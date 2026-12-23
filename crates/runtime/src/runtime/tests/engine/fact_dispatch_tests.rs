//! 锚点事实的订阅、场景序号门、去重、丢失合成与槽位校验（ADR-0064）。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::AnchorFact;
use crate::prelude::*;
use crate::runtime::*;

fn labelled(snapshot: &PresentationSnapshot, label: &str) -> NodeId {
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

type VisibilityLog = Rc<RefCell<Vec<(bool, u64)>>>;

#[test]
fn anchor_readings_are_deduplicated_and_stale_scenes_are_rejected() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let visibility: VisibilityLog = Rc::new(RefCell::new(Vec::new()));
    let visibility_for_mount = Rc::clone(&visibility);
    app.mount(move || {
        let trigger = element_ref();
        let visibility = Rc::clone(&visibility_for_mount);
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <overlay
                    anchor={trigger}
                    side="bottom"
                    align="start"
                    open={true}
                    on:anchorvisibility={move |event: &mut AnchorVisibilityEvent| {
                        visibility
                            .borrow_mut()
                            .push((event.visible(), event.scene_sequence()));
                    }}
                    on:anchorlost={move |_event: &mut AnchorLostEvent| {}}
                >
                    <view aria:label="panel">"Panel"</view>
                </overlay>
            </view>
        }
    })
    .expect("mount");

    let subscriptions = app
        .anchor_fact_subscriptions(None)
        .expect("root subscriptions");
    assert_eq!(subscriptions.len(), 1, "the overlay root is the receiver");
    let subscription = subscriptions[0];
    assert!(
        matches!(subscription.tree(), FactTree::Root { .. }),
        "the headless root tree is the fact tree"
    );
    let receiver = subscription.receiver();
    let anchor = subscription.anchor().expect("the trigger is bound");
    let revision = subscription.relation_revision();
    assert!(revision > 0, "a bound relation carries a nonzero revision");

    let deliver = |app: &mut Runtime, sequence: u64, visible: bool| {
        app.dispatch_anchor_facts(
            None,
            &[AnchorFact::new(
                receiver, anchor, revision, sequence, visible,
            )],
        )
        .expect("dispatch")
    };

    let report = deliver(&mut app, 10, true);
    assert!(report.errors().is_empty(), "{:?}", report.errors());
    assert_eq!(*visibility.borrow(), vec![(true, 10)]);

    let duplicate = deliver(&mut app, 10, true);
    assert!(duplicate.errors().is_empty());
    assert_eq!(
        *visibility.borrow(),
        vec![(true, 10)],
        "the same relation, scene and value is delivered once"
    );

    let stale = deliver(&mut app, 9, false);
    assert!(stale.errors().is_empty());
    assert_eq!(
        *visibility.borrow(),
        vec![(true, 10)],
        "an older scene never overrides a newer reading"
    );

    let changed = deliver(&mut app, 11, false);
    assert!(changed.errors().is_empty());
    assert_eq!(*visibility.borrow(), vec![(true, 10), (false, 11)]);
}

