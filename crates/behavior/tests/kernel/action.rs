//! 异步 action 契约测试：自有 `pending`、跨异步边界 `source` 保留、
//! 失败进入 error 状态、卸载取消迟到结果与超时礼貌播报。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use zenui_behavior::announce::{
    AnnouncePriority, Announcer, DEFAULT_ANNOUNCE_DELAY, RecordingAnnouncementSink,
};
use zenui_behavior::kernel::{
    ActionConfig, ActionDetails, ActionRunner, ChangeReason, ChangeSource,
    DEFAULT_PENDING_ANNOUNCE_DELAY, FakeClock, SyncActionOutcome, resolve_source,
};
use zenui_macro::view;
use zenui_runtime::{Runtime, TaskStatus, mount_cx};

#[test]
fn pending_owned_by_action_contract_captures_errors_and_preserves_source_across_async() {
    let clock = FakeClock::new();
    let runner: ActionRunner<String, FakeClock> = ActionRunner::new(clock.clone());
    assert!(!runner.is_pending());
    assert_eq!(runner.error(), None);

    // 同步成功不进入 pending，直接保留触发来源。
    let sync_source = Rc::new(Cell::new(None));
    let sync_res = runner.run_sync(
        ChangeSource::Mouse,
        |details| {
            assert_eq!(details.source(), ChangeSource::Mouse);
            Ok(true)
        },
        {
            let sync_source = Rc::clone(&sync_source);
            move |details| sync_source.set(Some(details.source()))
        },
    );
    assert_eq!(sync_res, SyncActionOutcome::Completed);
    assert!(!runner.is_pending());
    assert_eq!(sync_source.get(), Some(ChangeSource::Mouse));

    // 同步失败进入 error 状态而不逃逸。
    let failed_sync = runner.run_sync(
        ChangeSource::Keyboard,
        |_details| Err("validation failed".to_owned()),
        |_| unreachable!("failed sync action must not invoke on_done"),
    );
    assert_eq!(failed_sync, SyncActionOutcome::Failed);
    assert_eq!(runner.error().as_deref(), Some("validation failed"));

    // 开启异步动作：自动进入 pending 并清除上次错误，期间拒绝并发重入。
    let token = runner
        .start(ChangeSource::Agent)
        .expect("start async action");
    assert!(runner.is_pending());
    assert_eq!(runner.error(), None);
    assert_eq!(runner.active_source(), Some(ChangeSource::Agent));
    assert!(runner.start(ChangeSource::Mouse).is_none());

    // 异步成功结算：退出 pending；显式携带 ActionDetails 时跨边界保留 Agent，
    // 不携带时按 Programmatic 报告。
    let resolved_with_details = Rc::new(Cell::new(None));
    let resolved_without_details = Rc::new(Cell::new(None));
    assert!(runner.complete(token, Ok(()), {
        let resolved_with_details = Rc::clone(&resolved_with_details);
        let resolved_without_details = Rc::clone(&resolved_without_details);
        move |details: ActionDetails| {
            assert_eq!(details.source(), ChangeSource::Agent);
            resolved_with_details.set(Some(details.resolve_change(ChangeReason::Imperative, None)));
            resolved_without_details.set(Some(resolve_source(
                ChangeReason::Imperative,
                None,
                None,
            )));
        }
    }));
    assert!(!runner.is_pending());
    assert_eq!(resolved_with_details.get(), Some(ChangeSource::Agent));
    assert_eq!(
        resolved_without_details.get(),
        Some(ChangeSource::Programmatic)
    );

    // 非 Agent 来源（如 Touch 按下保存按钮后异步关闭对话框）：携带 details 跨异步保留 Touch。
    let touch_token = runner.start(ChangeSource::Touch).expect("start touch");
    let close_source = Rc::new(Cell::new(None));
    assert!(runner.complete(touch_token, Ok(()), {
        let close_source = Rc::clone(&close_source);
        move |details| {
            close_source.set(Some(details.resolve_change(ChangeReason::ClosePress, None)));
        }
    }));
    assert_eq!(close_source.get(), Some(ChangeSource::Touch));

    // 异步失败：退出 pending，错误写入部件 error 状态，不调用 on_done。
    let err_token = runner.start(ChangeSource::Mouse).expect("start failing");
    assert!(
        runner.complete(err_token, Err("network timeout".to_owned()), |_| {
            unreachable!("failed async action must not invoke on_done")
        })
    );
    assert!(!runner.is_pending());
    assert_eq!(runner.error().as_deref(), Some("network timeout"));
}

