//! Signal/Memo 槽位复用、旧代际句柄诊断与 owner cleanup 边界。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::RuntimeDiagnostic;
use zenui_runtime::prelude::*;

#[component]
fn ShowSlot(when: Memo<bool>, branch: ChildrenFactory) -> MountResult<MountPlan> {
    Ok(MountPlan::new(vec![zenui_runtime::view::show(
        when, branch, None,
    )]))
}

#[component]
fn StaleBranch(stale: Rc<RefCell<Option<Signal<String>>>>) -> MountResult<MountPlan> {
    let value = signal(String::from("payload"));
    // 只保留第一次挂载的句柄；重挂载会复用槽位并递增代际。
    let missing = stale.borrow().is_none();
    if missing {
        *stale.borrow_mut() = Some(value);
    }
    view! { <text>{value}</text> }
}

#[component]
fn StaleHost(stale: Rc<RefCell<Option<Signal<String>>>>) -> MountResult<MountPlan> {
    let open = signal(true);
    let probe = Rc::clone(&stale);
    let branch: ChildrenFactory = {
        let stale = Rc::clone(&stale);
        ChildrenFactory::from(move || {
            let stale = Rc::clone(&stale);
            view! { <StaleBranch stale={stale} /> }
        })
    };
    view! {
        <view>
            <button aria:label="hide" on:click={move || open.set(false)}>"Hide"</button>
            <button aria:label="show" on:click={move || open.set(true)}>"Show"</button>
            <button
                aria:label="probe"
                on:click={move || {
                    if let Some(handle) = *probe.borrow() {
                        let _ = handle.get();
                    }
                }}
            >"Probe"</button>
            <ShowSlot when={memo(move || open.get())} branch={branch} />
        </view>
    }
}

#[test]
fn a_stale_signal_handle_is_rejected_and_reported() {
    let stale: Rc<RefCell<Option<Signal<String>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let stale = Rc::clone(&stale);
        move || view! { <StaleHost stale={stale} /> }
    })
    .expect("mount");
    assert!(
        stale.borrow().is_some(),
        "the mounted payload exposes a handle"
    );

    // 卸载后槽位进入 free list；重新挂载会复用同一槽位并递增代际。
    app.click_label("hide").expect("unmount the payload");
    app.click_label("show").expect("remount the payload");

    let report = app.click_label("probe").expect("the panic is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerPanicked(panic)] if panic.message() == "signal belongs to a disposed owner"
        ),
        "a stale read is a contained panic: {:?}",
        report.errors()
    );

    // 旧代际读取只排队诊断；下一次公开刷新报告交付它，且恰好一次。
    let refresh = app.refresh().expect("refresh after the stale read");
    assert!(
        refresh.is_ok(),
        "the stale-read refresh reports no tree failure: {:?}",
        refresh.errors()
    );
    assert!(
        refresh
            .diagnostics()
            .iter()
            .any(|diagnostic| matches!(diagnostic, RuntimeDiagnostic::StaleSource { .. })),
        "the next refresh report delivers the queued stale source: {:?}",
        refresh.diagnostics()
    );
    assert!(
        app.refresh()
            .expect("a second refresh")
            .diagnostics()
            .is_empty(),
        "the refresh report delivers the stale source exactly once"
    );

    // 根挂载的读取没有生命周期窗口。带窗口挂载的 `Some(key)` 归属由
    // tests/diagnostics.rs 的 show 挂载用例对照。
    app.click_label("probe")
        .expect("the stale read is contained again");
    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics.len(),
        1,
        "one stale source per read: {diagnostics:?}"
    );
    assert!(
        matches!(
            &diagnostics[0],
            (None, RuntimeDiagnostic::StaleSource { .. })
        ),
        "a root-mount stale read has no lifecycle window: {diagnostics:?}"
    );
}

