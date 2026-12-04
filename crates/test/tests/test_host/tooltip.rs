//! Tooltip 与 HoverCard 的公共测试宿主场景：真实指针、延迟、UIA 与箭头。
//!
//! 挂载、输入、假时钟、场景与辅助功能树都来自公共测试宿主；组件只经
//! `zenui::ui` 的规范路径创建。

#![allow(unused_braces)]

use std::time::Duration;

use zenui::WindowSpec;
use zenui::prelude::*;
use zenui::style::vocabulary::PlacementSide;
use zenui::ui::{
    HoverCard, ScrollView, ScrollViewOptions, Tooltip, TooltipController, TooltipOptions,
};
use zenui_render::ScrollOffset;
use zenui_test::{ControlType, TestApp};

fn trigger(text: &'static str) -> impl Fn() -> MountResult<MountPlan> + 'static {
    move || {
        view! {
            <text>{text}</text>
        }
    }
}

fn tooltip_window(_: WindowCtx) -> MountResult<MountPlan> {
    let tip = TooltipController::new(TooltipOptions::default())?;
    let card = TooltipController::new(TooltipOptions::hover_card())?;
    let locked = TooltipController::new(TooltipOptions::default().disabled(true))?;
    view! {
        <view class="flex-col gap-2 p-2">
            <Tooltip
                label="Saves the file"
                trigger_label="Save"
                controller={tip}
                trigger={trigger("Save")}
            >
                <text>"Saves the file"</text>
            </Tooltip>
            <HoverCard
                label="Account details"
                trigger_label="Account"
                controller={card}
                trigger={trigger("Account")}
            >
                <view class="flex-col gap-1">
                    <text>"Ada Lovelace"</text>
                    <button aria:label="Open settings">"Open settings"</button>
                </view>
            </HoverCard>
            <Tooltip
                label="Never opens"
                trigger_label="Locked"
                controller={locked}
                trigger={trigger("Locked")}
            >
                <text>"Never opens"</text>
            </Tooltip>
            <button aria:label="Elsewhere">"Elsewhere"</button>
        </view>
    }
}

fn scene_center(win: &mut zenui_test::TestWindow<'_>, label: &str) -> (f32, f32) {
    let id = win
        .snapshot()
        .expect("snapshot")
        .find_label(label)
        .expect("the labelled element")
        .id();
    let rect = win
        .scene()
        .expect("scene")
        .node(id)
        .expect("geometry")
        .rect();
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn placed_overlay(win: &mut zenui_test::TestWindow<'_>) -> Option<zenui::presentation::NodeId> {
    win.scene().ok().and_then(|scene| {
        scene
            .elements()
            .iter()
            .find(|element| element.tag() == "overlay" && element.placement().is_some())
            .map(zenui_render::SceneElement::id)
    })
}

fn tooltip_visible(win: &mut zenui_test::TestWindow<'_>, name: &str) -> bool {
    win.a11y()
        .expect("accessibility")
        .find_name(name)
        .is_some_and(|node| node.control_type() == ControlType::ToolTip)
}

#[test]
fn hovering_opens_after_the_delay_with_tooltip_help_text_and_leaving_closes() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            tooltip_window,
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    assert!(!tooltip_visible(&mut win, "Saves the file"));
    let (x, y) = scene_center(&mut win, "Save");
    win.pointer_move(x, y).expect("hover the trigger");
    win.advance_time(Duration::from_millis(499));
    win.tick().expect("tick before the delay");
    assert!(
        !tooltip_visible(&mut win, "Saves the file"),
        "the tooltip waits for the full open delay"
    );
    assert_eq!(
        win.a11y()
            .expect("accessibility")
            .find_name("Save")
            .and_then(|node| node.help_text()),
        None,
        "a closed description target supplies no HelpText"
    );

    win.advance_time(Duration::from_millis(1));
    win.tick().expect("tick at the delay");
    assert!(tooltip_visible(&mut win, "Saves the file"));
    assert_eq!(
        win.a11y()
            .expect("accessibility")
            .find_name("Save")
            .and_then(|node| node.help_text()),
        Some("Saves the file"),
        "described-by projects the open tooltip as HelpText"
    );
    let overlay = placed_overlay(&mut win).expect("the open tooltip is placed");
    assert!(
        win.scene()
            .expect("scene")
            .overlay_arrow(overlay, 8.0)
            .is_some(),
        "the anchored tooltip derives an arrow from the resolved placement"
    );

    win.pointer_move(300.0, 220.0).expect("leave the trigger");
    assert!(!tooltip_visible(&mut win, "Saves the file"));
    assert_eq!(
        win.a11y()
            .expect("accessibility")
            .find_name("Save")
            .and_then(|node| node.help_text()),
        None
    );
    assert!(
        placed_overlay(&mut win).is_none(),
        "the closed overlay subtree leaves the scene"
    );
}

#[test]
fn escape_closes_the_tooltip_from_the_focused_trigger() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            tooltip_window,
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let trigger = win
        .snapshot()
        .expect("snapshot")
        .find_label("Save")
        .expect("trigger")
        .id();
    win.focus("Save").expect("focus the trigger");
    win.advance_time(Duration::from_millis(500));
    win.tick().expect("open on focus");
    assert!(tooltip_visible(&mut win, "Saves the file"));
    assert_eq!(
        win.snapshot().expect("snapshot").focus(),
        Some(trigger),
        "focus stays on the trigger; the tooltip never takes it"
    );

    win.key(Key::Escape, Modifiers::default()).expect("escape");
    assert!(!tooltip_visible(&mut win, "Saves the file"));
    assert!(placed_overlay(&mut win).is_none());
}

