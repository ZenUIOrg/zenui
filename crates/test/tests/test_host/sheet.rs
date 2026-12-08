//! Sheet 与 Drawer 的公共测试宿主：几何、焦点、指针、动效与 UIA 断言。

#![allow(unused_braces)]

use zenui::Modifiers;
use zenui::WindowSpec;
use zenui::prelude::*;
use zenui::presentation::{NodeId, PresentationSnapshot, SnapshotAttr, SnapshotState};
use zenui::ui::{
    AlertDialog, AlertDialogOptions, DialogController, DialogOptions, Drawer, Sheet,
    SheetController, SheetOpen, SheetOptions, SheetSide,
};
use zenui::view::Key;
use zenui_render::{Point, Rect};
use zenui_test::{ControlType, TestApp};

fn declare(factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static) -> TestApp {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), factory)?;
        Ok(())
    })
    .expect("catalog");
    app
}

fn focused_label(win: &mut zenui_test::TestWindow<'_>) -> Option<String> {
    let snapshot = win.snapshot().expect("snapshot");
    let id = snapshot.focus()?;
    snapshot
        .node(id)
        .and_then(|element| element.label().map(str::to_owned))
}

fn panel(snapshot: &PresentationSnapshot) -> NodeId {
    snapshot
        .elements()
        .find(|element| element.attr("slide-from").is_some())
        .expect("the sheet panel")
        .id()
}

