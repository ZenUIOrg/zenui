//! owner teardown 的 panic 收敛与完整性。
//!
//! 释放批次在 `RefCell<State>` 借用之外析构用户值；单条 `Drop` panic 收敛为
//! `RuntimeDiagnostic::CleanupPanicked`，同批次其余资源仍然释放、槽位回到
//! free list。应用 owner 的 cleanup 在 `quit` 时恰好运行一次，失败的
//! `setup`/根挂载也会运行本次尝试登记过的 cleanup。

#![allow(unused_braces)]

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use zenui_macro::view;
use zenui_runtime::RuntimeDiagnostic;
use zenui_runtime::prelude::*;

/// `armed` 之后析构即 panic 的值；用来证明释放批次收敛用户 `Drop`。
#[derive(Clone)]
struct PanicOnDrop {
    armed: Rc<Cell<bool>>,
    message: &'static str,
}

impl PanicOnDrop {
    fn new(armed: &Rc<Cell<bool>>, message: &'static str) -> Self {
        Self {
            armed: Rc::clone(armed),
            message,
        }
    }
}

impl PartialEq for PanicOnDrop {
    fn eq(&self, other: &Self) -> bool {
        self.message == other.message
    }
}

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        if self.armed.get() {
            panic!("{}", self.message);
        }
    }
}

/// 析构时读取另一个仍存活的 Signal；State 借用未释放时会触发 borrow panic。
#[derive(Clone)]
struct ReadOnDrop {
    source: Signal<i32>,
    seen: Rc<Cell<i32>>,
}

impl PartialEq for ReadOnDrop {
    fn eq(&self, _other: &Self) -> bool {
        false
    }
}

impl Drop for ReadOnDrop {
    fn drop(&mut self) {
        self.seen.set(self.source.get());
    }
}

/// 析构时读取自己被释放的 Signal；按 `ReadFault::Disposed` 契约 panic，
/// 由释放批次收敛，而不是 `RefCell` 的 borrow panic。
#[derive(Clone)]
struct SelfReadOnDrop {
    handle: Rc<Cell<Option<Signal<SelfReadOnDrop>>>>,
}

impl PartialEq for SelfReadOnDrop {
    fn eq(&self, _other: &Self) -> bool {
        false
    }
}

impl Drop for SelfReadOnDrop {
    fn drop(&mut self) {
        if let Some(signal) = self.handle.get() {
            let _ = signal.get();
        }
    }
}

