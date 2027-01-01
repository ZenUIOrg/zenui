//! Popover、Popconfirm 与 Toast 的公共测试宿主场景、指针与 UIA 断言。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui::Modifiers;
use zenui::WindowSpec;
use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::style::Direction;
use zenui::style::vocabulary::{PlacementAlign, PlacementSide, Role};
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::{
    Popconfirm, PopconfirmOptions, Popover, PopoverController, PopoverOpen, PopoverOptions,
    PopoverTrigger, ToastHost, ToastOptions, ToastPlacement, ToastQueue, ToastRequest,
};
use zenui::view::Key;
use zenui_render::LiveRegion;
use zenui_test::{ControlType, TestApp};

fn trigger(text: &'static str) -> impl Fn() -> MountResult<MountPlan> + 'static {
    move || {
        view! {
            <text>{text}</text>
        }
    }
}

fn popover_window(_: WindowCtx) -> MountResult<MountPlan> {
    let controller = PopoverController::new(PopoverOptions::default())?;
    view! {
        <view class="w-full h-full">
            <Popover
                label="Settings"
                trigger_label="Open settings"
                controller={controller}
                trigger={trigger("Open settings")}
            >
                <text aria:label="Panel body">"Panel body"</text>
            </Popover>
            <button aria:label="Behind">"Behind"</button>
        </view>
    }
}

fn arrow_popover_window(_: WindowCtx) -> MountResult<MountPlan> {
    let controller = PopoverController::new(
        PopoverOptions::default()
            .side(PlacementSide::Right)
            .arrow(true),
    )?;
    view! {
        <view class="w-full h-full">
            <Popover
                label="Settings"
                trigger_label="Open settings"
                controller={controller}
                trigger={trigger("Open settings")}
            >
                <text aria:label="Panel body">"Panel body"</text>
            </Popover>
        </view>
    }
}

#[test]
fn the_arrow_stays_on_the_panels_physical_anchor_edge_in_rtl() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), arrow_popover_window)?;
        Ok(())
    })
    .expect("catalog");
    app.host_mut().set_direction(Direction::Rtl);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Open settings").expect("open the popover");

    let (panel_rect, arrow_rect) = {
        let snapshot = win.snapshot().expect("snapshot");
        let panel = snapshot
            .elements()
            .find(|element| element.label() == Some("Settings"))
            .expect("the panel");
        let arrow = snapshot
            .elements()
            .find(|element| element.tag() == "icon")
            .expect("the arrow");
        let scene = win.scene().expect("scene");
        (
            scene.node(panel.id()).expect("panel rect").rect(),
            scene.node(arrow.id()).expect("arrow rect").rect(),
        )
    };
    assert!(
        arrow_rect.x >= panel_rect.x,
        "the arrow stays inside the panel: {arrow_rect:?} vs {panel_rect:?}"
    );
    assert!(
        arrow_rect.x - panel_rect.x < 16.0,
        "the right-side popover keeps its arrow on the physical left edge in RTL: {arrow_rect:?} vs {panel_rect:?}"
    );
}

fn focused_label(win: &mut zenui_test::TestWindow<'_>) -> Option<String> {
    let snapshot = win.snapshot().expect("snapshot");
    let id = snapshot.focus()?;
    snapshot
        .node(id)
        .and_then(|element| element.label().map(str::to_owned))
}

fn overlay_states(win: &mut zenui_test::TestWindow<'_>) -> Vec<bool> {
    win.snapshot()
        .expect("snapshot")
        .elements()
        .filter(|element| element.tag() == "overlay")
        .map(|element| {
            element
                .attr("open")
                .and_then(SnapshotAttr::as_bool)
                .unwrap_or(true)
        })
        .collect()
}

fn overlay_id(win: &mut zenui_test::TestWindow<'_>) -> zenui::presentation::NodeId {
    win.snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("an overlay element")
        .id()
}

