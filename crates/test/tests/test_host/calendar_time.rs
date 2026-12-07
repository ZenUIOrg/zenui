//! 范围选择器与时间输入的辅助功能证据：两个 Edit、ExpandCollapse 触发
//! 按钮、Grid/Selection 日历与 ValueError 无效状态。用例只经 facade 挂载。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::ui::behavior::locale::CivilDate;
use zenui::ui::behavior::locale::calendar::DateRange;
use zenui::ui::{DateRangePicker, DateRangePickerOptions, TimePicker, TimePickerOptions};
use zenui_test::{ControlType, TestApp, TestWindow};

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

fn date(year: i32, month: u8, day: u8) -> CivilDate {
    CivilDate::from_ymd(year, month, day).expect("test date")
}

#[component]
fn RangeProbe() -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2 p-4">
            <DateRangePicker
                label="Report period"
                range={DateRange::new(date(2026, 3, 10), date(2026, 3, 14))}
                on_change={|_: Option<DateRange>, _| {}}
                options={DateRangePickerOptions::new()
                    .today(date(2026, 3, 14))
                    .min(date(2026, 3, 10))
                    .max(date(2026, 3, 20))}
            />
        </view>
    }
}

#[component]
fn TimeProbe() -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2 p-4">
            <TimePicker
                label="Starts at"
                time={None::<zenui::ui::behavior::locale::TimeOfDay>}
                on_change={|_: Option<zenui::ui::behavior::locale::TimeOfDay>| {}}
                options={TimePickerOptions::new()
                    .min(zenui::ui::behavior::locale::TimeOfDay::new(8, 0, 0).expect("time"))
                    .max(zenui::ui::behavior::locale::TimeOfDay::new(17, 0, 0).expect("time"))}
            />
        </view>
    }
}

fn show(factory: fn(WindowCtx) -> MountResult<MountPlan>) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary().sized(640, 480), factory)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