fn cleanup_messages(app: &mut Runtime) -> Vec<String> {
    app.take_diagnostics()
        .into_iter()
        .filter_map(|diagnostic| match diagnostic {
            RuntimeDiagnostic::CleanupPanicked(panic) => Some(panic.message().to_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_panicking_signal_value_drop_is_contained_during_close_window() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", {
            let armed = Rc::clone(&armed);
            move |_| {
                let _first = signal(PanicOnDrop::new(&armed, "first value drop boom"));
                let _plain = signal(11_i32);
                let _second = signal(PanicOnDrop::new(&armed, "second value drop boom"));
                let bomb_memo = memo({
                    let armed = Rc::clone(&armed);
                    move || PanicOnDrop::new(&armed, "memo value drop boom")
                });
                // 未 armed 时先算出最后值，让释放路径同时析构 memo 值。
                let _ = bomb_memo.get();
                let _plain_memo = memo(|| 5_i32);
                let _ = _plain_memo.get();
                let compute_bomb = PanicOnDrop::new(&armed, "memo compute drop boom");
                let _compute_memo = memo(move || {
                    let _keep = &compute_bomb;
                    7_i32
                });
                view! { <view /> }
            }
        })
        .expect("open the window");
    let before = app.storage_report();
    armed.set(true);
    let contained = catch_unwind(AssertUnwindSafe(|| app.close_window(window)));
    // 先解除剩余析构炸弹：预修复版本会让它们留在槽位里，测试失败时的
    // unwind 不能再次触发 panic。
    armed.set(false);
    let close =
        contained.unwrap_or_else(|_| panic!("a user value destructor panic escaped close_window"));
    close.expect("a user value destructor panic is contained by the close");

    assert_eq!(
        app.live_signals(),
        0,
        "every signal in the batch is released"
    );
    assert_eq!(app.live_memos(), 0, "every memo in the batch is released");
    let after = app.storage_report();
    assert_eq!(
        after.free_signal_slots,
        before.free_signal_slots + 3,
        "the release batch continues after the panic and every signal slot returns to the free list"
    );
    assert_eq!(
        after.free_memo_slots,
        before.free_memo_slots + 3,
        "memo values and compute closures release like signals"
    );
    let messages = cleanup_messages(&mut app);
    for expected in [
        "first value drop boom",
        "second value drop boom",
        "memo value drop boom",
        "memo compute drop boom",
    ] {
        assert!(
            messages.iter().any(|message| message == expected),
            "missing contained drop panic {expected:?}: {messages:?}"
        );
    }
}

#[test]
fn an_event_handler_capture_with_a_panicking_drop_is_contained_on_close() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", {
            let armed = Rc::clone(&armed);
            move |_| {
                let bomb = PanicOnDrop::new(&armed, "handler drop boom");
                view! {
                    <view>
                        <button
                            aria:label="probe"
                            on:click={move || {
                                let _keep = &bomb;
                            }}
                        >"Probe"</button>
                    </view>
                }
            }
        })
        .expect("open the window");
    armed.set(true);
    let contained = catch_unwind(AssertUnwindSafe(|| app.close_window(window)));
    armed.set(false);
    let close = contained
        .unwrap_or_else(|_| panic!("the handler capture destructor panic escaped close_window"));
    close.expect("a handler capture destructor panic is contained by the close");

    let messages = cleanup_messages(&mut app);
    assert!(
        messages
            .iter()
            .any(|message| message == "handler drop boom"),
        "the event handler capture is dropped in the release batch: {messages:?}"
    );
}

#[test]
fn a_reentrant_signal_read_from_drop_is_contained() {
    let seen = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    let owner = app.app_owner();
    let live = app.signal_in(owner, 41_i32).expect("app-owned signal");
    let window = app
        .open_window("main", {
            let seen = Rc::clone(&seen);
            move |_| {
                let _ = signal(ReadOnDrop {
                    source: live,
                    seen: Rc::clone(&seen),
                });
                view! { <view /> }
            }
        })
        .expect("open the window");

    let contained = catch_unwind(AssertUnwindSafe(|| app.close_window(window)));
    let close =
        contained.unwrap_or_else(|_| panic!("the reentrant read panicked through close_window"));
    close.expect("the drop reads a live signal without hitting the state borrow");

    assert_eq!(
        seen.get(),
        41,
        "a live app-owned signal is readable from a released window value's Drop"
    );
    assert!(
        cleanup_messages(&mut app).is_empty(),
        "the reentrant read needs no containment diagnostic"
    );
}

#[test]
fn a_disposed_reentrant_read_from_drop_is_contained_without_a_borrow_panic() {
    let handle = Rc::new(Cell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", {
            let handle = Rc::clone(&handle);
            move |_| {
                let value = signal(SelfReadOnDrop {
                    handle: Rc::clone(&handle),
                });
                handle.set(Some(value));
                view! { <view /> }
            }
        })
        .expect("open the window");

    let contained = catch_unwind(AssertUnwindSafe(|| app.close_window(window)));
    let close = contained
        .unwrap_or_else(|_| panic!("the disposed reentrant read panicked through close_window"));
    close.expect("a disposed read from Drop is contained by the release batch");

    let messages = cleanup_messages(&mut app);
    assert!(
        messages
            .iter()
            .any(|message| message.contains("disposed owner")),
        "the reentrant read hits the typed disposed-owner path: {messages:?}"
    );
    assert!(
        !messages.iter().any(|message| message.contains("borrow")),
        "the read never observes the state RefCell borrow: {messages:?}"
    );
}

