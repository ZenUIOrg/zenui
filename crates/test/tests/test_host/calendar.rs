//! Calendar 与 DatePicker 在公共测试宿主上的辅助功能与交互投影。
//!
//! 用例只经 facade 挂载组件；辅助功能断言读取从已提交快照与场景派生的
//! 中立树：Grid/Table 行列、DataItem 与 SelectionItem、ExpandCollapse 与
//! Value。指针点击走真实场景命中，键盘走焦点节点。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::ui::behavior::locale::CivilDate;
use zenui::ui::{DatePicker, DatePickerOptions};
use zenui_test::{AccessibilitySnapshot, AccessibleNode, ControlType, TestApp, TestWindow};

fn date(year: i32, month: u8, day: u8) -> CivilDate {
    CivilDate::from_ymd(year, month, day).expect("test date")
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

#[component]
fn PickerProbe(open: bool) -> MountResult<MountPlan> {
    view! {
        <view role="main" class="flex-col gap-3 p-4">
            <DatePicker
                label="Release date"
                date={Some(date(2026, 3, 14))}
                on_change={|_date: Option<CivilDate>, _| {}}
                options={DatePickerOptions::new()
                    .today(date(2026, 3, 14))
                    .open(open)}
            />
        </view>
    }
}

fn app(open: bool) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(520, 420),
            move |_| view! { <PickerProbe open={open} /> },
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

fn node<'a>(tree: &'a AccessibilitySnapshot, name: &str) -> &'a AccessibleNode {
    tree.find_name(name)
        .unwrap_or_else(|| panic!("accessible node `{name}`"))
}

fn overlay_open(win: &TestWindow) -> Option<bool> {
    win.snapshot()
        .ok()?
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

fn focused_tag(win: &TestWindow) -> Option<&'static str> {
    let snapshot = win.snapshot().ok()?;
    let id = snapshot.focus()?;
    snapshot.node(id).map(|element| element.tag())
}

#[test]
fn hiding_the_window_closes_the_date_picker_popup() {
    let (mut app, window) = app(true);
    let mut win = app.window(window).expect("view");
    assert_eq!(overlay_open(&win), Some(true), "the picker starts open");

    win.hide().expect("hide the window");
    win.show().expect("show the window again");
    assert_eq!(
        overlay_open(&win),
        Some(false),
        "WindowHidden reaches the date picker's popover controller"
    );
}

#[test]
fn a_date_picker_publishes_expand_value_grid_and_selection() {
    let (mut app, window) = app(true);
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");

    let input = tree
        .iter()
        .find(|node| node.control_type() == ControlType::Edit)
        .expect("the date input");
    assert_eq!(input.name(), "Release date");
    assert_eq!(input.value(), Some("3/14/2026"));
    let trigger = node(tree, "Open calendar");
    assert_eq!(trigger.control_type(), ControlType::Button);
    assert_eq!(trigger.expanded(), Some(true));
    assert!(trigger.has_action(zenui::presentation::SnapshotAction::Click));

    let grid = tree
        .iter()
        .find(|node| node.control_type() == ControlType::Table)
        .expect("the calendar grid");
    assert_eq!(grid.name(), "March 2026");
    let info = grid.grid().expect("the calendar exposes Grid");
    assert_eq!(
        (info.row_count(), info.column_count()),
        (7, 7),
        "one column-header row plus six day rows"
    );
    assert!(
        grid.is_selection_container(),
        "the table exposes Selection over its cells"
    );
    assert_eq!(node(tree, "Sunday").control_type(), ControlType::HeaderItem);

    let selected = node(tree, "Saturday, 3/14/2026");
    assert_eq!(selected.control_type(), ControlType::DataItem);
    assert_eq!(selected.selected(), Some(true));
    let item = selected.grid_item().expect("a day is a GridItem");
    assert_eq!(
        (item.row(), item.column()),
        (2, 6),
        "row 0 is the column-header row; 14 March is in the second data row"
    );
    assert_eq!(node(tree, "Sunday, 3/15/2026").selected(), Some(false));
}

#[test]
fn escape_closes_the_calendar_and_restores_the_input() {
    let (mut app, window) = app(false);
    let mut win = app.window(window).expect("view");
    assert_eq!(overlay_open(&win), Some(false));
    win.click("Open calendar").expect("open");
    assert_eq!(overlay_open(&win), Some(true));
    let snapshot = win.snapshot().expect("snapshot");
    let focused = snapshot
        .node(snapshot.focus().expect("the popup takes focus"))
        .expect("focused element");
    assert_eq!(
        focused.semantics().role(),
        Some(zenui::style::vocabulary::Role::Table),
        "the grid receives initial focus inside the popup"
    );

    win.key(Key::Escape, mods()).expect("escape");
    assert_eq!(overlay_open(&win), Some(false));
    assert_eq!(focused_tag(&win), Some("text-input"));
}

#[test]
fn an_outside_press_dismisses_the_calendar() {
    let (mut app, window) = app(false);
    let mut win = app.window(window).expect("view");
    win.click("Open calendar").expect("open");
    assert_eq!(overlay_open(&win), Some(true));
    // dismiss 层在 pointerdown 时关闭弹层；按下本身不再合成 click。
    win.pointer_down(4.0, 4.0).expect("outside press");
    assert_eq!(overlay_open(&win), Some(false));
    win.pointer_cancel(4.0, 4.0).expect("cancel the sequence");
}

#[test]
fn keyboard_selection_updates_the_value_and_closes_the_popup() {
    let (mut app, window) = app(false);
    let mut win = app.window(window).expect("view");
    win.click("Open calendar").expect("open");
    win.key(Key::ArrowRight, mods())
        .expect("move to the next day");
    win.key(Key::Enter, mods()).expect("select the day");
    assert_eq!(overlay_open(&win), Some(false));
    let tree = win.a11y().expect("accessibility");
    let input = tree
        .iter()
        .find(|node| node.control_type() == ControlType::Edit)
        .expect("the date input");
    assert_eq!(input.value(), Some("3/15/2026"));
    assert_eq!(node(tree, "Open calendar").expanded(), Some(false));
}
