//! popover 控制器与组件的单元测试。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeReason;
use zenui_macro::view;
use zenui_presentation::{SnapshotAttr, SnapshotState};
use zenui_runtime::{Intent, Key, MountPlan, MountResult, Runtime, Signal, signal};
use zenui_style::Property;
use zenui_style::token::MotionDurationToken;

use super::*;

fn trigger_plan(label: &'static str) -> impl Fn() -> MountResult<MountPlan> + 'static {
    move || {
        view! {
            root = ::zenui_runtime;
            <text>{label}</text>
        }
    }
}

fn mount_popover(options: PopoverOptions) -> (Runtime, PopoverController) {
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let controller = PopoverController::new(options)?;
            *capture.borrow_mut() = Some(controller.clone());
            let close = controller.clone();
            let open = controller.clone();
            let anchor = controller.clone();
            let focus_lost = controller.clone();
            let focus_inside = controller.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Open" on:click={move |_| open.open()}>"Open"</button>
                    <button aria:label="Close" on:click={move |_| close.close()}>"Close"</button>
                    <button
                        aria:label="Anchor hidden"
                        on:click={move |_| anchor.anchor_visible(false)}
                    >
                        "Anchor hidden"
                    </button>
                    <button
                        aria:label="Focus lost"
                        on:click={move |_| focus_lost.focus_changed(false)}
                    >
                        "Focus lost"
                    </button>
                    <button
                        aria:label="Focus inside"
                        on:click={move |_| focus_inside.focus_changed(true)}
                    >
                        "Focus inside"
                    </button>
                    <Popover
                        label="Settings"
                        trigger_label="Open settings"
                        controller={controller}
                        trigger={trigger_plan("Trigger text")}
                    >
                        <text>"Panel body"</text>
                    </Popover>
                </view>
            }
        })
        .expect("mount popover");
    let controller = slot.borrow().clone().expect("controller");
    (runtime, controller)
}

fn overlay_open(runtime: &Runtime) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

/// 根 overlay 声明的过渡时长；没有过渡声明时返回 `None`。
fn overlay_transition(runtime: &Runtime) -> Option<MotionDurationToken> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| {
            element.styles().iter().find_map(|declaration| {
                if declaration.property() != Property::Transition {
                    return None;
                }
                match declaration.value() {
                    zenui_style::StyleValue::Transition(transition) => Some(transition.duration()),
                    _ => None,
                }
            })
        })
}

#[test]
fn horizontal_arrows_attach_to_the_physical_anchor_side() {
    use zenui_style::vocabulary::PlacementSide;

    for (side, edge) in [
        (PlacementSide::Right, Property::InsetLeft),
        (PlacementSide::Left, Property::InsetRight),
    ] {
        let (runtime, _) = mount_popover(PopoverOptions::default().side(side).arrow(true));
        let presenting = runtime.presentation().expect("snapshot");
        let arrow = presenting
            .elements()
            .find(|element| {
                element.tag() == "icon"
                    && element
                        .styles()
                        .iter()
                        .any(|declaration| declaration.property() == edge)
            })
            .unwrap_or_else(|| panic!("the {side:?} arrow uses the physical anchor edge"));
        assert!(
            arrow.attr("name").is_some(),
            "the arrow keeps its icon name"
        );
        let panel = presenting
            .elements()
            .find(|element| element.label() == Some("Settings"))
            .expect("the panel");
        assert!(
            panel.styles().iter().any(|declaration| {
                declaration.property() == Property::Position
                    && matches!(
                        declaration.value(),
                        zenui_style::StyleValue::Position(zenui_style::Position::Relative)
                    )
            }),
            "the panel is the containing block for the physical arrow"
        );
        assert!(
            !arrow
                .styles()
                .iter()
                .any(|declaration| declaration.property() == Property::MirrorInRtl),
            "physical Left/Right arrows stay on their physical edge without RTL mirroring"
        );
    }
}