#[test]
fn an_application_owner_cleanup_runs_exactly_once_on_quit() {
    let runs = Rc::new(Cell::new(0));
    let seen = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    let owner = app.app_owner();
    let _value = app
        .setup({
            let runs = Rc::clone(&runs);
            let seen = Rc::clone(&seen);
            move || {
                let value = signal(41_i32);
                on_cleanup({
                    let runs = Rc::clone(&runs);
                    let seen = Rc::clone(&seen);
                    move || {
                        runs.set(runs.get() + 1);
                        seen.set(value.get());
                    }
                });
                value
            }
        })
        .expect("application setup");
    let _window = app
        .open_window("main", |_| view! { <view /> })
        .expect("open a window");

    app.quit().expect("quit the session");
    assert_eq!(runs.get(), 1, "the application-owner cleanup runs on quit");
    assert_eq!(
        seen.get(),
        41,
        "the cleanup reads app signals before their release"
    );
    assert!(
        matches!(app.signal_in(owner, 1_i32), Err(CreationError::StaleOwner)),
        "quit disposes the application owner"
    );

    app.quit().expect("quit is idempotent");
    assert_eq!(
        runs.get(),
        1,
        "the application-owner cleanup runs exactly once"
    );
}

#[test]
fn a_root_mount_cleanup_runs_on_quit() {
    let runs = Rc::new(Cell::new(0));
    let seen = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let runs = Rc::clone(&runs);
        let seen = Rc::clone(&seen);
        move || {
            let value = signal(6_i32);
            on_cleanup({
                let runs = Rc::clone(&runs);
                let seen = Rc::clone(&seen);
                move || {
                    runs.set(runs.get() + 1);
                    seen.set(value.get());
                }
            });
            view! { <view><text>"root"</text></view> }
        }
    })
    .expect("mount the headless root");

    app.quit().expect("quit the session");
    assert_eq!(
        runs.get(),
        1,
        "a root factory cleanup belongs to the application owner and runs on quit"
    );
    assert_eq!(seen.get(), 6, "the cleanup reads the root's signal");
    assert_eq!(
        app.live_signals(),
        0,
        "the headless root's application-owner resources are released"
    );
    assert_eq!(
        app.texts().len(),
        0,
        "the headless root tree is released with the session"
    );
}

#[test]
fn an_application_owner_cleanup_does_not_run_when_a_window_closes() {
    let runs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.setup({
        let runs = Rc::clone(&runs);
        move || {
            on_cleanup({
                let runs = Rc::clone(&runs);
                move || runs.set(runs.get() + 1)
            });
        }
    })
    .expect("application setup");
    let window = app
        .open_window("main", |_| view! { <view /> })
        .expect("open a window");

    app.close_window(window).expect("close the window");
    assert_eq!(
        runs.get(),
        0,
        "closing a window keeps the application owner alive"
    );
}

#[test]
fn a_failed_application_setup_runs_cleanups_registered_before_the_failure() {
    let runs = Rc::new(Cell::new(0));
    let seen = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .setup({
            let runs = Rc::clone(&runs);
            let seen = Rc::clone(&seen);
            move || -> i32 {
                let value = signal(7_i32);
                on_cleanup({
                    let runs = Rc::clone(&runs);
                    let seen = Rc::clone(&seen);
                    move || {
                        runs.set(runs.get() + 1);
                        seen.set(value.get());
                    }
                });
                panic!("setup boom");
            }
        })
        .expect_err("the setup panics");
    assert!(matches!(error, MountError::Panic(_)));
    assert_eq!(
        runs.get(),
        1,
        "the failed setup still runs the cleanups registered before the failure"
    );
    assert_eq!(
        seen.get(),
        7,
        "the cleanup runs before the failed attempt's resources are released"
    );
    assert_eq!(
        app.live_signals(),
        0,
        "the failed attempt's signal is released"
    );

    app.setup(|| ()).expect("the failed setup can be retried");
    app.quit().expect("quit after the retry");
    assert_eq!(
        runs.get(),
        1,
        "the failed attempt's cleanup is not registered twice"
    );
}

