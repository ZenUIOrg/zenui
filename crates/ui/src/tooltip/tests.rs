//! tooltip / hover card 控制器与组件的单元测试。
//!
//! 指针/焦点生命周期经页面内的辅助按钮送入控制器，所有写入都发生在
//! runtime 的 Event turn 内；时间经假时钟与 `dispatch_tick` 结算。真实指针/
//! 键盘路由由公共测试宿主与隐藏 smoke 覆盖，这里只验证适配器投影、延迟
//! 边界、禁用门与卸载收尾。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui_macro::view;
use zenui_presentation::SnapshotAttr;
use zenui_runtime::{FakeClock, Intent, Key, Modifiers, MountPlan, Runtime, signal};
use zenui_style::Property;
use zenui_style::token::MotionDurationToken;
use zenui_view::PlanNode;

use super::*;

/// 一个 tooltip / hover card 的测试页面与控制器。
struct Fixture {
    runtime: Runtime,
    clock: FakeClock,
    controller: TooltipController,
}

fn trigger_content(
    text: &'static str,
) -> impl Fn() -> zenui_runtime::MountResult<MountPlan> + 'static {
    move || {
        view! {
            root = ::zenui_runtime;
            <text>{text}</text>
        }
    }
}

/// 辅助按钮：把一次控制器入口放进真实的 Event turn。
fn action(
    controller: &TooltipController,
    label: &'static str,
    act: fn(&TooltipController),
) -> PlanNode {
    let controller = controller.clone();
    zenui_view::element(
        "button",
        vec![
            zenui_view::semantic_label(zenui_runtime::Read::Static(String::from(label))),
            zenui_view::on_click0(move || act(&controller)),
        ],
        vec![zenui_view::PlanNode::Text(zenui_runtime::Read::Static(
            String::from(label),
        ))],
    )
}

fn enter_anchor(controller: &TooltipController) {
    controller.pointer_enter_anchor();
}

fn leave_anchor(controller: &TooltipController) {
    controller.pointer_leave_anchor();
}

fn anchor_hidden(controller: &TooltipController) {
    controller.anchor_visible(false);
}

fn anchor_visible(controller: &TooltipController) {
    controller.anchor_visible(true);
}

fn enter_content(controller: &TooltipController) {
    controller.pointer_enter_content();
}

fn leave_content(controller: &TooltipController) {
    controller.pointer_leave_content();
}

fn focus_content(controller: &TooltipController) {
    controller.focus_content();
}

fn blur_content(controller: &TooltipController) {
    controller.blur_content();
}

fn window_hidden(controller: &TooltipController) {
    controller.window_hidden();
}

fn disable(controller: &TooltipController) {
    controller.set_disabled(true);
}

fn enable(controller: &TooltipController) {
    controller.set_disabled(false);
}

fn action_toolbar(controller: &TooltipController) -> Vec<PlanNode> {
    vec![
        action(controller, "Enter anchor", enter_anchor),
        action(controller, "Leave anchor", leave_anchor),
        action(controller, "Hide anchor", anchor_hidden),
        action(controller, "Show anchor", anchor_visible),
        action(controller, "Enter content", enter_content),
        action(controller, "Leave content", leave_content),
        action(controller, "Focus content", focus_content),
        action(controller, "Blur content", blur_content),
        action(controller, "Hide window", window_hidden),
        action(controller, "Disable", disable),
        action(controller, "Enable", enable),
    ]
}