#[test]
fn unmount_cancels_in_flight_action_and_ignores_late_results() {
    let clock = FakeClock::new();
    let runner: ActionRunner<&'static str, FakeClock> = ActionRunner::new(clock.clone());
    let done_calls = Rc::new(Cell::new(0usize));
    let cancel_calls = Rc::new(Cell::new(0usize));

    let mut runtime = Runtime::new();
    let token_slot = Rc::new(RefCell::new(None));
    runtime
        .mount({
            let runner = runner.clone();
            let cancel_calls = Rc::clone(&cancel_calls);
            let token_slot = Rc::clone(&token_slot);
            move || {
                let mut cx = mount_cx()?;
                runner.bind_owner(&mut cx)?;
                let token = runner.start(ChangeSource::Keyboard).expect("start");
                runner.set_cancel_hook(token, {
                    let cancel_calls = Rc::clone(&cancel_calls);
                    move || cancel_calls.set(cancel_calls.get() + 1)
                });
                *token_slot.borrow_mut() = Some(token);
                view! {
                    root = ::zenui_runtime;
                    <text>"action"</text>
                }
            }
        })
        .expect("mount");

    let token = token_slot.borrow().expect("token");
    assert!(runner.is_pending());

    // 卸载组件：立即触发取消钩子并离开 pending。
    runtime.quit().expect("quit");
    assert!(runner.is_disposed());
    assert!(!runner.is_pending());
    assert_eq!(cancel_calls.get(), 1);

    // 迟到的成功或失败结果均被静默忽略，不产生任何状态变化或回调。
    assert!(!runner.complete(token, Ok(()), {
        let done_calls = Rc::clone(&done_calls);
        move |_| done_calls.set(done_calls.get() + 1)
    }));
    assert!(!runner.complete(token, Err("late error"), |_| {}));
    assert_eq!(done_calls.get(), 0);
    assert_eq!(runner.error(), None);
}