#[test]
fn a_failed_root_mount_runs_cleanups_registered_before_the_failure() {
    let runs = Rc::new(Cell::new(0));
    let seen = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .mount({
            let runs = Rc::clone(&runs);
            let seen = Rc::clone(&seen);
            move || -> MountResult<MountPlan> {
                let value = signal(3_i32);
                on_cleanup({
                    let runs = Rc::clone(&runs);
                    let seen = Rc::clone(&seen);
                    move || {
                        runs.set(runs.get() + 1);
                        seen.set(value.get());
                    }
                });
                Err(MountError::Component("root rejected"))
            }
        })
        .expect_err("the root mount fails");
    assert_eq!(error, MountError::Component("root rejected"));
    assert_eq!(
        runs.get(),
        1,
        "the failed root mount runs the cleanups registered before the failure"
    );
    assert_eq!(seen.get(), 3);
    assert_eq!(
        app.live_signals(),
        0,
        "the failed attempt's signal is released"
    );
}

#[test]
fn a_panicking_application_value_drop_is_contained_during_quit() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    let _value = app
        .setup({
            let armed = Rc::clone(&armed);
            move || signal(PanicOnDrop::new(&armed, "app value drop boom"))
        })
        .expect("application setup");
    let _window = app
        .open_window("main", |_| view! { <view /> })
        .expect("open a window");
    let before = app.storage_report();
    armed.set(true);
    let contained = catch_unwind(AssertUnwindSafe(|| app.quit()));
    armed.set(false);
    let quit = contained
        .unwrap_or_else(|_| panic!("the application-owner value destructor panic escaped quit"));
    quit.expect("quit contains the application-owner value destructor panic");

    assert_eq!(app.live_signals(), 0);
    assert_eq!(
        app.storage_report().free_signal_slots,
        before.free_signal_slots + 1,
        "the app-owner signal slot returns to the free list"
    );
    let messages = cleanup_messages(&mut app);
    assert!(
        messages
            .iter()
            .any(|message| message == "app value drop boom"),
        "the quit release batch reports the contained drop: {messages:?}"
    );
}

#[test]
fn a_panicking_continuation_capture_is_contained_during_close_window() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", |_| view! { <view /> })
        .expect("open the window");
    let task = app
        .spawn_task(window.task_scope(), |_| 5_i32)
        .expect("spawn the window task");
    app.task_done(task, {
        let bomb = PanicOnDrop::new(&armed, "continuation capture boom");
        move |_| {
            let _keep = &bomb;
            Ok(())
        }
    })
    .expect("register the continuation");

    armed.set(true);
    let contained = catch_unwind(AssertUnwindSafe(|| app.close_window(window)));
    armed.set(false);
    let close = contained
        .unwrap_or_else(|_| panic!("a continuation capture destructor panic escaped close_window"));
    close.expect("the continuation capture destructor panic is contained by the close");

    assert!(
        !app.window_alive(window),
        "the close still releases the window after the contained panic"
    );
    let messages = cleanup_messages(&mut app);
    assert!(
        messages
            .iter()
            .any(|message| message == "continuation capture boom"),
        "the cancelled continuation is dropped in the release batch: {messages:?}"
    );

    // 取消仍然完整：worker 结果进入交付队列后作为丢弃结算，任务记录不残留
    // continuation。
    app.wait_for_tasks();
    let report = app
        .drive_tasks()
        .expect("the cancelled delivery is discarded");
    assert_eq!(report.discarded, 1, "the cancelled result is discarded");
    assert_eq!(
        app.task_status(task),
        Some(TaskStatus::Stale),
        "the task record settles as stale"
    );
}