fn overlay_open(win: &mut zenui_test::TestWindow<'_>) -> Option<bool> {
    win.snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

fn sheet_window_for(side: SheetSide) -> impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static {
    move |_| {
        let sheet =
            SheetController::new(SheetOptions::default().side(side).size(Length::px(240.0)))?;
        let open = sheet.clone();
        let cancel = sheet.clone();
        view! {
            <view class="w-full h-full">
                <button aria:label="Open sheet" on:click={move || open.open()}>"Open sheet"</button>
                <button aria:label="Behind" on:click={move || {}}>"Behind"</button>
                <Sheet
                    title="Filters"
                    description="The modal scope blocks the background."
                    controller={sheet}
                >
                    <button aria:label="Cancel" on:click={move || cancel.close()}>"Cancel"</button>
                    <button aria:label="Apply" on:click={move || {}}>"Apply"</button>
                </Sheet>
            </view>
        }
    }
}

fn drawer_window(_: WindowCtx) -> MountResult<MountPlan> {
    let drawer = SheetController::new(
        SheetOptions::drawer()
            .side(SheetSide::End)
            .size(Length::px(220.0)),
    )?;
    let open = drawer.clone();
    let close = drawer.clone();
    view! {
        <view class="w-full h-full">
            <button aria:label="Open drawer" on:click={move || open.open()}>"Open drawer"</button>
            <button aria:label="Behind" on:click={move || {}}>"Behind"</button>
            <Drawer
                title="Navigation"
                description="The page stays interactive beside the drawer."
                controller={drawer}
            >
                <button aria:label="Close drawer" on:click={move || close.close()}>"Close"</button>
            </Drawer>
        </view>
    }
}

fn outside_dismiss_drawer_window(_: WindowCtx) -> MountResult<MountPlan> {
    let drawer = SheetController::new(
        SheetOptions::drawer()
            .side(SheetSide::End)
            .size(Length::px(220.0))
            .outside_press_dismiss(true),
    )?;
    let open = drawer.clone();
    view! {
        <view class="w-full h-full">
            <button aria:label="Open drawer" on:click={move || open.open()}>"Open drawer"</button>
            <Drawer title="Navigation" description="" controller={drawer}>
                <text>"Links"</text>
            </Drawer>
        </view>
    }
}

fn removable_trigger_window(_: WindowCtx) -> MountResult<MountPlan> {
    let sheet = SheetController::new(SheetOptions::default().size(Length::px(240.0)))?;
    let open = sheet.clone();
    let present = signal(true);
    let hide = present;
    view! {
        <view class="w-full h-full">
            <Show when={present} fallback={move || view! { <text>"trigger removed"</text> }}>
                <button aria:label="Focus me" on:click={move || {}}>"Focus me"</button>
            </Show>
            <button aria:label="Open sheet" on:click={move || open.open()}>"Open sheet"</button>
            <Sheet title="Filters" description="" controller={sheet}>
                <button aria:label="Remove trigger" on:click={move || hide.set(false)}>
                    "Remove trigger"
                </button>
            </Sheet>
        </view>
    }
}

fn nested_sheet_window(_: WindowCtx) -> MountResult<MountPlan> {
    let sheet = SheetController::new(SheetOptions::default().size(Length::px(240.0)))?;
    let open_sheet = sheet.clone();
    let cancel_sheet = sheet.clone();
    let alert = DialogController::new(DialogOptions::default())?;
    let open_alert = alert.clone();
    view! {
        <view class="w-full h-full">
            <button aria:label="Open sheet" on:click={move || open_sheet.open()}>"Open sheet"</button>
            <Sheet
                title="Filters"
                description=""
                controller={sheet}
            >
                <button aria:label="Cancel" on:click={move || cancel_sheet.close()}>"Cancel"</button>
                <button aria:label="Delete file" on:click={move || open_alert.open()}>"Delete…"</button>
            </Sheet>
            <AlertDialog
                title="Delete this file?"
                message="This cannot be undone."
                on_confirm={move || {}}
                controller={alert}
                options={AlertDialogOptions::default()
                    .danger(true)
                    .confirm_label("Delete")
                    .cancel_label("Keep file")}
            />
        </view>
    }
}

#[test]
fn a_sheet_anchors_to_each_edge_and_respects_rtl_logical_edges() {
    for (side, expected) in [
        (SheetSide::Left, 0.0),
        (SheetSide::Right, 660.0),
        (SheetSide::Start, 0.0),
        (SheetSide::End, 660.0),
    ] {
        let mut app = declare(sheet_window_for(side));
        let window = app.show("main").expect("show");
        let mut win = app.window(window).expect("view");
        win.click("Open sheet").expect("open");
        let (panel_rect, viewport) = {
            let snapshot = win.snapshot().expect("snapshot");
            let scene = win.scene().expect("scene");
            (
                scene.node(panel(&snapshot)).expect("panel rect").rect(),
                scene.viewport(),
            )
        };
        assert_eq!(panel_rect.width, 240.0, "{side:?}");
        assert_eq!(panel_rect.height, viewport.height(), "{side:?}");
        assert_eq!(panel_rect.y, 0.0, "{side:?}");
        assert!(
            (panel_rect.x - if side.is_vertical() { expected } else { 0.0 }).abs() < 0.5,
            "{side:?} panel x {} (expected {expected})",
            panel_rect.x
        );
    }

    for side in [SheetSide::Top, SheetSide::Bottom] {
        let mut app = declare(sheet_window_for(side));
        let window = app.show("main").expect("show");
        let mut win = app.window(window).expect("view");
        win.click("Open sheet").expect("open");
        let (panel_rect, viewport) = {
            let snapshot = win.snapshot().expect("snapshot");
            let scene = win.scene().expect("scene");
            (
                scene.node(panel(&snapshot)).expect("panel rect").rect(),
                scene.viewport(),
            )
        };
        assert_eq!(panel_rect.width, viewport.width(), "{side:?}");
        assert_eq!(panel_rect.height, 240.0, "{side:?}");
        assert_eq!(panel_rect.x, 0.0, "{side:?}");
        let expected = if matches!(side, SheetSide::Top) {
            0.0
        } else {
            viewport.height() - 240.0
        };
        assert!((panel_rect.y - expected).abs() < 0.5, "{side:?}");
    }

    // RTL: Start is the right edge, End is the left edge.
    for (side, expected) in [(SheetSide::Start, 660.0), (SheetSide::End, 0.0)] {
        let mut app = declare(sheet_window_for(side));
        app.host_mut().set_direction(zenui::style::Direction::Rtl);
        let window = app.show("main").expect("show");
        let mut win = app.window(window).expect("view");
        win.click("Open sheet").expect("open");
        let panel_rect = {
            let snapshot = win.snapshot().expect("snapshot");
            let scene = win.scene().expect("scene");
            scene.node(panel(&snapshot)).expect("panel rect").rect()
        };
        assert!(
            (panel_rect.x - expected).abs() < 0.5,
            "RTL {side:?} panel x {} (expected {expected})",
            panel_rect.x
        );
    }
}

#[test]
fn a_modal_sheet_traps_tab_restores_focus_and_inerts_the_background() {
    let mut app = declare(sheet_window_for(SheetSide::End));
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Open sheet").expect("focus the trigger");
    win.click("Open sheet").expect("open");

    let panel_id = {
        let snapshot = win.snapshot().expect("snapshot");
        panel(&snapshot)
    };
    assert_eq!(win.snapshot().expect("snapshot").focus(), Some(panel_id));
    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Cancel"));
    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Apply"));
    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab wraps");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Cancel"));

    let error = win
        .click("Behind")
        .expect_err("the background must be inert");
    assert!(
        format!("{error}").contains("inert"),
        "unexpected error: {error}"
    );

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("escape");
    assert_eq!(overlay_open(&mut win), Some(false));
    assert_eq!(focused_label(&mut win).as_deref(), Some("Open sheet"));
}