#[test]
fn a_popover_places_below_the_trigger_and_spans_the_window_with_its_dismiss_layer() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), popover_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Open settings").expect("open the popover");
    let overlay = overlay_id(&mut win);
    let trigger_node = win
        .snapshot()
        .expect("snapshot")
        .find_label("Open settings")
        .expect("trigger")
        .id();
    let (trigger_rect, overlay_rect, placement) = {
        let scene = win.scene().expect("scene");
        (
            scene.node(trigger_node).expect("trigger rect").rect(),
            scene.node(overlay).expect("overlay rect").rect(),
            scene.placement(overlay).expect("resolved placement"),
        )
    };
    assert_eq!(placement.side(), PlacementSide::Bottom);
    assert_eq!(placement.align(), PlacementAlign::Start);
    assert!(overlay_rect.y >= trigger_rect.bottom());
    assert!(overlay_rect.width > 0.0 && overlay_rect.height > 0.0);

    let dismiss = {
        let snapshot = win.snapshot().expect("snapshot");
        let viewport = win.scene().expect("scene").viewport();
        snapshot
            .elements()
            .find(|element| {
                element.semantics().role() == Some(Role::Spacer)
                    && element.tag() == "view"
                    && win
                        .scene()
                        .ok()
                        .and_then(|scene| scene.node(element.id()))
                        .is_some_and(|node| {
                            let rect = node.rect();
                            (rect.width - viewport.width()).abs() < 0.5
                                && (rect.height - viewport.height()).abs() < 0.5
                        })
            })
            .expect("the dismiss layer covers the window")
            .id()
    };
    let scene = win.scene().expect("scene");
    assert_eq!(scene.node(dismiss).expect("dismiss rect").rect().x, 0.0);
}

#[test]
fn an_outside_press_closes_the_popover_through_the_dismiss_layer() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), popover_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Open settings").expect("open");
    win.pointer_down(10.0, 10.0).expect("outside press");
    win.pointer_up(10.0, 10.0).expect("outside release");
    let open = win
        .snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open").and_then(SnapshotAttr::as_bool));
    assert_eq!(open, Some(false));
}

#[test]
fn the_dismiss_layer_is_above_later_page_content() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), popover_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Open settings").expect("open");
    let behind = {
        let snapshot = win.snapshot().expect("snapshot");
        let id = snapshot.find_label("Behind").expect("behind").id();
        win.scene().expect("scene").node(id).expect("rect").rect()
    };
    win.pointer_down(behind.x + 4.0, behind.y + behind.height / 2.0)
        .expect("outside press over later content");
    win.pointer_up(behind.x + 4.0, behind.y + behind.height / 2.0)
        .expect("outside release");
    let open = win
        .snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open").and_then(SnapshotAttr::as_bool));
    assert_eq!(
        open,
        Some(false),
        "the dismiss layer wins the hit over later siblings"
    );
}

#[test]
fn escape_closes_the_popover_and_returns_focus_to_the_trigger() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), popover_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Open settings").expect("open");
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Settings"),
        "the panel takes initial focus"
    );
    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("escape");
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Open settings"),
        "focus returns to the trigger"
    );
    let open = win
        .snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open").and_then(SnapshotAttr::as_bool));
    assert_eq!(open, Some(false));
}

#[test]
fn a_popover_publishes_expanded_and_controls_semantics() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), popover_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Open settings").expect("open");
    let a11y = win.a11y().expect("accessibility tree");
    let trigger = a11y.find_name("Open settings").expect("trigger node");
    assert_eq!(trigger.control_type(), ControlType::Button);
    assert_eq!(trigger.expanded(), Some(true));
    assert!(
        a11y.iter()
            .any(|node| node.name() == "Settings" && node.control_type() == ControlType::Group),
        "the panel is a named group"
    );
}

fn confirm_window(_: WindowCtx) -> MountResult<MountPlan> {
    let controller = PopoverController::new(PopoverOptions::default())?;
    view! {
        <view class="w-full h-full">
            <Popconfirm
                label="Delete confirmation"
                trigger_label="Delete item"
                message="Delete this item?"
                on_confirm={|| {}}
                controller={controller}
                trigger={trigger("Delete")}
                options={PopconfirmOptions::default()
                    .danger(true)
                    .confirm_label("Confirm delete")}
            />
        </view>
    }
}

#[test]
fn a_popconfirm_focuses_cancel_for_the_danger_variant_and_returns_focus() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), confirm_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Delete item").expect("open the confirm");
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Cancel"),
        "the destructive default focuses the safe action"
    );
    let a11y = win.a11y().expect("accessibility tree");
    let trigger = a11y.find_name("Delete item").expect("trigger");
    assert_eq!(trigger.expanded(), Some(true));
    win.click("Cancel").expect("cancel");
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Delete item"),
        "focus returns to the trigger"
    );
}