#[test]
fn logical_inline_arrows_use_flow_alignment_and_mirror_in_rtl() {
    use zenui_style::vocabulary::PlacementSide;
    use zenui_style::{AlignSelf, StyleValue};

    for (side, expected_align, expected_icon) in [
        (PlacementSide::End, AlignSelf::Start, "chevron-left"),
        (PlacementSide::InlineEnd, AlignSelf::Start, "chevron-left"),
        (PlacementSide::Start, AlignSelf::End, "chevron-right"),
        (PlacementSide::InlineStart, AlignSelf::End, "chevron-right"),
    ] {
        let (runtime, _) = mount_popover(PopoverOptions::default().side(side).arrow(true));
        let presenting = runtime.presentation().expect("snapshot");
        let arrow = presenting
            .elements()
            .find(|element| {
                element.tag() == "icon"
                    && element.attr("name").and_then(|a| a.as_text()) == Some(expected_icon)
            })
            .unwrap_or_else(|| panic!("the {side:?} arrow should render {expected_icon}"));
        assert!(
            arrow.styles().iter().any(|declaration| {
                declaration.property() == Property::AlignSelf
                    && matches!(declaration.value(), StyleValue::AlignSelf(a) if a == expected_align)
            }),
            "the {side:?} arrow uses logical self alignment"
        );
        assert!(
            arrow
                .styles()
                .iter()
                .any(|declaration| declaration.property() == Property::MirrorInRtl),
            "the {side:?} arrow mirrors horizontally in RTL"
        );
        assert!(
            !arrow
                .styles()
                .iter()
                .any(|declaration| declaration.property() == Property::Position),
            "logical inline arrows stay in normal column flow without physical absolute insets"
        );
    }
}

#[test]
fn an_initially_open_popover_is_registered_with_the_popup_stack() {
    let (mut runtime, _) =
        mount_popover(PopoverOptions::default().open(PopoverOpen::Uncontrolled(true)));
    assert_eq!(overlay_open(&runtime), Some(true));

    runtime
        .click_label("Close")
        .expect("close the initially open popover");
    assert_eq!(
        overlay_open(&runtime),
        Some(false),
        "the initial open value is part of the popup stack, not only the local signal"
    );
}

#[test]
fn motion_options_switch_the_overlay_between_animated_and_still() {
    let (runtime, _) = mount_popover(PopoverOptions::default());
    assert_eq!(
        overlay_transition(&runtime),
        Some(MotionDurationToken::Fast),
        "the default popover root animates"
    );

    let (runtime, _) = mount_popover(
        PopoverOptions::default()
            .enter_motion(false)
            .exit_motion(false),
    );
    assert_eq!(
        overlay_transition(&runtime),
        Some(MotionDurationToken::Instant),
        "disabling both directions leaves no entrance or exit frame"
    );
}

#[test]
fn options_defaults_are_stable() {
    let options = PopoverOptions::default();
    assert_eq!(
        options.side_value(),
        zenui_style::vocabulary::PlacementSide::Bottom
    );
    assert_eq!(
        options.align_value(),
        zenui_style::vocabulary::PlacementAlign::Start
    );
    assert!(options.dismisses_on_outside_press());
    assert!(options.dismisses_on_escape());
    assert!(!options.dismisses_on_focus_loss());
    assert_eq!(options.triggers_value(), PopoverTrigger::CLICK);
    assert!(!options.is_modal());
}