#[test]
fn a_lost_relation_is_synthesized_once_and_a_rebind_gets_a_new_revision() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let visibility: VisibilityLog = Rc::new(RefCell::new(Vec::new()));
    let lost_count = Rc::new(RefCell::new(0_i32));
    let (visibility_for_mount, lost_for_mount) = (Rc::clone(&visibility), Rc::clone(&lost_count));
    app.mount(move || {
        let shown = signal(true);
        let trigger = element_ref();
        let visibility = Rc::clone(&visibility_for_mount);
        let lost = Rc::clone(&lost_for_mount);
        view! {
            <view>
                <Show when={move || shown.get()}>
                    <button ref={trigger} aria:label="trigger">"Trigger"</button>
                </Show>
                <button aria:label="toggle" on:click={move || shown.set(!shown.get())}>
                    "Toggle"
                </button>
                <overlay
                    anchor={trigger}
                    side="bottom"
                    align="start"
                    open={true}
                    on:anchorvisibility={move |event: &mut AnchorVisibilityEvent| {
                        visibility
                            .borrow_mut()
                            .push((event.visible(), event.scene_sequence()));
                    }}
                    on:anchorlost={move |_event: &mut AnchorLostEvent| {
                        *lost.borrow_mut() += 1;
                    }}
                >
                    <view aria:label="panel">"Panel"</view>
                </overlay>
            </view>
        }
    })
    .expect("mount");

    let first = app
        .anchor_fact_subscriptions(None)
        .expect("subscriptions")
        .into_iter()
        .next()
        .expect("one receiver");
    let receiver = first.receiver();
    let first_anchor = first.anchor().expect("first trigger");
    let first_revision = first.relation_revision();
    app.dispatch_anchor_facts(
        None,
        &[AnchorFact::new(
            receiver,
            first_anchor,
            first_revision,
            1,
            true,
        )],
    )
    .expect("visible fact");
    assert_eq!(*visibility.borrow(), vec![(true, 1)]);

    let toggle = labelled(&app.presentation().expect("snapshot"), "toggle");
    app.activate_node(toggle).expect("unmount the trigger");
    let lost = app
        .anchor_fact_subscriptions(None)
        .expect("refresh relations");
    assert_eq!(
        lost[0].anchor(),
        None,
        "an unmounted relation target is not reported as bound"
    );

    // 空批次也会合成每个失效关系的一次 AnchorLost。
    app.dispatch_anchor_facts(None, &[]).expect("lost dispatch");
    assert_eq!(*lost_count.borrow(), 1, "lost is delivered exactly once");
    app.dispatch_anchor_facts(None, &[])
        .expect("repeat dispatch");
    assert_eq!(*lost_count.borrow(), 1, "a repeated dispatch is silent");
    assert_eq!(
        *visibility.borrow(),
        vec![(true, 1)],
        "geometry facts are not invented from a lost relation"
    );

    let toggle = labelled(&app.presentation().expect("snapshot"), "toggle");
    app.activate_node(toggle).expect("remount the trigger");
    let rebound = app
        .anchor_fact_subscriptions(None)
        .expect("refresh relations");
    let anchor = rebound[0].anchor().expect("a new trigger is bound");
    let revision = rebound[0].relation_revision();
    assert_ne!(anchor, first_anchor, "the remount creates a new identity");
    assert!(
        revision > first_revision,
        "the rebind bumps the relation revision"
    );

    let stale = app
        .dispatch_anchor_facts(
            None,
            &[AnchorFact::new(
                receiver,
                first_anchor,
                first_revision,
                2,
                false,
            )],
        )
        .expect("stale relation fact");
    assert!(stale.errors().is_empty());
    assert_eq!(
        *visibility.borrow(),
        vec![(true, 1)],
        "a fact for the old relation revision is dropped"
    );

    app.dispatch_anchor_facts(
        None,
        &[AnchorFact::new(receiver, anchor, revision, 3, true)],
    )
    .expect("fresh relation fact");
    assert_eq!(*visibility.borrow(), vec![(true, 1), (true, 3)]);
}