/// 挂载一个带触发器和动作工具栏的 tooltip / hover card 页面。
fn mount(options: TooltipOptions) -> Fixture {
    let clock = FakeClock::new();
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let interactive = options.is_interactive();
    let mount_options = options;
    let mut runtime = Runtime::with_clock(clock.clone());
    runtime
        .mount(move || {
            let controller = TooltipController::new(mount_options)?;
            *capture.borrow_mut() = Some(controller.clone());
            let mut nodes = action_toolbar(&controller);
            let trigger = trigger_content("Save");
            let tooltip_nodes = if interactive {
                HoverCard::builder()
                    .label("Account details")
                    .trigger_label("Save")
                    .controller(controller.clone())
                    .trigger(trigger)
                    .children(move || {
                        view! {
                            root = ::zenui_runtime;
                            <text>"Account details"</text>
                        }
                    })
                    .mount()?
                    .into_nodes()
            } else {
                Tooltip::builder()
                    .label("Saves the file")
                    .trigger_label("Save")
                    .controller(controller.clone())
                    .trigger(trigger)
                    .children(move || {
                        view! {
                            root = ::zenui_runtime;
                            <text>"Saves the file"</text>
                        }
                    })
                    .mount()?
                    .into_nodes()
            };
            nodes.extend(tooltip_nodes);
            nodes.push(zenui_view::element(
                "button",
                vec![
                    zenui_view::semantic_label(zenui_runtime::Read::Static(String::from("Other"))),
                    zenui_view::on_click0(|| {}),
                ],
                vec![zenui_view::PlanNode::Text(zenui_runtime::Read::Static(
                    String::from("Other"),
                ))],
            ));
            Ok(MountPlan::new(nodes))
        })
        .expect("mount tooltip");
    let controller = slot.borrow().clone().expect("controller");
    Fixture {
        runtime,
        clock,
        controller,
    }
}

fn tick(fixture: &mut Fixture, millis: u64) {
    fixture.clock.advance(Duration::from_millis(millis));
    fixture.runtime.dispatch_tick().expect("tick");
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

fn overlay_attr(runtime: &Runtime, name: &str) -> Option<String> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr(name))
        .and_then(SnapshotAttr::as_text)
        .map(str::to_owned)
}

fn trigger_node(runtime: &Runtime) -> zenui_presentation::NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label("Save")
        .expect("the trigger")
        .id()
}