#[test]
fn the_backdrop_closes_a_sheet_but_the_alert_dialog_backdrop_does_not() {
    let mut app = declare(sheet_window_for(SheetSide::End));
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Open sheet").expect("open");
    win.pointer_down(4.0, 4.0).expect("backdrop press");
    win.pointer_up(4.0, 4.0).expect("backdrop release");
    assert_eq!(overlay_open(&mut win), Some(false));

    let mut app = declare(nested_sheet_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Open sheet").expect("focus the trigger");
    win.click("Open sheet").expect("open the sheet");
    win.focus("Delete file").expect("focus the sheet action");
    win.click("Delete file")
        .expect("open the alert over the sheet");
    win.pointer_down(4.0, 4.0).expect("alert backdrop press");
    win.pointer_up(4.0, 4.0).expect("alert backdrop release");
    let overlay_states = win
        .snapshot()
        .expect("snapshot")
        .elements()
        .filter(|element| element.tag() == "overlay")
        .filter_map(|element| element.attr("open").and_then(SnapshotAttr::as_bool))
        .collect::<Vec<_>>();
    assert_eq!(
        overlay_states,
        vec![true, true],
        "the alert dialog ignores the backdrop and the sheet below stays open"
    );
}

#[test]
fn a_removed_trigger_does_not_break_focus_restoration() {
    let mut app = declare(removable_trigger_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Focus me").expect("focus the trigger");
    win.click("Open sheet").expect("open");
    win.click("Remove trigger").expect("remove the trigger");
    assert!(
        win.snapshot()
            .expect("snapshot")
            .find_label("Focus me")
            .is_none(),
        "the focus target is unmounted while the sheet is open"
    );

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("escape");
    assert_eq!(overlay_open(&mut win), Some(false));
    assert_ne!(
        focused_label(&mut win).as_deref(),
        Some("Focus me"),
        "focus is not restored to a removed identity or a reused slot"
    );
}

#[test]
fn a_nested_alert_dialog_pops_before_the_sheet() {
    let mut app = declare(nested_sheet_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Open sheet").expect("focus the trigger");
    win.click("Open sheet").expect("open the sheet");
    win.focus("Delete file").expect("focus the sheet action");
    win.click("Delete file").expect("open the alert");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Keep file"));

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("first escape");
    let states = win
        .snapshot()
        .expect("snapshot")
        .elements()
        .filter(|element| element.tag() == "overlay")
        .filter_map(|element| element.attr("open").and_then(SnapshotAttr::as_bool))
        .collect::<Vec<_>>();
    assert_eq!(states, vec![true, false], "the alert closes first");
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Delete file"),
        "the alert restores focus inside the sheet"
    );

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("second escape");
    assert_eq!(overlay_open(&mut win), Some(false));
    assert_eq!(focused_label(&mut win).as_deref(), Some("Open sheet"));
}

#[test]
fn a_non_modal_drawer_leaves_the_page_interactive_and_never_traps_focus() {
    let mut app = declare(drawer_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Open drawer").expect("focus the trigger");
    win.click("Open drawer").expect("open");

    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Open drawer"),
        "a non-modal drawer does not steal focus"
    );

    // 面板之外的指针命中继续落到页面：点击 Behind 的成功就是证据。
    let behind = {
        let snapshot = win.snapshot().expect("snapshot");
        let scene = win.scene().expect("scene");
        let id = snapshot.find_label("Behind").expect("behind").id();
        (scene.node(id).expect("behind rect").rect(), id)
    };
    assert_eq!(
        win.scene().expect("scene").hit_test(beam_center(behind.0)),
        Some(behind.1),
        "the transparent frame does not capture the page"
    );
    win.click("Behind").expect("the page stays interactive");

    // Tab 顺序包含页面与抽屉内容，没有作用域。
    let mut seen = Vec::new();
    for _ in 0..6 {
        win.key(Key::Tab, Modifiers::new(false, false, false, false))
            .expect("tab");
        seen.push(focused_label(&mut win));
    }
    assert!(
        seen.iter().any(|label| label.as_deref() == Some("Behind")),
        "the page stays in the tab order: {seen:?}"
    );
    assert!(
        seen.iter()
            .any(|label| label.as_deref() == Some("Close drawer")),
        "the drawer stays in the tab order: {seen:?}"
    );

    // Escape 只有在焦点位于抽屉子树内时才关闭。
    win.focus("Behind").expect("focus the page");
    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("page escape");
    assert_eq!(overlay_open(&mut win), Some(true));

    win.focus("Close drawer").expect("focus the drawer");
    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("drawer escape");
    assert_eq!(overlay_open(&mut win), Some(false));
}

fn beam_center(rect: Rect) -> Point {
    Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

#[test]
fn an_explicit_outside_press_dismisses_a_non_modal_drawer() {
    let mut app = declare(outside_dismiss_drawer_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Open drawer").expect("open");
    assert_eq!(overlay_open(&mut win), Some(true));
    win.pointer_down(4.0, 4.0).expect("outside press");
    win.pointer_up(4.0, 4.0).expect("outside release");
    assert_eq!(overlay_open(&mut win), Some(false));
}

#[test]
fn a_sheet_publishes_dialog_uia_semantics_and_hides_closed_content() {
    let mut app = declare(sheet_window_for(SheetSide::End));
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let a11y = win.a11y().expect("accessibility tree");
    assert!(
        a11y.find_name("Filters").is_none(),
        "closed sheet content is not published"
    );

    win.click("Open sheet").expect("open");
    let a11y = win.a11y().expect("accessibility tree");
    let dialog = a11y.find_name("Filters").expect("sheet node");
    assert_eq!(dialog.control_type(), ControlType::Pane);
    assert_eq!(dialog.modal(), Some(true));
    assert_eq!(
        dialog.help_text(),
        Some("The modal scope blocks the background.")
    );

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("escape");
    let a11y = win.a11y().expect("accessibility tree");
    assert!(
        a11y.find_name("Filters").is_none(),
        "the closing sheet leaves the tree before its exit animation ends"
    );
}

#[test]
fn a_non_modal_drawer_publishes_a_non_modal_pane() {
    let mut app = declare(drawer_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Open drawer").expect("open");
    let a11y = win.a11y().expect("accessibility tree");
    let drawer = a11y.find_name("Navigation").expect("drawer node");
    assert_eq!(drawer.control_type(), ControlType::Pane);
    assert_eq!(drawer.modal(), Some(false));
    assert_eq!(
        drawer.help_text(),
        Some("The page stays interactive beside the drawer.")
    );

    // 非模态面板不建立 B07 作用域。
    let snapshot = win.snapshot().expect("snapshot");
    assert!(
        snapshot
            .elements()
            .filter(|element| element.semantics().state(SnapshotState::Modal) == Some(true))
            .count()
            == 0
    );
}

#[test]
fn motion_slides_the_panel_and_reduced_motion_presents_the_final_rect() {
    let mut app = declare(sheet_window_for(SheetSide::End));
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    // 先构建关闭状态的场景，缓存才有上一帧可比较。
    win.scene().expect("scene");
    win.click("Open sheet").expect("open");
    let (rect, bounds) = {
        let snapshot = win.snapshot().expect("snapshot");
        let scene = win.scene().expect("scene");
        assert!(scene.is_animating(), "the sheet slides in");
        let element = scene.node(panel(&snapshot)).expect("panel");
        (element.rect(), element.paint_bounds())
    };
    assert!(
        bounds.x > rect.x + 100.0,
        "the first enter frame sits outside the final edge: {bounds:?} vs {rect:?}"
    );

    let mut app = TestApp::new();
    app.host_mut()
        .set_preferences(zenui_host::SystemPreferences::default().with_reduced_motion(true));
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary(),
            sheet_window_for(SheetSide::End),
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.scene().expect("scene");
    win.click("Open sheet").expect("open");
    let (rect, bounds) = {
        let snapshot = win.snapshot().expect("snapshot");
        let scene = win.scene().expect("scene");
        assert!(
            !scene.is_animating(),
            "reduced motion presents the final state"
        );
        let element = scene.node(panel(&snapshot)).expect("panel");
        (element.rect(), element.paint_bounds())
    };
    assert!(
        bounds.x < rect.x + 1.0,
        "reduced motion paints the panel at its final edge (shadow may extend past it): \
         {bounds:?} vs {rect:?}"
    );
}

#[test]
fn a_controlled_sheet_converges_when_the_parent_writes_the_signal() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            let open = signal(false);
            let write = open;
            let controller = SheetController::new(
                SheetOptions::default()
                    .open(SheetOpen::Controlled(open))
                    .on_open_change(move |value, _details| write.set(value)),
            )?;
            let request = controller.clone();
            view! {
                <view class="w-full h-full">
                    <button aria:label="Request" on:click={move || request.open()}>"Request"</button>
                    <Sheet title="Filters" description="" controller={controller}>
                        <button aria:label="Close" on:click={move || {}}>"Close"</button>
                    </Sheet>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Request").expect("proposal");
    assert_eq!(overlay_open(&mut win), Some(true));
}

#[test]
fn a_drawer_has_no_backdrop_and_the_modal_sheet_does() {
    let mut app = declare(sheet_window_for(SheetSide::End));
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Open sheet").expect("open");
    let modal_backdrops = win
        .snapshot()
        .expect("snapshot")
        .elements()
        .filter(|element| {
            element.styles().iter().any(|declaration| {
                declaration.property() == zenui::style::Property::Background
                    && matches!(
                        declaration.value(),
                        zenui::style::StyleValue::Color(zenui::style::Color::Token(
                            zenui::style::token::ColorToken::Overlay
                        ))
                    )
            })
        })
        .count();
    assert_eq!(modal_backdrops, 1);

    let mut app = declare(drawer_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Open drawer").expect("open");
    let drawer_backdrops = win
        .snapshot()
        .expect("snapshot")
        .elements()
        .filter(|element| {
            element.styles().iter().any(|declaration| {
                declaration.property() == zenui::style::Property::Background
                    && matches!(
                        declaration.value(),
                        zenui::style::StyleValue::Color(zenui::style::Color::Token(
                            zenui::style::token::ColorToken::Overlay
                        ))
                    )
            })
        })
        .count();
    assert_eq!(drawer_backdrops, 0);
}
