//! Signal/Memo 创建守卫、显式 Owner 路径与 cleanup 边界。
//!
//! 隐式 `signal()`/`memo()` 在事件处理器、memo 计算与 owner cleanup 中
//! 返回 typed `CreationError`（经 turn/flush 或窗口关闭错误通道），不再
//! panic；`signal_in`/`memo_in` 与 `MountCx` 给出合法的显式 owner 路径。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

#[component]
fn HandlerCreator(
    created: Rc<RefCell<Option<Signal<i32>>>>,
    observed: Rc<Cell<i32>>,
) -> MountResult<MountPlan> {
    let owner = mount_cx()?.owner();
    let slot = Rc::clone(&created);
    let probe = Rc::clone(&observed);
    let check = Rc::clone(&created);
    view! {
        <view>
            <button
                aria:label="implicit signal"
                on:click={move || {
                    let _leak = signal(1_u32);
                }}
            >"Signal"</button>
            <button
                aria:label="implicit memo"
                on:click={move || {
                    let _leak = memo(|| 1_u32);
                }}
            >"Memo"</button>
            <button
                aria:label="explicit"
                on:click={move || {
                    let value = signal_in(owner, 7_i32)
                        .expect("an explicit owner accepts creation from a handler");
                    *slot.borrow_mut() = Some(value);
                }}
            >"Explicit"</button>
            <button
                aria:label="probe"
                on:click={move || {
                    if let Some(value) = *check.borrow() {
                        probe.set(value.get());
                    }
                }}
            >"Probe"</button>
        </view>
    }
}

#[test]
fn handler_creation_is_a_typed_error_while_the_explicit_owner_path_works() {
    let created = Rc::new(RefCell::new(None));
    let observed = Rc::new(Cell::new(-1));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let created = Rc::clone(&created);
        let observed = Rc::clone(&observed);
        move || view! { <HandlerCreator created={created} observed={observed} /> }
    })
    .expect("mount");

    let signals = app.live_signals();
    let memos = app.live_memos();
    let slots = app.storage_report().signal_slots;
    let report = app
        .click_label("implicit signal")
        .expect("the rejected creation is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Creation(CreationError::NoOwner {
                phase: Phase::Event
            })]
        ),
        "unexpected errors: {:?}",
        report.errors()
    );
    assert_eq!(app.live_signals(), signals, "no unowned signal is created");
    assert_eq!(
        app.storage_report().signal_slots,
        slots,
        "a rejected creation allocates no slot"
    );

    let report = app
        .click_label("implicit memo")
        .expect("the rejected memo creation is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Creation(CreationError::NoOwner {
                phase: Phase::Event
            })]
        ),
        "unexpected errors: {:?}",
        report.errors()
    );
    assert_eq!(app.live_memos(), memos, "no unowned memo is created");

    let report = app
        .click_label("explicit")
        .expect("the explicit owner accepts creation");
    assert!(
        report.errors().is_empty(),
        "explicit creation is legal: {:?}",
        report.errors()
    );
    assert_eq!(
        app.live_signals(),
        signals + 1,
        "the explicit signal is attached to its owner"
    );

    app.click_label("probe").expect("read the explicit signal");
    assert_eq!(observed.get(), 7, "the explicit signal holds its value");
    assert!(
        created.borrow().is_some(),
        "the handler publishes the explicit handle"
    );
}

#[component]
fn ImplicitMemoCreator() -> MountResult<MountPlan> {
    let source = signal(1_i32);
    let derived = memo(move || {
        // memo 计算默认拒绝隐式创建，即使当前有 owner。
        let _rejected = signal(source.get());
        format!("v={}", source.get() + 1)
    });
    view! { <text>{derived}</text> }
}

#[test]
fn memo_compute_rejects_implicit_creation_by_default() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .mount(|| view! { <ImplicitMemoCreator /> })
        .expect_err("implicit creation in a memo compute is rejected");
    assert_eq!(
        error,
        MountError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
        "a memo compute outside a mount scope has no owner; the phase names Memo"
    );
}

#[component]
fn FactoryMemoCreator() -> MountResult<MountPlan> {
    let source = signal(1_i32);
    let derived = memo(move || {
        let _rejected = signal(source.get());
        format!("v={}", source.get())
    });
    // 首次在组件 setup（有 owner）内读取，memo 计算阶段本身仍拒绝隐式创建。
    let initial = derived.get();
    view! { <text>{once(initial)}</text> }
}

#[test]
fn memo_compute_inside_a_mount_owner_names_the_forbidden_phase() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .mount(|| view! { <FactoryMemoCreator /> })
        .expect_err("implicit creation in a memo compute is rejected");
    assert_eq!(
        error,
        MountError::Creation(CreationError::ForbiddenPhase { phase: Phase::Memo }),
        "an owner in scope does not make the Memo phase legal"
    );
}

#[component]
fn ExplicitOwnerBranch(
    owner: Owner,
    signal_slot: Rc<RefCell<Option<Signal<i32>>>>,
    memo_slot: Rc<RefCell<Option<Memo<i32>>>>,
) -> MountResult<MountPlan> {
    let source = signal(1_i32);
    let signals = Rc::clone(&signal_slot);
    let memos = Rc::clone(&memo_slot);
    let derived = memo(move || {
        // 显式 owner 是 memo 计算内派生资源的合法路径。
        let value = signal_in(owner, 7_i32).expect("explicit signal creation in a memo compute");
        *signals.borrow_mut() = Some(value);
        let doubled = memo_in(owner, || 9_i32).expect("explicit memo creation in a memo compute");
        *memos.borrow_mut() = Some(doubled);
        format!("v={}", source.get() + 1)
    });
    view! { <text>{derived}</text> }
}

#[component]
fn ShowSlot(when: Memo<bool>, then: ChildrenFactory) -> MountResult<MountPlan> {
    Ok(MountPlan::new(vec![zenui_runtime::view::show(
        when, then, None,
    )]))
}

#[component]
fn ExplicitOwnerHost(
    owner: Owner,
    signal_slot: Rc<RefCell<Option<Signal<i32>>>>,
    memo_slot: Rc<RefCell<Option<Memo<i32>>>>,
    observed: Rc<Cell<i32>>,
    observed_memo: Rc<Cell<i32>>,
) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let signals = Rc::clone(&signal_slot);
    let memos = Rc::clone(&memo_slot);
    let branch = ChildrenFactory::from({
        let signal_slot = Rc::clone(&signal_slot);
        let memo_slot = Rc::clone(&memo_slot);
        move || {
            // 每次挂载都重新克隆，工厂可以重复执行。
            let signal_slot = Rc::clone(&signal_slot);
            let memo_slot = Rc::clone(&memo_slot);
            view! {
                <ExplicitOwnerBranch
                    owner={owner}
                    signal_slot={signal_slot}
                    memo_slot={memo_slot}
                />
            }
        }
    });
    view! {
        <view>
            <button aria:label="toggle" on:click={move || open.set(!open.get())}>"Toggle"</button>
            <button
                aria:label="probe"
                on:click={move || {
                    if let Some(value) = *signals.borrow() {
                        observed.set(value.get());
                    }
                    if let Some(value) = *memos.borrow() {
                        observed_memo.set(value.get());
                    }
                }}
            >"Probe"</button>
            <ShowSlot when={when} then={branch} />
        </view>
    }
}

#[test]
fn memo_compute_creation_works_with_an_explicit_owner_and_outlives_the_branch() {
    let signal_slot = Rc::new(RefCell::new(None));
    let memo_slot = Rc::new(RefCell::new(None));
    let observed = Rc::new(Cell::new(-1));
    let observed_memo = Rc::new(Cell::new(-1));
    let mut app = Runtime::with_clock(FakeClock::new());
    let owner = app.app_owner();
    app.mount({
        let signal_slot = Rc::clone(&signal_slot);
        let memo_slot = Rc::clone(&memo_slot);
        let observed = Rc::clone(&observed);
        let observed_memo = Rc::clone(&observed_memo);
        move || {
            view! {
                <ExplicitOwnerHost
                    owner={owner}
                    signal_slot={signal_slot}
                    memo_slot={memo_slot}
                    observed={observed}
                    observed_memo={observed_memo}
                />
            }
        }
    })
    .expect("mount");

    app.click_label("toggle").expect("mount the branch");
    assert!(
        signal_slot.borrow().is_some() && memo_slot.borrow().is_some(),
        "the memo compute published both explicit resources"
    );
    let live_inside = app.live_signals();
    let memos_inside = app.live_memos();

    // 分支卸载：组件自己的 source 释放，显式挂到应用 owner 的资源保留。
    app.click_label("toggle").expect("unmount the branch");
    assert_eq!(
        app.live_signals(),
        live_inside - 1,
        "only the branch-owned source is released"
    );
    assert_eq!(
        app.live_memos(),
        memos_inside - 1,
        "only the branch-owned derived memo is released"
    );

    app.click_label("probe")
        .expect("read the app-owned resources");
    assert_eq!(observed.get(), 7, "the explicit signal survives the branch");
    assert_eq!(
        observed_memo.get(),
        9,
        "the explicit memo survives the branch"
    );
}