#[test]
fn run_task_integrates_with_runtime_task_scope_and_preserves_source_and_cancel() {
    let clock = FakeClock::new();
    let runner: ActionRunner<&'static str, FakeClock> = ActionRunner::new(clock.clone());
    let (tx, rx) = mpsc::channel::<()>();
    let rx_slot = Rc::new(RefCell::new(Some(rx)));
    let task_slot = Rc::new(RefCell::new(None));
    let delivered = Rc::new(RefCell::new(Vec::<(i32, ChangeSource)>::new()));

    let mut runtime = Runtime::new();
    let scope = runtime.task_scope();
    runtime
        .mount({
            let runner = runner.clone();
            let rx_slot = Rc::clone(&rx_slot);
            let task_slot = Rc::clone(&task_slot);
            let delivered = Rc::clone(&delivered);
            move || {
                let mut cx = mount_cx()?;
                runner.bind_owner(&mut cx)?;
                let click_runner = runner.clone();
                view! {
                    root = ::zenui_runtime;
                    <button
                        aria:label="Save"
                        on:click={move || {
                            let rx = rx_slot.borrow_mut().take().expect("rx");
                            let delivered = Rc::clone(&delivered);
                            let task = click_runner
                                .run_task(
                                    scope,
                                    ChangeSource::Keyboard,
                                    move |_cancel| {
                                        let _ = rx.recv();
                                        Ok(42_i32)
                                    },
                                    move |value, details| {
                                        delivered.borrow_mut().push((value, details.source()));
                                    },
                                )
                                .expect("spawn task action");
                            *task_slot.borrow_mut() = Some(task);
                        }}
                    >"Save"</button>
                }
            }
        })
        .expect("mount");

    runtime.click_label("Save").expect("click save");
    let task = task_slot.borrow_mut().take().expect("spawned task");
    assert!(runner.is_pending());
    tx.send(()).expect("release worker");

    for _ in 0..200 {
        if runtime.task_status(task.task()) == Some(TaskStatus::Completed) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let report = runtime.drive_tasks().expect("drive tasks");
    assert_eq!(report.delivered, 1);
    assert!(!runner.is_pending());
    assert_eq!(*delivered.borrow(), vec![(42, ChangeSource::Keyboard)]);
}

#[test]
fn pending_past_threshold_announces_politely_while_fast_or_canceled_stays_silent() {
    let clock = FakeClock::new();
    let sink = RecordingAnnouncementSink::new();
    let announcer = Announcer::new(clock.clone());
    announcer.set_sink(sink.clone());
    let runner: ActionRunner<&'static str, FakeClock> = ActionRunner::with_config(
        clock.clone(),
        ActionConfig::default().pending_announcement("Saving"),
    )
    .with_announcer(announcer.clone());

    // 1. 快速完成的动作在阈值前结算：不发出任何播报。
    let fast = runner.start(ChangeSource::Mouse).expect("fast start");
    clock.advance(DEFAULT_PENDING_ANNOUNCE_DELAY - Duration::from_millis(1));
    assert!(!runner.poll());
    assert!(runner.complete(fast, Ok(()), |_| {}));
    clock.advance(DEFAULT_PENDING_ANNOUNCE_DELAY);
    assert!(!runner.poll());
    assert!(announcer.poll().is_empty());
    assert!(sink.take_events().is_empty());

    // 2. 慢动作持续超过 1000 ms：触发礼貌播报，再经播报器 100 ms 延迟写入区域。
    let slow = runner.start(ChangeSource::Keyboard).expect("slow start");
    assert_eq!(runner.next_timeout(), Some(DEFAULT_PENDING_ANNOUNCE_DELAY));
    clock.advance(DEFAULT_PENDING_ANNOUNCE_DELAY);
    assert!(runner.poll());
    // 只播报一次，不重复触发；播报完成后自身不再返回非空超时（避免 0ms 忙等），
    // 播报器自己的延迟由 `announcer.next_timeout()` 驱动。
    assert!(!runner.poll());
    assert_eq!(runner.next_timeout(), None);
    assert_eq!(announcer.next_timeout(), Some(DEFAULT_ANNOUNCE_DELAY));
    clock.advance(DEFAULT_ANNOUNCE_DELAY);
    assert_eq!(
        announcer.poll(),
        vec![(AnnouncePriority::Polite, "Saving".to_owned())]
    );
    assert!(runner.complete(slow, Ok(()), |_| {}));

    // 3. 未挂载播报器时 `next_timeout()` 始终为 `None`，且超过阈值调用 `poll()` 不得消费等待播报；
    //    之后补装 `set_announcer(Some(..))` 再 `poll()` 仍可发出等待播报。
    let silent_runner: ActionRunner<&'static str, FakeClock> = ActionRunner::with_config(
        clock.clone(),
        ActionConfig::default().pending_announcement("Late announcer"),
    );
    let silent_token = silent_runner.start(ChangeSource::Mouse).expect("start");
    assert_eq!(silent_runner.next_timeout(), None);
    clock.advance(DEFAULT_PENDING_ANNOUNCE_DELAY * 2);
    assert!(!silent_runner.poll());

    let late_announcer = Announcer::new(clock.clone());
    silent_runner.set_announcer(Some(late_announcer.clone()));
    assert_eq!(silent_runner.next_timeout(), Some(Duration::ZERO));
    assert!(silent_runner.poll());
    clock.advance(DEFAULT_ANNOUNCE_DELAY);
    assert_eq!(
        late_announcer.poll(),
        vec![(AnnouncePriority::Polite, "Late announcer".to_owned())]
    );
    assert!(silent_runner.complete(silent_token, Ok(()), |_| {}));
}

