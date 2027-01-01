#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui_runtime::prelude::*;

fn report(result: Result<(), TaskError>, error: Signal<String>) {
    if let Err(failure) = result {
        error.set(failure.to_string());
    }
}

#[component]
fn TaskProbe(window: WindowCtx, todos: crate::todo::TodoStore) -> MountResult<MountPlan> {
    use crate::todo::TodoFilter;
    let preview = signal(String::new());
    let error = signal(String::new());
    let count = {
        let todos = todos.clone();
        memo(move || todos.rows(TodoFilter::All).len())
    };
    let count_txt = memo(move || format!("n={}", count.get()));

    let window_scope = window.task_scope();
    let app_scope = window.app_task_scope();
    let memo_rejected = memo(move || {
        matches!(
            window.task_scope().spawn(|_| 1),
            Err(TaskError::Context { .. })
        )
    });
    let memo_rejected_txt = memo(move || {
        if memo_rejected.get() {
            String::from("memo spawn rejected")
        } else {
            String::from("memo spawn allowed")
        }
    });

    let window_task = move || {
        let result = (|| -> Result<(), TaskError> {
            let task = window_scope.spawn(|_| String::from("window result"))?;
            task.on_done(move |value| {
                preview.set(value);
                Ok(())
            })
        })();
        report(result, error);
    };
    let slow_window_task = move || {
        let result = (|| -> Result<(), TaskError> {
            let task = window_scope.spawn(|token| {
                while !token.is_cancelled() {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                String::from("late window result")
            })?;
            task.on_done(move |value| {
                preview.set(value);
                Ok(())
            })
        })();
        report(result, error);
    };
    let app_todos = todos.clone();
    let app_task = move || {
        let todos = app_todos.clone();
        let result = (|| -> Result<(), TaskError> {
            let task = app_scope.spawn(|_| vec![String::from("Shared")])?;
            task.on_done(move |titles| {
                todos
                    .insert_batch(titles)
                    .map_err(|err| MountError::from(WriteError::from(err)))?;
                Ok(())
            })
        })();
        report(result, error);
    };
    let bad_todos = todos.clone();
    let bad_app_task = move || {
        let todos = bad_todos.clone();
        let result = (|| -> Result<(), TaskError> {
            let task = app_scope.spawn(|_| String::from("bad"))?;
            task.on_done(move |_| {
                preview.with(|_| {
                    todos
                        .insert("must not commit")
                        .map(|_| ())
                        .map_err(|err| MountError::from(WriteError::from(err)))
                })
            })
        })();
        report(result, error);
    };
    let disposed_app_task = move || {
        let result = (|| -> Result<(), TaskError> {
            let task = app_scope.spawn(|_| String::from("too late"))?;
            task.on_done(move |value| {
                preview.set(value);
                Ok(())
            })
        })();
        report(result, error);
    };
    let with_disposed_app_task = move || {
        let result = (|| -> Result<(), TaskError> {
            let task = app_scope.spawn(|_| String::from("too late"))?;
            task.on_done(move |_| preview.with(|_| Ok(())))
        })();
        report(result, error);
    };

    view! {
        <view role="main">
            <text>{count_txt}</text>
            <text>{memo_rejected_txt}</text>
            <text>{preview}</text>
            <text>{error}</text>
            <button on:click={move || window_task()}>"Window task"</button>
            <button on:click={move || slow_window_task()}>"Slow window task"</button>
            <button on:click={move || app_task()}>"App task"</button>
            <button on:click={move || bad_app_task()}>"Bad app task"</button>
            <button on:click={move || disposed_app_task()}>"Disposed app task"</button>
            <button on:click={move || with_disposed_app_task()}>"With disposed app task"</button>
        </view>
    }
}

#[component]
fn FailingInner() -> MountResult<MountPlan> {
    let _ = signal(1);
    Err(MountError::Component("inner"))
}

#[component]
fn FaultingBinding() -> MountResult<MountPlan> {
    let state = signal(0);
    let bad = memo(move || {
        state.set(1);
        String::from("bad binding")
    });

    view! { <text>{bad}</text> }
}

fn open_with_store(app: &mut Runtime, todos: crate::todo::TodoStore) -> WindowCtx {
    app.open_window("main", move |window| {
        let todos = todos.clone();
        view! { <TaskProbe window={window} todos={todos} /> }
    })
    .expect("open window")
}

fn open(app: &mut Runtime) -> WindowCtx {
    open_with_store(app, crate::todo::TodoStore::new())
}

#[test]
fn a_window_owned_task_delivers_inside_its_activation() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = open(&mut app);

    app.click_text("Window task").expect("spawn");
    let report = app.settle_tasks().expect("settle");

    assert_eq!(report.delivered, 1);
    assert_eq!(report.discarded, 0);
    assert!(app.texts().iter().any(|text| text == "window result"));
    assert!(
        app.texts().iter().any(|text| text == "memo spawn rejected"),
        "spawning from a Memo is rejected before a worker starts"
    );
    assert!(app.window_alive(window));
}

#[test]
fn drive_tasks_polls_ready_results_without_blocking() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = open(&mut app);

    let task = app.spawn_task(window.task_scope(), |_| 9).expect("spawn");
    app.task_done(task, |_| Ok(())).expect("continuation");

    let delivered = (0..1000).find_map(|_| {
        let report = app.drive_tasks().expect("poll");
        if report.delivered > 0 {
            Some(report.delivered)
        } else {
            std::thread::sleep(std::time::Duration::from_millis(1));
            None
        }
    });
    assert_eq!(delivered, Some(1));
    assert_eq!(app.task_status(task), Some(TaskStatus::Delivered));
}

#[test]
fn an_app_continuation_writing_a_disposed_window_signal_is_rejected() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = open(&mut app);

    app.click_text("Disposed app task").expect("spawn");
    app.close_window(window).expect("close");

    let report = app
        .settle_tasks()
        .expect("a delivery error stays in the batch report");
    assert!(matches!(
        report.errors(),
        [MountError::Context {
            operation: "Signal::set",
            ..
        }]
    ));
    assert!(!app.texts().iter().any(|text| text == "too late"));
}

#[test]
fn a_panicking_read_scope_does_not_poison_later_delivery() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = open(&mut app);

    app.click_text("With disposed app task").expect("spawn");
    app.close_window(window).expect("close");
    let report = app
        .settle_tasks()
        .expect("a continuation panic stays in the batch report");
    assert!(matches!(report.errors(), [MountError::Panic(_)]));

    let _second = open(&mut app);
    app.click_text("Window task").expect("window task");
    let report = app
        .settle_tasks()
        .expect("the read-only scope was released with the panic");
    assert_eq!(report.delivered, 1);
    assert!(app.texts().iter().any(|text| text == "window result"));
}