#[component]
fn CleanupCreator(
    explicit: Rc<RefCell<Option<Result<(), CreationError>>>>,
) -> MountResult<MountPlan> {
    let owner = mount_cx()?.owner();
    let slot = Rc::clone(&explicit);
    on_cleanup(move || {
        *slot.borrow_mut() = Some(signal_in(owner, 2_i32).map(|_| ()));
    });
    on_cleanup(|| {
        let _leak = signal(1_u32);
    });
    on_cleanup(|| panic!("cleanup boom"));
    view! { <text>"payload"</text> }
}

#[component]
fn CleanupHost(explicit: Rc<RefCell<Option<Result<(), CreationError>>>>) -> MountResult<MountPlan> {
    let open = signal(true);
    let when = memo(move || open.get());
    let branch = ChildrenFactory::from({
        let explicit = Rc::clone(&explicit);
        move || {
            let explicit = Rc::clone(&explicit);
            view! { <CleanupCreator explicit={explicit} /> }
        }
    });
    view! {
        <view>
            <button aria:label="close" on:click={move || open.set(false)}>"Close"</button>
            <ShowSlot when={when} then={branch} />
        </view>
    }
}

#[test]
fn cleanup_creation_is_typed_while_genuine_cleanup_panics_stay_contained() {
    let explicit = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let explicit = Rc::clone(&explicit);
        move || view! { <CleanupHost explicit={explicit} /> }
    })
    .expect("mount");
    let signals = app.live_signals();

    let report = app
        .click_label("close")
        .expect("the cleanup creation is contained in the turn report");
    assert!(
        matches!(
            report.errors(),
            [
                TurnError::Creation(CreationError::Cleanup),
                TurnError::CleanupPanicked(panic),
            ] if panic.message() == "cleanup boom"
        ),
        "the cleanup creation is typed and the user panic stays contained: {:?}",
        report.errors()
    );
    assert_eq!(
        app.live_signals(),
        signals,
        "neither cleanup path creates a leaked signal"
    );
    assert!(
        matches!(
            explicit.borrow().as_ref(),
            Some(Err(CreationError::Cleanup))
        ),
        "the explicit path also rejects cleanup creation: {:?}",
        explicit.borrow()
    );

    let refresh = app.refresh().expect("refresh after the cleanup panic");
    assert!(
        refresh.diagnostics().iter().any(|diagnostic| matches!(
            diagnostic,
            zenui_runtime::RuntimeDiagnostic::CleanupPanicked(panic) if panic.message() == "cleanup boom"
        )),
        "a genuine user panic is still a contained diagnostic: {:?}",
        refresh.diagnostics()
    );

    app.click_label("close").expect("the runtime stays usable");
}

#[test]
fn mount_cx_outside_an_installed_runtime_is_typed() {
    assert_eq!(
        mount_cx().err(),
        Some(CreationError::NoRuntime),
        "no runtime is installed on this thread"
    );
}

#[test]
fn implicit_creation_outside_an_installed_runtime_panics_by_contract() {
    // 隐式入口在无 runtime 时仍是调用契约 panic（文档 # Panics），而不是
    // typed error；只有显式入口（mount_cx/signal_in/memo_in）返回 Err。
    assert!(
        catch_unwind(AssertUnwindSafe(|| signal(1_u32))).is_err(),
        "signal() without an installed runtime panics by contract"
    );
    assert!(
        catch_unwind(AssertUnwindSafe(|| memo(|| 1_u32))).is_err(),
        "memo() without an installed runtime panics by contract"
    );
}

#[component]
fn CloseCleanupBranch() -> MountResult<MountPlan> {
    on_cleanup(|| {
        let _leak = signal(1_u32);
    });
    view! { <text>"payload"</text> }
}

#[test]
fn window_close_cleanup_creation_is_a_typed_window_error() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", |_| view! { <CloseCleanupBranch /> })
        .expect("open the window");
    let error = app
        .close_window(window)
        .expect_err("cleanup creation is rejected");
    assert_eq!(error, WindowError::Creation(CreationError::Cleanup));
    assert!(
        !app.window_alive(window),
        "cleanup rejection happens after the window is already closed"
    );
    assert_eq!(
        app.live_signals(),
        0,
        "the rejected cleanup creation allocates no resource"
    );
}

#[test]
fn close_cleanup_write_fault_is_a_typed_window_error_and_is_consumed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            // setup 登记的合法资源在 cleanup 里变成非法写入；关闭入口必须
            // 经 Mount(Context) 报告它，而不是让窗口以成功关闭掩盖违反。
            let sink = signal(0_i32);
            on_cleanup(move || sink.set(1));
            view! { <view /> }
        })?;
        catalog.window(WindowSpec::new("other"), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the main window");
    app.show("other").expect("show the surviving window");

    let error = app
        .close_window(main)
        .expect_err("the cleanup write is rejected");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Context {
            operation: "Signal::set",
            phase: Phase::Idle,
        }),
        "a cleanup write fault is the second close channel"
    );
    assert!(
        !app.window_alive(main),
        "the window is already released when the cleanup error surfaces"
    );
    app.refresh()
        .expect("the concurrent fault is consumed by the close entry");
    assert_eq!(
        app.windows().len(),
        1,
        "the surviving window is the only activation"
    );
}

#[test]
fn close_cleanup_transaction_write_is_a_typed_window_error_and_is_consumed() {
    use crate::todo::TodoStore;
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    let window_store = store.clone();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let cleanup_store = window_store.clone();
            on_cleanup(move || {
                // cleanup 里的 Store 写入在 disposing 阶段被拒绝；typed
                // WriteError 走 Mount(Write) 而不是泛化的关闭失败。
                let _ = cleanup_store.insert("draft");
            });
            view! { <view /> }
        })?;
        catalog.window(WindowSpec::new("other"), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the main window");
    app.show("other").expect("show the surviving window");
    let before_rev = store.row_store().data_revision();

    let error = app
        .close_window(main)
        .expect_err("the cleanup transaction is rejected");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Write(WriteError::Context {
            operation: "RowStore::insert",
            phase: Phase::Idle,
        })),
        "the cleanup write error keeps its typed origin"
    );
    assert_eq!(
        store.row_store().data_revision(),
        before_rev,
        "the rejected cleanup write commits no batch"
    );
    app.refresh()
        .expect("the write error is consumed by the close entry");
}

#[test]
fn close_cleanup_reports_creation_before_a_concurrent_write_fault() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            let sink = signal(0_i32);
            on_cleanup(move || {
                let _rejected = signal(1_u32);
                sink.set(1);
            });
            view! { <view /> }
        })?;
        catalog.window(WindowSpec::new("other"), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the main window");
    app.show("other").expect("show the surviving window");

    let error = app
        .close_window(main)
        .expect_err("the cleanup creation rejection wins");
    assert_eq!(
        error,
        WindowError::Creation(CreationError::Cleanup),
        "Creation outranks the concurrent write fault on the single close channel"
    );
    app.refresh()
        .expect("the concurrent write fault is consumed with the creation rejection");
}

#[test]
fn app_owner_is_stable_and_rejects_a_foreign_runtime_owner() {
    let mut first = Runtime::with_clock(FakeClock::new());
    let owner = first.app_owner();
    let second = Runtime::with_clock(FakeClock::new());
    assert_eq!(
        second.signal_in(owner, 1_i32).expect_err("foreign owner"),
        CreationError::WrongRuntime
    );
    assert_eq!(
        second.memo_in(owner, || 1_i32).expect_err("foreign owner"),
        CreationError::WrongRuntime,
        "memo_in applies the same runtime check as signal_in"
    );
    let value = first
        .signal_in(owner, String::from("app"))
        .expect("the application owner stays live");
    first
        .mount(move || view! { <text>{value}</text> })
        .expect("an app-owned signal can be bound");
    assert_eq!(first.texts(), ["app"]);
}

#[test]
fn setup_creation_rejection_is_a_mount_error_and_releases_setup_resources() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .setup(|| {
            // setup 本身是挂载期；首次读取让 memo 在 Memo 阶段计算，
            // 其中的隐式创建必须让 setup 失败而不是静默返回死哨兵。
            let derived = memo(|| {
                let _rejected = signal(1_u32);
                7_i32
            });
            derived.get()
        })
        .expect_err("the rejected creation fails the application setup");
    assert_eq!(
        error,
        MountError::Creation(CreationError::ForbiddenPhase { phase: Phase::Memo }),
        "the memo compute runs under the application owner in Phase::Memo"
    );
    assert_eq!(app.live_memos(), 0, "failed setup releases its memo");
    app.setup(|| 3_i32)
        .expect("a failed setup does not consume the one-shot setup");
}