#[test]
fn foreign_runner_token_disposed_run_sync_and_external_task_cancel_are_safe() {
    let clock = FakeClock::new();
    let runner_a: ActionRunner<&'static str, FakeClock> = ActionRunner::new(clock.clone());
    let runner_b: ActionRunner<&'static str, FakeClock> = ActionRunner::new(clock.clone());

    let token_a = runner_a.start(ChangeSource::Mouse).expect("start a");
    let token_b = runner_b.start(ChangeSource::Keyboard).expect("start b");
    // 跨 runner 的同代令牌不能结算彼此的动作。
    assert!(!runner_a.complete(token_b, Ok(()), |_| {
        unreachable!("foreign token must be rejected");
    }));
    assert!(!runner_b.complete(token_a, Err("wrong runner"), |_| {}));
    assert!(runner_a.is_pending());
    assert!(runner_b.is_pending());
    assert!(runner_a.complete(token_a, Ok(()), |_| {}));
    assert!(runner_b.complete(token_b, Ok(()), |_| {}));

    // 同步回调内 dispose 后，后续 `on_done` 不再触发。
    let done_called = Rc::new(Cell::new(false));
    let outcome = runner_a.run_sync(
        ChangeSource::Mouse,
        {
            let runner = runner_a.clone();
            move |_| {
                runner.dispose();
                Ok(true)
            }
        },
        {
            let done_called = Rc::clone(&done_called);
            move |_| done_called.set(true)
        },
    );
    assert_eq!(outcome, SyncActionOutcome::Rejected);
    assert!(!done_called.get());

    // 通过底层 `Runtime::cancel_task` 外部取消任务时，RAII 守卫自动清除 `is_pending()`。
    let runner_c: ActionRunner<&'static str, FakeClock> = ActionRunner::new(clock);
    let (tx, rx) = mpsc::channel::<()>();
    let rx_slot = Rc::new(RefCell::new(Some(rx)));
    let task_slot = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::new();
    let scope = runtime.task_scope();
    runtime
        .mount({
            let runner_c = runner_c.clone();
            let rx_slot = Rc::clone(&rx_slot);
            let task_slot = Rc::clone(&task_slot);
            move || {
                let mut cx = mount_cx()?;
                runner_c.bind_owner(&mut cx)?;
                let click_runner = runner_c.clone();
                view! {
                    root = ::zenui_runtime;
                    <button
                        aria:label="Start Cancelable"
                        on:click={move || {
                            let rx = rx_slot.borrow_mut().take().expect("rx");
                            let action_task = click_runner
                                .run_task(
                                    scope,
                                    ChangeSource::Keyboard,
                                    move |_cancel| {
                                        let _ = rx.recv();
                                        Ok(7_i32)
                                    },
                                    |_val, _details| {
                                        unreachable!("cancelled task must not invoke on_done")
                                    },
                                )
                                .expect("spawn task");
                            *task_slot.borrow_mut() = Some(action_task);
                        }}
                    >"Start"</button>
                }
            }
        })
        .expect("mount");
    runtime.click_label("Start Cancelable").expect("start task");
    let action_task = task_slot.borrow_mut().take().expect("spawned task");
    assert!(runner_c.is_pending());
    runtime
        .cancel_task(action_task.task())
        .expect("cancel task");
    let _ = tx.send(());
    for _ in 0..200 {
        if matches!(
            runtime.task_status(action_task.task()),
            Some(TaskStatus::Cancelled | TaskStatus::Completed)
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let _ = runtime.drive_tasks().expect("drive tasks");
    assert!(!runner_c.is_pending());
}

#[test]
fn action_runner_drops_hooks_and_errors_outside_borrow() {
    struct ReenterOnDrop {
        runner: ActionRunner<ReenterErr, FakeClock>,
        dropped: Rc<Cell<usize>>,
    }
    impl Drop for ReenterOnDrop {
        fn drop(&mut self) {
            let _ = self.runner.is_pending();
            self.dropped.set(self.dropped.get() + 1);
        }
    }
    struct ReenterErr {
        runner: ActionRunner<ReenterErr, FakeClock>,
        dropped: Rc<Cell<usize>>,
    }
    impl Drop for ReenterErr {
        fn drop(&mut self) {
            let _ = self.runner.is_pending();
            self.dropped.set(self.dropped.get() + 1);
        }
    }

    let clock = FakeClock::new();
    let runner: ActionRunner<ReenterErr, FakeClock> = ActionRunner::new(clock);
    let hook_drops = Rc::new(Cell::new(0usize));
    let err_drops = Rc::new(Cell::new(0usize));

    let tok1 = runner.start(ChangeSource::Mouse).expect("start 1");
    let guard = ReenterOnDrop {
        runner: runner.clone(),
        dropped: Rc::clone(&hook_drops),
    };
    runner.set_cancel_hook(tok1, move || {
        let _keep = &guard;
    });
    assert!(runner.complete(
        tok1,
        Err(ReenterErr {
            runner: runner.clone(),
            dropped: Rc::clone(&err_drops),
        }),
        |_| {}
    ));
    assert_eq!(hook_drops.get(), 1);
    runner.clear_error();
    assert_eq!(err_drops.get(), 1);
}

#[test]
fn action_runner_error_drop_reentry_and_panic_do_not_corrupt_state() {
    struct DisposeOnDrop {
        runner: ActionRunner<DisposeOnDrop, FakeClock>,
        should_dispose: bool,
        should_panic: bool,
    }
    impl Drop for DisposeOnDrop {
        fn drop(&mut self) {
            if self.should_dispose {
                self.runner.dispose();
            }
            if self.should_panic {
                panic!("boom in E::Drop");
            }
        }
    }

    let clock = FakeClock::new();

    // 1. `run_sync` 释放旧错误时 `E::Drop` 重入 `dispose()`：用户动作绝不能再被执行。
    let r1: ActionRunner<DisposeOnDrop, FakeClock> = ActionRunner::new(clock.clone());
    let _ = r1.run_sync(
        ChangeSource::Mouse,
        |_| {
            Err(DisposeOnDrop {
                runner: r1.clone(),
                should_dispose: true,
                should_panic: false,
            })
        },
        |_| {},
    );
    let ran = Rc::new(Cell::new(false));
    let out = r1.run_sync(
        ChangeSource::Mouse,
        {
            let ran = Rc::clone(&ran);
            move |_| {
                ran.set(true);
                Ok(true)
            }
        },
        |_| {},
    );
    assert_eq!(out, SyncActionOutcome::Rejected);
    assert!(!ran.get());

    // 2. `start` 释放旧错误时 `E::Drop` 重入 `dispose()`：必须返回 `None`，不发放失效令牌。
    let r2: ActionRunner<DisposeOnDrop, FakeClock> = ActionRunner::new(clock.clone());
    let _ = r2.run_sync(
        ChangeSource::Mouse,
        |_| {
            Err(DisposeOnDrop {
                runner: r2.clone(),
                should_dispose: true,
                should_panic: false,
            })
        },
        |_| {},
    );
    assert!(r2.start(ChangeSource::Keyboard).is_none());
    assert!(!r2.is_pending());

    // 3. `start` 释放旧错误时 `E::Drop` 发生 panic：运行器不得卡死在 `is_pending() == true`。
    let r3: ActionRunner<DisposeOnDrop, FakeClock> = ActionRunner::new(clock);
    let _ = r3.run_sync(
        ChangeSource::Mouse,
        |_| {
            Err(DisposeOnDrop {
                runner: r3.clone(),
                should_dispose: false,
                should_panic: true,
            })
        },
        |_| {},
    );
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = r3.start(ChangeSource::Mouse);
    }));
    assert!(panicked.is_err());
    assert!(
        !r3.is_pending(),
        "panicking old error drop during start must not wedge ActionRunner pending"
    );
    let tok = r3
        .start(ChangeSource::Mouse)
        .expect("can still start cleanly");
    assert!(r3.complete(tok, Ok(()), |_| {}));
}