fn press_escape(runtime: &mut Runtime) {
    let node = trigger_node(runtime);
    runtime
        .dispatch_intent(Intent::keydown_with(
            node,
            Key::Escape,
            zenui_runtime::Code::Other(0),
            Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape");
}

#[test]
fn hover_opens_only_after_the_open_delay() {
    let mut fixture = mount(TooltipOptions::default());
    assert_eq!(overlay_open(&fixture.runtime), Some(false));

    fixture.runtime.click_label("Enter anchor").expect("enter");
    assert!(fixture.controller.is_pending_open());
    tick(&mut fixture, 499);
    assert!(
        !fixture.controller.is_open(),
        "the tooltip waits for the full delay"
    );
    assert_eq!(overlay_open(&fixture.runtime), Some(false));
    assert!(fixture.controller.is_pending_open());

    tick(&mut fixture, 1);
    assert!(fixture.controller.is_open());
    assert!(!fixture.controller.is_pending_open());
    assert_eq!(overlay_open(&fixture.runtime), Some(true));
}

#[test]
fn zero_delay_opens_on_the_next_tick_not_inside_the_event() {
    let mut fixture = mount(TooltipOptions::default().open_delay(Duration::ZERO));
    fixture.runtime.click_label("Enter anchor").expect("enter");
    assert!(
        !fixture.controller.is_open(),
        "the delay is a kernel timer, not an inline open"
    );
    assert!(fixture.controller.is_pending_open());
    tick(&mut fixture, 0);
    assert!(fixture.controller.is_open());
    assert_eq!(overlay_open(&fixture.runtime), Some(true));
}

#[test]
fn escape_cancels_a_pending_open_without_closing() {
    let mut fixture = mount(TooltipOptions::default());
    fixture.runtime.click_label("Enter anchor").expect("enter");
    assert!(fixture.controller.is_pending_open());

    press_escape(&mut fixture.runtime);
    assert!(!fixture.controller.is_pending_open());
    tick(&mut fixture, 1_000);
    assert!(!fixture.controller.is_open());
    assert_eq!(overlay_open(&fixture.runtime), Some(false));
}

#[test]
fn escape_closes_an_open_tooltip() {
    let mut fixture = mount(TooltipOptions::default());
    fixture.runtime.click_label("Enter anchor").expect("enter");
    tick(&mut fixture, 500);
    assert!(fixture.controller.is_open());

    press_escape(&mut fixture.runtime);
    assert!(!fixture.controller.is_open());
    assert_eq!(overlay_open(&fixture.runtime), Some(false));
    assert_eq!(
        fixture.controller.last_close(),
        Some(zenui_behavior::popup::DismissReason::Escape)
    );
}

#[test]
fn pointer_leave_closes_a_plain_tooltip_immediately() {
    let mut fixture = mount(TooltipOptions::default());
    fixture.runtime.click_label("Enter anchor").expect("enter");
    tick(&mut fixture, 500);
    assert!(fixture.controller.is_open());

    fixture.runtime.click_label("Leave anchor").expect("leave");
    assert!(!fixture.controller.is_open());
    assert_eq!(overlay_open(&fixture.runtime), Some(false));
    assert_eq!(
        fixture.controller.last_close(),
        Some(zenui_behavior::popup::DismissReason::PointerLeave)
    );
}

#[test]
fn hover_card_content_intent_cancels_the_close_grace() {
    let mut fixture = mount(TooltipOptions::hover_card());
    fixture.runtime.click_label("Enter anchor").expect("enter");
    tick(&mut fixture, 500);
    assert!(fixture.controller.is_open());

    fixture.runtime.click_label("Leave anchor").expect("leave");
    assert_eq!(
        fixture.controller.pending_close_reason(),
        Some(zenui_behavior::popup::DismissReason::PointerLeave)
    );

    // 宽限未到期前进入内容：取消待关闭，浮层保持打开。
    tick(&mut fixture, 100);
    fixture
        .runtime
        .click_label("Enter content")
        .expect("enter content");
    assert!(fixture.controller.is_open());
    assert_eq!(fixture.controller.pending_close_reason(), None);
    tick(&mut fixture, 1_000);
    assert!(fixture.controller.is_open());

    // 离开内容重新开始完整宽限，而不是沿用旧截止。
    fixture
        .runtime
        .click_label("Leave content")
        .expect("leave content");
    tick(&mut fixture, 149);
    assert!(fixture.controller.is_open());
    tick(&mut fixture, 1);
    assert!(!fixture.controller.is_open());
}

#[test]
fn hover_card_content_focus_keeps_it_open_across_the_anchor_blur() {
    let mut fixture = mount(TooltipOptions::hover_card());
    let trigger = trigger_node(&fixture.runtime);
    fixture.runtime.focus_node(trigger).expect("focus anchor");
    tick(&mut fixture, 500);
    assert!(fixture.controller.is_open());

    // 面板根可被程序化聚焦：焦点移动先让锚点失焦，再由内容焦点取消待关闭。
    let panel = fixture
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Account details")
        .expect("the panel root")
        .id();
    fixture.runtime.focus_node(panel).expect("focus content");
    assert!(fixture.controller.is_open());
    tick(&mut fixture, 1_000);
    assert!(
        fixture.controller.is_open(),
        "content focus keeps the hover card open after the anchor blur"
    );

    let other = fixture
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Other")
        .expect("other button")
        .id();
    fixture.runtime.focus_node(other).expect("leave content");
    tick(&mut fixture, 150);
    assert!(!fixture.controller.is_open());
    assert_eq!(
        fixture.controller.last_close(),
        Some(zenui_behavior::popup::DismissReason::FocusLost)
    );
}

#[test]
fn focus_opens_after_the_delay_and_blur_closes() {
    let mut fixture = mount(TooltipOptions::default());
    let trigger = trigger_node(&fixture.runtime);
    fixture.runtime.focus_node(trigger).expect("focus trigger");
    assert!(fixture.controller.is_pending_open());
    tick(&mut fixture, 500);
    assert!(fixture.controller.is_open());

    let other = fixture
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Other")
        .expect("other button")
        .id();
    fixture.runtime.focus_node(other).expect("move focus");
    assert!(!fixture.controller.is_open());
    assert_eq!(
        fixture.controller.last_close(),
        Some(zenui_behavior::popup::DismissReason::FocusLost)
    );
}

#[test]
fn disabled_triggers_never_arm_and_reenable_needs_a_new_hover() {
    let mut fixture = mount(TooltipOptions::default().disabled(true));
    assert!(
        fixture
            .runtime
            .presentation()
            .expect("snapshot")
            .find_label("Save")
            .expect("trigger")
            .disabled(),
        "the trigger carries the disabled data bit"
    );

    // 行为层也拒绝打开：即使事件到达，也不安排计时器。
    fixture.runtime.click_label("Enter anchor").expect("enter");
    assert!(!fixture.controller.is_pending_open());
    tick(&mut fixture, 1_000);
    assert!(!fixture.controller.is_open());

    fixture.runtime.click_label("Enable").expect("enable");
    tick(&mut fixture, 1_000);
    assert!(
        !fixture.controller.is_open(),
        "re-enabling does not open an already-hovered anchor"
    );

    // 新的离开/进入才是新的悬停意图。
    fixture.runtime.click_label("Leave anchor").expect("leave");
    fixture.runtime.click_label("Enter anchor").expect("enter");
    assert!(fixture.controller.is_pending_open());
    tick(&mut fixture, 500);
    assert!(fixture.controller.is_open());
}

#[test]
fn disabling_during_the_delay_cancels_the_pending_open() {
    let mut fixture = mount(TooltipOptions::default());
    fixture.runtime.click_label("Enter anchor").expect("enter");
    assert!(fixture.controller.is_pending_open());

    fixture.runtime.click_label("Disable").expect("disable");
    assert!(!fixture.controller.is_pending_open());
    tick(&mut fixture, 1_000);
    assert!(!fixture.controller.is_open());
    assert_eq!(overlay_open(&fixture.runtime), Some(false));
}

#[test]
fn disabling_an_open_tooltip_closes_it_explicitly() {
    let mut fixture = mount(TooltipOptions::default());
    fixture.runtime.click_label("Enter anchor").expect("enter");
    tick(&mut fixture, 500);
    assert!(fixture.controller.is_open());

    fixture.runtime.click_label("Disable").expect("disable");
    assert!(!fixture.controller.is_open());
    assert_eq!(overlay_open(&fixture.runtime), Some(false));
    assert_eq!(
        fixture.controller.last_close(),
        Some(zenui_behavior::popup::DismissReason::Explicit)
    );
    assert!(
        fixture
            .runtime
            .presentation()
            .expect("snapshot")
            .find_label("Save")
            .expect("trigger")
            .disabled()
    );
}

#[test]
fn placement_options_are_projected_to_the_overlay() {
    use zenui_style::vocabulary::{CollisionPolicy, PlacementAlign, PlacementSide};

    for (side, align, collision) in [
        (
            PlacementSide::Top,
            PlacementAlign::Center,
            CollisionPolicy::Flip,
        ),
        (
            PlacementSide::Bottom,
            PlacementAlign::Start,
            CollisionPolicy::Clamp,
        ),
        (
            PlacementSide::Left,
            PlacementAlign::End,
            CollisionPolicy::Ignore,
        ),
        (
            PlacementSide::Right,
            PlacementAlign::Center,
            CollisionPolicy::Flip,
        ),
    ] {
        // 箭头默认开启时挂载固定 clamp；这里关闭箭头以验证碰撞策略投影。
        let fixture = mount(
            TooltipOptions::default()
                .side(side)
                .align(align)
                .offset(9.0)
                .collision(collision)
                .arrow(false),
        );
        assert_eq!(
            overlay_attr(&fixture.runtime, "side").as_deref(),
            Some(side.name())
        );
        assert_eq!(
            overlay_attr(&fixture.runtime, "align").as_deref(),
            Some(align.name())
        );
        assert_eq!(
            overlay_attr(&fixture.runtime, "offset").as_deref(),
            Some("9")
        );
        assert_eq!(
            overlay_attr(&fixture.runtime, "collision").as_deref(),
            Some(collision.name())
        );
    }
}

#[test]
fn the_default_arrow_paints_the_anchor_facing_chevron_and_keeps_the_requested_side() {
    let fixture = mount(TooltipOptions::default());
    assert!(fixture.controller.options().has_arrow());
    assert_eq!(
        overlay_attr(&fixture.runtime, "collision").as_deref(),
        Some("clamp"),
        "an arrow cannot follow a flip, so the requested side stays stable"
    );
    let snapshot = fixture.runtime.presentation().expect("snapshot");
    let arrow = snapshot
        .elements()
        .find(|element| element.tag() == "icon")
        .expect("the default tooltip paints an arrow");
    assert_eq!(
        arrow.attr("name").and_then(SnapshotAttr::as_text),
        Some("chevron-down"),
        "the default top placement points down at the trigger"
    );
    assert!(
        arrow.label().is_none(),
        "the arrow is a decorative leaf, not an accessible target"
    );
}

#[test]
fn disabling_the_arrow_restores_flip_and_removes_the_chevron() {
    let fixture = mount(TooltipOptions::default().arrow(false));
    assert_eq!(
        overlay_attr(&fixture.runtime, "collision").as_deref(),
        Some("flip")
    );
    assert!(
        fixture
            .runtime
            .presentation()
            .expect("snapshot")
            .elements()
            .all(|element| element.tag() != "icon"),
        "no arrow is mounted when the option is off"
    );
}

#[test]
fn each_side_paints_its_physical_chevron_on_the_panel() {
    use zenui_style::vocabulary::PlacementSide;
    use zenui_style::{AlignSelf, Position, StyleValue};

    for (side, name, inset) in [
        (PlacementSide::Top, "chevron-down", None),
        (PlacementSide::Bottom, "chevron-up", None),
        (
            PlacementSide::Left,
            "chevron-right",
            Some(Property::InsetRight),
        ),
        (
            PlacementSide::Right,
            "chevron-left",
            Some(Property::InsetLeft),
        ),
    ] {
        let fixture = mount(TooltipOptions::default().side(side));
        assert_eq!(
            overlay_attr(&fixture.runtime, "collision").as_deref(),
            Some("clamp")
        );
        let snapshot = fixture.runtime.presentation().expect("snapshot");
        let arrow = snapshot
            .elements()
            .find(|element| element.tag() == "icon")
            .unwrap_or_else(|| panic!("the {side:?} tooltip paints an arrow"));
        assert_eq!(
            arrow.attr("name").and_then(SnapshotAttr::as_text),
            Some(name),
            "{side:?} points at the anchor"
        );
        match inset {
            Some(edge) => {
                assert!(
                    arrow
                        .styles()
                        .iter()
                        .any(|declaration| declaration.property() == edge),
                    "the {side:?} arrow sits on the physical anchor edge"
                );
                let panel = snapshot
                    .elements()
                    .find(|element| element.label() == Some("Saves the file"))
                    .expect("the panel");
                assert!(
                    panel.styles().iter().any(|declaration| {
                        declaration.property() == Property::Position
                            && matches!(
                                declaration.value(),
                                StyleValue::Position(Position::Relative)
                            )
                    }),
                    "the panel is the containing block for the absolute arrow"
                );
            }
            None => {
                assert!(
                    arrow.styles().iter().any(|declaration| {
                        declaration.property() == Property::AlignSelf
                            && matches!(
                                declaration.value(),
                                StyleValue::AlignSelf(AlignSelf::Center)
                            )
                    }),
                    "the vertical arrow centers above the content"
                );
            }
        }
    }
}

#[test]
fn the_hover_card_preset_also_paints_an_arrow() {
    let fixture = mount(TooltipOptions::hover_card());
    let snapshot = fixture.runtime.presentation().expect("snapshot");
    assert!(snapshot.elements().any(|element| {
        element.tag() == "icon"
            && element.attr("name").and_then(SnapshotAttr::as_text) == Some("chevron-down")
    }));
}

#[test]
fn motion_options_switch_the_overlay_between_animated_and_still() {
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
                        zenui_style::StyleValue::Transition(transition) => {
                            Some(transition.duration())
                        }
                        _ => None,
                    }
                })
            })
    }

    let fixture = mount(TooltipOptions::default());
    assert_eq!(
        overlay_transition(&fixture.runtime),
        Some(MotionDurationToken::Fast),
        "the default tooltip root animates"
    );
    let fixture = mount(
        TooltipOptions::default()
            .enter_motion(false)
            .exit_motion(false),
    );
    assert_eq!(
        overlay_transition(&fixture.runtime),
        Some(MotionDurationToken::Instant),
        "disabling both directions leaves no entrance or exit frame"
    );
}