#[test]
fn a_programmatic_open_publishes_the_overlay_and_expanded_state() {
    let (mut runtime, _) = mount_popover(PopoverOptions::default());
    assert_eq!(overlay_open(&runtime), Some(false));
    runtime.click_label("Open").expect("click open");
    assert_eq!(overlay_open(&runtime), Some(true));
    let snapshot = runtime.presentation().expect("snapshot");
    let trigger = snapshot.find_label("Open settings").expect("trigger label");
    assert_eq!(
        trigger.semantics().state(SnapshotState::Expanded),
        Some(true)
    );
    runtime.click_label("Close").expect("click close");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn a_visible_anchor_stays_open_and_a_hidden_anchor_closes() {
    let (mut runtime, controller) = mount_popover(PopoverOptions::default());
    runtime.click_label("Open").expect("open");
    controller.anchor_visible(true);
    assert!(controller.is_open());
    runtime.click_label("Anchor hidden").expect("anchor hidden");
    assert!(!controller.is_open());
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn focus_loss_closes_only_when_the_option_is_enabled() {
    let (mut runtime, controller) = mount_popover(PopoverOptions::default());
    runtime.click_label("Open").expect("open");
    runtime.click_label("Focus lost").expect("focus lost");
    assert!(
        controller.is_open(),
        "focus-loss dismissal is off by default"
    );

    let (mut runtime, controller) =
        mount_popover(PopoverOptions::default().focus_loss_dismiss(true));
    runtime.click_label("Open").expect("open");
    runtime.click_label("Focus inside").expect("inside");
    assert!(controller.is_open(), "focus inside the panel keeps it open");
    runtime.click_label("Focus lost").expect("focus lost");
    assert!(!controller.is_open());
}

#[test]
fn an_arrow_reserves_the_requested_side_and_implies_clamp() {
    let (runtime, _) = mount_popover(PopoverOptions::default().arrow(true));
    let snapshot = runtime.presentation().expect("snapshot");
    let overlay = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("overlay");
    assert_eq!(
        overlay.attr("collision").and_then(SnapshotAttr::as_text),
        Some("clamp")
    );
    assert!(
        snapshot.elements().any(|element| {
            element.tag() == "icon"
                && element.attr("name").and_then(SnapshotAttr::as_text) == Some("chevron-up")
        }),
        "a bottom popover points its arrow up"
    );
}

#[test]
fn a_trigger_click_toggles_between_open_and_closed() {
    let (mut runtime, controller) = mount_popover(PopoverOptions::default());
    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Open settings")
        .expect("trigger")
        .id();
    runtime
        .dispatch_intent(Intent::click(trigger))
        .expect("click");
    assert!(controller.is_open());
    runtime
        .dispatch_intent(Intent::click(trigger))
        .expect("click");
    assert!(!controller.is_open());
}

#[test]
fn escape_closes_an_open_popover() {
    let (mut runtime, controller) = mount_popover(PopoverOptions::default());
    runtime.click_label("Open").expect("click open");
    assert!(controller.is_open());
    let panel = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Settings")
        .expect("panel")
        .id();
    runtime.focus_node(panel).expect("focus panel");
    runtime
        .dispatch_intent(Intent::keydown_with(
            panel,
            Key::Escape,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape");
    assert!(!controller.is_open());
}

#[test]
fn a_controlled_source_only_opens_after_the_parent_writes_the_signal() {
    let slot = Rc::new(RefCell::new(None::<(PopoverController, Signal<bool>)>));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let open = signal(false);
            let write = open;
            let controller = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open))
                    .on_open_change(move |value, _| write.set(value)),
            )?;
            *capture.borrow_mut() = Some((controller.clone(), open));
            let toggle = controller.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Toggle" on:click={move |_| toggle.toggle()}>"Toggle"</button>
                    <Popover
                        label="Settings"
                        trigger_label="Open settings"
                        controller={controller}
                        trigger={trigger_plan("Trigger text")}
                    >
                        <text>"Panel body"</text>
                    </Popover>
                </view>
            }
        })
        .expect("mount popover");
    let (_controller, _open) = slot.borrow().clone().expect("controller");
    runtime.click_label("Toggle").expect("toggle");
    assert_eq!(
        overlay_open(&runtime),
        Some(true),
        "the parent wrote the controlled signal and the view converged"
    );
}

#[test]
fn a_controlled_close_waits_for_the_parent_and_converges() {
    let slot = Rc::new(RefCell::new(None::<(PopoverController, Signal<bool>)>));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let open = signal(true);
            let write = open;
            let controller = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open))
                    .on_open_change(move |value, _| write.set(value)),
            )?;
            *capture.borrow_mut() = Some((controller.clone(), open));
            let close = controller.clone();
            let sync = controller.clone();
            let write_false = open;
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Close" on:click={move |_| close.close()}>"Close"</button>
                    <button aria:label="Sync" on:click={move |_| sync.sync()}>"Sync"</button>
                    <button
                        aria:label="Write false"
                        on:click={move |_| write_false.set(false)}
                    >
                        "Write false"
                    </button>
                    <Popover
                        label="Settings"
                        trigger_label="Open settings"
                        controller={controller}
                        trigger={trigger_plan("Trigger text")}
                    >
                        <text>"Panel body"</text>
                    </Popover>
                </view>
            }
        })
        .expect("mount popover");
    let (_controller, _open) = slot.borrow().clone().expect("controller");
    assert_eq!(overlay_open(&runtime), Some(true));
    runtime.click_label("Close").expect("close proposal");
    assert_eq!(
        overlay_open(&runtime),
        Some(false),
        "the proposal was written by the parent and the view converged"
    );

    // 外部直接写入后，显式 sync 让弹层栈收敛。
    runtime.click_label("Write false").expect("write false");
    runtime.click_label("Sync").expect("sync");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn a_controlled_lifecycle_close_notifies_the_parent() {
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let open = signal(true);
            let write = open;
            let controller = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open))
                    .on_open_change(move |value, _| write.set(value)),
            )?;
            let anchor = controller.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button
                        aria:label="Anchor hidden"
                        on:click={move |_| anchor.anchor_visible(false)}
                    >
                        "Anchor hidden"
                    </button>
                    <Popover
                        label="Settings"
                        trigger_label="Open settings"
                        controller={controller}
                        trigger={trigger_plan("Trigger text")}
                    >
                        <text>"Panel body"</text>
                    </Popover>
                </view>
            }
        })
        .expect("mount popover");
    assert_eq!(overlay_open(&runtime), Some(true));
    runtime.click_label("Anchor hidden").expect("anchor hidden");
    assert_eq!(
        overlay_open(&runtime),
        Some(false),
        "the lifecycle close writes the controlled source false"
    );
}