#[test]
fn hover_card_grace_keeps_it_open_when_the_pointer_reaches_the_content() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            tooltip_window,
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let (x, y) = scene_center(&mut win, "Account");
    win.pointer_move(x, y).expect("hover the trigger");
    win.advance_time(Duration::from_millis(500));
    win.tick().expect("open the card");
    assert!(tooltip_visible(&mut win, "Account details"));

    let overlay = placed_overlay(&mut win).expect("the card is placed");
    let content_point = {
        let rect = win
            .scene()
            .expect("scene")
            .node(overlay)
            .expect("geometry")
            .rect();
        (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    };

    // 离开锚点到页面：记录 150 毫秒宽限；在到期前进入内容取消关闭。
    win.pointer_move(5.0, 5.0).expect("leave the trigger");
    win.advance_time(Duration::from_millis(100));
    win.tick().expect("tick inside the grace");
    assert!(tooltip_visible(&mut win, "Account details"));
    win.pointer_move(content_point.0, content_point.1)
        .expect("enter the content");
    assert!(tooltip_visible(&mut win, "Account details"));
    win.advance_time(Duration::from_millis(1_000));
    win.tick().expect("tick well past the grace");
    assert!(
        tooltip_visible(&mut win, "Account details"),
        "pointer intent inside the content keeps the hover card open"
    );

    // 点击内容控件不关闭卡片。
    let (bx, by) = scene_center(&mut win, "Open settings");
    win.click_at(bx, by).expect("click inside the content");
    assert!(tooltip_visible(&mut win, "Account details"));

    // 离开内容后重新开始完整宽限。
    win.pointer_move(5.0, 5.0).expect("leave the content");
    win.advance_time(Duration::from_millis(149));
    win.tick().expect("tick before the grace");
    assert!(tooltip_visible(&mut win, "Account details"));
    win.advance_time(Duration::from_millis(1));
    win.tick().expect("tick at the grace");
    assert!(!tooltip_visible(&mut win, "Account details"));
}