#[test]
fn a_panicking_receiver_does_not_stop_independent_receivers() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let later = Rc::new(Cell::new(0_i32));
    let later_for_mount = Rc::clone(&later);
    app.mount(move || {
        let trigger = element_ref();
        let later = Rc::clone(&later_for_mount);
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <overlay
                    anchor={trigger}
                    open={true}
                    on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {
                        panic!("the first receiver panics");
                        #[allow(unreachable_code)]
                        ()
                    }}
                    on:anchorlost={move |_event: &mut AnchorLostEvent| {}}
                >
                    <text>"first"</text>
                </overlay>
                <overlay
                    anchor={trigger}
                    open={true}
                    on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {
                        later.set(later.get().saturating_add(1));
                    }}
                    on:anchorlost={move |_event: &mut AnchorLostEvent| {}}
                >
                    <text>"second"</text>
                </overlay>
            </view>
        }
    })
    .expect("mount");

    let subscriptions = app
        .anchor_fact_subscriptions(None)
        .expect("root subscriptions");
    assert_eq!(subscriptions.len(), 2);
    let facts: Vec<AnchorFact> = subscriptions
        .iter()
        .map(|subscription| {
            AnchorFact::new(
                subscription.receiver(),
                subscription.anchor().expect("both relations are bound"),
                subscription.relation_revision(),
                1,
                true,
            )
        })
        .collect();
    let report = app.dispatch_anchor_facts(None, &facts).expect("dispatch");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::HandlerPanicked(_))),
        "the panic is reported: {:?}",
        report.errors()
    );
    assert_eq!(
        later.get(),
        1,
        "the independent receiver runs after the panicking one"
    );
}

fn mount_error(build: impl FnOnce() -> MountResult<MountPlan> + 'static) -> MountError {
    Runtime::with_clock(FakeClock::new())
        .mount(build)
        .expect_err("the mount must be rejected")
}

#[test]
fn an_anchor_slot_requires_an_anchored_overlay_root() {
    let error = mount_error(|| {
        let trigger = element_ref();
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <view
                    anchor={trigger}
                    on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {}}
                />
            </view>
        }
    });
    assert!(
        matches!(
            error,
            MountError::FactSlot {
                slot: "anchorvisibility",
                reason: "anchor facts require an `overlay` element"
            }
        ),
        "unexpected error: {error:?}"
    );

    let error = mount_error(|| {
        view! {
            <view>
                <view on:anchorlost={move |_event: &mut AnchorLostEvent| {}} />
            </view>
        }
    });
    assert!(
        matches!(
            error,
            MountError::FactSlot {
                slot: "anchorlost",
                reason: "anchor facts require an `overlay` element"
            }
        ),
        "a lone anchorlost slot reports its own name: {error:?}"
    );

    let error = mount_error(|| {
        view! {
            <view>
                <overlay on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {}} />
            </view>
        }
    });
    assert!(
        matches!(
            error,
            MountError::FactSlot {
                slot: "anchorvisibility",
                reason: "the overlay root must declare an element `anchor` relation"
            }
        ),
        "unexpected error: {error:?}"
    );
}

#[test]
fn overlay_motion_completion_reaches_the_root_slots() {
    let entered = Rc::new(Cell::new(0_u32));
    let exited = Rc::new(Cell::new(0_u32));
    let (entered_slot, exited_slot) = (Rc::clone(&entered), Rc::clone(&exited));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let trigger = element_ref();
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <overlay
                    aria:label="motion-root"
                    anchor={trigger}
                    open={true}
                    on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {}}
                    on:anchorlost={move |_event: &mut AnchorLostEvent| {}}
                    on:enterfinished={move |_event: &mut EnterFinishedEvent| {
                        entered_slot.set(entered_slot.get() + 1);
                    }}
                    on:exitfinished={move |_event: &mut ExitFinishedEvent| {
                        exited_slot.set(exited_slot.get() + 1);
                    }}
                >
                    <text>"panel"</text>
                </overlay>
            </view>
        }
    })
    .expect("mount");
    let root = labelled(&app.presentation().expect("snapshot"), "motion-root");

    let report = app
        .dispatch_overlay_motion(None, &[root], &[])
        .expect("deliver enter completion");
    assert!(report.is_ok());
    assert_eq!(entered.get(), 1, "the enter slot runs once");
    assert_eq!(exited.get(), 0);

    let report = app
        .dispatch_overlay_motion(None, &[], &[root])
        .expect("deliver exit completion");
    assert!(report.is_ok());
    assert_eq!(entered.get(), 1);
    assert_eq!(exited.get(), 1, "the exit slot runs once");
}