#[test]
fn delivery_creation_rejection_reaches_the_report_without_a_mounted_tree() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let scope = app.task_scope();
    let task = app
        .spawn_task(scope, |_| 5_i32)
        .expect("spawn an app-owned task");
    app.task_done(task, |_| {
        assert_eq!(
            mount_cx().err(),
            Some(CreationError::ForbiddenPhase {
                phase: Phase::Delivery
            }),
            "a delivery continuation has an owner but not a mount phase"
        );
        let _rejected = signal(1_u32);
        Ok(())
    })
    .expect("register the continuation");
    app.wait_for_tasks();
    let report = app.drive_tasks().expect("drive the delivery");
    assert_eq!(report.delivered, 1);
    assert!(
        matches!(
            report.errors(),
            [MountError::Creation(CreationError::ForbiddenPhase {
                phase: Phase::Delivery
            })]
        ),
        "unexpected errors: {:?}",
        report.errors()
    );
    assert_eq!(
        app.storage_report().signal_slots,
        0,
        "the rejected creation allocates no slot"
    );
    let next = app.drive_tasks().expect("the runtime stays usable");
    assert!(
        next.errors().is_empty(),
        "the rejection is not carried into the next batch: {:?}",
        next.errors()
    );
}

#[component]
fn ConcurrentCreationAndWrite() -> MountResult<MountPlan> {
    let trigger = signal(0_i32);
    let sink = signal(0_i32);
    let derived = memo(move || {
        let value = trigger.get();
        if value > 0 {
            // 同一个 memo 既隐式创建又非法写入：两类错误必须在同一 turn
            // 报告里都可见。
            let _rejected = signal(value);
            sink.set(value + 1);
        }
        value
    });
    let label = memo(move || derived.get().to_string());
    view! {
        <view>
            <button aria:label="advance" on:click={move || trigger.set(trigger.get() + 1)}>"Advance"</button>
            <text>{label}</text>
        </view>
    }
}

#[test]
fn a_memo_that_creates_and_writes_illegally_reports_both_errors() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ConcurrentCreationAndWrite /> })
        .expect("mount");
    let report = app
        .click_label("advance")
        .expect("the conflicting flush is contained");
    assert_eq!(
        report.errors(),
        [
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            }),
            TurnError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
        ],
        "the primary context fault and the deferred creation rejection are exact"
    );
}

/// 同一个 memo 在 Memo 阶段提交 RowStore 写入并隐式创建 Signal：写入错误是
/// flush 的入口错误（Write），创建拒绝是同一轮已取走的暂存项。
#[component]
fn ConcurrentTransactionAndCreation(store: crate::todo::TodoStore) -> MountResult<MountPlan> {
    let trigger = signal(0_i32);
    let derived = memo(move || {
        let value = trigger.get();
        if value > 0 {
            let _ = store.insert("ghost");
            let _rejected = signal(value);
        }
        value
    });
    let label = memo(move || derived.get().to_string());
    view! {
        <view>
            <button aria:label="advance" on:click={move || trigger.set(trigger.get() + 1)}>"Advance"</button>
            <button aria:label="noop" on:click={move || {}}>"Noop"</button>
            <text>{label}</text>
        </view>
    }
}

#[test]
fn a_memo_transaction_and_creation_report_the_write_first_then_creation() {
    use crate::todo::TodoStore;
    let store = TodoStore::new();
    let mount_store = store.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let store = mount_store.clone();
        view! { <ConcurrentTransactionAndCreation store={store} /> }
    })
    .expect("mount");
    let before_rev = store.row_store().data_revision();
    let report = app
        .click_label("advance")
        .expect("the conflicting flush is contained");
    assert_eq!(
        report.errors(),
        [
            TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                operation: "RowStore::insert",
                phase: Phase::Memo,
            })),
            TurnError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
        ],
        "Write outranks Creation and the deferred creation is not dropped"
    );
    assert_eq!(
        store.row_store().data_revision(),
        before_rev,
        "the rejected memo write commits no batch"
    );
    let next = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        !next
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::Reactive(ReactiveError::Write(_)))),
        "the memo's write error is not re-reported on the next turn: {:?}",
        next.errors()
    );
}

/// 同一个 memo 记录 Context fault、RowStore 写入错误与隐式创建拒绝：入口按
/// Context 返回主错误，其余两类按 Context → Write → Creation 的顺序暂存，
/// 全部进入本轮报告。
#[component]
fn ConcurrentContextWriteAndCreation() -> MountResult<MountPlan> {
    use crate::todo::TodoStore;
    let store = TodoStore::new();
    let trigger = signal(0_i32);
    let sink = signal(0_i32);
    let derived = memo(move || {
        let value = trigger.get();
        if value > 0 {
            sink.set(value);
            let _ = store.insert("ghost");
            let _rejected = signal(value);
        }
        value
    });
    let label = memo(move || derived.get().to_string());
    view! {
        <view>
            <button aria:label="advance" on:click={move || trigger.set(trigger.get() + 1)}>"Advance"</button>
            <button aria:label="noop" on:click={move || {}}>"Noop"</button>
            <text>{label}</text>
        </view>
    }
}

#[test]
fn a_memo_context_fault_defers_the_write_and_creation_in_order() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ConcurrentContextWriteAndCreation /> })
        .expect("mount");
    let report = app
        .click_label("advance")
        .expect("the conflicting flush is contained");
    assert_eq!(
        report.errors(),
        [
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            }),
            TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                operation: "RowStore::insert",
                phase: Phase::Memo,
            })),
            TurnError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
        ],
        "Context is primary; Write and Creation follow in the documented order"
    );
    let next = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        !next.errors().iter().any(|error| matches!(
            error,
            TurnError::Reactive(ReactiveError::Context { .. })
                | TurnError::Reactive(ReactiveError::Write(_))
                | TurnError::Creation(_)
        )),
        "the flush's taken channels do not leak into the next turn: {:?}",
        next.errors()
    );
}

type MountCxProbe = Rc<RefCell<Option<Result<Owner, CreationError>>>>;

#[component]
fn MountCxPhaseProbe(
    slot: MountCxProbe,
    synchronous: Rc<RefCell<Option<CreationError>>>,
) -> MountResult<MountPlan> {
    // 组件 setup 是合法的取得阶段。
    mount_cx()?;
    // setup 内同步读取 memo：Memo 阶段仍有当前 owner，必须命中的是
    // ForbiddenPhase 而不是靠“没有 owner”碰巧拒绝。
    let sync_slot = Rc::clone(&synchronous);
    let direct = memo(move || {
        if let Err(error) = mount_cx() {
            *sync_slot.borrow_mut() = Some(error);
        }
        String::from("direct")
    });
    let _ = direct.get();
    let memo_slot = Rc::clone(&slot);
    let derived = memo(move || {
        // flush 期间的 memo 计算没有当前 owner。
        *memo_slot.borrow_mut() = Some(mount_cx().map(|cx| cx.owner()));
        String::from("probe")
    });
    view! { <view><text>{derived}</text></view> }
}

#[test]
fn mount_cx_is_only_available_during_mount_phases() {
    let slot = Rc::new(RefCell::new(None));
    let synchronous = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let slot = Rc::clone(&slot);
        let synchronous = Rc::clone(&synchronous);
        move || view! { <MountCxPhaseProbe slot={slot} synchronous={synchronous} /> }
    })
    .expect("mount");
    assert_eq!(
        *synchronous.borrow(),
        Some(CreationError::ForbiddenPhase { phase: Phase::Memo }),
        "a memo compute with an owner in scope cannot acquire a mount context"
    );
    assert!(
        matches!(
            slot.borrow().as_ref(),
            Some(Err(CreationError::NoOwner { phase: Phase::Memo }))
        ),
        "a flush-time memo compute has no owner and still names Memo: {:?}",
        slot.borrow()
    );
    assert_eq!(
        app.mount_cx().err(),
        Some(CreationError::NoOwner { phase: Phase::Idle }),
        "outside a mount scope there is no current owner"
    );
}

#[component]
fn MountCxSurface(cleaned: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let mut cx = mount_cx()?;
    let value = cx.signal(5_i32)?;
    let derived = cx.memo(move || (value.get() * 2).to_string())?;
    cx.on_cleanup({
        let cleaned = Rc::clone(&cleaned);
        move || cleaned.set(true)
    })?;
    view! { <view><text>{derived}</text></view> }
}