#[test]
fn anchor_hidden_cancels_pending_open_and_never_reopens_from_visibility_alone() {
    let mut fixture = mount(TooltipOptions::default());
    fixture.runtime.click_label("Enter anchor").expect("enter");
    assert!(fixture.controller.is_pending_open());

    fixture.runtime.click_label("Hide anchor").expect("hidden");
    assert!(!fixture.controller.is_pending_open());
    tick(&mut fixture, 1_000);
    assert!(!fixture.controller.is_open());

    fixture.runtime.click_label("Show anchor").expect("visible");
    tick(&mut fixture, 1_000);
    assert!(
        !fixture.controller.is_open(),
        "a visible fact is not a new open intent"
    );
}

#[test]
fn anchor_hidden_close_then_visibility_restored_allows_a_new_hover() {
    let mut fixture = mount(TooltipOptions::default());
    fixture.runtime.click_label("Enter anchor").expect("enter");
    tick(&mut fixture, 500);
    assert!(fixture.controller.is_open());

    fixture.runtime.click_label("Hide anchor").expect("hidden");
    assert!(!fixture.controller.is_open());
    fixture.runtime.click_label("Show anchor").expect("visible");
    tick(&mut fixture, 1_000);
    assert!(
        !fixture.controller.is_open(),
        "restoring visibility is not an open intent"
    );

    // 可见事实更新了 popup 的重开前提；新的悬停意图可以重新打开。
    fixture
        .runtime
        .click_label("Enter anchor")
        .expect("new hover");
    assert!(fixture.controller.is_pending_open());
    tick(&mut fixture, 500);
    assert!(fixture.controller.is_open());
    assert_eq!(overlay_open(&fixture.runtime), Some(true));
}