#[test]
fn a_popconfirm_points_its_alert_dialog_at_the_message() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), confirm_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Delete item").expect("open the confirm");
    let a11y = win.a11y().expect("accessibility tree");
    let dialog = a11y
        .find_name("Delete confirmation")
        .expect("the alert dialog");
    assert_eq!(dialog.help_text(), Some("Delete this item?"));
}

fn hover_window(_: WindowCtx) -> MountResult<MountPlan> {
    let controller = PopoverController::new(
        PopoverOptions::default().triggers(PopoverTrigger::HOVER | PopoverTrigger::CLICK),
    )?;
    view! {
        <view class="w-full h-full">
            <Popover
                label="Hover panel"
                trigger_label="Hover trigger"
                controller={controller}
                trigger={trigger("Hover me")}
            >
                <text aria:label="Hover body">"Hover body"</text>
            </Popover>
        </view>
    }
}

#[test]
fn hover_triggers_open_and_close_without_flapping_across_the_trigger_panel_boundary() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), hover_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let trigger_rect = {
        let snapshot = win.snapshot().expect("snapshot");
        let trigger = snapshot.find_label("Hover trigger").expect("trigger").id();
        win.scene()
            .expect("scene")
            .node(trigger)
            .expect("rect")
            .rect()
    };
    win.pointer_move(
        trigger_rect.x + trigger_rect.width / 2.0,
        trigger_rect.y + trigger_rect.height / 2.0,
    )
    .expect("hover trigger");
    assert_eq!(overlay_states(&mut win), vec![true]);

    let panel_rect = {
        let overlay = overlay_id(&mut win);
        win.scene()
            .expect("scene")
            .node(overlay)
            .expect("rect")
            .rect()
    };
    win.pointer_move(
        panel_rect.x + panel_rect.width / 2.0,
        panel_rect.y + panel_rect.height / 2.0,
    )
    .expect("move into the panel");
    assert_eq!(
        overlay_states(&mut win),
        vec![true],
        "moving from the trigger into the panel does not close it"
    );

    win.pointer_move(700.0, 600.0).expect("leave");
    assert_eq!(overlay_states(&mut win), vec![false]);
}

fn focus_window(_: WindowCtx) -> MountResult<MountPlan> {
    let controller =
        PopoverController::new(PopoverOptions::default().triggers(PopoverTrigger::FOCUS))?;
    view! {
        <view class="w-full h-full">
            <Popover
                label="Focus panel"
                trigger_label="Focus trigger"
                controller={controller}
                trigger={trigger("Focus me")}
            >
                <text aria:label="Focus body">"Focus body"</text>
            </Popover>
            <button aria:label="Next">"Next"</button>
        </view>
    }
}

#[test]
fn clicking_a_hover_opened_popover_pins_it_until_the_next_click() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), hover_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let trigger_rect = {
        let snapshot = win.snapshot().expect("snapshot");
        let trigger = snapshot.find_label("Hover trigger").expect("trigger").id();
        win.scene()
            .expect("scene")
            .node(trigger)
            .expect("rect")
            .rect()
    };
    win.pointer_move(
        trigger_rect.x + trigger_rect.width / 2.0,
        trigger_rect.y + trigger_rect.height / 2.0,
    )
    .expect("hover trigger");
    assert_eq!(overlay_states(&mut win), vec![true]);
    win.click("Hover trigger").expect("pin the popover");
    assert_eq!(overlay_states(&mut win), vec![true]);
    win.pointer_move(700.0, 600.0).expect("leave");
    assert_eq!(
        overlay_states(&mut win),
        vec![true],
        "a pinned popover ignores hover-out"
    );
    win.click("Hover trigger").expect("unpin");
    assert_eq!(overlay_states(&mut win), vec![false]);
}

#[test]
fn focusing_the_trigger_opens_and_tab_leaves_the_panel_without_trapping() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), focus_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.focus("Focus trigger").expect("focus trigger");
    assert_eq!(overlay_states(&mut win), vec![true]);
    assert_eq!(focused_label(&mut win).as_deref(), Some("Focus panel"));

    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("first tab");
    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("second tab");
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Next"),
        "Tab leaves the non-modal panel"
    );
    assert_eq!(
        overlay_states(&mut win),
        vec![true],
        "leaving focus does not dismiss by default"
    );
}

fn modal_window(_: WindowCtx) -> MountResult<MountPlan> {
    let controller = PopoverController::new(PopoverOptions::default().modal(true))?;
    view! {
        <view class="w-full h-full">
            <Popover
                label="Modal panel"
                trigger_label="Open modal"
                controller={controller}
                trigger={trigger("Modal")}
            >
                <button aria:label="Inside">"Inside"</button>
            </Popover>
            <button aria:label="Next">"Next"</button>
        </view>
    }
}