#[test]
fn show_unmount_preserves_exitfinished_delivery_for_exiting_ghost() {
    let exited = Rc::new(Cell::new(0_u32));
    let exited_slot = Rc::clone(&exited);
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let visible = signal(true);
        let exited_inner = Rc::clone(&exited_slot);
        view! {
            <view>
                <button aria:label="hide" on:click={move |_| visible.set(false)}>"Hide"</button>
                <Show when={visible}>
                    <view
                        aria:label="ghost-target"
                        on:exitfinished={{
                            let exited_cb = Rc::clone(&exited_inner);
                            move |_event: &mut ExitFinishedEvent| {
                                exited_cb.set(exited_cb.get() + 1);
                            }
                        }}
                    >
                        <text>"Animated child"</text>
                    </view>
                </Show>
            </view>
        }
    })
    .expect("mount");

    let ghost = labelled(&app.presentation().expect("snapshot"), "ghost-target");
    app.click_label("hide").expect("hide show branch");
    assert!(
        app.presentation()
            .expect("after hide")
            .node(ghost)
            .is_none(),
        "Show branch unmounts the element immediately"
    );

    // 渲染器退场幽灵结束后通过 NodeId 回传 exitfinished，暂存的处理器仍须触发一次。
    let report = app
        .dispatch_overlay_motion(None, &[], &[ghost])
        .expect("deliver parked exit completion");
    assert!(report.is_ok());
    assert_eq!(
        exited.get(),
        1,
        "parked on:exitfinished must fire once after Show unmount"
    );

    // 再次回传同一 NodeId 不重复执行。
    let dup = app
        .dispatch_overlay_motion(None, &[], &[ghost])
        .expect("duplicate exit completion is a no-op");
    assert!(dup.is_ok());
    assert_eq!(exited.get(), 1);
}

#[test]
fn an_anchored_overlay_must_declare_both_anchor_fact_slots() {
    let error = mount_error(|| {
        let trigger = element_ref();
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <overlay anchor={trigger} open={true} />
            </view>
        }
    });
    assert!(
        matches!(
            error,
            MountError::MissingFactSlots {
                slot: "anchorvisibility",
                ..
            }
        ),
        "an anchored overlay without fact slots is rejected: {error:?}"
    );

    let error = mount_error(|| {
        let trigger = element_ref();
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <overlay
                    anchor={trigger}
                    open={true}
                    on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {}}
                />
            </view>
        }
    });
    assert!(
        matches!(
            error,
            MountError::MissingFactSlots {
                slot: "anchorlost",
                ..
            }
        ),
        "the second missing slot is reported by name: {error:?}"
    );
}

#[test]
fn anchor_facts_none_opts_out_and_other_values_are_rejected() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let trigger = element_ref();
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <overlay anchor={trigger} open={true} anchor-facts="none">
                    <text>"panel"</text>
                </overlay>
            </view>
        }
    })
    .expect("the explicit opt-out mounts without anchor fact slots");

    let error = mount_error(|| {
        let trigger = element_ref();
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <overlay anchor={trigger} open={true} anchor-facts="all" />
            </view>
        }
    });
    assert!(
        matches!(
            error,
            MountError::MissingFactSlots {
                slot: "anchor-facts",
                reason
            } if reason.contains("only accepts `none`")
        ),
        "an unknown opt-out value is rejected explicitly: {error:?}"
    );
}

#[test]
fn a_window_framed_or_virtual_anchor_overlay_cannot_receive_anchor_facts() {
    let error = mount_error(|| {
        let trigger = element_ref();
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <overlay
                    frame={true}
                    anchor={trigger}
                    on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {}}
                />
            </view>
        }
    });
    assert!(
        matches!(
            error,
            MountError::FactSlot {
                slot: "anchorvisibility",
                reason: "a window-framed overlay has no anchor facts"
            }
        ),
        "unexpected error: {error:?}"
    );

    let error = mount_error(|| {
        let trigger = element_ref();
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <overlay
                    anchor-x="12"
                    anchor-y="24"
                    on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {}}
                />
            </view>
        }
    });
    assert!(
        matches!(
            error,
            MountError::FactSlot {
                slot: "anchorvisibility",
                reason: "a virtual anchor point has no anchor facts"
            }
        ),
        "unexpected error: {error:?}"
    );
}