#[component]
fn MountCxHost(cleaned: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let open = signal(true);
    let when = memo(move || open.get());
    let branch = ChildrenFactory::from({
        let cleaned = Rc::clone(&cleaned);
        move || {
            let cleaned = Rc::clone(&cleaned);
            view! { <MountCxSurface cleaned={cleaned} /> }
        }
    });
    view! {
        <view>
            <button aria:label="unmount-cx" on:click={move || open.set(false)}>"Unmount"</button>
            <ShowSlot when={when} then={branch} />
        </view>
    }
}

#[test]
fn mount_cx_creates_signals_memos_and_registers_cleanup() {
    let cleaned = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let cleaned = Rc::clone(&cleaned);
        move || view! { <MountCxHost cleaned={cleaned} /> }
    })
    .expect("mount");
    assert!(
        app.texts().iter().any(|text| text == "10"),
        "the MountCx memo is bound: {:?}",
        app.texts()
    );
    let signals = app.live_signals();
    let memos = app.live_memos();
    app.click_label("unmount-cx").expect("unmount the branch");
    assert!(
        cleaned.get(),
        "MountCx::on_cleanup runs when its owner is released"
    );
    assert_eq!(
        app.live_signals(),
        signals - 1,
        "only the MountCx signal is released with its owner"
    );
    assert_eq!(
        app.live_memos(),
        memos - 1,
        "only the MountCx memo is released with its owner"
    );
}

type FactoryMountCxSlot = Rc<RefCell<Option<Signal<String>>>>;

#[component]
fn BindingMountCxHost(
    captured: FactoryMountCxSlot,
    cleaned: Rc<Cell<bool>>,
) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let branch = ChildrenFactory::from({
        let captured = Rc::clone(&captured);
        let cleaned = Rc::clone(&cleaned);
        move || -> MountResult<MountPlan> {
            // 结构 factory 由 toggle 驱动的刷新执行，阶段是 `Phase::Binding`，
            // 当前 owner 是本分支 owner：`mount_cx()` 必须和组件 setup 一样
            // 成功，而不是只在 Setup 可用。
            let mut cx = mount_cx()?;
            let label = cx.signal(String::from("factory-cx"))?;
            let derived = cx.memo(move || format!("{}!", label.get()))?;
            cx.on_cleanup({
                let cleaned = Rc::clone(&cleaned);
                move || cleaned.set(true)
            })?;
            *captured.borrow_mut() = Some(label);
            view! { <text>{derived}</text> }
        }
    });
    view! {
        <view>
            <button
                aria:label="toggle-factory-cx"
                on:click={move || open.set(!open.get())}
            >"Toggle"</button>
            <ShowSlot when={when} then={branch} />
        </view>
    }
}

#[test]
fn mount_cx_in_a_binding_factory_creates_and_releases_branch_resources() {
    let captured: FactoryMountCxSlot = Rc::new(RefCell::new(None));
    let cleaned = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let captured = Rc::clone(&captured);
        let cleaned = Rc::clone(&cleaned);
        move || view! { <BindingMountCxHost captured={captured} cleaned={cleaned} /> }
    })
    .expect("mount");
    let signals = app.live_signals();
    let memos = app.live_memos();
    assert!(
        captured.borrow().is_none(),
        "the closed Show branch never ran its factory"
    );

    let report = app
        .click_label("toggle-factory-cx")
        .expect("the toggle-driven refresh runs the factory in Binding");
    assert!(
        report.errors().is_empty(),
        "Phase::Binding with a live owner yields a mount context: {:?}",
        report.errors()
    );
    assert!(
        captured.borrow().is_some(),
        "the factory published the MountCx signal"
    );
    assert_eq!(
        app.live_signals(),
        signals + 1,
        "the MountCx signal is attached to the branch owner"
    );
    assert_eq!(
        app.live_memos(),
        memos + 1,
        "the MountCx memo is attached to the branch owner"
    );
    assert!(
        app.texts().iter().any(|text| text == "factory-cx!"),
        "the MountCx memo is bound: {:?}",
        app.texts()
    );

    app.click_label("toggle-factory-cx")
        .expect("unmount the branch");
    assert!(
        cleaned.get(),
        "the cleanup registered through the factory MountCx ran"
    );
    assert_eq!(
        app.live_signals(),
        signals,
        "the MountCx signal is released with the branch"
    );
    assert_eq!(
        app.live_memos(),
        memos,
        "the MountCx memo is released with the branch"
    );
}

#[component]
fn OwnerCapture(slot: Rc<RefCell<Option<Owner>>>) -> MountResult<MountPlan> {
    *slot.borrow_mut() = Some(mount_cx()?.owner());
    view! { <view /> }
}

#[test]
fn owner_from_a_window_becomes_stale_after_the_window_closes() {
    let slot = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", {
            let slot = Rc::clone(&slot);
            move |_| {
                let slot = Rc::clone(&slot);
                view! { <OwnerCapture slot={slot} /> }
            }
        })
        .expect("open the window");
    let owner = slot
        .borrow()
        .expect("the factory captured the window owner");
    assert!(
        app.signal_in(owner, 4_i32).is_ok(),
        "the live owner accepts explicit creation"
    );
    app.close_window(window).expect("close the window");
    assert_eq!(
        app.signal_in(owner, 5_i32).err(),
        Some(CreationError::StaleOwner),
        "a released owner cannot attach resources"
    );
    assert_eq!(
        app.memo_in(owner, || 6_i32).err(),
        Some(CreationError::StaleOwner)
    );
}

type RejectedHandles = Rc<RefCell<Option<(Signal<String>, Memo<String>)>>>;

#[component]
fn RejectedSentinelHost(state: RejectedHandles) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let branch = ChildrenFactory::from({
        let state = Rc::clone(&state);
        move || {
            let state = Rc::clone(&state);
            let captured = state.borrow();
            let (sig, mem) = captured
                .as_ref()
                .expect("the rejected handles are captured");
            let sig = *sig;
            let mem = *mem;
            view! {
                <view>
                    <text>{sig}</text>
                    <text>{mem}</text>
                    <button
                        aria:label="get-sentinel-signal"
                        on:click={move || { let _ = sig.get(); }}
                    >"Get signal"</button>
                    <button
                        aria:label="get-sentinel-memo"
                        on:click={move || { let _ = mem.get(); }}
                    >"Get memo"</button>
                    <button
                        aria:label="set-sentinel"
                        on:click={move || sig.set(String::from("x"))}
                    >"Set"</button>
                    <button
                        aria:label="with-sentinel"
                        on:click={move || { sig.with(|_| ()); }}
                    >"With"</button>
                </view>
            }
        }
    });
    view! {
        <view>
            <button
                aria:label="reject-both"
                on:click={move || {
                    let signal = signal(String::from("s"));
                    let memo = memo(|| String::from("m"));
                    *state.borrow_mut() = Some((signal, memo));
                }}
            >"Reject"</button>
            <button
                aria:label="mount-sentinels"
                on:click={move || open.set(true)}
            >"Mount"</button>
            <ShowSlot when={when} then={branch} />
        </view>
    }
}

#[test]
fn rejected_sentinels_panic_on_read_fault_on_write_and_report_disposed_bindings() {
    let state = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let state = Rc::clone(&state);
        move || view! { <RejectedSentinelHost state={state} /> }
    })
    .expect("mount");
    let signals = app.live_signals();
    let memos = app.live_memos();

    let report = app
        .click_label("reject-both")
        .expect("the rejection is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Creation(CreationError::NoOwner {
                phase: Phase::Event
            })]
        ),
        "unexpected errors: {:?}",
        report.errors()
    );
    assert_eq!(app.live_signals(), signals);
    assert_eq!(app.live_memos(), memos);
    assert!(state.borrow().is_some(), "the sentinels are captured");

    app.click_label("mount-sentinels")
        .expect("mount the sentinel bindings");
    let refresh = app.refresh().expect("the binding faults are contained");
    assert!(
        refresh.faults().contains(&ReadFault::Disposed),
        "sentinels are Disposed binding sources: {:?}",
        refresh.faults()
    );

    let report = app
        .click_label("get-sentinel-signal")
        .expect("the read panic is contained");
    assert!(
        matches!(
            report.errors(),
            [
                TurnError::HandlerPanicked(panic),
                TurnError::FieldFault(ReadFault::Disposed),
            ] if panic.message().contains("disposed owner")
        ),
        "Signal::get on a sentinel panics with the disposed-owner contract and the          flush still reports its fault: {:?}",
        report.errors()
    );

    let report = app
        .click_label("get-sentinel-memo")
        .expect("the memo read panic is contained");
    assert!(
        matches!(
            report.errors(),
            [
                TurnError::HandlerPanicked(panic),
                TurnError::FieldFault(ReadFault::Disposed),
            ] if panic.message().contains("disposed owner")
        ),
        "Memo::get on a sentinel panics with the disposed-owner contract and the          flush still reports its fault: {:?}",
        report.errors()
    );

    let report = app
        .click_label("set-sentinel")
        .expect("the write is rejected as a context fault");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Event
            })]
        ),
        "a sentinel write records a Context fault: {:?}",
        report.errors()
    );

    let report = app
        .click_label("with-sentinel")
        .expect("the sentinel with() panic is contained");
    assert!(
        matches!(
            report.errors(),
            [
                TurnError::HandlerPanicked(panic),
                TurnError::FieldFault(ReadFault::Disposed),
            ] if panic.message().contains("disposed owner")
        ),
        "Signal::with on a sentinel panics with the disposed-owner contract and the          flush still reports its fault: {:?}",
        report.errors()
    );
    assert_eq!(app.live_signals(), signals);
    assert_eq!(app.live_memos(), memos);
}