#[test]
fn a_modal_popover_traps_tab_inside_the_panel_and_restores_focus() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), modal_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let trigger_rect = {
        let snapshot = win.snapshot().expect("snapshot");
        let trigger = snapshot.find_label("Open modal").expect("trigger").id();
        win.scene()
            .expect("scene")
            .node(trigger)
            .expect("rect")
            .rect()
    };
    win.click_at(
        trigger_rect.x + trigger_rect.width / 2.0,
        trigger_rect.y + trigger_rect.height / 2.0,
    )
    .expect("open with a pointer press");
    let a11y = win.a11y().expect("accessibility tree");
    let panel = a11y.find_name("Modal panel").expect("panel");
    assert_eq!(panel.control_type(), ControlType::Pane);
    assert_eq!(panel.modal(), Some(true));

    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab into the panel");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Inside"));
    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab wraps inside the modal scope");
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Inside"),
        "the background is inert, so Tab cannot reach Next"
    );

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("escape");
    assert_eq!(overlay_states(&mut win), vec![false]);
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Open modal"),
        "the modal scope restores the trigger focus"
    );
}

fn nested_window(_: WindowCtx) -> MountResult<MountPlan> {
    let outer = PopoverController::new(PopoverOptions::default())?;
    let inner = PopoverController::child_of(&outer, PopoverOptions::default())?;
    view! {
        <view class="w-full h-full">
            <Popover
                label="Outer panel"
                trigger_label="Open outer"
                controller={outer}
                trigger={trigger("Outer")}
            >
                <Popover
                    label="Inner panel"
                    trigger_label="Open inner"
                    controller={inner}
                    trigger={trigger("Inner")}
                >
                    <text aria:label="Inner body">"Inner body"</text>
                </Popover>
            </Popover>
        </view>
    }
}

#[test]
fn escape_closes_the_innermost_popover_before_the_parent() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), nested_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Open outer").expect("open outer");
    win.click("Open inner").expect("open inner");
    assert_eq!(overlay_states(&mut win), vec![true, true]);
    assert_eq!(focused_label(&mut win).as_deref(), Some("Inner panel"));

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("first escape");
    assert_eq!(overlay_states(&mut win), vec![true, false]);
    assert_eq!(focused_label(&mut win).as_deref(), Some("Open inner"));

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("second escape");
    assert_eq!(overlay_states(&mut win), vec![false, false]);
    assert_eq!(focused_label(&mut win).as_deref(), Some("Open outer"));
}

#[test]
fn reduced_motion_skips_the_popover_enter_animation() {
    let mut app = TestApp::new();
    app.host_mut()
        .set_preferences(zenui_host::SystemPreferences::default().with_reduced_motion(true));
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), popover_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Open settings").expect("open");
    let scene = win.scene().expect("scene");
    assert!(
        !scene.is_animating(),
        "reduced motion presents the final state"
    );
}