#[test]
fn a_panicking_worker_is_visible_and_never_delivers() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = open(&mut app);

    let task = app
        .spawn_task(window.task_scope(), |_| panic!("worker boom"))
        .expect("spawn");
    app.wait_for_tasks();
    assert_eq!(app.task_status(task), Some(TaskStatus::Panicked));

    let report = app.drive_tasks().expect("nothing to deliver");
    assert_eq!(report.delivered, 0);
    assert_eq!(app.task_status(task), Some(TaskStatus::Panicked));
}

#[test]
fn a_panicking_continuation_is_reported_and_restores_the_context() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = open(&mut app);

    let task = app.spawn_task(window.task_scope(), |_| 3).expect("spawn");
    app.task_done(task, |_| panic!("continuation boom"))
        .expect("continuation");

    let report = app
        .settle_tasks()
        .expect("a continuation panic is a delivery report error");
    assert!(matches!(
        report.errors(),
        [MountError::Panic(panic)] if panic.message() == "continuation boom"
    ));
    assert_eq!(app.task_status(task), Some(TaskStatus::Panicked));

    app.click_text("Window task")
        .expect("a later event still runs");
    let report = app.settle_tasks().expect("later delivery");
    assert_eq!(report.delivered, 1);
}

#[test]
fn completion_is_distinct_from_delivery_and_a_late_continuation_runs() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = open(&mut app);

    let task = app.spawn_task(window.task_scope(), |_| 7).expect("spawn");
    app.wait_for_tasks();
    assert_eq!(
        app.task_status(task),
        Some(TaskStatus::Completed),
        "worker completion is not UI delivery"
    );
    let report = app.drive_tasks().expect("no continuation yet");
    assert_eq!(report.delivered, 0);

    app.task_done(task, |value| {
        assert_eq!(value, 7);
        Ok(())
    })
    .expect("late continuation");
    let report = app.drive_tasks().expect("deliver the buffered result");
    assert_eq!(report.delivered, 1);
    assert_eq!(app.task_status(task), Some(TaskStatus::Delivered));
}

#[test]
fn closing_a_window_cancels_window_owned_delivery() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = open(&mut app);

    app.click_text("Slow window task").expect("spawn");
    app.close_window(window).expect("close");
    let report = app.settle_tasks().expect("settle");

    assert_eq!(report.delivered, 0);
    assert_eq!(report.discarded, 1);
    assert!(
        !app.texts().iter().any(|text| text == "late window result"),
        "a cancelled delivery never reaches the interface"
    );
    assert!(!app.window_alive(window));
    assert!(matches!(app.close_window(window), Err(WindowError::Stale)));
    assert!(matches!(
        app.spawn_task(window.task_scope(), |_| 1),
        Err(TaskError::TargetClosed)
    ));
}

#[test]
fn reopening_uses_a_new_activation_and_discards_the_old_delivery() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let first = open(&mut app);
    let stale_scope = first.task_scope();

    app.click_text("Slow window task").expect("spawn");
    app.close_window(first).expect("close");
    let second = open(&mut app);
    assert_eq!(second.activation(), first.activation() + 1);
    assert_eq!(app.setup_count("TaskProbe"), 2, "reopen remounts the UI");

    let report = app.settle_tasks().expect("settle");
    assert_eq!(report.delivered, 0);
    assert_eq!(report.discarded, 1);
    assert!(
        !app.texts().iter().any(|text| text == "late window result"),
        "the old delivery must not hit the new interface generation"
    );
    assert!(!app.window_alive(first));
    assert!(app.window_alive(second));
    assert!(matches!(
        app.spawn_task(stale_scope, |_| 2),
        Err(TaskError::TargetClosed)
    ));
    assert!(matches!(app.close_window(first), Err(WindowError::Stale)));
}

#[test]
fn an_app_owned_task_commits_the_shared_model_after_the_window_closes() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let todos = crate::todo::TodoStore::new();
    let first = open_with_store(&mut app, todos.clone());

    app.click_text("App task").expect("spawn");
    app.close_window(first).expect("close");
    let report = app.settle_tasks().expect("settle");
    assert_eq!(report.delivered, 1, "app delivery survives window close");

    let second = open_with_store(&mut app, todos);
    assert!(app.window_alive(second));
    assert!(
        app.texts().iter().any(|text| text == "n=1"),
        "the reopened interface reads the committed model"
    );
    assert_eq!(app.setup_count("TaskProbe"), 2);
}

#[test]
fn delivery_obeys_context_checks_and_later_delivery_recovers() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let _window = open(&mut app);

    app.click_text("Bad app task").expect("spawn");
    let report = app
        .settle_tasks()
        .expect("a read-only delivery error stays in the batch report");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, MountError::Write(WriteError::Context { .. }))),
        "unexpected report: {report:?}"
    );
    assert!(
        app.texts().iter().any(|text| text == "n=0"),
        "the rejected delivery committed nothing"
    );

    app.click_text("App task").expect("spawn");
    let report = app.settle_tasks().expect("a later legal delivery runs");
    assert_eq!(report.delivered, 1);
    assert!(app.texts().iter().any(|text| text == "n=1"));
}

#[test]
fn unsupported_abilities_and_stale_windows_are_clear_errors() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let first = open(&mut app);

    assert!(matches!(
        app.open_window("second", |_| Ok(MountPlan::new(Vec::new()))),
        Err(WindowError::Unsupported(_))
    ));

    app.close_window(first).expect("close");
    let second = app
        .open_window("second", |_| Ok(MountPlan::new(Vec::new())))
        .expect("a new key opens after the previous window closed");
    assert!(app.window_alive(second));
    assert!(!app.window_alive(first));
}

#[test]
fn task_status_tracks_completion_and_delivery() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = open(&mut app);

    let task = app.spawn_task(window.task_scope(), |_| 5).expect("spawn");
    assert_eq!(app.task_status(task), Some(TaskStatus::Running));
    app.task_done(task, |value| {
        assert_eq!(value, 5);
        Ok(())
    })
    .expect("continuation");

    let report = app.settle_tasks().expect("settle");
    assert_eq!(report.delivered, 1);
    assert_eq!(app.task_status(task), Some(TaskStatus::Delivered));
}

#[test]
fn a_closed_window_cancels_status_and_rejects_late_registration() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = open(&mut app);

    let task = app.spawn_task(window.task_scope(), |_| 5).expect("spawn");
    app.close_window(window).expect("close");
    assert_eq!(app.task_status(task), Some(TaskStatus::Cancelled));
    assert!(matches!(
        app.task_done(task, |_| Ok(())),
        Err(TaskError::TargetClosed)
    ));

    let report = app.settle_tasks().expect("settle");
    assert_eq!(report.discarded, 1);
    assert_eq!(app.task_status(task), Some(TaskStatus::Stale));
}