#[test]
fn window_hidden_closes_and_cancels_pending_timers() {
    let mut fixture = mount(TooltipOptions::default());
    fixture.runtime.click_label("Enter anchor").expect("enter");
    tick(&mut fixture, 500);
    assert!(fixture.controller.is_open());

    fixture
        .runtime
        .click_label("Hide window")
        .expect("hide window");
    assert!(!fixture.controller.is_open());
    assert_eq!(overlay_open(&fixture.runtime), Some(false));
    assert_eq!(
        fixture.controller.last_close(),
        Some(zenui_behavior::popup::DismissReason::WindowHidden)
    );
}

#[test]
fn component_construction_validates_label_and_interactivity() {
    fn attempt(options: TooltipOptions, label: &'static str, interactive_component: bool) -> bool {
        let mut runtime = Runtime::new();
        runtime
            .mount(move || {
                let controller = TooltipController::new(options)?;
                if interactive_component {
                    HoverCard::builder()
                        .label(label)
                        .trigger_label("Save")
                        .controller(controller)
                        .trigger(trigger_content("Save"))
                        .children(move || {
                            view! {
                                root = ::zenui_runtime;
                                <text>"body"</text>
                            }
                        })
                        .mount()
                } else {
                    Tooltip::builder()
                        .label(label)
                        .trigger_label("Save")
                        .controller(controller)
                        .trigger(trigger_content("Save"))
                        .children(move || {
                            view! {
                                root = ::zenui_runtime;
                                <text>"body"</text>
                            }
                        })
                        .mount()
                }
            })
            .is_ok()
    }

    assert!(attempt(TooltipOptions::default(), "Tip", false));
    assert!(attempt(TooltipOptions::hover_card(), "Card", true));
    assert!(
        !attempt(TooltipOptions::hover_card(), "Card", false),
        "Tooltip rejects interactive options"
    );
    assert!(
        !attempt(TooltipOptions::default(), "Tip", true),
        "HoverCard rejects the plain tooltip preset"
    );
    assert!(
        !attempt(TooltipOptions::default(), "   ", false),
        "blank labels are rejected"
    );
}