#[test]
fn a_parent_close_cascades_to_nested_controllers() {
    let slot = Rc::new(RefCell::new(None::<(PopoverController, PopoverController)>));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let parent = PopoverController::new(PopoverOptions::default())?;
            let child = PopoverController::child_of(&parent, PopoverOptions::default())?;
            *capture.borrow_mut() = Some((parent.clone(), child.clone()));
            let open_parent = parent.clone();
            let open_child = child.clone();
            let close_parent = parent.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Open parent" on:click={move |_| open_parent.open()}>
                        "Open parent"
                    </button>
                    <button aria:label="Open child" on:click={move |_| open_child.open()}>
                        "Open child"
                    </button>
                    <button aria:label="Close parent" on:click={move |_| close_parent.close()}>
                        "Close parent"
                    </button>
                    <Popover
                        label="Outer"
                        trigger_label="Outer trigger"
                        controller={parent}
                        trigger={trigger_plan("Outer trigger")}
                    >
                        <Popover
                            label="Inner"
                            trigger_label="Inner trigger"
                            controller={child}
                            trigger={trigger_plan("Inner trigger")}
                        >
                            <text>"Inner body"</text>
                        </Popover>
                    </Popover>
                </view>
            }
        })
        .expect("mount nested popovers");
    let (parent, child) = slot.borrow().clone().expect("controllers");
    runtime.click_label("Open parent").expect("open parent");
    runtime.click_label("Open child").expect("open child");
    assert!(parent.is_open());
    assert!(child.is_open());
    runtime.click_label("Close parent").expect("close parent");
    assert!(!parent.is_open());
    assert!(!child.is_open(), "the parent close cascades");
}

#[test]
fn focus_reaching_the_trigger_opens_with_a_trigger_focus_reason() {
    // 焦点到达不是按下：栈记录的原因必须是 `TriggerFocus`。控制器没有携带
    // 原因的公开回调，所以经 `test_seam` 观察弹层栈实际发出的 `Command::Open`。
    crate::test_seam::take();
    let (mut runtime, controller) =
        mount_popover(PopoverOptions::default().triggers(PopoverTrigger::FOCUS));
    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Open settings")
        .expect("the trigger")
        .id();
    runtime.focus_node(trigger).expect("focus the trigger");
    assert!(
        crate::test_seam::saw_open(ChangeReason::TriggerFocus),
        "focus on the trigger must open with `trigger-focus`"
    );
    assert!(controller.is_open());
}