#[test]
fn free_explicit_creation_requires_an_installed_runtime() {
    let app = Runtime::with_clock(FakeClock::new());
    let owner = app.app_owner();
    assert_eq!(
        signal_in(owner, 1_i32).err(),
        Some(CreationError::NoRuntime)
    );
    assert_eq!(
        memo_in(owner, || 1_i32).err(),
        Some(CreationError::NoRuntime)
    );
}

#[component]
fn MenuStateCreator() -> MountResult<MountPlan> {
    view! { <view /> }
}

#[test]
fn menu_state_creation_rejection_is_typed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", |window| {
            window
                .on_menu_state(|command| {
                    let _rejected = signal(1_u32);
                    command.default_state()
                })
                .expect("register the menu state handler");
            view! { <MenuStateCreator /> }
        })
        .expect("open the window");
    let command = MenuCommand::new("probe", "Probe");
    let error = app
        .menu_state(window, &command)
        .expect_err("the implicit creation is rejected");
    assert!(
        matches!(
            error,
            MenuStateError::Creation(CreationError::NoOwner { phase: Phase::Idle })
        ),
        "unexpected error: {error:?}"
    );
    assert_eq!(
        app.live_signals(),
        0,
        "the rejected creation allocates no resource"
    );
}

#[test]
fn close_handler_creation_keeps_the_window_open() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(|_event| {
                        let _rejected = signal(1_u32);
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! { <view /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let window = app.show("main").expect("show the primary window");
    let error = app
        .request_close(window)
        .expect_err("the close handler creation is rejected");
    assert_eq!(
        error,
        WindowError::Creation(CreationError::NoOwner {
            phase: Phase::Event
        })
    );
    assert!(
        app.window_alive(window),
        "the aborted close epoch keeps the parent window open"
    );
    assert!(
        app.windows()
            .iter()
            .all(|info| info.spec.key() != "confirm"),
        "the confirmation window is never opened"
    );
    // epoch 已撤销：再次请求关闭仍然运行处理器，而不是返回 Stale。
    let error = app
        .request_close(window)
        .expect_err("the handler still rejects");
    assert_eq!(
        error,
        WindowError::Creation(CreationError::NoOwner {
            phase: Phase::Event
        })
    );
    assert!(app.window_alive(window));
}

// ---------------------------------------------------------------------------
// 失败的刷新/挂载/交付不能把创建拒绝泄漏到无关的关闭或下一 turn。
// ---------------------------------------------------------------------------

#[component]
fn FlakyStructureHost(fail_once: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let branch = ChildrenFactory::from({
        let fail_once = Rc::clone(&fail_once);
        move || -> MountResult<MountPlan> {
            if fail_once.get() == 0 {
                fail_once.set(1);
                // 结构 factory 处于 Binding + owner：创建 memo 合法；读取它
                // 会在 Memo 阶段计算，其中的隐式创建被拒绝。
                let source = signal(1_i32);
                let probe = memo(move || {
                    let _rejected = signal(source.get());
                    source.get()
                });
                let _ = probe.get();
                return Err(MountError::Component("probe structure failure"));
            }
            view! { <text>"recovered"</text> }
        }
    });
    view! {
        <view>
            <button aria:label="open-branch" on:click={move || open.set(true)}>"Open"</button>
            <ShowSlot when={when} then={branch} />
        </view>
    }
}

#[test]
fn a_failed_structure_refresh_does_not_reject_a_later_close() {
    let fail_once = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let fail_once = Rc::clone(&fail_once);
        move |catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                {
                    let fail_once = Rc::clone(&fail_once);
                    move |window| {
                        window
                            .on_close(move |_event| {
                                window
                                    .request_show("confirm")
                                    .expect("queue the confirmation");
                                CloseOutcome::Pending
                            })
                            .expect("register the close handler");
                        let fail_once = Rc::clone(&fail_once);
                        view! { <FlakyStructureHost fail_once={fail_once} /> }
                    }
                },
            )?;
            catalog.window(
                WindowSpec::new("confirm").confirmation_for("main"),
                |_| view! { <view /> },
            )?;
            Ok(())
        }
    })
    .expect("declare the windows");
    let window = app.show("main").expect("show the primary window");

    let report = app
        .click_label("open-branch")
        .expect("the failed structure refresh is contained");
    assert_eq!(
        report.errors(),
        [
            TurnError::FactoryFailed(MountError::Component("probe structure failure")),
            TurnError::Creation(CreationError::ForbiddenPhase { phase: Phase::Memo }),
        ],
        "the structure error stays primary and the creation rejection is reported with it"
    );

    app.request_close(window)
        .expect("the stale creation rejection must not reject the close");
    assert!(
        app.window_alive(window),
        "the parent stays open while the confirmation is pending"
    );
    let confirmation = app
        .windows()
        .into_iter()
        .find(|info| info.spec.key() == "confirm")
        .expect("the confirmation window exists");
    assert!(
        confirmation.visible,
        "the confirmation is shown instead of keeping the close aborted"
    );
}

#[test]
fn a_failed_mount_keeps_app_owner_resources_created_before_it() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let owner = app.app_owner();
    let kept = app
        .signal_in(owner, String::from("7"))
        .expect("create the app signal");
    let transient = Rc::new(RefCell::new(None));
    let error = app
        .mount({
            let transient = Rc::clone(&transient);
            move || -> MountResult<MountPlan> {
                *transient.borrow_mut() = Some(signal(1_i32));
                Err(MountError::Component("mount rejected"))
            }
        })
        .expect_err("the mount fails");
    assert_eq!(error, MountError::Component("mount rejected"));
    assert!(
        transient.borrow().is_some(),
        "the factory created its signal"
    );
    assert_eq!(
        app.live_signals(),
        1,
        "only the signal created before the attempt survives"
    );
    app.signal_in(owner, 8_i32)
        .expect("the application owner is still live");
    app.mount(move || view! { <text>{kept}</text> })
        .expect("retry the mount");
    assert_eq!(
        app.texts(),
        ["7"],
        "the app-owned signal is still readable after the failed mount"
    );
}

#[test]
fn a_failed_setup_keeps_app_owner_resources_created_before_it() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let owner = app.app_owner();
    let kept = app.signal_in(owner, 4_i32).expect("create the app signal");
    let error = app
        .setup(|| -> i32 {
            let _transient = signal(1_i32);
            panic!("setup boom");
        })
        .expect_err("the setup panics");
    assert!(matches!(error, MountError::Panic(_)));
    assert_eq!(
        app.live_signals(),
        1,
        "the failed setup releases only the signal it created"
    );
    assert_eq!(
        app.setup(|| kept.get()).expect("retry the setup"),
        4,
        "the app-owned signal survives the failed setup and stays readable"
    );
}

#[test]
fn a_failed_open_does_not_leak_cleanup_creation_into_the_next_refresh() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let signals = app.live_signals();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
        catalog.window(WindowSpec::new("bad"), |_| {
            on_cleanup(|| {
                let _rejected = signal(1_u32);
            });
            Err(MountError::Component("bad factory"))
        })?;
        Ok(())
    })
    .expect("declare the windows");
    app.show("main").expect("show the healthy window");
    let error = app.show("bad").expect_err("the factory fails");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Component("bad factory"))
    );
    assert_eq!(
        app.live_signals(),
        signals,
        "the rejected cleanup creation allocates no signal"
    );
    app.refresh()
        .expect("the next refresh is clean instead of reporting Creation(Cleanup)");
}

#[component]
fn SharedTriggerHost(trigger: Signal<bool>) -> MountResult<MountPlan> {
    let when = memo(move || trigger.get());
    let branch = ChildrenFactory::from(|| -> MountResult<MountPlan> {
        let source = signal(1_i32);
        let probe = memo(move || {
            let _rejected = signal(source.get());
            source.get()
        });
        let _ = probe.get();
        view! { <text>"branch"</text> }
    });
    view! {
        <view>
            <button aria:label="arm-branch" on:click={move || trigger.set(true)}>"Arm"</button>
            <ShowSlot when={when} then={branch} />
        </view>
    }
}