fn center(win: &mut TestWindow, name: &str) -> (f32, f32) {
    let node = win
        .a11y()
        .expect("accessibility")
        .iter()
        .find(|node| node.name() == name)
        .unwrap_or_else(|| panic!("accessible node `{name}`"));
    let rect = node.rect();
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn a11y_value(win: &mut TestWindow, name: &str) -> Option<String> {
    win.a11y()
        .expect("accessibility")
        .iter()
        .find(|node| node.name() == name && node.control_type() == ControlType::Edit)
        .and_then(|node| node.value().map(str::to_owned))
}

fn a11y_invalid(win: &mut TestWindow, name: &str) -> Option<bool> {
    win.a11y()
        .expect("accessibility")
        .iter()
        .find(|node| node.name() == name && node.control_type() == ControlType::Edit)
        .and_then(|node| node.invalid())
}

#[test]
fn a_date_range_picker_publishes_two_edits_expand_and_a_grid() {
    let (mut app, window) = show(|_| view! { <RangeProbe /> });
    let mut win = app.window(window).expect("window");
    {
        let tree = win.a11y().expect("accessibility");
        let start = tree
            .iter()
            .find(|node| node.name() == "Start date")
            .expect("start edit");
        assert_eq!(start.control_type(), ControlType::Edit);
        assert_eq!(start.value(), Some("3/10/2026"));
        let end = tree
            .iter()
            .find(|node| node.name() == "End date")
            .expect("end edit");
        assert_eq!(end.value(), Some("3/14/2026"));
        let trigger = tree
            .iter()
            .find(|node| node.name() == "Open range calendar")
            .expect("trigger");
        assert_eq!(trigger.control_type(), ControlType::Button);
        assert_eq!(trigger.expanded(), Some(false));
    }

    win.click("Open range calendar").expect("open the popup");
    {
        let tree = win.a11y().expect("accessibility");
        let trigger = tree
            .iter()
            .find(|node| node.name() == "Open range calendar")
            .expect("trigger");
        assert_eq!(trigger.expanded(), Some(true));

        let grid = tree
            .iter()
            .find(|node| node.control_type() == ControlType::Table && node.name() == "March 2026")
            .expect("range grid");
        assert_eq!(grid.multi_selectable(), Some(true));
        assert!(grid.is_selection_container());
        let info = grid.grid().expect("Grid/Table info");
        assert_eq!(
            (info.row_count(), info.column_count()),
            (7, 7),
            "one column-header row plus six day rows"
        );
        let selected = tree
            .iter()
            .filter(|node| node.control_type() == ControlType::DataItem)
            .filter(|node| node.selected() == Some(true))
            .count();
        assert_eq!(selected, 5);
    }

    // 点击一个端点后弹层保持打开，Edit 值随范围提交收敛。
    win.click("Saturday, 3/14/2026").expect("pick a start");
    assert_eq!(
        a11y_value(&mut win, "Start date").as_deref(),
        Some("3/14/2026")
    );
    win.click("Thursday, 3/19/2026").expect("pick an end");
    assert_eq!(
        a11y_value(&mut win, "Start date").as_deref(),
        Some("3/14/2026")
    );
    assert_eq!(
        a11y_value(&mut win, "End date").as_deref(),
        Some("3/19/2026")
    );

    // Escape 关闭弹层并把焦点还给起始输入。
    let focused_before = win.tree().expect("tree").focus.clone();
    assert!(focused_before.is_some());
    win.key(Key::Escape, mods()).expect("close the popup");
    {
        let tree = win.a11y().expect("accessibility");
        let trigger = tree
            .iter()
            .find(|node| node.name() == "Open range calendar")
            .expect("trigger");
        assert_eq!(trigger.expanded(), Some(false));
    }
    let start_path = win.node("Start date").expect("start node").path;
    assert_eq!(
        win.tree().expect("tree").focus.as_deref(),
        Some(start_path.as_str()),
        "Escape restores focus to the attached input"
    );
}

#[test]
fn hovering_after_a_start_previews_the_pending_range_without_selecting() {
    let (mut app, window) = show(|_| view! { <RangeProbe /> });
    let mut win = app.window(window).expect("window");
    win.click("Open range calendar").expect("open the popup");
    win.click("Saturday, 3/14/2026").expect("pick a start");

    let (x, y) = center(&mut win, "Wednesday, 3/18/2026");
    win.pointer_move(x, y).expect("hover the pending end");
    let snapshot = win.snapshot().expect("snapshot");
    let highlighted = |label: &str| {
        snapshot.find_label(label).and_then(|cell| {
            cell.semantics()
                .state(zenui::presentation::SnapshotState::Highlighted)
        })
    };
    for day in [
        "Sunday, 3/15/2026",
        "Monday, 3/16/2026",
        "Tuesday, 3/17/2026",
    ] {
        assert_eq!(highlighted(day), Some(true), "{day} is inside the preview");
    }
    assert_eq!(highlighted("Wednesday, 3/18/2026"), Some(true));
    assert_eq!(highlighted("Thursday, 3/19/2026"), Some(false));
    let selected = snapshot
        .elements()
        .filter(|element| {
            element.semantics().role() == Some(zenui::style::vocabulary::Role::Cell)
                && element
                    .semantics()
                    .state(zenui::presentation::SnapshotState::Selected)
                    == Some(true)
        })
        .count();
    assert_eq!(selected, 1, "preview never commits the range");

    win.pointer_move(1.0, 1.0).expect("leave the grid");
    let snapshot = win.snapshot().expect("snapshot");
    assert_eq!(
        snapshot
            .find_label("Wednesday, 3/18/2026")
            .and_then(|cell| cell
                .semantics()
                .state(zenui::presentation::SnapshotState::Highlighted)),
        Some(false),
        "leaving the cell clears the preview"
    );
}

#[test]
fn a_time_picker_publishes_value_invalid_and_keyboard_steps() {
    let (mut app, window) = show(|_| view! { <TimeProbe /> });
    let mut win = app.window(window).expect("window");
    {
        let tree = win.a11y().expect("accessibility");
        let edit = tree
            .iter()
            .find(|node| node.name() == "Starts at" && node.control_type() == ControlType::Edit)
            .expect("time edit");
        assert_eq!(edit.value(), Some(""));
    }

    win.focus("Starts at").expect("focus the time input");
    win.key(Key::ArrowUp, mods())
        .expect("step to the lower bound");
    assert_eq!(
        a11y_value(&mut win, "Starts at").as_deref(),
        Some("8:00 AM")
    );
    win.key(Key::End, mods()).expect("jump to the upper bound");
    assert_eq!(
        a11y_value(&mut win, "Starts at").as_deref(),
        Some("5:00 PM")
    );

    win.select("Starts at", 0, 8).expect("select the time");
    win.type_text("Starts at", "x")
        .expect("replace with invalid text");
    win.key(Key::Enter, mods()).expect("commit invalid text");
    assert_eq!(a11y_invalid(&mut win, "Starts at"), Some(true));
    let value = a11y_value(&mut win, "Starts at").expect("value");
    assert!(value.ends_with('x'), "invalid text is preserved: {value}");
}
