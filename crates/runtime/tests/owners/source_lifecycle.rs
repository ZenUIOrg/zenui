//! Reactive source release: unmounting an owner drops signal values and removes
//! memo dependencies/reverse edges instead of retaining them with the slot.

#![allow(unused_braces)]

use std::cell::Cell;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

/// A dropped payload proves the signal's value allocation was released, not
/// merely marked disposed.
#[derive(Clone)]
struct Probe(Rc<Cell<u32>>);

impl PartialEq for Probe {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

#[component]
fn Branch(drops: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let probe = signal(Probe(drops));
    let trigger = signal(0_u32);
    let derived = memo(move || {
        let _ = trigger.get();
        String::from("live")
    });
    // Keep the probe signal inside this owner even though the view only reads
    // the memo; it must still be released with the Show branch.
    let _keep = probe;
    view! { <text>{derived}</text> }
}

#[component]
fn ShowHost(when: Memo<bool>, then: ChildrenFactory) -> MountResult<MountPlan> {
    Ok(MountPlan::new(vec![zenui_runtime::view::show(
        when, then, None,
    )]))
}

#[component]
fn Churn(drops: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(true);
    let branch: ChildrenFactory = {
        let drops = drops.clone();
        ChildrenFactory::from(move || {
            let drops = drops.clone();
            view! { <Branch drops={drops} /> }
        })
    };
    view! {
        <view>
            <button aria:label="toggle" on:click={move || open.set(!open.get())}>
                "Toggle"
            </button>
            <ShowHost when={memo(move || open.get())} then={branch} />
        </view>
    }
}

#[component]
fn Creator() -> MountResult<MountPlan> {
    view! {
        <button
            aria:label="make"
            on:click={move || {
                let _leak = signal(1_u32);
            }}
        >"Make"</button>
    }
}

#[test]
fn signal_creation_outside_an_owner_is_a_typed_turn_error() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Creator /> }).expect("mount");
    let before = app.live_signals();
    let slots = app.storage_report().signal_slots;
    let report = app
        .click_label("make")
        .expect("the rejected creation is contained in the turn");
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
    assert_eq!(
        app.live_signals(),
        before,
        "the rejected signal never becomes an unowned resource"
    );
    assert_eq!(
        app.storage_report().signal_slots,
        slots,
        "the rejected creation allocates no slot"
    );
}

#[test]
fn unmounting_a_branch_drops_signal_values_and_memo_edges() {
    let drops = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let drops = drops.clone();
        move || view! { <Churn drops={drops} /> }
    })
    .expect("mount");
    assert_eq!(drops.get(), 0);
    assert_eq!(
        app.live_signals(),
        3,
        "Show driver, probe and trigger are live"
    );
    assert_eq!(app.live_memos(), 2, "Show driver and derived memo are live");

    let mounted = app.storage_report();
    assert!(
        mounted.memo_deps_live >= 2,
        "both memos recorded their dependencies"
    );

    app.click_label("toggle").expect("unmount the branch");
    assert_eq!(drops.get(), 1, "the signal value is dropped on unmount");
    assert_eq!(app.live_signals(), 1, "only the Show driver remains");
    assert_eq!(app.live_memos(), 1, "the Show driver memo remains");

    let released = app.storage_report();
    assert_eq!(
        released.memo_deps_live, 1,
        "the branch memo's dependency is cleared"
    );
    assert!(
        released.memo_deps_live < mounted.memo_deps_live,
        "unmounting removes dependency entries"
    );
    assert_eq!(
        released.dep_entries, released.memo_deps_live,
        "reverse edges match the remaining live dependencies"
    );
    assert_eq!(released.consumer_edges, released.memo_deps_live);

    for expected in 2..=4 {
        app.click_label("toggle").expect("mount the branch again");
        app.click_label("toggle").expect("unmount the branch again");
        assert_eq!(
            drops.get(),
            expected,
            "every branch mount releases exactly one value"
        );
        let report = app.storage_report();
        assert_eq!(report.memo_deps_live, released.memo_deps_live);
        assert_eq!(
            report.memo_deps_storage_bytes, released.memo_deps_storage_bytes,
            "dependency capacity does not grow with churn"
        );
        assert_eq!(report.dep_entries, released.dep_entries);
        assert_eq!(report.consumer_edges, released.consumer_edges);
    }
}