#[test]
fn every_tree_reports_its_creation_rejection_in_one_flush() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let trigger = app.setup(|| signal(false)).expect("application setup");
    app.declare_windows({
        move |catalog| {
            catalog.window(WindowSpec::new("left").primary(), move |_| {
                view! { <SharedTriggerHost trigger={trigger} /> }
            })?;
            catalog.window(WindowSpec::new("right"), move |_| {
                view! { <SharedTriggerHost trigger={trigger} /> }
            })?;
            Ok(())
        }
    })
    .expect("declare the windows");
    app.show("left").expect("show the left window");
    app.show("right").expect("show the right window");

    let report = app
        .click_label("arm-branch")
        .expect("the multi-tree flush is contained");
    assert_eq!(
        report.errors(),
        [
            TurnError::Creation(CreationError::ForbiddenPhase { phase: Phase::Memo }),
            TurnError::Creation(CreationError::ForbiddenPhase { phase: Phase::Memo }),
        ],
        "both trees' typed creation rejections reach the report"
    );
}

#[component]
fn DeliveryMemoProbe(trigger: Signal<i32>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let derived = memo(move || {
        let value = trigger.get();
        if value > 0 {
            // 批次末 flush 的 memo 计算没有当前 owner，且 Memo 阶段禁止写入。
            let _rejected = signal(value);
            sink.set(value + 1);
        }
        value
    });
    let label = memo(move || derived.get().to_string());
    view! { <text>{label}</text> }
}

#[test]
fn a_delivery_flush_reports_its_deferred_creation_in_the_same_report() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let owner = app.app_owner();
    let trigger = app.signal_in(owner, 0_i32).expect("create the trigger");
    app.mount(move || view! { <DeliveryMemoProbe trigger={trigger} /> })
        .expect("mount");
    let scope = app.task_scope();
    let task = app.spawn_task(scope, |_| 1_i32).expect("spawn a task");
    app.task_done(task, move |_| {
        trigger.set(1);
        Ok(())
    })
    .expect("register the continuation");
    app.wait_for_tasks();

    let report = app.drive_tasks().expect("drive the delivery");
    assert_eq!(
        report.errors(),
        [
            MountError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            },
            MountError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
        ],
        "the flush's primary and deferred errors both stay in the delivery report"
    );
    let next = app.drive_tasks().expect("the runtime stays usable");
    assert!(
        next.errors().is_empty(),
        "the deferral is not carried into the next batch: {:?}",
        next.errors()
    );
}

#[test]
fn a_close_handler_reports_creation_first_and_consumes_the_write_fault() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                // setup 阶段登记的合法资源；memo 在关闭处理器里首次读取。
                let sink = signal(0_i32);
                let lazy = memo(move || {
                    sink.set(1_i32);
                    1_i32
                });
                window
                    .on_close(move |_event| {
                        let _rejected = signal(1_u32);
                        let _ = lazy.get();
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! {
                    <view>
                        <button aria:label="noop" on:click={move || {}}>"Noop"</button>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let window = app.show("main").expect("show the primary window");

    let error = app
        .request_close(window)
        .expect_err("the close handler's creation rejection wins");
    assert_eq!(
        error,
        WindowError::Creation(CreationError::NoOwner {
            phase: Phase::Event
        }),
        "creation outranks the concurrent write fault on the single close channel"
    );
    assert!(
        app.window_alive(window),
        "the aborted epoch keeps the window open"
    );

    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the concurrent write fault is consumed, not deferred: {:?}",
        report.errors()
    );
}

#[test]
fn a_close_handler_write_fault_is_a_typed_window_error_and_is_consumed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                // setup 阶段登记的合法资源；处理器首次读取 memo 时在 Memo
                // 阶段写入，被拒绝的 fault 走 Mount(Context) 关闭通道。
                let sink = signal(0_i32);
                let lazy = memo(move || {
                    sink.set(1_i32);
                    1_i32
                });
                window
                    .on_close(move |_event| {
                        let _ = lazy.get();
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! {
                    <view>
                        <button aria:label="noop" on:click={move || {}}>"Noop"</button>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");

    let error = app
        .request_close(main)
        .expect_err("the close-handler write fault aborts the epoch");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        }),
        "a close-handler write fault is reported as Mount(Context)"
    );
    assert!(
        app.window_alive(main),
        "the aborted epoch keeps the window open"
    );
    assert!(
        app.windows()
            .iter()
            .all(|info| info.spec.key() != "confirm"),
        "the confirmation never opens"
    );
    app.refresh()
        .expect("the close-handler fault is consumed, not left for the next refresh");
}

#[test]
fn a_close_handler_transaction_write_is_a_typed_window_error_and_is_consumed() {
    use crate::todo::TodoStore;
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    let window_store = store.clone();
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let memo_store = window_store.clone();
                let lazy = memo(move || {
                    let _ = memo_store.insert("ghost");
                    1_i32
                });
                window
                    .on_close(move |_event| {
                        let _ = lazy.get();
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! {
                    <view>
                        <button aria:label="noop" on:click={move || {}}>"Noop"</button>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");
    let before_rev = store.row_store().data_revision();

    let error = app
        .request_close(main)
        .expect_err("the close-handler transaction is rejected");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Write(WriteError::Context {
            operation: "RowStore::insert",
            phase: Phase::Memo,
        })),
        "a close-handler write error keeps its typed origin"
    );
    assert!(
        app.window_alive(main),
        "the aborted epoch keeps the window open"
    );
    assert_eq!(
        store.row_store().data_revision(),
        before_rev,
        "the rejected close-handler write commits no batch"
    );
    app.refresh()
        .expect("the close-handler write error is consumed");
}

#[test]
fn menu_state_reports_creation_before_a_concurrent_write_fault() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let sink = app.setup(|| signal(0_i32)).expect("application setup");
    let window = app
        .open_window("main", move |window| {
            window
                .on_menu_state(move |command| {
                    let _rejected = signal(1_u32);
                    sink.set(2);
                    command.default_state()
                })
                .expect("register the menu state handler");
            view! {
                <view>
                    <button aria:label="noop" on:click={move || {}}>"Noop"</button>
                </view>
            }
        })
        .expect("open the window");
    let command = MenuCommand::new("probe", "Probe");
    let error = app
        .menu_state(window, &command)
        .expect_err("the menu state creation rejection wins");
    assert_eq!(
        error,
        MenuStateError::Creation(CreationError::NoOwner { phase: Phase::Idle }),
        "creation outranks the write fault recorded in the read-only scope"
    );
    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the concurrent write fault is consumed, not deferred: {:?}",
        report.errors()
    );
}

// ---------------------------------------------------------------------------
// quit 与关闭确认结算：cleanup 中的创建拒绝经窗口关闭通道返回。
// ---------------------------------------------------------------------------

#[component]
fn QuitCleanupBranch() -> MountResult<MountPlan> {
    on_cleanup(|| {
        let _rejected = signal(1_u32);
    });
    view! { <text>"quit payload"</text> }
}

#[test]
fn quit_reports_cleanup_creation_and_closes_every_activation() {
    let close_runs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let close_runs = Rc::clone(&close_runs);
        move |catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                {
                    let close_runs = Rc::clone(&close_runs);
                    move |window| {
                        let close_runs = Rc::clone(&close_runs);
                        window
                            .on_close(move |_event| {
                                close_runs.set(close_runs.get() + 1);
                                window
                                    .request_show("confirm")
                                    .expect("queue the confirmation");
                                CloseOutcome::Pending
                            })
                            .expect("register the close handler");
                        view! { <QuitCleanupBranch /> }
                    }
                },
            )?;
            catalog.window(WindowSpec::new("confirm").confirmation_for("main"), |_| {
                view! { <view /> }
            })?;
            catalog.window(WindowSpec::new("details"), |_| view! { <view /> })?;
            Ok(())
        }
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");
    app.show("details").expect("show the details window");
    let signals = app.live_signals();

    let error = app
        .quit()
        .expect_err("the cleanup creation rejection is reported");
    assert_eq!(
        error,
        SessionError::Window(WindowError::Creation(CreationError::Cleanup)),
        "quit surfaces the close cleanup rejection through the session channel"
    );
    assert_eq!(
        close_runs.get(),
        0,
        "explicit quit bypasses the per-window close confirmation"
    );
    assert!(
        !app.window_alive(main),
        "the window is closed even though its cleanup reported a contract error"
    );
    assert!(app.windows().is_empty(), "every activation is released");
    assert!(!app.session_alive(), "quit ends the session");
    assert_eq!(
        app.live_signals(),
        signals,
        "the rejected cleanup creation allocates no resource"
    );
    // 会话结束后没有公开 turn 能再观察内部错误通道：`quit()` 是幂等的，
    // 空队列的 `apply_window_requests()` 也不读取通道。三条通道都为空由
    // `src/runtime.rs` 的 `quit_reports_the_first_activation_error_and_consumes_every_channel`
    // 直接断言。
}