#[test]
fn handles_from_another_runtime_are_clear_errors() {
    let mut first = Runtime::with_clock(FakeClock::new());
    let mut second = Runtime::with_clock(FakeClock::new());
    let first_window = open(&mut first);
    let second_window = open(&mut second);

    assert!(matches!(
        first.close_window(second_window),
        Err(WindowError::WrongRuntime)
    ));
    assert!(!first.window_alive(second_window));
    assert!(matches!(
        first.spawn_task(second_window.task_scope(), |_| 1),
        Err(TaskError::WrongRuntime)
    ));

    let foreign = second
        .spawn_task(second.task_scope(), |_| 2)
        .expect("foreign task");
    assert!(matches!(
        first.task_done(foreign, |_| Ok(())),
        Err(TaskError::WrongRuntime)
    ));
    assert_eq!(first.task_status(foreign), None);
    assert!(first.window_alive(first_window));

    first.close_window(first_window).expect("close");
    let foreign_scope = second.task_scope();
    let foreign_task = second
        .spawn_task(second.task_scope(), |_| 3)
        .expect("foreign app task");
    let scope_rejected = std::rc::Rc::new(std::cell::Cell::new(false));
    let done_rejected = std::rc::Rc::new(std::cell::Cell::new(false));
    let scope_flag = std::rc::Rc::clone(&scope_rejected);
    let done_flag = std::rc::Rc::clone(&done_rejected);
    first
        .open_window("cross", move |_| {
            scope_flag.set(matches!(
                foreign_scope.spawn(|_| 1),
                Err(TaskError::WrongRuntime)
            ));
            done_flag.set(matches!(
                foreign_task.on_done(|_| Ok(())),
                Err(TaskError::WrongRuntime)
            ));
            Ok(MountPlan::new(Vec::new()))
        })
        .expect("cross-runtime factory does not panic");
    assert!(scope_rejected.get());
    assert!(done_rejected.get());
}

#[test]
fn a_failing_window_factory_releases_resources_and_can_retry() {
    let mut app = Runtime::with_clock(FakeClock::new());

    let failure = app.open_window("main", |_| {
        let created = signal(1);
        created.set(2);
        Err(MountError::Component("boom"))
    });
    assert!(matches!(
        failure,
        Err(WindowError::Mount(MountError::Component("boom")))
    ));
    assert_eq!(app.live_signals(), 0, "the proposed window is released");
    assert!(app.texts().is_empty());

    let window = app
        .open_window("main", |_| Ok(MountPlan::new(Vec::new())))
        .expect("retry");
    assert_eq!(
        window.activation(),
        2,
        "a failed open still consumes a generation"
    );
    assert!(app.window_alive(window));
}

#[test]
fn a_failing_child_mount_aborts_the_window_plan_and_can_retry() {
    let mut app = Runtime::with_clock(FakeClock::new());

    let failure = app.open_window("main", |_| view! { <FailingInner /> });
    assert!(matches!(
        failure,
        Err(WindowError::Mount(MountError::Component("inner")))
    ));
    assert_eq!(app.live_signals(), 0);

    let window = app
        .open_window("main", |_| Ok(MountPlan::new(Vec::new())))
        .expect("retry");
    assert_eq!(window.activation(), 2);
}

#[test]
fn a_binding_fault_aborts_the_window_plan_and_can_retry() {
    let mut app = Runtime::with_clock(FakeClock::new());

    let failure = app.open_window("main", |_| view! { <FaultingBinding /> });
    assert!(matches!(
        failure,
        Err(WindowError::Mount(MountError::Context {
            operation: "Signal::set",
            ..
        }))
    ));
    assert_eq!(app.live_signals(), 0);

    let window = app
        .open_window("main", |_| Ok(MountPlan::new(Vec::new())))
        .expect("retry after the fault is cleared");
    assert_eq!(window.activation(), 2);
}

#[test]
fn a_failed_window_factory_cancels_tasks_started_in_its_setup() {
    use std::cell::Cell;
    use std::rc::Rc;

    let mut app = Runtime::with_clock(FakeClock::new());
    let started: Rc<Cell<Option<Task<()>>>> = Rc::new(Cell::new(None));
    let slot = Rc::clone(&started);

    let failure = app.open_window("main", move |window| {
        let task = window
            .app_task_scope()
            .spawn(|token| {
                while !token.is_cancelled() {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            })
            .expect("spawn in factory");
        slot.set(Some(task));
        Err(MountError::Component("boom"))
    });
    assert!(matches!(
        failure,
        Err(WindowError::Mount(MountError::Component("boom")))
    ));

    let task = started.get().expect("factory task");
    assert_eq!(app.task_status(task), Some(TaskStatus::Cancelled));
    app.settle_tasks()
        .expect("the cancelled setup task is discarded");
    assert_eq!(app.task_status(task), Some(TaskStatus::Stale));
}

#[component]
fn BatchProbe(value: Signal<u32>) -> MountResult<MountPlan> {
    let label = memo(move || format!("v={}", value.get()));
    view! { <text>{label}</text> }
}

#[test]
fn one_delivery_batch_flushes_once_after_all_continuations() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let value = app.setup(|| signal(0u32)).expect("application setup");
    app.open_window("main", move |_| view! { <BatchProbe value={value} /> })
        .expect("open the batch probe window");

    let first = app.spawn_task(app.task_scope(), |_| ()).expect("first");
    let second = app.spawn_task(app.task_scope(), |_| ()).expect("second");
    app.task_done(first, move |_| {
        value.set(1);
        Ok(())
    })
    .expect("first continuation");
    app.task_done(second, move |_| {
        value.set(2);
        Ok(())
    })
    .expect("second continuation");
    app.wait_for_tasks();

    let revision = app.presentation_revision();
    let evaluations = app.binding_evaluations();
    let report = app.drive_tasks().expect("one delivery batch");
    assert_eq!(report.delivered, 2);
    assert!(report.is_ok(), "unexpected report: {report:?}");
    assert_eq!(
        app.presentation_revision(),
        revision + 1,
        "two continuations share one batch-end flush"
    );
    assert_eq!(
        app.binding_evaluations() - evaluations,
        1,
        "the label binding settles once after both writes"
    );
    assert_eq!(app.texts(), vec!["v=2"]);
}

#[component]
fn TaskFailingA() -> MountResult<MountPlan> {
    Err(MountError::Component("a boom"))
}

#[component]
fn TaskFailingB() -> MountResult<MountPlan> {
    Err(MountError::Component("b boom"))
}