fn center_of(win: &mut zenui_test::TestWindow<'_>, label: &str) -> (f32, f32) {
    let snapshot = win.snapshot().expect("snapshot");
    let id = snapshot.find_label(label).expect("labeled node").id();
    let rect = win.scene().expect("scene").node(id).expect("rect").rect();
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

#[test]
fn click_and_focus_popover_opens_on_first_real_pointer_click_and_emits_once() {
    // 1. 非受控 `CLICK | FOCUS`：真实鼠标点击（PointerDown 聚焦 + PointerUp 合成 click）
    //    必须首击打开并只发出一次 `(true, TriggerPress, Mouse)`，二击关闭；键盘 Tab 仍按 TriggerFocus 打开。
    let ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut app = TestApp::new();
    app.declare_windows({
        let ctrl_slot = Rc::clone(&ctrl_slot);
        let events = Rc::clone(&events);
        move |catalog| {
            let ctrl_slot = Rc::clone(&ctrl_slot);
            let events = Rc::clone(&events);
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let recorded = Rc::clone(&events);
                let controller = PopoverController::new(
                    PopoverOptions::default()
                        .triggers(PopoverTrigger::CLICK | PopoverTrigger::FOCUS)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            recorded
                                .borrow_mut()
                                .push((open, details.reason(), details.source()));
                        }),
                )?;
                *ctrl_slot.borrow_mut() = Some(controller.clone());
                view! {
                    <view class="w-full h-full">
                        <button aria:label="BeforeTrigger">"Before"</button>
                        <Popover
                            label="Combo panel"
                            trigger_label="Combo trigger"
                            controller={controller}
                            trigger={trigger("Combo trigger")}
                        >
                            <text aria:label="Combo body">"Combo body"</text>
                        </Popover>
                    </view>
                }
            })?;
            Ok(())
        }
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let controller = ctrl_slot.borrow().clone().expect("controller");

    let (trigger_x, trigger_y) = center_of(&mut win, "Combo trigger");
    win.click_at(trigger_x, trigger_y)
        .expect("first pointer click");
    assert!(
        controller.is_open(),
        "CLICK | FOCUS popover must stay open after the first real pointer click"
    );
    assert_eq!(overlay_states(&mut win), vec![true]);
    assert_eq!(
        *events.borrow(),
        vec![(true, ChangeReason::TriggerPress, ChangeSource::Mouse)],
        "first pointer click on CLICK | FOCUS popover must emit a single TriggerPress open"
    );

    win.click_at(trigger_x, trigger_y)
        .expect("second pointer click");
    assert!(!controller.is_open());
    assert_eq!(overlay_states(&mut win), vec![false]);
    assert_eq!(
        *events.borrow(),
        vec![
            (true, ChangeReason::TriggerPress, ChangeSource::Mouse),
            (false, ChangeReason::TriggerPress, ChangeSource::Mouse),
        ]
    );

    // 键盘 Tab 聚焦触发器仍必须按 `TriggerFocus + Keyboard` 打开。
    events.borrow_mut().clear();
    win.focus("BeforeTrigger").expect("focus before");
    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab to trigger");
    assert!(controller.is_open());
    assert_eq!(
        *events.borrow(),
        vec![(true, ChangeReason::TriggerFocus, ChangeSource::Keyboard)],
        "keyboard focus on CLICK | FOCUS popover must still open with TriggerFocus"
    );

    // 2. 受控 `CLICK | FOCUS`（父级不写回）：一次真实鼠标点击只发一次 `TriggerPress` 提案。
    let controlled_events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut controlled_app = TestApp::new();
    controlled_app
        .declare_windows({
            let events = Rc::clone(&controlled_events);
            move |catalog| {
                let events = Rc::clone(&events);
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let open_sig = signal(false);
                    let recorded = Rc::clone(&events);
                    let controller = PopoverController::new(
                        PopoverOptions::default()
                            .open(PopoverOpen::Controlled(open_sig))
                            .triggers(PopoverTrigger::CLICK | PopoverTrigger::FOCUS)
                            .on_open_change(move |open: bool, details: ChangeDetails| {
                                recorded.borrow_mut().push((
                                    open,
                                    details.reason(),
                                    details.source(),
                                ));
                            }),
                    )?;
                    view! {
                        <view class="w-full h-full">
                            <Popover
                                label="Controlled combo panel"
                                trigger_label="Controlled combo trigger"
                                controller={controller}
                                trigger={trigger("Controlled combo trigger")}
                            >
                                <text>"Body"</text>
                            </Popover>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("controlled catalog");
    let controlled_window = controlled_app.show("main").expect("controlled show");
    let mut controlled_win = controlled_app.window(controlled_window).expect("view");
    let (controlled_x, controlled_y) = center_of(&mut controlled_win, "Controlled combo trigger");
    controlled_win
        .click_at(controlled_x, controlled_y)
        .expect("controlled pointer click");
    assert_eq!(
        *controlled_events.borrow(),
        vec![(true, ChangeReason::TriggerPress, ChangeSource::Mouse)],
        "controlled CLICK | FOCUS popover must not emit duplicate TriggerFocus + TriggerPress proposals"
    );

    // 3. 仅启用 `FOCUS`：真实鼠标点击触发器仍通过指针按下聚焦打开，且抬起不立刻关闭。
    let focus_only_events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut focus_only_app = TestApp::new();
    focus_only_app
        .declare_windows({
            let events = Rc::clone(&focus_only_events);
            move |catalog| {
                let events = Rc::clone(&events);
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let recorded = Rc::clone(&events);
                    let controller = PopoverController::new(
                        PopoverOptions::default()
                            .triggers(PopoverTrigger::FOCUS)
                            .on_open_change(move |open: bool, details: ChangeDetails| {
                                recorded.borrow_mut().push((
                                    open,
                                    details.reason(),
                                    details.source(),
                                ));
                            }),
                    )?;
                    view! {
                        <view class="w-full h-full">
                            <Popover
                                label="Focus only panel"
                                trigger_label="Focus only trigger"
                                controller={controller}
                                trigger={trigger("Focus only trigger")}
                            >
                                <text>"Body"</text>
                            </Popover>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("focus only catalog");
    let focus_only_window = focus_only_app.show("main").expect("focus only show");
    let mut focus_only_win = focus_only_app.window(focus_only_window).expect("view");
    let (focus_x, focus_y) = center_of(&mut focus_only_win, "Focus only trigger");
    focus_only_win
        .click_at(focus_x, focus_y)
        .expect("focus only pointer click");
    assert_eq!(overlay_states(&mut focus_only_win), vec![true]);
    assert_eq!(
        *focus_only_events.borrow(),
        vec![(true, ChangeReason::TriggerFocus, ChangeSource::Mouse)],
        "FOCUS-only popover must still open on pointer focus and stay open on release"
    );
}

#[test]
fn focus_only_popover_canceled_real_pointer_click_emits_once_and_honors_selective_cancel() {
    // 1. 非受控 `FOCUS`-only 选择性取消 `TriggerFocus`：首次真实鼠标点击只发一次 `TriggerFocus`
    //    并保持关闭（不得被同次按压抬起合成的 `TriggerPress` 绕过）；已聚焦状态下再次点击才以 `TriggerPress` 打开。
    let selective_events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut selective_app = TestApp::new();
    selective_app
        .declare_windows({
            let events = Rc::clone(&selective_events);
            move |catalog| {
                let events = Rc::clone(&events);
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let recorded = Rc::clone(&events);
                    let controller = PopoverController::new(
                        PopoverOptions::default()
                            .triggers(PopoverTrigger::FOCUS)
                            .on_open_change(move |open: bool, details: ChangeDetails| {
                                recorded.borrow_mut().push((
                                    open,
                                    details.reason(),
                                    details.source(),
                                ));
                                if details.reason() == ChangeReason::TriggerFocus {
                                    details.cancel();
                                }
                            }),
                    )?;
                    view! {
                        <view class="w-full h-full">
                            <Popover
                                label="Selective focus panel"
                                trigger_label="Selective focus trigger"
                                controller={controller}
                                trigger={trigger("Selective focus trigger")}
                            >
                                <text>"Body"</text>
                            </Popover>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("selective catalog");
    let selective_window = selective_app.show("main").expect("selective show");
    let mut selective_win = selective_app.window(selective_window).expect("view");
    let (selective_x, selective_y) = center_of(&mut selective_win, "Selective focus trigger");

    selective_win
        .click_at(selective_x, selective_y)
        .expect("first real click with selective cancel");
    assert_eq!(
        overlay_states(&mut selective_win),
        vec![false],
        "trailing pointer click must not bypass canceled TriggerFocus on FOCUS-only popover"
    );
    assert_eq!(
        *selective_events.borrow(),
        vec![(true, ChangeReason::TriggerFocus, ChangeSource::Mouse)],
        "first click on canceled FOCUS-only popover must emit TriggerFocus once"
    );

    // 触发器已保持聚焦：第二次真实鼠标点击不会重发 focus，应正常按 TriggerPress 打开。
    selective_win
        .click_at(selective_x, selective_y)
        .expect("second click on already-focused trigger");
    assert_eq!(overlay_states(&mut selective_win), vec![true]);
    assert_eq!(
        *selective_events.borrow(),
        vec![
            (true, ChangeReason::TriggerFocus, ChangeSource::Mouse),
            (true, ChangeReason::TriggerPress, ChangeSource::Mouse),
        ]
    );

    // 2. 受控 `FOCUS`-only 与 `HOVER | FOCUS` 无条件取消：真实点击不得补发 `TriggerPress`。
    for (label, trigger_label, triggers, controlled, expected) in [
        (
            "Controlled focus cancel",
            "Controlled focus cancel trigger",
            PopoverTrigger::FOCUS,
            true,
            vec![(true, ChangeReason::TriggerFocus, ChangeSource::Mouse)],
        ),
        (
            "Hover focus cancel",
            "Hover focus cancel trigger",
            PopoverTrigger::HOVER | PopoverTrigger::FOCUS,
            false,
            vec![
                (true, ChangeReason::TriggerHover, ChangeSource::Mouse),
                (true, ChangeReason::TriggerFocus, ChangeSource::Mouse),
            ],
        ),
    ] {
        let events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
            Rc::new(RefCell::new(Vec::new()));
        let mut app = TestApp::new();
        app.declare_windows({
            let events = Rc::clone(&events);
            move |catalog| {
                let events = Rc::clone(&events);
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let recorded = Rc::clone(&events);
                    let mut options = PopoverOptions::default().triggers(triggers).on_open_change(
                        move |open: bool, details: ChangeDetails| {
                            recorded
                                .borrow_mut()
                                .push((open, details.reason(), details.source()));
                            details.cancel();
                        },
                    );
                    if controlled {
                        let open_sig = signal(false);
                        options = options.open(PopoverOpen::Controlled(open_sig));
                    }
                    let controller = PopoverController::new(options)?;
                    view! {
                        <view class="w-full h-full">
                            <Popover
                                label={label}
                                trigger_label={trigger_label}
                                controller={controller}
                                trigger={trigger(label)}
                            >
                                <text>"Body"</text>
                            </Popover>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("cancel catalog");
        let window = app.show("main").expect("cancel show");
        let mut win = app.window(window).expect("view");
        let (target_x, target_y) = center_of(&mut win, trigger_label);
        win.click_at(target_x, target_y)
            .expect("canceled pointer click");
        assert_eq!(overlay_states(&mut win), vec![false]);
        assert_eq!(
            *events.borrow(),
            expected,
            "canceled real pointer click on {label} must not emit trailing TriggerPress"
        );
    }
}

fn toast_window(queue: ToastQueue) -> impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static {
    move |_| {
        let push = queue.clone();
        let push_other = queue.clone();
        let close_first = queue.clone();
        let host = queue.clone();
        view! {
            <view class="w-full h-full">
                <button aria:label="Push" on:click={move |_| {
                    push.push(ToastRequest::new("Saved"));
                }}>"Push"</button>
                <button aria:label="Push other" on:click={move |_| {
                    push_other.push(ToastRequest::new("Other"));
                }}>"Push other"</button>
                <button aria:label="Close first" on:click={move |_| {
                    if let Some(id) = close_first.visible().first().copied() {
                        close_first.dismiss(id);
                    }
                }}>"Close first"</button>
                <ToastHost controller={host} />
            </view>
        }
    }
}

fn toast_app(max_visible: usize, placement: ToastPlacement) -> (TestApp, ToastQueue) {
    let mut app = TestApp::new();
    let queue = app
        .setup(|| ToastQueue::new(ToastOptions::new(max_visible, placement)))
        .expect("setup")
        .expect("queue");
    let factory_queue = queue.clone();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary(),
            toast_window(factory_queue),
        )?;
        Ok(())
    })
    .expect("catalog");
    (app, queue)
}

#[test]
fn toasts_stack_in_the_requested_corner_and_announce_through_a_live_region() {
    let (mut app, queue) = toast_app(3, ToastPlacement::BottomRight);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    assert!(queue.is_empty());

    win.click("Push").expect("push");
    let overlay = overlay_id(&mut win);
    let placement = win
        .scene()
        .expect("scene")
        .placement(overlay)
        .expect("placement");
    assert_eq!(placement.side(), PlacementSide::Top);
    assert_eq!(placement.align(), PlacementAlign::End);
    let rect = win
        .scene()
        .expect("scene")
        .node(overlay)
        .expect("overlay")
        .rect();
    let viewport = win.scene().expect("scene").viewport();
    assert!(rect.right() <= viewport.width() - 7.0);
    assert!(rect.bottom() <= viewport.height() - 7.0);

    let a11y = win.a11y().expect("accessibility tree");
    let toast = a11y.find_name("Saved").expect("the toast status node");
    assert_eq!(toast.live_region(), Some(LiveRegion::Polite));
    assert_eq!(toast.live_text(), Some("Saved"));

    assert!(win.set_time(Duration::from_secs(5)));
    win.tick().expect("tick");
    assert!(queue.is_empty());
    assert!(
        !win.snapshot()
            .expect("snapshot")
            .elements()
            .any(|element| element.text() == "Saved"),
        "the expired toast left the tree"
    );
}

#[test]
fn rtl_keeps_the_physical_bottom_right_toast_corner() {
    let mut app = TestApp::new();
    app.host_mut().set_direction(Direction::Rtl);
    let queue = app
        .setup(|| {
            ToastQueue::new(
                ToastOptions::new(1, ToastPlacement::BottomRight).direction(Direction::Rtl),
            )
        })
        .expect("setup")
        .expect("queue");
    let factory_queue = queue.clone();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary(),
            toast_window(factory_queue),
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Push").expect("push");

    let overlay = overlay_id(&mut win);
    let (rect, viewport_width) = {
        let scene = win.scene().expect("scene");
        (
            scene.node(overlay).expect("overlay").rect(),
            scene.viewport().width(),
        )
    };
    assert!(
        rect.x > viewport_width / 2.0,
        "the bottom-right corner stays on the physical right in RTL: {rect:?}"
    );
}

#[test]
fn hovering_a_toast_pauses_its_timer_and_releasing_resumes_the_remainder() {
    let (mut app, queue) = toast_app(3, ToastPlacement::BottomRight);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Push").expect("push");

    let (x, y) = {
        let snapshot = win.snapshot().expect("snapshot");
        let status = snapshot
            .elements()
            .find(|element| element.semantics().role() == Some(Role::Status))
            .expect("toast status");
        let scene = win.scene().expect("scene");
        let rect = scene.node(status.id()).expect("toast rect").rect();
        (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    };
    assert!(win.set_time(Duration::from_secs(3)));
    win.tick().expect("tick");
    win.pointer_move(x, y).expect("hover the toast");
    assert!(win.set_time(Duration::from_secs(30)));
    win.tick().expect("tick");
    assert!(!queue.is_empty(), "hover pauses the expiry");
    assert_eq!(queue.is_paused(queue.visible()[0]), Some(true));

    win.pointer_move(10.0, 10.0).expect("leave the toast");
    assert!(win.set_time(Duration::from_secs(32)));
    win.tick().expect("tick");
    assert!(queue.is_empty(), "the remaining two seconds elapsed");
}

#[test]
fn hiding_the_window_closes_live_toasts_and_cancels_their_timers() {
    let (mut app, queue) = toast_app(3, ToastPlacement::BottomRight);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Push").expect("push");
    assert_eq!(queue.len(), 1);

    win.hide().expect("hide the window");
    // 窗口隐藏事实关闭可见 lane、丢弃排队项并取消计时器；显示后旧计时器
    // 不会把已经关闭的 toast 重新带回。
    assert_eq!(
        queue.len(),
        0,
        "a hidden window closes its live toasts instead of suspending them"
    );
    assert!(win.set_time(Duration::from_secs(10)));
    win.tick().expect("tick while hidden");
    assert_eq!(queue.len(), 0, "the canceled timer must not revive a toast");

    win.show().expect("show the window again");
    win.tick().expect("tick after showing");
    assert!(
        queue.is_empty(),
        "showing the window does not restore lifecycle-closed toasts"
    );
}

#[test]
fn closing_the_window_drops_visible_and_queued_toasts() {
    let (mut app, queue) = toast_app(1, ToastPlacement::BottomRight);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Push").expect("push");
    win.click("Push other").expect("queue another");
    assert_eq!(queue.len(), 2, "one visible and one queued toast");
    assert!(!queue.is_empty());

    win.close_now().expect("close the window");
    assert!(
        queue.is_empty(),
        "WindowClosed reaches the toast lane before the tree is released"
    );
}

#[test]
fn closing_one_toast_keeps_the_remaining_live_region_identity() {
    let (mut app, queue) = toast_app(3, ToastPlacement::BottomRight);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Push").expect("first");
    win.click("Push other").expect("second");
    assert_eq!(queue.len(), 2);

    let before = win
        .a11y()
        .expect("accessibility tree")
        .find_name("Other")
        .expect("the second live region")
        .node_id()
        .expect("runtime node id");
    win.click("Close first").expect("close first");
    let after = win
        .a11y()
        .expect("accessibility tree")
        .find_name("Other")
        .expect("the surviving live region")
        .node_id()
        .expect("runtime node id");
    assert_eq!(
        before, after,
        "the surviving toast keeps its identity, so its text is not announced twice"
    );
    assert_eq!(queue.len(), 1);
}

#[test]
fn reduced_motion_skips_the_toast_enter_animation() {
    let (mut app, _queue) = toast_app(3, ToastPlacement::BottomRight);
    app.host_mut()
        .set_preferences(zenui_host::SystemPreferences::default().with_reduced_motion(true));
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Push").expect("push");
    let scene = win.scene().expect("scene");
    assert!(
        !scene.is_animating(),
        "reduced motion presents the final state"
    );
}