#[component]
fn CleanupBranch(log: Rc<RefCell<Vec<String>>>) -> MountResult<MountPlan> {
    let alive = signal(String::from("alive"));
    let first = Rc::clone(&log);
    let second = Rc::clone(&log);
    let seen = Rc::clone(&log);
    on_cleanup(move || first.borrow_mut().push(String::from("first")));
    on_cleanup(move || {
        second.borrow_mut().push(String::from("second"));
        panic!("cleanup boom");
    });
    // cleanup 在 Signal 释放前运行，仍可读取本 owner 的存活状态。
    on_cleanup(move || seen.borrow_mut().push(alive.get()));
    view! { <text>{alive}</text> }
}

#[component]
fn CleanupHost(log: Rc<RefCell<Vec<String>>>) -> MountResult<MountPlan> {
    let open = signal(true);
    let branch: ChildrenFactory = {
        let log = Rc::clone(&log);
        ChildrenFactory::from(move || {
            let log = Rc::clone(&log);
            view! { <CleanupBranch log={log} /> }
        })
    };
    view! {
        <view>
            <button aria:label="close" on:click={move || open.set(false)}>"Close"</button>
            <ShowSlot when={memo(move || open.get())} branch={branch} />
        </view>
    }
}

#[test]
fn cleanups_run_in_reverse_order_and_contain_panics() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let log = Rc::clone(&log);
        move || view! { <CleanupHost log={log} /> }
    })
    .expect("mount");

    let report = app.click_label("close").expect("close the payload");
    assert!(
        matches!(
            report.errors(),
            [TurnError::CleanupPanicked(panic)] if panic.message() == "cleanup boom"
        ),
        "the cleanup panic belongs to the turn that unmounted the owner: {:?}",
        report.errors()
    );
    assert_eq!(
        *log.borrow(),
        ["alive", "second", "first"],
        "reverse registration order; the panic does not stop later cleanups"
    );
    app.click_label("close")
        .expect("the runtime stays usable after a cleanup panic");

    let refresh = app.refresh().expect("refresh after cleanup panic");
    assert!(
        refresh.is_ok(),
        "the cleanup-panic refresh reports no tree failure: {:?}",
        refresh.errors()
    );
    assert!(
        refresh.diagnostics().iter().any(|diagnostic| matches!(
            diagnostic,
            RuntimeDiagnostic::CleanupPanicked(panic) if panic.message() == "cleanup boom"
        )),
        "cleanup panics are contained diagnostics: {:?}",
        refresh.diagnostics()
    );
}

#[component]
fn CleanupWriteBranch(value: Signal<i32>) -> MountResult<MountPlan> {
    on_cleanup(move || value.set(42));
    view! { <text>"payload"</text> }
}

#[component]
fn CleanupWriteHost(observed: Rc<Cell<i32>>) -> MountResult<MountPlan> {
    let value = signal(0);
    let open = signal(true);
    view! {
        <view>
            <button aria:label="close" on:click={move || open.set(false)}>"Close"</button>
            <button
                aria:label="probe"
                on:click={move || observed.set(value.get())}
            >"Probe"</button>
            <Show when={open}><CleanupWriteBranch value={value} /></Show>
        </view>
    }
}

#[test]
fn a_cleanup_write_is_a_typed_context_error() {
    let observed = Rc::new(Cell::new(-1));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let observed = Rc::clone(&observed);
        move || view! { <CleanupWriteHost observed={observed} /> }
    })
    .expect("mount");

    let report = app
        .click_label("close")
        .expect("the cleanup write is contained in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })]
        ),
        "unexpected error: {:?}",
        report.errors()
    );

    app.click_label("probe").expect("the runtime stays usable");
    assert_eq!(
        observed.get(),
        0,
        "the rejected cleanup write does not change the signal"
    );
}

#[component]
fn StaleMemoBranch(stale: Rc<RefCell<Option<Memo<String>>>>) -> MountResult<MountPlan> {
    let local = signal(2i32);
    let derived = memo(move || (local.get() * 2).to_string());
    // 只保留第一次挂载的句柄；重挂载会复用槽位并递增代际。
    let missing = stale.borrow().is_none();
    if missing {
        *stale.borrow_mut() = Some(derived);
    }
    view! {
        <view>
            <button aria:label="bump memo" on:click={move || local.set(local.get() + 1)}>"Bump"</button>
            <text aria:label="derived">{derived}</text>
        </view>
    }
}