#[component]
fn ObservationBudgetProbe(
    log: Rc<RefCell<Vec<(&'static str, bool)>>>,
    exhaust: Rc<Cell<bool>>,
) -> MountResult<MountPlan> {
    let cx = mount_cx()?;
    let first = signal(false);
    let second = signal(false);
    let third = signal(false);

    let first_log = Rc::clone(&log);
    let first_exhaust = Rc::clone(&exhaust);
    cx.observe_open(Read::from(first), move |value| {
        first_log.borrow_mut().push(("first", value));
        if first_exhaust.get() {
            first_exhaust.set(false);
            crate::context::with_state(|state| {
                state.turn.handlers = TurnBudget::DEFAULT.handlers;
            });
        }
    })?;
    let second_log = Rc::clone(&log);
    cx.observe_open(Read::from(second), move |value| {
        second_log.borrow_mut().push(("second", value));
    })?;
    let third_log = Rc::clone(&log);
    cx.observe_open(Read::from(third), move |value| {
        third_log.borrow_mut().push(("third", value));
    })?;

    view! { <view aria:label="observations"><text>"observe"</text></view> }
}

#[test]
fn budget_deferred_observations_retry_without_losing_values() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let exhaust = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let log = Rc::clone(&log);
        let exhaust = Rc::clone(&exhaust);
        move || view! { <ObservationBudgetProbe log={log} exhaust={exhaust} /> }
    })
    .expect("mount the observation probe");

    let report = app.settle_observations().expect("settle observations");

    assert!(
        report.errors().is_empty(),
        "a retried observation is not reported as a budget failure: {:?}",
        report.errors()
    );
    assert_eq!(
        *log.borrow(),
        [("first", false), ("second", false), ("third", false)],
        "the callback that exhausted the turn budget runs once, and later \
         observations are deferred to a fresh turn instead of being dropped"
    );
}

#[test]
fn a_deferred_receiver_unmounted_by_an_earlier_handler_is_skipped() {
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let log = Rc::clone(&log);
        move || {
            let show_b = signal(true);
            let trigger_a = element_ref();
            let trigger_b = element_ref();
            let log_a = Rc::clone(&log);
            let log_b = Rc::clone(&log);
            view! {
                <view>
                    <button ref={trigger_a} aria:label="trigger-a">"A"</button>
                    <button ref={trigger_b} aria:label="trigger-b">"B"</button>
                    <overlay
                        anchor={trigger_a}
                        open={true}
                        on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {
                            log_a.borrow_mut().push("a");
                            show_b.set(false);
                            crate::context::with_state(|state| {
                                state.turn.handlers = TurnBudget::DEFAULT.handlers;
                            });
                        }}
                        on:anchorlost={move |_event: &mut AnchorLostEvent| {}}
                    >
                        <text>"A panel"</text>
                    </overlay>
                    <Show when={move || show_b.get()}>
                        <overlay
                            anchor={trigger_b}
                            open={true}
                            on:anchorvisibility={{
                                // 分支 factory 必须可重跑：每次运行克隆共享日志，
                                // 不能把 Rc 移进一次性闭包。
                                let log = Rc::clone(&log_b);
                                move |_event: &mut AnchorVisibilityEvent| {
                                    log.borrow_mut().push("b");
                                }
                            }}
                            on:anchorlost={move |_event: &mut AnchorLostEvent| {}}
                        >
                            <text>"B panel"</text>
                        </overlay>
                    </Show>
                </view>
            }
        }
    })
    .expect("mount the two receivers");

    let subscriptions = app
        .anchor_fact_subscriptions(None)
        .expect("root subscriptions");
    assert_eq!(subscriptions.len(), 2, "both anchored roots subscribe");
    let facts: Vec<AnchorFact> = subscriptions
        .iter()
        .map(|subscription| {
            AnchorFact::new(
                subscription.receiver(),
                subscription.anchor().expect("both anchors are bound"),
                subscription.relation_revision(),
                1,
                true,
            )
        })
        .collect();

    let first = app.dispatch_anchor_facts(None, &facts).expect("dispatch");
    assert!(
        first
            .errors()
            .iter()
            .all(|error| matches!(error, TurnError::BudgetExceeded(_))),
        "the only report is the retryable budget marker: {:?}",
        first.errors()
    );
    assert_eq!(
        *log.borrow(),
        ["a"],
        "the first receiver runs and exhausts the turn budget"
    );

    // 第一批提交卸载了 B 的 overlay 子树；重试同一批事实时只跳过失效接收者。
    let second = app.dispatch_anchor_facts(None, &facts).expect("retry");
    assert!(
        second.errors().is_empty(),
        "an unmounted frozen receiver is stale, not a failure: {:?}",
        second.errors()
    );
    assert_eq!(
        *log.borrow(),
        ["a"],
        "the sibling unmounted before its deferred delivery is skipped"
    );
    let remaining = app
        .anchor_fact_subscriptions(None)
        .expect("remaining subscriptions");
    assert_eq!(remaining.len(), 1, "only the surviving receiver subscribes");
}