#[test]
fn live_disposal_of_signal_and_memo_invalidates_surviving_fail_closed_wrapper_in_same_turn() {
    #[derive(Clone, Copy)]
    struct SigSlot(Signal<bool>);
    impl PartialEq for SigSlot {
        fn eq(&self, _: &Self) -> bool {
            false
        }
    }

    #[derive(Clone, Copy)]
    struct MemoSlot(Memo<bool>);
    impl PartialEq for MemoSlot {
        fn eq(&self, _: &Self) -> bool {
            false
        }
    }

    #[component]
    fn ShortLivedSource(
        sig_out: Signal<Option<SigSlot>>,
        memo_out: Signal<Option<MemoSlot>>,
    ) -> MountResult<MountPlan> {
        let local_sig = signal(false);
        let local_memo = memo(move || local_sig.get());
        view! {
            <button
                aria:label="capture"
                on:click={move || {
                    sig_out.set(Some(SigSlot(local_sig)));
                    memo_out.set(Some(MemoSlot(local_memo)));
                }}
            >"Capture"</button>
        }
    }

    #[component]
    fn SurvivingConsumer(
        sig_in: Signal<Option<SigSlot>>,
        memo_in: Signal<Option<MemoSlot>>,
    ) -> MountResult<MountPlan> {
        let s = sig_in.try_get_once().ok().flatten().expect("sig").0;
        let m = memo_in.try_get_once().ok().flatten().expect("memo").0;
        let wrapped_sig = memo(move || {
            if s.try_get().unwrap_or(true) {
                String::from("sig=closed")
            } else {
                String::from("sig=open")
            }
        });
        let wrapped_memo = memo(move || {
            if m.try_get().unwrap_or(true) {
                String::from("memo=closed")
            } else {
                String::from("memo=open")
            }
        });
        view! {
            <view>
                <text>{wrapped_sig}</text>
                <text>{wrapped_memo}</text>
            </view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let source_alive = signal(true);
        let show_consumer = signal(false);
        let sig_slot: Signal<Option<SigSlot>> = signal(None);
        let memo_slot: Signal<Option<MemoSlot>> = signal(None);
        view! {
            <view>
                <Show when={move || source_alive.get()}>
                    <ShortLivedSource sig_out={sig_slot} memo_out={memo_slot} />
                </Show>
                <Show when={move || show_consumer.get()}>
                    <SurvivingConsumer sig_in={sig_slot} memo_in={memo_slot} />
                </Show>
                <button aria:label="mount-consumer" on:click={move || show_consumer.set(true)}>"Mount"</button>
                <button aria:label="kill-source" on:click={move || source_alive.set(false)}>"Kill"</button>
            </view>
        }
    })
    .expect("mount");

    app.click_label("capture").expect("capture handles");
    app.click_label("mount-consumer")
        .expect("mount surviving consumer while live");
    assert!(app.texts().iter().any(|t| t == "sig=open"));
    assert!(app.texts().iter().any(|t| t == "memo=open"));

    // 存活期内销毁源 owner：幸存的 fail-closed 包装 memo 须在同一 turn 重算并投影安全态。
    let report = app.click_label("kill-source").expect("dispose live source");
    assert!(
        report.errors().is_empty(),
        "live disposal must not emit unexpected turn errors: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|t| t == "sig=closed"),
        "surviving signal wrapper memo must flip to closed in same turn: {:?}",
        app.texts()
    );
    assert!(
        app.texts().iter().any(|t| t == "memo=closed"),
        "surviving memo wrapper memo must flip to closed in same turn: {:?}",
        app.texts()
    );
}