#[test]
fn action_runner_complete_revalidates_after_hook_drop_and_clock_reentry_is_safe() {
    use zenui_behavior::kernel::Clock;

    struct HookGuard {
        on_drop: Option<Box<dyn FnOnce()>>,
    }
    impl Drop for HookGuard {
        fn drop(&mut self) {
            if let Some(f) = self.on_drop.take() {
                f();
            }
        }
    }

    let clock = FakeClock::new();

    // 1. `complete(Ok(()))` 释放旧取消钩子时重入 `dispose()`：`on_done` 绝不能运行且返回 `false`。
    let r1: ActionRunner<&'static str, FakeClock> = ActionRunner::new(clock.clone());
    let tok1 = r1.start(ChangeSource::Mouse).expect("start r1");
    let guard1 = HookGuard {
        on_drop: Some(Box::new({
            let r = r1.clone();
            move || r.dispose()
        })),
    };
    r1.set_cancel_hook(tok1, move || {
        let _keep = guard1;
    });
    let done1 = Rc::new(Cell::new(false));
    assert!(
        !r1.complete(tok1, Ok(()), {
            let done = Rc::clone(&done1);
            move |_| done.set(true)
        }),
        "complete must return false when cancel hook drop disposes the runner"
    );
    assert!(r1.is_disposed());
    assert!(!done1.get());

    // 2. `complete(Ok(()))` 释放旧取消钩子时重入 `start()`：旧 `on_done` 不得运行，新动作保持 pending。
    let r2: ActionRunner<&'static str, FakeClock> = ActionRunner::new(clock.clone());
    let tok2 = r2.start(ChangeSource::Mouse).expect("start r2");
    let next_tok: Rc<RefCell<Option<zenui_behavior::kernel::ActionToken>>> =
        Rc::new(RefCell::new(None));
    let guard2 = HookGuard {
        on_drop: Some(Box::new({
            let r = r2.clone();
            let slot = Rc::clone(&next_tok);
            move || {
                *slot.borrow_mut() = r.start(ChangeSource::Keyboard);
            }
        })),
    };
    r2.set_cancel_hook(tok2, move || {
        let _keep = guard2;
    });
    let done2 = Rc::new(Cell::new(false));
    assert!(
        !r2.complete(tok2, Ok(()), {
            let done = Rc::clone(&done2);
            move |_| done.set(true)
        }),
        "complete must suppress old on_done when cancel hook drop starts a newer action"
    );
    assert!(!done2.get());
    assert!(r2.is_pending());
    let tok2_new = next_tok
        .borrow_mut()
        .take()
        .expect("re-entrant start token");
    assert!(r2.complete(tok2_new, Ok(()), |_| {}));
    assert!(!r2.is_pending());

    // 3. `run_sync` 内部调用 `dispose()` 并返回 `Err`：必须返回 `Rejected` 且不写入错误。
    let r3: ActionRunner<&'static str, FakeClock> = ActionRunner::new(clock);
    let out3 = r3.run_sync(
        ChangeSource::Mouse,
        |_| {
            r3.dispose();
            Err("ignored after dispose")
        },
        |_| unreachable!("on_done must not run on Err"),
    );
    assert_eq!(out3, SyncActionOutcome::Rejected);
    assert_eq!(r3.error(), None);

    // 4. 注入时钟 `Clock::now()` 重入读取 `ActionRunner` 状态不得触发 `RefCell` 借用冲突。
    #[derive(Clone)]
    struct ReentrantClock {
        inner: FakeClock,
        runner: Rc<RefCell<Option<ActionRunner<&'static str, ReentrantClock>>>>,
        reads: Rc<Cell<usize>>,
    }
    impl Clock for ReentrantClock {
        fn now(&self) -> Duration {
            if let Some(runner) = self.runner.borrow().as_ref() {
                let _ = runner.is_pending();
                let _ = runner.error();
                self.reads.set(self.reads.get() + 1);
            }
            self.inner.now()
        }
    }

    let inner_clock = FakeClock::new();
    let reads = Rc::new(Cell::new(0usize));
    let runner_slot: Rc<RefCell<Option<ActionRunner<&'static str, ReentrantClock>>>> =
        Rc::new(RefCell::new(None));
    let rclock = ReentrantClock {
        inner: inner_clock.clone(),
        runner: Rc::clone(&runner_slot),
        reads: Rc::clone(&reads),
    };
    let announcer = Announcer::new(rclock.clone());
    let r4: ActionRunner<&'static str, ReentrantClock> =
        ActionRunner::new(rclock).with_announcer(announcer);
    *runner_slot.borrow_mut() = Some(r4.clone());

    let tok4 = r4
        .start(ChangeSource::Mouse)
        .expect("start with reentrant clock");
    let _ = r4.next_timeout();
    inner_clock.advance(Duration::from_millis(1200));
    assert!(r4.poll());
    assert!(reads.get() >= 3);
    assert!(r4.complete(tok4, Ok(()), |_| {}));
    *runner_slot.borrow_mut() = None;
}