#[test]
fn quit_cleanup_write_fault_is_a_typed_session_error() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.open_window("main", |_| {
        let sink = signal(0_i32);
        on_cleanup(move || sink.set(1));
        view! { <view /> }
    })
    .expect("open the window");

    let error = app.quit().expect_err("the cleanup write fault is reported");
    assert_eq!(
        error,
        SessionError::Window(WindowError::Mount(MountError::Context {
            operation: "Signal::set",
            phase: Phase::Idle,
        })),
        "quit surfaces the cleanup write fault through the session channel"
    );
    assert!(app.windows().is_empty(), "every activation is released");
    assert!(!app.session_alive(), "quit ends the session");
}

#[test]
fn quit_reports_only_the_first_activation_cleanup_error() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        // 字典序 "alpha" 在前：它的 cleanup fault 是 quit 报告的错误。
        catalog.window(WindowSpec::new("alpha").primary(), |_| {
            let sink = signal(0_i32);
            on_cleanup(move || sink.set(1));
            view! { <view /> }
        })?;
        // 第二个 activation 的创建拒绝已被消费，但不会替换首个错误。
        catalog.window(WindowSpec::new("beta"), |_| {
            on_cleanup(|| {
                let _rejected = signal(1_u32);
            });
            view! { <view /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    app.show("alpha").expect("show alpha");
    app.show("beta").expect("show beta");

    let error = app
        .quit()
        .expect_err("the first activation's cleanup fault is reported");
    assert_eq!(
        error,
        SessionError::Window(WindowError::Mount(MountError::Context {
            operation: "Signal::set",
            phase: Phase::Idle,
        })),
        "quit reports only the first activation's cleanup error, not beta's creation rejection"
    );
    assert!(
        app.windows().is_empty(),
        "both activations are released despite the dropped rejection"
    );
    assert!(!app.session_alive(), "quit ends the session");
}

#[test]
fn close_confirmation_replies_report_creating_cleanups_without_reviving_the_epoch() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(move |_event| {
                        window
                            .request_show("confirm")
                            .expect("queue the confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! { <view><text>"parent"</text></view> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |window| {
                let request = window
                    .close_request()
                    .expect("read the pending request")
                    .expect("the confirmation opens during a pending close");
                on_cleanup(|| {
                    let _rejected = signal(1_u32);
                });
                view! {
                    <view>
                        <button
                            aria:label="deny"
                            on:click={move || request.deny().expect("deny")}
                        >"Deny"</button>
                        <button
                            aria:label="allow"
                            on:click={move || request.allow().expect("allow")}
                        >"Allow"</button>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");
    let signals = app.live_signals();

    // Deny：确认窗口释放时 cleanup 创建被拒绝；父窗口保持打开。
    app.request_close(main).expect("open the confirmation");
    app.click_label("deny").expect("queue the deny reply");
    let error = app
        .apply_window_requests()
        .expect_err("the deny settlement reports the cleanup rejection");
    assert_eq!(
        error,
        WindowError::Creation(CreationError::Cleanup),
        "deny_close closes the confirmation before restoring the parent"
    );
    assert!(app.window_alive(main), "deny keeps the parent open");
    assert!(
        app.windows()
            .iter()
            .all(|info| info.spec.key() != "confirm"),
        "the confirmation is released"
    );
    assert_eq!(
        app.live_signals(),
        signals,
        "the rejected cleanup creation allocates no resource"
    );
    app.refresh()
        .expect("the deny rejection is consumed by its settlement");

    // Allow：同一拒绝仍以 typed error 返回，但父窗口与确认窗口作为一组释放。
    app.request_close(main).expect("open a second confirmation");
    app.click_label("allow").expect("queue the allow reply");
    let error = app
        .apply_window_requests()
        .expect_err("the allow settlement reports the cleanup rejection");
    assert_eq!(
        error,
        WindowError::Creation(CreationError::Cleanup),
        "release_close_group reports the confirmation cleanup after closing it"
    );
    assert!(
        app.windows().is_empty(),
        "allow releases the parent and confirmation together"
    );
    assert_eq!(app.live_signals(), signals);
    // allow 之后没有存活的树，公开 turn 无法再读取内部通道；fault/write/
    // creation 三条通道的消费由 `src/runtime.rs` 的
    // `confirmation_settlement_consumes_every_cleanup_channel` 直接断言。
}

// ---- review: settlement/refresh ownership of typed creation errors ----

/// 焦点结算期间 blur 处理器读取的 memo：计算在 Memo 阶段运行，写入被拒绝，
/// 同一计算里的隐式创建也被拒绝。两类错误必须都归入触发结算的 turn。
#[component]
fn SettlementCreationProbe() -> MountResult<MountPlan> {
    let disabled = signal(false);
    let is_disabled = memo(move || disabled.get());
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1_i32);
        let _rejected = signal(1_u32);
        1_i32
    });
    view! {
        <view>
            <button
                aria:label="victim"
                disabled={is_disabled}
                on:blur={move |_event: BlurEvent| {
                    let _ = lazy.get();
                }}
            >"Victim"</button>
            <button aria:label="survivor">"Survivor"</button>
            <button aria:label="disable" on:click={move || disabled.set(true)}>"Disable"</button>
        </view>
    }
}

#[test]
fn focus_settlement_reports_its_creation_with_the_turn_and_does_not_poison_the_next_refresh() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SettlementCreationProbe /> })
        .expect("mount");
    app.focus("victim").expect("focus the victim");

    let report = app
        .click_label("disable")
        .expect("the settlement is contained");
    assert_eq!(
        report.errors(),
        [
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            }),
            TurnError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
        ],
        "the settlement turn reports its Context fault and deferred Creation"
    );

    let refresh = app
        .refresh()
        .expect("the next refresh is not poisoned by the settlement creation");
    assert!(
        refresh.errors().is_empty(),
        "the settlement already delivered its Creation: {:?}",
        refresh.errors()
    );
}

/// 每次求值都失败的结构分支：factory 先创建一个 memo 并在 Memo 阶段触发
/// 隐式创建，再把自身错误返回。刷新失败时创建拒绝按 typed 记录暂存。
#[component]
fn DeferredRefreshBranch() -> MountResult<MountPlan> {
    let probe = memo(|| {
        let _rejected = signal(1_u32);
        1_i32
    });
    let _ = probe.get();
    Err(MountError::Component("branch factory failure"))
}

#[component]
fn DeferredRefreshHost() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let branch = ChildrenFactory::from(|| view! { <DeferredRefreshBranch /> });
    view! {
        <view>
            <button aria:label="arm" on:click={move || open.set(true)}>"Arm"</button>
            <ShowSlot when={when} then={branch} />
        </view>
    }
}

#[test]
fn a_failed_open_preserves_errors_deferred_by_an_earlier_public_refresh() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <DeferredRefreshHost /> }
        })?;
        catalog.window(WindowSpec::new("bad"), |_| {
            Err(MountError::Component("bad factory"))
        })?;
        Ok(())
    })
    .expect("declare the windows");
    app.show("main").expect("show the main window");
    let report = app
        .click_label("arm")
        .expect("the failed branch turn is contained");
    assert_eq!(
        report.errors(),
        [
            TurnError::FactoryFailed(MountError::Component("branch factory failure")),
            TurnError::Creation(CreationError::ForbiddenPhase { phase: Phase::Memo }),
        ],
        "the failed structure turn already carries its creation rejection"
    );

    // 失败结构保持 dirty；公开刷新重试并再次失败，创建拒绝以 epoch 0
    // 暂存给下一次带报告的 turn。
    let refresh = app
        .refresh()
        .expect("the retried structure failure is contained by the report");
    assert_eq!(
        refresh.errors(),
        [MountError::Component("branch factory failure")],
        "the public refresh reports the retried structure failure"
    );

    // 失败的打开收尾只撤销本次操作追加的记录；更早的公开刷新暂存项必须保留。
    let error = app.show("bad").expect_err("the bad factory fails");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Component("bad factory"))
    );

    let report = app
        .click_label("arm")
        .expect("the next turn drains the preserved record");
    assert_eq!(
        report.errors(),
        [
            TurnError::FactoryFailed(MountError::Component("branch factory failure")),
            TurnError::Creation(CreationError::ForbiddenPhase { phase: Phase::Memo }),
            TurnError::Creation(CreationError::ForbiddenPhase { phase: Phase::Memo }),
        ],
        "the earlier public refresh's Creation survives the failed open"
    );
}