#[test]
fn a_controlled_child_is_notified_when_the_parent_closes() {
    // 受控子项的外部 open 信号不会自己变 false；父层关闭必须补一次
    // `on_open_change(false)`，否则父级无从收敛。
    let opens: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&opens);
    let slot = Rc::new(RefCell::new(None::<(PopoverController, PopoverController)>));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let parent = PopoverController::new(PopoverOptions::default())?;
            let open_signal = signal(true);
            let child = PopoverController::child_of(
                &parent,
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_signal))
                    .on_open_change(move |open: bool, _| record.borrow_mut().push(open)),
            )?;
            *capture.borrow_mut() = Some((parent.clone(), child.clone()));
            let open_parent = parent.clone();
            let open_child = child.clone();
            let close_parent = parent.clone();
            let write = open_signal;
            let sync_child = child.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Open parent" on:click={move |_| open_parent.open()}>
                        "Open parent"
                    </button>
                    <button aria:label="Open child" on:click={move |_| open_child.open()}>
                        "Open child"
                    </button>
                    <button aria:label="Accept child" on:click={move |_| write.set(true)}>
                        "Accept child"
                    </button>
                    <button aria:label="Sync child" on:click={move |_| sync_child.sync()}>
                        "Sync child"
                    </button>
                    <button aria:label="Close parent" on:click={move |_| close_parent.close()}>
                        "Close parent"
                    </button>
                    <Popover
                        label="Outer"
                        trigger_label="Outer trigger"
                        controller={parent}
                        trigger={trigger_plan("Outer trigger")}
                    >
                        <Popover
                            label="Inner"
                            trigger_label="Inner trigger"
                            controller={child}
                            trigger={trigger_plan("Inner trigger")}
                        >
                            <text>"Inner body"</text>
                        </Popover>
                    </Popover>
                </view>
            }
        })
        .expect("mount nested popovers");
    let (parent, child) = slot.borrow().clone().expect("controllers");

    runtime.click_label("Open parent").expect("open parent");
    runtime
        .click_label("Open child")
        .expect("propose the child");
    runtime
        .click_label("Sync child")
        .expect("deliver the parent value");
    assert!(
        child.is_open(),
        "the child opens once the parent writes true"
    );

    opens.borrow_mut().clear();
    runtime.click_label("Close parent").expect("close parent");
    assert!(!parent.is_open());
    assert!(!child.is_open(), "the parent close cascades");
    assert_eq!(
        *opens.borrow(),
        [false],
        "the controlled child must be told the parent closed"
    );
}

/// 悬停进入/离开触发器的指针输入；几何不是这个用例的证据。
fn hover_pointer(
    kind: zenui_runtime::PointerEventKind,
    node: zenui_runtime::NodeId,
) -> zenui_runtime::PointerInput {
    let rect = zenui_runtime::Rect::new(0.0, 0.0, 40.0, 20.0);
    zenui_runtime::PointerInput::new(
        kind,
        1,
        zenui_runtime::PointerType::Mouse,
        zenui_runtime::Point::new(4.0, 4.0),
    )
    .with_hit_path(Some(zenui_runtime::HitPath::new(vec![
        zenui_runtime::HitLevel::new(node, rect),
    ])))
}

#[test]
fn the_adapter_submits_a_trigger_hover_reason_for_a_hover_close() {
    // 适配器与弹层栈的边界：悬停离开时适配器自己提交的 `RequestDismiss`
    // 必须带 `TriggerHover`。栈之后如何收敛是另一条缝，见下一个用例。
    crate::test_seam::take_dispatched();
    let (mut runtime, controller) =
        mount_popover(PopoverOptions::default().triggers(PopoverTrigger::HOVER));
    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Open settings")
        .expect("the trigger")
        .id();

    runtime
        .dispatch_pointer(hover_pointer(
            zenui_runtime::PointerEventKind::Enter,
            trigger,
        ))
        .expect("hover the trigger");
    assert!(controller.is_open(), "hover opens the panel");

    crate::test_seam::take_dispatched();
    runtime
        .dispatch_pointer(hover_pointer(
            zenui_runtime::PointerEventKind::Leave,
            trigger,
        ))
        .expect("leave the trigger");

    assert!(
        crate::test_seam::saw_dispatch(ChangeReason::TriggerHover),
        "the adapter must submit `trigger-hover`, not a programmatic reason"
    );
}

#[test]
fn the_stack_records_a_trigger_hover_reason_for_a_hover_close() {
    // 栈层：适配器提交的原因经弹层栈收敛后，栈实际发出的 `Closed` 仍是
    // `TriggerHover`。与上一个用例互补——一个看适配器提交了什么，一个看
    // 消费者最终看到什么。
    crate::test_seam::take();
    let (mut runtime, controller) =
        mount_popover(PopoverOptions::default().triggers(PopoverTrigger::HOVER));
    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Open settings")
        .expect("the trigger")
        .id();

    runtime
        .dispatch_pointer(hover_pointer(
            zenui_runtime::PointerEventKind::Enter,
            trigger,
        ))
        .expect("hover the trigger");
    assert!(controller.is_open(), "hover opens the panel");

    crate::test_seam::take();
    runtime
        .dispatch_pointer(hover_pointer(
            zenui_runtime::PointerEventKind::Leave,
            trigger,
        ))
        .expect("leave the trigger");

    assert!(
        crate::test_seam::saw_closed(ChangeReason::TriggerHover),
        "a hover-away close must record `trigger-hover`"
    );
    assert!(!controller.is_open());
}