#[test]
fn a_panicking_continuation_capture_is_contained_during_quit() {
    let armed = Rc::new(Cell::new(false));
    let runs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.setup({
        let runs = Rc::clone(&runs);
        move || {
            on_cleanup({
                let runs = Rc::clone(&runs);
                move || runs.set(runs.get() + 1)
            });
        }
    })
    .expect("application setup");
    let window = app
        .open_window("main", |_| view! { <view /> })
        .expect("open the window");
    let task = app
        .spawn_task(window.task_scope(), |_| 5_i32)
        .expect("spawn the window task");
    app.task_done(task, {
        let bomb = PanicOnDrop::new(&armed, "continuation capture boom");
        move |_| {
            let _keep = &bomb;
            Ok(())
        }
    })
    .expect("register the continuation");

    armed.set(true);
    let contained = catch_unwind(AssertUnwindSafe(|| app.quit()));
    armed.set(false);
    let quit = contained
        .unwrap_or_else(|_| panic!("a continuation capture destructor panic escaped quit"));
    quit.expect("quit contains the continuation capture destructor panic");

    assert_eq!(
        runs.get(),
        1,
        "the application-owner cleanup still runs after the contained panic"
    );
    assert!(!app.session_alive(), "the session still ends");
    assert!(app.windows().is_empty(), "every activation is released");
    let messages = cleanup_messages(&mut app);
    assert!(
        messages
            .iter()
            .any(|message| message == "continuation capture boom"),
        "the cancelled continuation is dropped in the release batch: {messages:?}"
    );
}

#[test]
fn a_reentrant_signal_read_from_a_continuation_drop_is_contained() {
    let seen = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    let owner = app.app_owner();
    let live = app.signal_in(owner, 41_i32).expect("app-owned signal");
    let window = app
        .open_window("main", |_| view! { <view /> })
        .expect("open the window");
    let task = app
        .spawn_task(window.task_scope(), |_| ())
        .expect("spawn the window task");
    app.task_done(task, {
        let guard = ReadOnDrop {
            source: live,
            seen: Rc::clone(&seen),
        };
        move |_| {
            let _keep = &guard;
            Ok(())
        }
    })
    .expect("register the continuation");

    let contained = catch_unwind(AssertUnwindSafe(|| app.close_window(window)));
    let close =
        contained.unwrap_or_else(|_| panic!("the continuation drop panicked through close_window"));
    close.expect("the continuation drop reads a live signal outside the state borrow");

    assert_eq!(
        seen.get(),
        41,
        "a live app-owned signal is readable from a cancelled continuation's Drop"
    );
    let messages = cleanup_messages(&mut app);
    assert!(
        !messages.iter().any(|message| message.contains("borrow")),
        "the read never observes the state RefCell borrow: {messages:?}"
    );
    app.quit().expect("quit after the contained reentrant read");
}

#[test]
fn a_panicking_show_factory_capture_is_contained_on_close() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", {
            let armed = Rc::clone(&armed);
            move |_| {
                let show = signal(true);
                let bomb = PanicOnDrop::new(&armed, "show factory boom");
                // `then` 工厂归 Show payload 所有；关闭时随 payload 在释放
                // 批次里析构，而不是在 State 借用内。
                let then = move || -> MountResult<MountPlan> {
                    let _keep = &bomb;
                    Ok(MountPlan::new(vec![zenui_runtime::view::text_static(
                        "shown",
                    )]))
                };
                Ok(MountPlan::new(vec![zenui_runtime::view::element(
                    "view",
                    Vec::new(),
                    vec![zenui_runtime::view::show(show, then, None)],
                )]))
            }
        })
        .expect("open the window");
    assert!(
        app.texts().iter().any(|text| text == "shown"),
        "the Show branch mounts"
    );

    armed.set(true);
    let contained = catch_unwind(AssertUnwindSafe(|| app.close_window(window)));
    armed.set(false);
    let close =
        contained.unwrap_or_else(|_| panic!("the Show factory capture panic escaped close_window"));
    close.expect("the Show factory capture panic is contained by the close");

    let messages = cleanup_messages(&mut app);
    assert!(
        messages
            .iter()
            .any(|message| message == "show factory boom"),
        "the Show payload factory is dropped in the release batch: {messages:?}"
    );
}