#[test]
fn a_disabled_trigger_ignores_the_pointer() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            tooltip_window,
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let (x, y) = scene_center(&mut win, "Locked");
    win.pointer_move(x, y).expect("hover the disabled trigger");
    win.advance_time(Duration::from_millis(2_000));
    win.tick().expect("tick past the delay");
    assert!(!tooltip_visible(&mut win, "Never opens"));
    assert!(placed_overlay(&mut win).is_none());
}

fn flipping_window(_: WindowCtx) -> MountResult<MountPlan> {
    let top = TooltipController::new(TooltipOptions::default().side(PlacementSide::Top))?;
    let bottom = TooltipController::new(TooltipOptions::default().side(PlacementSide::Bottom))?;
    let left = TooltipController::new(TooltipOptions::default().side(PlacementSide::Left))?;
    let right = TooltipController::new(TooltipOptions::default().side(PlacementSide::Right))?;
    view! {
        <view class="relative">
            <view class="absolute top-0 left-20">
                <Tooltip
                    label="Tip top"
                    trigger_label="Top"
                    controller={top}
                    trigger={trigger("Top")}
                >
                    <text>"Tip top"</text>
                </Tooltip>
            </view>
            <view class="absolute bottom-0 left-20">
                <Tooltip
                    label="Tip bottom"
                    trigger_label="Bottom"
                    controller={bottom}
                    trigger={trigger("Bottom")}
                >
                    <text>"Tip bottom"</text>
                </Tooltip>
            </view>
            <view class="absolute left-0 top-20">
                <Tooltip
                    label="Tip left"
                    trigger_label="Left"
                    controller={left}
                    trigger={trigger("Left")}
                >
                    <text>"Tip left"</text>
                </Tooltip>
            </view>
            <view class="absolute right-0 top-20">
                <Tooltip
                    label="Tip right"
                    trigger_label="Right"
                    controller={right}
                    trigger={trigger("Right")}
                >
                    <text>"Tip right"</text>
                </Tooltip>
            </view>
        </view>
    }
}

#[test]
fn four_sides_flip_at_the_viewport_edges_and_the_arrow_follows_the_resolved_side() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            flipping_window,
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    for (requested, resolved, label, name) in [
        (PlacementSide::Top, PlacementSide::Bottom, "Top", "Tip top"),
        (
            PlacementSide::Bottom,
            PlacementSide::Top,
            "Bottom",
            "Tip bottom",
        ),
        (
            PlacementSide::Left,
            PlacementSide::Right,
            "Left",
            "Tip left",
        ),
        (
            PlacementSide::Right,
            PlacementSide::Left,
            "Right",
            "Tip right",
        ),
    ] {
        win.focus(label).expect("focus the edge trigger");
        win.advance_time(Duration::from_millis(500));
        win.tick().expect("open the tooltip");
        assert!(tooltip_visible(&mut win, name), "{name} is open");

        let overlay = placed_overlay(&mut win).expect("the tooltip is placed");
        let scene = win.scene().expect("scene");
        let placement = scene.placement(overlay).expect("resolved placement");
        let rect = scene.node(overlay).expect("geometry").rect();
        assert_eq!(
            placement.side(),
            resolved,
            "{requested:?} flips at the edge"
        );
        assert!(placement.flipped(), "the placement reports the flip");
        let arrow = scene.overlay_arrow(overlay, 8.0).expect("arrow geometry");
        assert_eq!(
            arrow.side(),
            resolved,
            "the arrow follows the resolved side, not the request"
        );
        match resolved {
            PlacementSide::Bottom => assert_eq!(arrow.center().y, rect.y),
            PlacementSide::Top => assert_eq!(arrow.center().y, rect.bottom()),
            PlacementSide::Right => assert_eq!(arrow.center().x, rect.x),
            PlacementSide::Left => assert_eq!(arrow.center().x, rect.right()),
        }
    }
}