#[test]
fn unmounting_during_the_delay_cancels_the_pending_open() {
    use zenui_runtime::Read;
    use zenui_view::{element, on_click0, semantic_label, show};

    let clock = FakeClock::new();
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let view_controller = Rc::clone(&slot);
    let mut runtime = Runtime::with_clock(clock.clone());
    runtime
        .mount(move || {
            let shown = signal(true);
            let controller = TooltipController::new(TooltipOptions::default())?;
            *capture.borrow_mut() = Some(controller);
            let hide = shown;
            let show_again = shown;
            let hide_controller = Rc::clone(&view_controller);
            let hide_button = element(
                "button",
                vec![
                    semantic_label(Read::Static(String::from("Hide"))),
                    on_click0(move || hide.set(false)),
                ],
                vec![zenui_view::PlanNode::Text(Read::Static(String::from(
                    "Hide",
                )))],
            );
            let show_button = element(
                "button",
                vec![
                    semantic_label(Read::Static(String::from("Show"))),
                    on_click0(move || show_again.set(true)),
                ],
                vec![zenui_view::PlanNode::Text(Read::Static(String::from(
                    "Show",
                )))],
            );
            let enter_button = element(
                "button",
                vec![
                    semantic_label(Read::Static(String::from("Enter anchor"))),
                    on_click0(move || {
                        hide_controller
                            .borrow()
                            .clone()
                            .expect("controller")
                            .pointer_enter_anchor();
                    }),
                ],
                vec![zenui_view::PlanNode::Text(Read::Static(String::from(
                    "Enter anchor",
                )))],
            );
            // Show 的分支 factory 必须可重复运行；每次从共享槽取一个控制器，
            // 避免把控制器本体移出外层闭包。
            let tooltip_factory = move || {
                let controller = view_controller
                    .borrow()
                    .clone()
                    .expect("the tooltip controller");
                Tooltip::builder()
                    .label("Saves the file")
                    .trigger_label("Save")
                    .controller(controller)
                    .trigger(trigger_content("Save"))
                    .children(move || {
                        view! {
                            root = ::zenui_runtime;
                            <text>"Saves the file"</text>
                        }
                    })
                    .mount()
            };
            Ok(MountPlan::new(vec![
                hide_button,
                show_button,
                enter_button,
                show(shown, tooltip_factory, None),
            ]))
        })
        .expect("mount tooltip");
    let controller = slot.borrow().clone().expect("controller");
    runtime.click_label("Enter anchor").expect("enter");
    assert!(controller.is_pending_open());

    runtime.click_label("Hide").expect("unmount during delay");
    clock.advance(Duration::from_millis(1_000));
    runtime.dispatch_tick().expect("tick after unmount");
    runtime.click_label("Show").expect("remount");
    clock.advance(Duration::from_millis(1_000));
    runtime.dispatch_tick().expect("tick after remount");
    assert!(
        !controller.is_open(),
        "a stale pending timer must not open a remounted tooltip"
    );
    assert!(!controller.is_pending_open());

    // 重新挂载后打开，再在打开状态下卸载：视图不能被旧 signal 留在打开态。
    runtime.click_label("Enter anchor").expect("new hover");
    clock.advance(Duration::from_millis(500));
    runtime.dispatch_tick().expect("open after remount");
    assert!(controller.is_open());
    runtime.click_label("Hide").expect("unmount while open");
    let report = runtime.click_label("Show").expect("remount after open");
    assert!(report.is_ok(), "remount errors: {:?}", report.errors());
    runtime.dispatch_tick().expect("settle the remount");
    assert!(!controller.is_open());
    assert_eq!(
        overlay_open(&runtime),
        Some(false),
        "the remounted view follows the behavior, not the stale open signal"
    );
}
