//! Dialog 与 AlertDialog 的公共测试宿主场景、焦点、指针与 UIA 断言。

#![allow(unused_braces)]

use zenui::Modifiers;
use zenui::WindowSpec;
use zenui::prelude::*;
use zenui::presentation::{NodeId, PresentationSnapshot, SnapshotAttr, SnapshotNode};
use zenui::style::vocabulary::Role;
use zenui::ui::{
    AlertDialog, AlertDialogOptions, Dialog, DialogController, DialogOptions, Popover,
    PopoverController, PopoverOptions,
};
use zenui::view::Key;
use zenui_test::{ControlType, TestApp};

fn trigger(text: &'static str) -> impl Fn() -> MountResult<MountPlan> + 'static {
    move || {
        view! {
            <text>{text}</text>
        }
    }
}

fn dialog_window(_: WindowCtx) -> MountResult<MountPlan> {
    let dialog = DialogController::new(DialogOptions::default())?;
    let open_dialog = dialog.clone();
    let cancel = dialog.clone();
    let alert = DialogController::new(DialogOptions::default())?;
    let open_alert = alert.clone();
    view! {
        <view class="w-full h-full">
            <button aria:label="Open dialog" on:click={move || open_dialog.open()}>"Open dialog"</button>
            <button aria:label="Open alert" on:click={move || open_alert.open()}>"Open alert"</button>
            <button aria:label="Behind" on:click={move || {}}>"Behind"</button>
            <Dialog
                title="Rename this file?"
                description="The modal scope blocks the background."
                controller={dialog}
            >
                <view class="flex-row justify-between gap-2">
                    <button aria:label="Cancel" on:click={move || cancel.close()}>"Cancel"</button>
                    <button aria:label="Rename" on:click={move || {}}>"Rename"</button>
                </view>
            </Dialog>
            <AlertDialog
                title="Delete this file?"
                message="This cannot be undone."
                on_confirm={move || {}}
                controller={alert}
                options={AlertDialogOptions::default()
                    .danger(true)
                    .confirm_label("Delete")
                    .cancel_label("Dismiss")}
            />
        </view>
    }
}

fn nested_window(_: WindowCtx) -> MountResult<MountPlan> {
    let dialog = DialogController::new(DialogOptions::default())?;
    let open_dialog = dialog.clone();
    let popover = PopoverController::new(PopoverOptions::default())?;
    view! {
        <view class="w-full h-full">
            <button aria:label="Open dialog" on:click={move || open_dialog.open()}>"Open dialog"</button>
            <Dialog
                title="Rename this file?"
                description="The modal scope blocks the background."
                controller={dialog}
            >
                <Popover
                    label="Actions"
                    trigger_label="Open actions"
                    controller={popover}
                    trigger={trigger("Actions")}
                >
                    <text aria:label="Actions body">"Actions body"</text>
                </Popover>
            </Dialog>
        </view>
    }
}

fn declare(factory: fn(WindowCtx) -> MountResult<MountPlan>) -> TestApp {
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

fn frame(snapshot: &PresentationSnapshot, role: Role) -> NodeId {
    snapshot
        .elements()
        .find(|element| element.tag() == "overlay" && element.semantics().role() == Some(role))
        .unwrap_or_else(|| panic!("missing {role:?} frame"))
        .id()
}

fn panel(snapshot: &PresentationSnapshot, role: Role) -> NodeId {
    let frame = snapshot
        .elements()
        .find(|element| element.tag() == "overlay" && element.semantics().role() == Some(role))
        .unwrap_or_else(|| panic!("missing {role:?} frame"));
    frame
        .children()
        .find_map(|child| match child {
            SnapshotNode::Element(element)
                if element.tag() == "view" && element.semantics().role() != Some(Role::Spacer) =>
            {
                Some(element.id())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {role:?} panel"))
}

fn overlay_states(win: &mut zenui_test::TestWindow<'_>) -> Vec<bool> {
    win.snapshot()
        .expect("snapshot")
        .elements()
        .filter(|element| element.tag() == "overlay")
        .filter_map(|element| element.attr("open").and_then(SnapshotAttr::as_bool))
        .collect()
}

fn overlay_open(win: &mut zenui_test::TestWindow<'_>, role: Role) -> Option<bool> {
    win.snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay" && element.semantics().role() == Some(role))
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

#[test]
fn a_dialog_fills_the_window_frame_and_centers_its_panel() {
    let mut app = declare(dialog_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Open dialog").expect("open");

    let (frame_rect, panel_rect, viewport) = {
        let snapshot = win.snapshot().expect("snapshot");
        let scene = win.scene().expect("scene");
        (
            scene
                .node(frame(&snapshot, Role::Dialog))
                .expect("frame rect")
                .rect(),
            scene
                .node(panel(&snapshot, Role::Dialog))
                .expect("panel rect")
                .rect(),
            scene.viewport(),
        )
    };
    assert_eq!(frame_rect.x, 0.0);
    assert_eq!(frame_rect.y, 0.0);
    assert_eq!(frame_rect.width, viewport.width());
    assert_eq!(frame_rect.height, viewport.height());
    assert!((panel_rect.x + panel_rect.width / 2.0 - viewport.width() / 2.0).abs() < 0.5);
    assert!((panel_rect.y + panel_rect.height / 2.0 - viewport.height() / 2.0).abs() < 0.5);

    let placement = {
        let snapshot = win.snapshot().expect("snapshot");
        win.scene()
            .expect("scene")
            .placement(frame(&snapshot, Role::Dialog))
            .expect("frame placement")
    };
    assert_eq!(placement.anchor_rect(), None);
    assert_eq!(placement.available_width(), viewport.width());
}

#[test]
fn a_dialog_traps_tab_restores_focus_and_makes_the_background_inert() {
    let mut app = declare(dialog_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Open dialog").expect("focus the trigger");
    win.click("Open dialog").expect("open");

    // 初始焦点在对话框表面；Tab 进入第一个动作。
    let dialog_panel = {
        let snapshot = win.snapshot().expect("snapshot");
        panel(&snapshot, Role::Dialog)
    };
    assert_eq!(
        win.snapshot().expect("snapshot").focus(),
        Some(dialog_panel)
    );
    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Cancel"));
    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Rename"));
    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab wraps");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Cancel"));
    win.key(Key::Tab, Modifiers::new(false, false, true, false))
        .expect("shift-tab wraps");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Rename"));

    // 背景对程序化激活 inert。
    let error = win
        .click("Behind")
        .expect_err("the background must be inert");
    assert!(
        format!("{error}").contains("inert"),
        "unexpected error: {error}"
    );

    // Escape 关闭并恢复打开前的焦点。
    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("escape");
    assert_eq!(overlay_open(&mut win, Role::Dialog), Some(false));
    assert_eq!(focused_label(&mut win).as_deref(), Some("Open dialog"));
}

#[test]
fn the_dialog_backdrop_closes_but_the_alert_dialog_backdrop_does_not() {
    let mut app = declare(dialog_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Open dialog").expect("open dialog");
    win.pointer_down(4.0, 4.0).expect("backdrop press");
    win.pointer_up(4.0, 4.0).expect("backdrop release");
    assert_eq!(overlay_open(&mut win, Role::Dialog), Some(false));

    win.focus("Open alert").expect("focus the trigger");
    win.click("Open alert").expect("open alert");
    win.pointer_down(4.0, 4.0).expect("alert backdrop press");
    win.pointer_up(4.0, 4.0).expect("alert backdrop release");
    assert_eq!(
        overlay_open(&mut win, Role::AlertDialog),
        Some(true),
        "AlertDialog ignores the outside press"
    );
    let error = win
        .click("Behind")
        .expect_err("the background must be inert");
    assert!(
        format!("{error}").contains("inert"),
        "unexpected error: {error}"
    );

    win.click("Dismiss").expect("cancel");
    assert_eq!(overlay_open(&mut win, Role::AlertDialog), Some(false));
}

#[test]
fn an_alert_dialog_starts_on_cancel_and_confirms_exactly_once() {
    let mut app = declare(dialog_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Open alert").expect("focus the trigger");
    win.click("Open alert").expect("open alert");

    let a11y = win.a11y().expect("accessibility tree");
    let dialog = a11y.find_name("Delete this file?").expect("dialog node");
    assert_eq!(dialog.control_type(), ControlType::Pane);
    assert_eq!(dialog.modal(), Some(true));
    assert_eq!(
        dialog.help_text(),
        Some("This cannot be undone."),
        "the message is the described-by target"
    );
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Dismiss"),
        "the alert starts on the least-destructive action"
    );

    win.click("Delete").expect("confirm");
    assert_eq!(overlay_open(&mut win, Role::AlertDialog), Some(false));
    assert_eq!(focused_label(&mut win).as_deref(), Some("Open alert"));
}

#[test]
fn the_dialog_title_names_the_frame_and_hidden_content_is_not_published() {
    let mut app = declare(dialog_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let a11y = win.a11y().expect("accessibility tree");
    assert!(
        a11y.find_name("Rename this file?").is_none(),
        "closed dialog content is not published"
    );

    win.click("Open dialog").expect("open");
    let a11y = win.a11y().expect("accessibility tree");
    let dialog = a11y.find_name("Rename this file?").expect("dialog node");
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
        a11y.find_name("Rename this file?").is_none(),
        "the closing dialog leaves the tree before its exit animation ends"
    );
}

#[test]
fn escape_closes_a_nested_popover_before_the_dialog() {
    let mut app = declare(nested_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Open dialog").expect("focus the trigger");
    win.click("Open dialog").expect("open dialog");
    win.click("Open actions").expect("open the nested popover");
    assert_eq!(
        overlay_states(&mut win),
        vec![true, true],
        "dialog and nested popover are open"
    );

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("first escape");
    assert_eq!(
        overlay_open(&mut win, Role::Dialog),
        Some(true),
        "the dialog survives the first escape"
    );
    assert_eq!(focused_label(&mut win).as_deref(), Some("Open actions"));

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("second escape");
    assert_eq!(overlay_open(&mut win, Role::Dialog), Some(false));
    assert_eq!(focused_label(&mut win).as_deref(), Some("Open dialog"));
}

#[test]
fn reduced_motion_skips_the_dialog_enter_animation() {
    let mut app = TestApp::new();
    app.host_mut()
        .set_preferences(zenui_host::SystemPreferences::default().with_reduced_motion(true));
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), dialog_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Open dialog").expect("open");
    let scene = win.scene().expect("scene");
    assert!(
        !scene.is_animating(),
        "reduced motion presents the final state"
    );
}

fn nested_dialog_window(_: WindowCtx) -> MountResult<MountPlan> {
    let dialog = DialogController::new(DialogOptions::default())?;
    let open_dialog = dialog.clone();
    let cancel_dialog = dialog.clone();
    let alert = DialogController::new(DialogOptions::default())?;
    let open_alert = alert.clone();
    view! {
        <view class="w-full h-full">
            <button aria:label="Open dialog" on:click={move || open_dialog.open()}>"Open dialog"</button>
            <Dialog
                title="Rename this file?"
                description=""
                controller={dialog}
            >
                <view class="flex-row justify-between gap-2">
                    <button aria:label="Cancel" on:click={move || cancel_dialog.close()}>"Cancel"</button>
                    <button aria:label="Delete file" on:click={move || open_alert.open()}>"Delete…"</button>
                </view>
            </Dialog>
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
fn a_nested_alert_dialog_becomes_the_topmost_scope_and_pops_first() {
    let mut app = declare(nested_dialog_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Open dialog").expect("focus the trigger");
    win.click("Open dialog").expect("open the dialog");
    win.focus("Delete file").expect("focus the dialog action");
    win.click("Delete file")
        .expect("open the alert over the dialog");
    assert_eq!(overlay_open(&mut win, Role::Dialog), Some(true));
    assert_eq!(overlay_open(&mut win, Role::AlertDialog), Some(true));
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Keep file"),
        "the topmost alert takes the initial focus"
    );

    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Delete"));
    win.key(Key::Tab, Modifiers::new(false, false, false, false))
        .expect("tab wraps inside the alert");
    assert_eq!(focused_label(&mut win).as_deref(), Some("Keep file"));
    assert!(
        win.click("Cancel").is_err(),
        "the dialog below the alert is inert"
    );

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("first escape");
    assert_eq!(overlay_open(&mut win, Role::AlertDialog), Some(false));
    assert_eq!(overlay_open(&mut win, Role::Dialog), Some(true));
    assert_eq!(
        focused_label(&mut win).as_deref(),
        Some("Delete file"),
        "the alert restores focus to the dialog control that opened it"
    );

    win.key(Key::Escape, Modifiers::new(false, false, false, false))
        .expect("second escape");
    assert_eq!(overlay_open(&mut win, Role::Dialog), Some(false));
    assert_eq!(focused_label(&mut win).as_deref(), Some("Open dialog"));
}

#[test]
fn motion_runs_the_dialog_enter_and_exit_transitions() {
    let mut app = declare(dialog_window);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    // 先构建关闭状态的场景，缓存才有上一帧可比较；首个已打开帧按约定静态呈现。
    win.scene().expect("scene");
    win.click("Open dialog").expect("open");
    assert!(
        win.scene().expect("scene").is_animating(),
        "opening a mounted dialog starts the enter transition"
    );
    win.click("Cancel").expect("close");
    let scene = win.scene().expect("scene");
    assert!(
        scene.is_animating(),
        "the closing dialog keeps painting until its exit finishes"
    );
    assert_eq!(scene.exiting_overlay_roots().len(), 1);
}