#[test]
fn a_failed_scene_build_leaves_subscriptions_and_evidence_unchanged() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let visibility: VisibilityLog = Rc::new(RefCell::new(Vec::new()));
    let visibility_for_mount = Rc::clone(&visibility);
    app.mount(move || {
        let trigger = element_ref();
        let visibility = Rc::clone(&visibility_for_mount);
        view! {
            <view>
                <button ref={trigger} aria:label="trigger">"Trigger"</button>
                <overlay
                    anchor={trigger}
                    open={true}
                    on:anchorvisibility={move |event: &mut AnchorVisibilityEvent| {
                        visibility
                            .borrow_mut()
                            .push((event.visible(), event.scene_sequence()));
                    }}
                    on:anchorlost={move |_event: &mut AnchorLostEvent| {}}
                >
                    <text>"panel"</text>
                </overlay>
            </view>
        }
    })
    .expect("mount");

    let before = app
        .anchor_fact_subscriptions(None)
        .expect("subscriptions")
        .into_iter()
        .next()
        .expect("one receiver");
    let receiver = before.receiver();
    let anchor = before.anchor().expect("bound anchor");
    let revision = before.relation_revision();
    app.dispatch_anchor_facts(
        None,
        &[AnchorFact::new(receiver, anchor, revision, 10, false)],
    )
    .expect("first successful scene");
    assert_eq!(*visibility.borrow(), vec![(false, 10)]);

    // 场景构建失败不产生新提交：refresh 不推进关系修订，最后一次成功
    // 读数的去重游标也不会被清空。
    let after = app
        .anchor_fact_subscriptions(None)
        .expect("refresh without a committed scene");
    let kept = after.into_iter().next().expect("one receiver");
    assert_eq!(
        kept.relation_revision(),
        revision,
        "a failed build does not invent a relation change"
    );
    app.dispatch_anchor_facts(
        None,
        &[AnchorFact::new(receiver, anchor, revision, 10, false)],
    )
    .expect("retry the last successful scene");
    assert_eq!(
        *visibility.borrow(),
        vec![(false, 10)],
        "the retained evidence deduplicates a repeated reading"
    );

    app.dispatch_anchor_facts(
        None,
        &[AnchorFact::new(receiver, anchor, revision, 11, true)],
    )
    .expect("next successful scene");
    assert_eq!(*visibility.borrow(), vec![(false, 10), (true, 11)]);
}