#[test]
fn a_panicking_for_factory_capture_is_contained_on_close() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", {
            let armed = Rc::clone(&armed);
            move |_| {
                use crate::todo::{TodoFilter, TodoRow, TodoStore};
                let store = TodoStore::new();
                let rows = store.rows(TodoFilter::All);
                let bomb = PanicOnDrop::new(&armed, "for factory boom");
                view! {
                    <view>
                        <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                            {move |_item: RowView<TodoRow>| {
                                let _keep = &bomb;
                                view! { <text>"row"</text> }
                            }}
                        </For>
                    </view>
                }
            }
        })
        .expect("open the window");

    armed.set(true);
    let contained = catch_unwind(AssertUnwindSafe(|| app.close_window(window)));
    armed.set(false);
    let close =
        contained.unwrap_or_else(|_| panic!("the For factory capture panic escaped close_window"));
    close.expect("the For factory capture panic is contained by the close");

    let messages = cleanup_messages(&mut app);
    assert!(
        messages.iter().any(|message| message == "for factory boom"),
        "the For payload driver drops its row factory in the release batch: {messages:?}"
    );
}

#[test]
fn window_handler_captures_with_panicking_drops_are_contained_on_close() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let armed = Rc::clone(&armed);
        move |catalog| {
            catalog.menu("main", MenuSpec::new().command("main.capture", "Capture"))?;
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                {
                    let armed = Rc::clone(&armed);
                    move |window| {
                        let close_bomb = PanicOnDrop::new(&armed, "close handler drop boom");
                        window
                            .on_close(move |_| {
                                let _keep = &close_bomb;
                                CloseOutcome::Deny
                            })
                            .expect("register the close handler");
                        let keydown_bomb = PanicOnDrop::new(&armed, "keydown handler drop boom");
                        window
                            .on_keydown(move |_| {
                                let _keep = &keydown_bomb;
                                HandlerOutcome::Ok
                            })
                            .expect("register the keydown handler");
                        let drop_bomb = PanicOnDrop::new(&armed, "file drop handler drop boom");
                        window
                            .on_drop(move |_| {
                                let _keep = &drop_bomb;
                            })
                            .expect("register the file drop handler");
                        let command_bomb = PanicOnDrop::new(&armed, "command handler drop boom");
                        window
                            .on_command("main.capture", move |_| {
                                let _keep = &command_bomb;
                                HandlerOutcome::Ok
                            })
                            .expect("register the command handler");
                        let menu_bomb = PanicOnDrop::new(&armed, "menu state handler drop boom");
                        window
                            .on_menu_state(move |_| {
                                let _keep = &menu_bomb;
                                MenuCommandState::new(true, false)
                            })
                            .expect("register the menu state handler");
                        view! { <view /> }
                    }
                },
            )?;
            Ok(())
        }
    })
    .expect("declare the windows");
    let window = app.show("main").expect("show the window");

    armed.set(true);
    let contained = catch_unwind(AssertUnwindSafe(|| app.close_window(window)));
    armed.set(false);
    let close =
        contained.unwrap_or_else(|_| panic!("a window handler capture panic escaped close_window"));
    close.expect("the window handler capture panics are contained by the close");

    let messages = cleanup_messages(&mut app);
    for expected in [
        "close handler drop boom",
        "keydown handler drop boom",
        "file drop handler drop boom",
        "command handler drop boom",
        "menu state handler drop boom",
    ] {
        assert!(
            messages.iter().any(|message| message == expected),
            "missing contained handler capture drop {expected:?}: {messages:?}"
        );
    }
}

#[test]
fn an_application_cleanup_contract_violation_is_a_single_session_error_on_quit() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.setup(|| {
        on_cleanup(|| {
            let _rejected = signal(1_i32);
        });
    })
    .expect("application setup");

    let error = app
        .quit()
        .expect_err("the application cleanup contract violation is reported");
    assert_eq!(
        error,
        SessionError::Window(WindowError::Creation(CreationError::Cleanup)),
        "quit surfaces the application cleanup rejection through the session channel"
    );
    app.quit()
        .expect("the consumed fault does not resurface on the idempotent quit");
}

#[test]
fn a_failed_setup_consumes_rollback_cleanup_contract_violations() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .setup(|| {
            on_cleanup(|| {
                let _rejected = signal(1_i32);
            });
            panic!("setup boom");
        })
        .expect_err("the setup panics");
    assert!(
        matches!(&error, MountError::Panic(panic) if panic.message() == "setup boom"),
        "the original setup failure is reported: {error:?}"
    );

    app.quit().expect(
        "a cleanup contract violation during the failed setup's rollback is consumed, not a later session error",
    );
}