fn scrolling_window(_: WindowCtx) -> MountResult<MountPlan> {
    let tip = TooltipController::new(TooltipOptions::default())?;
    view! {
        <view class="w-full h-full">
            <ScrollView
                label="Scroller"
                options={ScrollViewOptions::default().max_height(px(120.0))}
            >
                <view style:height={once(px(20.0))} />
                <Tooltip
                    label="Saves the file"
                    trigger_label="Save"
                    controller={tip}
                    trigger={trigger("Save")}
                >
                    <text>"Saves the file"</text>
                </Tooltip>
                <view style:height={once(px(400.0))} />
            </ScrollView>
        </view>
    }
}

#[test]
fn scrolling_the_anchor_out_of_its_clip_closes_the_tooltip() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            scrolling_window,
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.focus("Save").expect("focus the trigger");
    win.advance_time(Duration::from_millis(500));
    win.tick().expect("open the tooltip");
    assert!(tooltip_visible(&mut win, "Saves the file"));

    let scroller = win
        .snapshot()
        .expect("snapshot")
        .find_label("Scroller")
        .expect("the scroll viewport")
        .id();
    win.scroll_container_to(scroller, ScrollOffset::new(0, 120))
        .expect("scroll the anchor out of the clip");
    assert!(
        !tooltip_visible(&mut win, "Saves the file"),
        "the anchor fact closes the tooltip"
    );
    assert!(placed_overlay(&mut win).is_none());

    // 可见事实只更新重开前提；滚回后新的悬停意图可以重新打开。
    win.scroll_container_to(scroller, ScrollOffset::new(0, 0))
        .expect("scroll the anchor back");
    assert!(!tooltip_visible(&mut win, "Saves the file"));
    let (x, y) = scene_center(&mut win, "Save");
    win.pointer_move(x, y).expect("hover the restored anchor");
    win.advance_time(Duration::from_millis(500));
    win.tick().expect("open after the anchor is visible");
    assert!(
        tooltip_visible(&mut win, "Saves the file"),
        "a new hover reopens once the anchor is visible again"
    );
}

#[test]
fn hiding_the_window_closes_the_tooltip_and_showing_does_not_reopen_it() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            tooltip_window,
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.focus("Save").expect("focus the trigger");
    win.advance_time(Duration::from_millis(500));
    win.tick().expect("open the tooltip");
    assert!(tooltip_visible(&mut win, "Saves the file"));

    win.hide().expect("hide the window");
    win.show().expect("show the window");
    win.tick().expect("settle after showing");
    assert!(
        !tooltip_visible(&mut win, "Saves the file"),
        "WindowHidden closes the tooltip and show is not a new open intent"
    );
    assert!(placed_overlay(&mut win).is_none());
}

#[test]
fn closed_tooltip_content_is_not_in_the_tab_order() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            tooltip_window,
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    fn focused_label(win: &mut zenui_test::TestWindow<'_>) -> Option<String> {
        let snapshot = win.snapshot().expect("snapshot");
        snapshot.focus().and_then(|node| {
            snapshot
                .elements()
                .find(|element| element.id() == node)
                .and_then(|element| element.label().map(str::to_owned))
        })
    }

    win.focus("Save").expect("focus the first trigger");
    win.key(Key::Tab, Modifiers::default()).expect("tab once");
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Account"),
        "Tab moves to the next trigger"
    );
    win.key(Key::Tab, Modifiers::default()).expect("tab twice");
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Elsewhere"),
        "the closed hover card content and the disabled trigger are skipped in the tab order"
    );

    // 打开后同一批内容控件重新进入 Tab 顺序；tooltip 不困住焦点。
    win.focus("Account").expect("focus the card trigger");
    win.advance_time(Duration::from_millis(500));
    win.tick().expect("open the hover card");
    assert!(tooltip_visible(&mut win, "Account details"));
    win.key(Key::Tab, Modifiers::default())
        .expect("tab into the open content");
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Open settings"),
        "open content controls are reachable in the normal tab order"
    );
}