#[test]
fn a_failed_mount_preserves_errors_deferred_by_an_earlier_public_refresh() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <DeferredRefreshHost /> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the main window");
    app.click_label("arm")
        .expect("the failed branch turn is contained");
    let refresh = app.refresh().expect("the retried structure failure");
    assert_eq!(
        refresh.errors().len(),
        1,
        "only the structure error this time"
    );
    app.close_window(window).expect("close the window");

    let error = app
        .mount(|| -> MountResult<MountPlan> { Err(MountError::Component("root factory failure")) })
        .expect_err("the root factory fails");
    assert_eq!(error, MountError::Component("root factory failure"));

    app.mount(|| {
        view! {
            <view>
                <button aria:label="noop" on:click={move || {}}>"Noop"</button>
            </view>
        }
    })
    .expect("mount a healthy root");
    let report = app.click_label("noop").expect("drain the preserved record");
    assert_eq!(
        report.errors(),
        [TurnError::Creation(CreationError::ForbiddenPhase {
            phase: Phase::Memo
        })],
        "the failed mount does not clear an earlier refresh's deferred Creation"
    );
}

#[test]
fn read_only_scope_in_setup_rejects_store_writes_as_a_typed_phase_error() {
    use crate::todo::TodoStore;
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .setup(|| {
            let store = TodoStore::new();
            let guard = signal(0_u32);
            // 只读作用域内即使忽略返回值也要让 setup 失败：写入错误由 setup 边界取走。
            guard.with(|_| {
                let _ = store.insert("draft");
            });
            1_i32
        })
        .expect_err("a read-only scope inside setup rejects RowStore writes");
    assert_eq!(
        error,
        MountError::Write(WriteError::Context {
            operation: "RowStore::insert",
            phase: Phase::Setup,
        })
    );
}

#[test]
fn a_rejected_close_flushes_the_handlers_committed_writes() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let status = app
        .setup(|| signal(String::from("before")))
        .expect("create the status signal");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let status = status;
                let view_status = status;
                window
                    .on_close(move |_event| {
                        status.set(String::from("written"));
                        let _rejected = signal(1_u32);
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! { <text>{view_status}</text> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let window = app.show("main").expect("show the main window");
    let error = app
        .request_close(window)
        .expect_err("the handler's creation rejection rejects the close");
    assert_eq!(
        error,
        WindowError::Creation(CreationError::NoOwner {
            phase: Phase::Event
        })
    );
    assert!(
        app.window_alive(window),
        "the aborted epoch keeps the window"
    );
    assert_eq!(
        app.texts(),
        ["written"],
        "the committed write is flushed even though the close was rejected"
    );
}

/// `reject_close_handler` 的收尾 flush 自身失败时，错误故意不上报：关闭
/// 入口只有单一 typed 错误通道，调用方已经拿到 handler 的拒绝。测试用
/// 一个在收尾 flush 的 memo 结算里再次拒绝创建的绑定制造该失败，并固定
/// 失败不残留到下一次 turn。
#[test]
fn a_rejected_close_drops_its_flush_error_without_poisoning_the_next_turn() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                let trigger = signal(0_i32);
                let rendered = memo(move || {
                    let value = trigger.get();
                    if value > 0 {
                        // 收尾 flush 的 memo 结算（flush 期间没有 owner）
                        // 再次记录创建拒绝，让 finish_command 失败。
                        let _rejected = signal(1_u32);
                    }
                    value.to_string()
                });
                window
                    .on_close(move |_event| {
                        trigger.set(1);
                        let _rejected = signal(1_u32);
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! {
                    <view>
                        <button aria:label="noop" on:click={move || {}}>"Noop"</button>
                        <text>{rendered}</text>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");

    let error = app
        .request_close(main)
        .expect_err("the handler's creation rejection wins");
    assert_eq!(
        error,
        WindowError::Creation(CreationError::NoOwner {
            phase: Phase::Event
        }),
        "the close channel reports only the handler's rejection"
    );
    assert!(
        app.window_alive(main),
        "the aborted epoch keeps the window open"
    );
    assert_eq!(
        app.texts(),
        ["Noop", "0"],
        "the failed close flush rendered nothing yet"
    );

    // 收尾 flush 的创建拒绝不写回全局通道，也不作为暂存项：下一次 turn
    // 只结算 handler 已提交的写入，报告保持干净。
    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the dropped close flush error is not reported later: {:?}",
        report.errors()
    );
    assert_eq!(
        app.texts(),
        ["Noop", "1"],
        "the handler's committed write reaches the next flush"
    );
}

/// 拒绝关闭的收尾 flush 入口错误是 Context、同轮另有 Creation 时，作为
/// 入口的 Context 被关闭入口丢弃，但 Creation 已由 `take_flush_faults`
/// 按 detached 记录暂存，下一次普通 turn 必须报告它。
///
/// 处理器写 trigger 并隐式创建（拒绝关闭）；收尾 flush 的 memo 结算先做
/// 非法 `Signal::set`（Context，入口错误）再隐式创建（Creation，次要错误）。
#[test]
fn a_context_primary_rejected_close_flush_keeps_its_creation_for_the_next_turn() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                let sink = signal(0_i32);
                let trigger = signal(0_i32);
                let rendered = memo(move || {
                    let value = trigger.get();
                    if value > 0 {
                        // 收尾 flush 的 memo 结算：写入在 Memo 阶段被拒绝
                        // （Context 入口错误），隐式创建没有 owner
                        // （Creation 次要错误）。
                        sink.set(1);
                        let _rejected = signal(1_u32);
                    }
                    value.to_string()
                });
                window
                    .on_close(move |_event| {
                        trigger.set(1);
                        // 处理器自己的隐式创建拒绝关闭。
                        let _rejected = signal(1_u32);
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! {
                    <view>
                        <button aria:label="noop" on:click={move || {}}>"Noop"</button>
                        <text>{rendered}</text>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");

    let error = app
        .request_close(main)
        .expect_err("the handler's creation rejection rejects the close");
    assert_eq!(
        error,
        WindowError::Creation(CreationError::NoOwner {
            phase: Phase::Event
        }),
        "the close channel reports the handler's rejection"
    );
    assert!(
        app.window_alive(main),
        "the aborted epoch keeps the window open"
    );

    // 入口是 Context：它随被放弃的关闭 turn 丢弃；Creation 已取走并暂存，
    // 下一次普通 turn 只报告这一条。
    let report = app
        .click_label("noop")
        .expect("the next turn reports the detached creation");
    assert_eq!(
        report.errors(),
        [TurnError::Creation(CreationError::NoOwner {
            phase: Phase::Memo
        })],
        "the Context entry error is dropped but the deferred Creation is reported"
    );
    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the detached record is not repeated: {:?}",
        report.errors()
    );
}

/// 关闭处理器 panic 前记录的创建拒绝：panic 撤销 epoch，但拒绝必须随关闭
/// turn 的报告一起交付，不能因为 `begin_turn` 清空 `creation_error` 或入口
/// 只返回 panic 而丢失。
#[test]
fn a_panicking_close_handler_reports_its_creation_rejection_in_the_close_turn() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(move |_event| {
                        let _rejected = signal(1_u32);
                        panic!("close handler boom");
                    })
                    .expect("register the close handler");
                view! {
                    <view>
                        <button aria:label="noop" on:click={move || {}}>"Noop"</button>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("the panic remains the close channel's error: {error:?}");
    };
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerPanicked(panic), TurnError::Creation(CreationError::NoOwner {
                phase: Phase::Event
            })] if panic.message() == "close handler boom"
        ),
        "the close turn reports the panic and its creation rejection: {:?}",
        report.errors()
    );
    assert!(
        app.window_alive(main),
        "the aborted epoch keeps the window open"
    );

    // 拒绝已随关闭 turn 交付，不会重复出现在之后的普通 turn。
    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the close-turn creation rejection is not repeated: {:?}",
        report.errors()
    );
}

#[test]
fn hiding_a_parent_with_a_pending_confirmation_still_hides_after_a_deny_error() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(move |_event| {
                        window
                            .request_show("confirm")
                            .expect("queue the confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! { <view><text>"parent"</text></view> }
            },
        )?;
        catalog.window(WindowSpec::new("confirm").confirmation_for("main"), |_| {
            on_cleanup(|| {
                let _rejected = signal(1_u32);
            });
            view! { <view /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let window = app.show("main").expect("show the primary window");
    app.request_close(window)
        .expect("open the confirmation epoch");
    let error = app
        .hide(window)
        .expect_err("deny reports the confirmation cleanup rejection");
    assert_eq!(error, WindowError::Creation(CreationError::Cleanup));
    assert!(
        app.window_alive(window),
        "the parent activation survives the deny"
    );
    assert!(
        !app.window_visible(window),
        "hide still takes effect after the deny error"
    );
}