#[component]
fn StaleMemoHost(stale: Rc<RefCell<Option<Memo<String>>>>) -> MountResult<MountPlan> {
    let open = signal(true);
    let branch: ChildrenFactory = {
        let stale = Rc::clone(&stale);
        ChildrenFactory::from(move || {
            let stale = Rc::clone(&stale);
            view! { <StaleMemoBranch stale={stale} /> }
        })
    };
    view! {
        <view>
            <button aria:label="hide memo" on:click={move || open.set(false)}>"Hide"</button>
            <button aria:label="show memo" on:click={move || open.set(true)}>"Show"</button>
            <button
                aria:label="probe memo"
                on:click={move || {
                    if let Some(handle) = *stale.borrow() {
                        let _ = handle.get();
                    }
                }}
            >"Probe"</button>
            <ShowSlot when={memo(move || open.get())} branch={branch} />
        </view>
    }
}

#[test]
fn a_stale_memo_handle_is_rejected_and_its_arena_slot_stays_isolated() {
    let stale: Rc<RefCell<Option<Memo<String>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let stale = Rc::clone(&stale);
        move || view! { <StaleMemoHost stale={stale} /> }
    })
    .expect("mount");
    assert!(
        stale.borrow().is_some(),
        "the mounted branch exposes a memo handle"
    );

    // Show 驱动 memo + 分支 memo，各有一条依赖。
    let mounted = app.storage_report();
    assert_eq!(app.live_memos(), 2);
    assert_eq!(mounted.memo_deps_live, 2, "{mounted:?}");
    assert!(app.texts().iter().any(|text| text == "4"));

    app.click_label("hide memo").expect("unmount the branch");
    assert_eq!(app.live_memos(), 1, "only the Show driver survives");
    let freed = app.storage_report();
    assert_eq!(freed.memo_deps_live, 1, "{freed:?}");
    assert!(
        freed.free_memo_slots >= 1,
        "the branch memo returns to the free list: {freed:?}"
    );

    for round in 0..3 {
        app.click_label("show memo").expect("remount the branch");
        let remounted = app.storage_report();
        assert_eq!(
            app.live_memos(),
            2,
            "round {round}: the branch memo is live"
        );
        assert_eq!(remounted.memo_deps_live, 2, "round {round}: {remounted:?}");
        assert_eq!(
            remounted.memo_slots, mounted.memo_slots,
            "round {round}: the memo slot is reused, not appended"
        );
        assert_eq!(
            remounted.memo_deps_storage, mounted.memo_deps_storage,
            "round {round}: the reused dependency list keeps its arena storage"
        );
        assert!(
            app.texts().iter().any(|text| text == "4"),
            "round {round}: the remounted memo reads its own dependencies"
        );

        // 旧代际句柄读取被拒绝，并排队一条 StaleSource 诊断；不会因为
        // 槽位与依赖列表被复用而读到新 memo 的状态。
        let report = app
            .click_label("probe memo")
            .expect("the stale read is contained");
        assert!(
            matches!(
                report.errors(),
                [TurnError::HandlerPanicked(panic)]
                    if panic.message() == "memo belongs to a disposed owner"
            ),
            "round {round}: unexpected error: {:?}",
            report.errors()
        );
        let refresh = app.refresh().expect("refresh after the stale read");
        assert!(
            refresh
                .diagnostics()
                .iter()
                .any(|diagnostic| matches!(diagnostic, RuntimeDiagnostic::StaleSource { .. })),
            "round {round}: the stale memo source is reported: {:?}",
            refresh.diagnostics()
        );

        app.click_label("hide memo").expect("unmount again");
        let after = app.storage_report();
        assert_eq!(
            after.memo_deps_storage, mounted.memo_deps_storage,
            "round {round}: leaving the branch does not grow arena storage: {after:?}"
        );
    }
}