#[test]
fn a_delivery_batch_reports_every_failing_tree() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let broken = app.setup(|| signal(false)).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("a").primary(), move |_| {
            view! { <view><Show when={broken}><TaskFailingA /></Show></view> }
        })?;
        catalog.window(WindowSpec::new("b"), move |_| {
            view! { <view><Show when={broken}><TaskFailingB /></Show></view> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let _a = app.show("a").expect("show a");
    let _b = app.show("b").expect("show b");

    let task = app
        .spawn_task(app.task_scope(), |_| ())
        .expect("spawn a task");
    app.task_done(task, move |_| {
        // 两棵窗口树在同一次批次末 flush 里挂载失败分支。
        broken.set(true);
        Ok(())
    })
    .expect("task continuation");
    app.wait_for_tasks();

    let report = app.drive_tasks().expect("the delivery batch is contained");
    assert_eq!(report.delivered, 1);
    assert_eq!(
        report.errors(),
        [
            MountError::Component("a boom"),
            MountError::Component("b boom"),
        ],
        "the first failing tree and the extra failing tree both reach the delivery report"
    );
}

#[test]
fn a_panicking_continuation_flushes_prior_writes_and_stops_the_batch() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let value = app.setup(|| signal(0u32)).expect("application setup");
    app.open_window("main", move |_| view! { <BatchProbe value={value} /> })
        .expect("open the batch probe window");

    let first = app.spawn_task(app.task_scope(), |_| ()).expect("first");
    let second = app.spawn_task(app.task_scope(), |_| ()).expect("second");
    app.task_done(first, move |_| {
        value.set(1);
        panic!("continuation boom");
    })
    .expect("first continuation");
    app.task_done(second, move |_| {
        value.set(2);
        Ok(())
    })
    .expect("second continuation");
    app.wait_for_tasks();

    let revision = app.presentation_revision();
    let report = app.drive_tasks().expect("delivery report");
    assert!(matches!(
        report.errors(),
        [MountError::Panic(panic)] if panic.message() == "continuation boom"
    ));
    assert_eq!(report.delivered, 0);
    assert_eq!(
        app.presentation_revision(),
        revision + 1,
        "the batch still flushes the write committed before the panic"
    );
    assert_eq!(app.texts(), vec!["v=1"], "the retained write is presented");
    assert_eq!(app.task_status(first), Some(TaskStatus::Panicked));
    assert_ne!(app.task_status(second), Some(TaskStatus::Delivered));

    let report = app.drive_tasks().expect("the next batch");
    assert_eq!(
        report.delivered, 1,
        "the stopped step runs on a later batch"
    );
    assert!(report.is_ok());
    assert_eq!(app.texts(), vec!["v=2"]);
}

/// 关闭确认目录：父窗口为 Confirm，确认窗口用同一 epoch 回复 Allow/Deny；
/// 另一个普通窗口用于验证 epoch 不会阻塞无关窗口的交付。
struct CloseTaskHarness {
    app: Runtime,
    main: WindowCtx,
    side: WindowCtx,
    runs: Rc<RefCell<Vec<u32>>>,
    written: Signal<u32>,
}

fn open_close_tasks() -> CloseTaskHarness {
    let mut app = Runtime::with_clock(FakeClock::new());
    let written = app.setup(|| signal(0u32)).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm")
                            .expect("show the confirmation window");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                let shown = memo(move || format!("delivered {}", written.get()));
                view! {
                    <view>
                        <text aria:label="delivered">{shown}</text>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |window| {
                let request = window
                    .close_request()
                    .expect("read the pending close request")
                    .expect("the confirmation opens during a pending close");
                view! {
                    <view>
                        <button
                            aria:label="Allow"
                            on:click={move || request.allow().expect("allow the close")}
                        >"Allow"</button>
                        <button
                            aria:label="Deny"
                            on:click={move || request.deny().expect("deny the close")}
                        >"Deny"</button>
                    </view>
                }
            },
        )?;
        catalog.window(WindowSpec::new("side"), |_| {
            view! { <view><text aria:label="side">"side"</text></view> }
        })?;
        Ok(())
    })
    .expect("declare the close-task catalog");
    let main = app.show("main").expect("show main");
    let side = app.show("side").expect("show the side window");
    CloseTaskHarness {
        app,
        main,
        side,
        runs: Rc::new(RefCell::new(Vec::new())),
        written,
    }
}

impl CloseTaskHarness {
    fn spawn_in(&mut self, window: WindowCtx, value: u32) -> Task<u32> {
        let task = self
            .app
            .spawn_task(window.task_scope(), move |_| value)
            .expect("spawn a window-owned task");
        let runs = Rc::clone(&self.runs);
        let written = self.written;
        self.app
            .task_done(task, move |value| {
                runs.borrow_mut().push(value);
                written.set(value);
                Ok(())
            })
            .expect("register the continuation");
        task
    }

    fn spawn_recording(&mut self, value: u32) -> Task<u32> {
        let main = self.main;
        self.spawn_in(main, value)
    }

    /// continuation 先写入模型再返回错误；批次必须停在它之后。
    fn spawn_failing(&mut self, value: u32) -> Task<u32> {
        let task = self
            .app
            .spawn_task(self.main.task_scope(), move |_| value)
            .expect("spawn a window-owned task");
        let runs = Rc::clone(&self.runs);
        let written = self.written;
        self.app
            .task_done(task, move |value| {
                runs.borrow_mut().push(value);
                written.set(value);
                Err(MountError::Component("continuation failed"))
            })
            .expect("register the failing continuation");
        task
    }

    fn delivered(&self) -> String {
        self.app
            .presentation_of(self.main)
            .expect("main snapshot")
            .find_label("delivered")
            .expect("delivered text")
            .text()
    }

    fn deny(&mut self) {
        self.app.click_label("Deny").expect("deny the close");
        self.app.apply_window_requests().expect("settle the deny");
    }

    fn allow(&mut self) {
        self.app.click_label("Allow").expect("allow the close");
        self.app.apply_window_requests().expect("settle the allow");
    }
}

#[test]
fn a_pending_close_delays_window_delivery_until_deny_resumes_it_in_order() {
    let mut harness = open_close_tasks();
    let first = harness.spawn_recording(1);
    let second = harness.spawn_recording(2);
    harness.app.wait_for_tasks();
    assert_eq!(harness.app.task_status(first), Some(TaskStatus::Completed));

    harness
        .app
        .request_close(harness.main)
        .expect("begin the close epoch");
    assert!(!harness.app.window_accepts_input(harness.main));
    let report = harness.app.drive_tasks().expect("pending batch");
    assert_eq!(report.delivered, 0, "the epoch delays window delivery");
    assert_eq!(report.discarded, 0);
    assert!(
        harness.runs.borrow().is_empty(),
        "no continuation runs while the confirmation is pending"
    );
    assert_eq!(
        harness.delivered(),
        "delivered 0",
        "no delayed window write lands while the confirmation is pending"
    );
    assert_eq!(harness.app.task_status(first), Some(TaskStatus::Completed));
    assert_eq!(harness.app.task_status(second), Some(TaskStatus::Completed));

    harness.deny();
    assert!(harness.app.window_alive(harness.main));
    let report = harness.app.drive_tasks().expect("resumed batch");
    assert_eq!(report.delivered, 2);
    assert_eq!(
        *harness.runs.borrow(),
        vec![1, 2],
        "the delayed deliveries resume in their original order"
    );
    assert_eq!(harness.delivered(), "delivered 2");
    assert_eq!(harness.app.task_status(first), Some(TaskStatus::Delivered));
    assert_eq!(harness.app.task_status(second), Some(TaskStatus::Delivered));
}

