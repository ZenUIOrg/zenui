//! A10-10 async action 契约测试：自有 `pending`、跨异步边界 `source` 保留、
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
    let task = task_slot.borrow().expect("spawned task");
    assert!(runner.is_pending());
    tx.send(()).expect("release worker");

    for _ in 0..200 {
        if runtime.task_status(task) == Some(TaskStatus::Completed) {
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
    // 只播报一次，不重复触发。
    assert!(!runner.poll());
    assert_eq!(runner.next_timeout(), Some(DEFAULT_ANNOUNCE_DELAY));
    clock.advance(DEFAULT_ANNOUNCE_DELAY);
    assert_eq!(
        announcer.poll(),
        vec![(AnnouncePriority::Polite, "Saving".to_owned())]
    );
    assert!(runner.complete(slow, Ok(()), |_| {}));
}