#[test]
fn a_window_close_epoch_does_not_block_app_owned_delivery() {
    let mut harness = open_close_tasks();
    let window_task = harness.spawn_recording(1);
    let app_runs: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
    let app_task = harness
        .app
        .spawn_task(harness.app.task_scope(), |_| 9u32)
        .expect("spawn an app-owned task");
    let runs = Rc::clone(&app_runs);
    harness
        .app
        .task_done(app_task, move |value| {
            runs.borrow_mut().push(value);
            Ok(())
        })
        .expect("register the app continuation");
    harness.app.wait_for_tasks();

    harness
        .app
        .request_close(harness.main)
        .expect("begin the close epoch");
    let report = harness.app.drive_tasks().expect("pending batch");
    assert_eq!(
        report.delivered, 1,
        "an app-owned continuation is not blocked by the window epoch"
    );
    assert_eq!(*app_runs.borrow(), vec![9]);
    assert!(
        harness.runs.borrow().is_empty(),
        "the window-owned continuation stays delayed"
    );
    assert_eq!(harness.delivered(), "delivered 0");
    assert_eq!(
        harness.app.task_status(window_task),
        Some(TaskStatus::Completed)
    );

    harness.deny();
    let report = harness.app.drive_tasks().expect("resumed window batch");
    assert_eq!(report.delivered, 1);
    assert_eq!(*harness.runs.borrow(), vec![1]);
    assert_eq!(harness.delivered(), "delivered 1");
    assert_eq!(
        harness.app.task_status(window_task),
        Some(TaskStatus::Delivered)
    );
}

#[test]
fn allow_discards_the_delayed_window_delivery() {
    let mut harness = open_close_tasks();
    let task = harness.spawn_recording(1);
    harness.app.wait_for_tasks();
    harness
        .app
        .request_close(harness.main)
        .expect("begin the close epoch");
    assert_eq!(
        harness.app.drive_tasks().expect("pending batch").delivered,
        0
    );
    assert_eq!(harness.delivered(), "delivered 0");

    harness.allow();
    assert!(!harness.app.window_alive(harness.main));
    let report = harness.app.drive_tasks().expect("closed batch");
    assert_eq!(report.delivered, 0);
    assert_eq!(
        report.discarded, 1,
        "the closed window's delayed delivery is discarded"
    );
    assert!(harness.runs.borrow().is_empty());
    assert_eq!(harness.app.task_status(task), Some(TaskStatus::Stale));
}

#[test]
fn closing_the_parent_during_the_epoch_discards_the_delayed_delivery() {
    let mut harness = open_close_tasks();
    let task = harness.spawn_recording(1);
    harness.app.wait_for_tasks();
    harness
        .app
        .request_close(harness.main)
        .expect("begin the close epoch");
    assert_eq!(
        harness.app.drive_tasks().expect("pending batch").delivered,
        0
    );
    assert_eq!(harness.delivered(), "delivered 0");

    harness
        .app
        .close_window(harness.main)
        .expect("close the pending group");
    assert!(!harness.app.window_alive(harness.main));
    let report = harness.app.drive_tasks().expect("closed batch");
    assert_eq!(report.delivered, 0);
    assert_eq!(report.discarded, 1);
    assert!(harness.runs.borrow().is_empty());
    assert_eq!(harness.app.task_status(task), Some(TaskStatus::Stale));
}

#[test]
fn another_window_delivers_while_a_close_epoch_is_pending() {
    let mut harness = open_close_tasks();
    let main_task = harness.spawn_recording(1);
    let side = harness.side;
    let side_task = harness.spawn_in(side, 2);
    harness.app.wait_for_tasks();
    harness
        .app
        .request_close(harness.main)
        .expect("begin the close epoch");

    let report = harness.app.drive_tasks().expect("pending batch");
    assert_eq!(
        report.delivered, 1,
        "an unrelated window is not blocked by the main epoch"
    );
    assert_eq!(report.deferred, 1, "only the pending window is delayed");
    assert_eq!(*harness.runs.borrow(), vec![2]);
    assert_eq!(harness.delivered(), "delivered 2");
    assert_eq!(
        harness.app.task_status(main_task),
        Some(TaskStatus::Completed)
    );
    assert_eq!(
        harness.app.task_status(side_task),
        Some(TaskStatus::Delivered)
    );

    harness.deny();
    let report = harness.app.drive_tasks().expect("resumed batch");
    assert_eq!(report.delivered, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(*harness.runs.borrow(), vec![2, 1]);
    assert_eq!(harness.delivered(), "delivered 1");
    assert_eq!(
        harness.app.task_status(main_task),
        Some(TaskStatus::Delivered)
    );
}

#[test]
fn a_failing_continuation_stops_the_resumed_batch() {
    let mut harness = open_close_tasks();
    let first = harness.spawn_recording(1);
    let second = harness.spawn_failing(2);
    let third = harness.spawn_recording(3);
    harness.app.wait_for_tasks();
    harness
        .app
        .request_close(harness.main)
        .expect("begin the close epoch");
    let report = harness.app.drive_tasks().expect("pending batch");
    assert_eq!(report.delivered, 0);
    assert_eq!(report.deferred, 3, "all three delayed steps are recorded");
    assert_eq!(harness.delivered(), "delivered 0");

    harness.deny();
    let report = harness.app.drive_tasks().expect("resumed batch");
    assert_eq!(
        report.delivered, 2,
        "the delayed steps run until the failing continuation"
    );
    assert_eq!(
        report.deferred, 0,
        "the stopped step is not suspended by an epoch"
    );
    assert!(matches!(
        report.errors(),
        [MountError::Component("continuation failed")]
    ));
    assert_eq!(*harness.runs.borrow(), vec![1, 2]);
    assert_eq!(
        harness.delivered(),
        "delivered 2",
        "the write before the failure still lands"
    );
    assert_eq!(harness.app.task_status(first), Some(TaskStatus::Delivered));
    assert_eq!(harness.app.task_status(second), Some(TaskStatus::Delivered));
    assert_eq!(
        harness.app.task_status(third),
        Some(TaskStatus::Completed),
        "the stopped step stays queued"
    );

    let report = harness.app.drive_tasks().expect("next batch");
    assert_eq!(report.delivered, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(*harness.runs.borrow(), vec![1, 2, 3]);
    assert_eq!(harness.delivered(), "delivered 3");
    assert_eq!(harness.app.task_status(third), Some(TaskStatus::Delivered));
}

#[test]
fn quitting_during_the_epoch_discards_the_delayed_delivery() {
    let mut harness = open_close_tasks();
    let task = harness.spawn_recording(1);
    harness.app.wait_for_tasks();
    harness
        .app
        .request_close(harness.main)
        .expect("begin the close epoch");
    let report = harness.app.drive_tasks().expect("pending batch");
    assert_eq!(report.delivered, 0);
    assert_eq!(report.deferred, 1);
    assert_eq!(harness.delivered(), "delivered 0");

    harness.app.quit().expect("quit the session");
    assert!(!harness.app.window_alive(harness.main));
    assert!(
        matches!(
            harness.app.show("main"),
            Err(WindowError::State("the application session has ended"))
        ),
        "the session does not reopen after quit"
    );

    let report = harness.app.drive_tasks().expect("closed batch");
    assert_eq!(report.delivered, 0);
    assert_eq!(
        report.discarded, 1,
        "quit releases the epoch and the delayed delivery with the window"
    );
    assert_eq!(report.deferred, 0);
    assert!(
        harness.runs.borrow().is_empty(),
        "no delayed continuation runs after quit"
    );
    assert_eq!(harness.app.task_status(task), Some(TaskStatus::Stale));
}

#[test]
fn a_continuation_registered_during_the_epoch_waits_for_deny() {
    let mut harness = open_close_tasks();
    let task = harness
        .app
        .spawn_task(harness.main.task_scope(), |_| 5u32)
        .expect("spawn a window-owned task");
    harness.app.wait_for_tasks();
    assert_eq!(harness.app.task_status(task), Some(TaskStatus::Completed));

    harness
        .app
        .request_close(harness.main)
        .expect("begin the close epoch");
    let report = harness.app.drive_tasks().expect("pending batch");
    assert_eq!(report.delivered, 0);
    assert_eq!(
        report.deferred, 0,
        "a completion without a continuation is not a delayed delivery"
    );

    let runs = Rc::clone(&harness.runs);
    let written = harness.written;
    harness
        .app
        .task_done(task, move |value| {
            runs.borrow_mut().push(value);
            written.set(value);
            Ok(())
        })
        .expect("register the continuation during the epoch");
    let report = harness.app.drive_tasks().expect("still suspended");
    assert_eq!(report.delivered, 0);
    assert_eq!(
        report.deferred, 1,
        "the late continuation is delayed by the pending epoch"
    );
    assert!(
        !harness.app.has_ready_delivery(),
        "a suspended continuation is not a ready delivery"
    );
    assert!(harness.runs.borrow().is_empty());
    assert_eq!(harness.delivered(), "delivered 0");
    assert_eq!(harness.app.task_status(task), Some(TaskStatus::Completed));

    harness.deny();
    assert!(
        harness.app.has_ready_delivery(),
        "Deny makes the delayed continuation ready without a new worker result"
    );
    let report = harness.app.drive_tasks().expect("resumed batch");
    assert_eq!(report.delivered, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(*harness.runs.borrow(), vec![5]);
    assert_eq!(harness.delivered(), "delivered 5");
    assert_eq!(harness.app.task_status(task), Some(TaskStatus::Delivered));
    assert!(!harness.app.has_ready_delivery());
}

/// 两个 Confirm 窗口同时进入关闭确认；确认窗口用不同的 Deny 标签回复。
struct TwoEpochHarness {
    app: Runtime,
    main: WindowCtx,
    other: WindowCtx,
    runs: Rc<RefCell<Vec<u32>>>,
}

fn open_two_close_tasks() -> TwoEpochHarness {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm-main")
                            .expect("show main's confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register main's close handler");
                view! { <view><text aria:label="main">"main"</text></view> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm-main").confirmation_for("main"),
            |window| {
                let request = window
                    .close_request()
                    .expect("read main's close request")
                    .expect("main's confirmation opens during a pending close");
                view! {
                    <view>
                        <button
                            aria:label="Deny main"
                            on:click={move || request.deny().expect("deny main")}
                        >"Deny main"</button>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("other").close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm-other")
                            .expect("show other's confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register other's close handler");
                view! { <view><text aria:label="other">"other"</text></view> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm-other").confirmation_for("other"),
            |window| {
                let request = window
                    .close_request()
                    .expect("read other's close request")
                    .expect("other's confirmation opens during a pending close");
                view! {
                    <view>
                        <button
                            aria:label="Deny other"
                            on:click={move || request.deny().expect("deny other")}
                        >"Deny other"</button>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("declare the two-epoch catalog");
    let main = app.show("main").expect("show main");
    let other = app.show("other").expect("show other");
    TwoEpochHarness {
        app,
        main,
        other,
        runs: Rc::new(RefCell::new(Vec::new())),
    }
}

impl TwoEpochHarness {
    fn spawn_in(&mut self, window: WindowCtx, value: u32) -> Task<u32> {
        let task = self
            .app
            .spawn_task(window.task_scope(), move |_| value)
            .expect("spawn a window-owned task");
        let runs = Rc::clone(&self.runs);
        self.app
            .task_done(task, move |value| {
                runs.borrow_mut().push(value);
                Ok(())
            })
            .expect("register the continuation");
        task
    }

    fn deny(&mut self, label: &str) {
        self.app.click_label(label).expect("deny the close");
        self.app.apply_window_requests().expect("settle the deny");
    }
}

#[test]
fn simultaneous_close_epochs_resume_independently_and_report_the_last_snapshot() {
    let mut harness = open_two_close_tasks();
    let main_first = harness.spawn_in(harness.main, 1);
    let main_second = harness.spawn_in(harness.main, 2);
    let other = harness.other;
    let other_first = harness.spawn_in(other, 11);
    let other_second = harness.spawn_in(other, 12);
    harness.app.wait_for_tasks();

    harness
        .app
        .request_close(harness.main)
        .expect("begin main's close epoch");
    harness
        .app
        .request_close(other)
        .expect("begin other's close epoch");
    assert!(!harness.app.window_accepts_input(harness.main));
    assert!(!harness.app.window_accepts_input(other));
    for task in [main_first, main_second, other_first, other_second] {
        assert_eq!(harness.app.task_status(task), Some(TaskStatus::Completed));
    }

    let report = harness
        .app
        .drive_tasks()
        .expect("a batch spanning both epochs");
    assert_eq!(report.delivered, 0);
    assert_eq!(
        report.deferred, 4,
        "both windows' delayed steps are recorded in the last snapshot"
    );
    assert!(!harness.app.has_ready_delivery());
    assert!(harness.runs.borrow().is_empty());

    // 只解除 main：两个 step 按登记顺序恢复，other 保持挂起。
    harness.deny("Deny main");
    assert!(
        harness.app.has_ready_delivery(),
        "main's delayed steps are ready without a new worker result"
    );
    assert!(
        !harness.app.window_accepts_input(other),
        "other's epoch is still pending"
    );
    let report = harness.app.drive_tasks().expect("resume main");
    assert_eq!(report.delivered, 2);
    assert_eq!(
        report.deferred, 2,
        "the batch reports only the still-suspended window"
    );
    assert_eq!(*harness.runs.borrow(), vec![1, 2]);
    assert_eq!(
        harness.app.task_status(main_first),
        Some(TaskStatus::Delivered)
    );
    assert_eq!(
        harness.app.task_status(main_second),
        Some(TaskStatus::Delivered)
    );
    assert_eq!(
        harness.app.task_status(other_first),
        Some(TaskStatus::Completed),
        "other's first step stays queued"
    );
    assert_eq!(
        harness.app.task_status(other_second),
        Some(TaskStatus::Completed)
    );
    assert!(!harness.app.has_ready_delivery());

    harness.deny("Deny other");
    let report = harness.app.drive_tasks().expect("resume other");
    assert_eq!(report.delivered, 2);
    assert_eq!(report.deferred, 0);
    assert_eq!(*harness.runs.borrow(), vec![1, 2, 11, 12]);
    assert_eq!(
        harness.app.task_status(other_first),
        Some(TaskStatus::Delivered)
    );
    assert_eq!(
        harness.app.task_status(other_second),
        Some(TaskStatus::Delivered)
    );
    assert!(!harness.app.has_ready_delivery());
}

#[component]
fn DeliveryBlurProbe(victim_gone: Signal<bool>) -> MountResult<MountPlan> {
    let disabled = memo(move || victim_gone.get());
    view! {
        <view>
            <button
                aria:label="victim"
                disabled={disabled}
                on:blur={move |_event: &mut BlurEvent| -> Result<(), HandlerError> {
                    Err(HandlerError::new("batch blur refused"))
                }}
            >"Victim"</button>
        </view>
    }
}

#[test]
fn a_delivery_batch_reports_a_batch_end_blur_handler_error() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let gone = app.setup(|| signal(false)).expect("application setup");
    app.open_window("main", move |_| {
        view! { <DeliveryBlurProbe victim_gone={gone} /> }
    })
    .expect("open the blur probe window");
    app.focus("victim").expect("focus the victim");

    let task = app
        .spawn_task(app.task_scope(), |_| ())
        .expect("spawn a task");
    app.task_done(task, move |_| {
        // 批次末 flush 会禁用仍聚焦的控件，焦点结算随即运行 on:blur。
        gone.set(true);
        Ok(())
    })
    .expect("task continuation");
    app.wait_for_tasks();

    let report = app.drive_tasks().expect("the batch report");
    assert_eq!(report.delivered, 1);
    assert_eq!(
        report.errors(),
        [MountError::HandlerFailed(HandlerError::new(
            "batch blur refused"
        ))],
        "the batch-end blur handler error belongs to the delivery report"
    );
    assert_eq!(
        app.focused(),
        None,
        "the disabled target blurs and focus settles"
    );

    // 报错后批次状态已经结束：下一批次不会继承该错误。
    let report = app.drive_tasks().expect("the next batch is clean");
    assert!(
        report.is_ok(),
        "the aggregated error does not leak into the next batch: {:?}",
        report.errors()
    );
}

#[component]
fn PanickingDeliveryBlurProbe(victim_gone: Signal<bool>) -> MountResult<MountPlan> {
    let disabled = memo(move || victim_gone.get());
    view! {
        <view>
            <button
                aria:label="victim"
                disabled={disabled}
                on:blur={move |_event: &mut BlurEvent| -> Result<(), HandlerError> {
                    panic!("batch blur boom")
                }}
            >"Victim"</button>
        </view>
    }
}

#[test]
fn a_delivery_batch_reports_a_panicking_batch_end_blur_handler() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let gone = app.setup(|| signal(false)).expect("application setup");
    app.open_window("main", move |_| {
        view! { <PanickingDeliveryBlurProbe victim_gone={gone} /> }
    })
    .expect("open the blur probe window");
    app.focus("victim").expect("focus the victim");

    let task = app
        .spawn_task(app.task_scope(), |_| ())
        .expect("spawn a task");
    app.task_done(task, move |_| {
        // 批次末 flush 会禁用仍聚焦的控件，焦点结算随即运行 on:blur。
        gone.set(true);
        Ok(())
    })
    .expect("task continuation");
    app.wait_for_tasks();

    let report = app.drive_tasks().expect("the batch report");
    assert_eq!(report.delivered, 1);
    assert!(
        matches!(
            report.errors(),
            [MountError::HandlerPanicked(panic)] if panic.message() == "batch blur boom"
        ),
        "the panicking batch-end blur handler belongs to the delivery report: {:?}",
        report.errors()
    );
    assert_eq!(
        app.focused(),
        None,
        "the disabled target blurs and focus settles"
    );

    // panic 后批次状态已经结束：下一批次不会继承该错误。
    let report = app.drive_tasks().expect("the next batch is clean");
    assert!(
        report.is_ok(),
        "the panicking handler does not leak into the next batch: {:?}",
        report.errors()
    );
}

#[test]
fn a_delivery_batch_reports_request_budget_exhaustion_from_a_continuation() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <view><text aria:label="main">"main"</text></view> }
        })?;
        catalog.window(WindowSpec::new("other"), |_| {
            view! { <view><text aria:label="other">"other"</text></view> }
        })?;
        Ok(())
    })
    .expect("declare the request catalog");
    let main = app.show("main").expect("show main");

    let task = app
        .spawn_task(main.task_scope(), |_| ())
        .expect("spawn a window-owned task");
    app.task_done(task, move |_| {
        // 一个 Delivery turn 的窗口请求上限是 64；超出的调用立即返回
        // BudgetExceeded，并由批次报告收走。
        for _ in 0..80 {
            let _ = main.request_show("other");
        }
        Ok(())
    })
    .expect("task continuation");
    app.wait_for_tasks();

    let report = app.drive_tasks().expect("the batch report");
    assert_eq!(report.delivered, 1);
    assert!(
        matches!(report.errors(), [MountError::BudgetExceeded]),
        "the exhausted request budget belongs to the delivery report: {:?}",
        report.errors()
    );

    // 预算计数按 turn 重置：下一批次干净，成功排队的请求不构成错误。
    let report = app.drive_tasks().expect("the next batch is clean");
    assert!(
        report.is_ok(),
        "the budget error does not leak into the next batch: {:?}",
        report.errors()
    );
}

#[derive(Clone, Debug, PartialEq)]
struct NonTurnProbeRow {
    key: u32,
    pinned: bool,
}

impl Row for NonTurnProbeRow {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

const NON_TURN_PINNED: FieldId = FieldId::new(0);
const NON_TURN_ALL: FilterId = FilterId::new(0);

struct AllNonTurnProbeRows;

impl FilterSpec<NonTurnProbeRow> for AllNonTurnProbeRows {
    fn id(&self) -> FilterId {
        NON_TURN_ALL
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }

    fn matches(&self, _row: &NonTurnProbeRow) -> bool {
        true
    }
}

fn non_turn_probe_store() -> RowStore<NonTurnProbeRow> {
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(
            NON_TURN_PINNED,
            |row: &NonTurnProbeRow| &row.pinned,
        ))
        .filter(AllNonTurnProbeRows)
        .build()
        .expect("non-turn probe schema");
    RowStore::new(schema)
}

#[component]
fn NonTurnBlurProbe(
    store: RowStore<NonTurnProbeRow>,
    blurs: Rc<Cell<u32>>,
) -> MountResult<MountPlan> {
    let rows = store.rows(AllNonTurnProbeRows)?;
    view! {
        <view>
            <button aria:label="other" on:click={|| {}}>"Other"</button>
            <For each={rows} key={|row: &NonTurnProbeRow| row.key}>
                {move |row: RowView<NonTurnProbeRow>| {
                    let pinned = row.field::<bool>(NON_TURN_PINNED);
                    let row_blurs = blurs.clone();
                    view! {
                        <button
                            aria:label="victim"
                            disabled={pinned}
                            on:blur={move |_event: &mut BlurEvent| -> Result<(), HandlerError> {
                                row_blurs.set(row_blurs.get() + 1);
                                Err(HandlerError::new("non-turn blur refused"))
                            }}
                        >"Victim"</button>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_non_turn_refresh_blur_error_is_not_claimed_by_a_later_delivery_batch() {
    let store = non_turn_probe_store();
    let row = store
        .insert(NonTurnProbeRow {
            key: 1,
            pinned: false,
        })
        .expect("insert the probe row")
        .0;

    let blurs = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let blurs = Rc::clone(&blurs);
        move || view! { <NonTurnBlurProbe store={store} blurs={blurs} /> }
    })
    .expect("mount the non-turn blur probe");
    app.focus("victim").expect("focus the victim");

    // 非 turn 刷新结算焦点：被禁用的焦点目标运行 on:blur，handler 返回 Err。
    store
        .update(row, |row| row.pinned = true)
        .expect("disable the focused row outside a turn");
    let report = app
        .refresh()
        .expect("the refresh settles the disabled target");
    assert!(
        report.is_ok(),
        "the refresh itself reports no failed tree: {:?}",
        report.errors()
    );
    assert_eq!(
        blurs.get(),
        1,
        "the disabled target blurs exactly once during the refresh"
    );
    assert_ne!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("victim")),
        "the disabled target no longer holds focus"
    );

    // 该错误不属于 Delivery 批次：空批次不能把它当成批次末错误。
    let report = app.drive_tasks().expect("an empty delivery batch");
    assert!(
        report.is_ok(),
        "the non-turn blur error is not a batch-end error: {:?}",
        report.errors()
    );

    // 错误没有静默丢弃：下一个带收尾报告的普通 turn 收走它。
    let report = app.click_label("other").expect("the next normal turn");
    assert_eq!(
        report.errors(),
        [TurnError::HandlerFailed(HandlerError::new(
            "non-turn blur refused"
        ))],
        "the refresh handler error is reported by the next normal turn"
    );

    // 报错后不再遗留：后续批次与 turn 都干净。
    let report = app.drive_tasks().expect("the next delivery batch");
    assert!(
        report.is_ok(),
        "the error does not leak into later batches: {:?}",
        report.errors()
    );
    let report = app.click_label("other").expect("a later normal turn");
    assert!(
        report.is_ok(),
        "the error is not reported twice: {:?}",
        report.errors()
    );
}

#[derive(Clone, Debug, PartialEq)]
struct BatchFieldRow {
    key: u32,
    text: String,
}

impl Row for BatchFieldRow {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

const BATCH_TEXT: FieldId = FieldId::new(0);

fn batch_field_store() -> RowStore<BatchFieldRow> {
    RowStore::new(
        SchemaBuilder::new()
            .field(FieldDef::comparing(BATCH_TEXT, |row: &BatchFieldRow| {
                &row.text
            }))
            .build()
            .expect("batch field schema"),
    )
}

#[component]
fn FieldTailProbe(text: Field<String>) -> MountResult<MountPlan> {
    view! { <view><text>{text}</text></view> }
}

/// 批次末 flush 读到已删除行的字段：fault 必须进入批次报告，不能只留给
/// 之后的公开刷新或静默清空。
#[test]
fn a_delivery_batch_reports_a_batch_end_field_fault() {
    let store = batch_field_store();
    let row = store
        .insert(BatchFieldRow {
            key: 1,
            text: String::from("alpha"),
        })
        .expect("insert the row")
        .0;
    let mut app = Runtime::with_clock(FakeClock::new());
    let field_store = store.clone();
    let field = app
        .setup(move || field_store.field::<String>(row, BATCH_TEXT))
        .expect("field setup");
    app.open_window("main", move |_| view! { <FieldTailProbe text={field} /> })
        .expect("open the field probe window");

    let task = app
        .spawn_task(app.task_scope(), |_| ())
        .expect("spawn a task");
    app.task_done(task, move |_| {
        store.remove(row).expect("remove the bound row");
        Ok(())
    })
    .expect("task continuation");
    app.wait_for_tasks();

    let report = app.drive_tasks().expect("the batch report");
    assert_eq!(
        report.errors(),
        [MountError::Read(ReadFault::FieldMissing(
            FieldError::MissingRow(row)
        ))],
        "the batch-end field fault is the delivery report's only error"
    );
}

#[component]
fn CleanupBomb() -> MountResult<MountPlan> {
    on_cleanup(|| panic!("batch cleanup boom"));
    view! { <text>"bomb"</text> }
}

#[component]
fn CleanupTailProbe(gone: Signal<bool>) -> MountResult<MountPlan> {
    let shown = memo(move || gone.get());
    view! {
        <view>
            <Show when={shown}><CleanupBomb /></Show>
        </view>
    }
}

/// 批次末结构 flush 卸载分支时运行的 cleanup panic 属于本批次报告。
#[test]
fn a_delivery_batch_reports_a_batch_end_cleanup_panic() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let gone = app.setup(|| signal(true)).expect("application setup");
    app.open_window("main", move |_| view! { <CleanupTailProbe gone={gone} /> })
        .expect("open the cleanup probe window");

    let task = app
        .spawn_task(app.task_scope(), |_| ())
        .expect("spawn a task");
    app.task_done(task, move |_| {
        gone.set(false);
        Ok(())
    })
    .expect("task continuation");
    app.wait_for_tasks();

    let report = app.drive_tasks().expect("the batch report");
    assert_eq!(
        report.errors(),
        [MountError::CleanupPanicked(PanicInfo::new(
            "batch cleanup boom"
        ))],
        "the batch-end cleanup panic is the delivery report's only error"
    );
}
