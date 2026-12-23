//! `RangeCalendar` 的组件级矩阵：网格结构、两次提交、预览、边界与受控值。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::locale::calendar::DateRange;
use zenui_behavior::locale::{CivilDate, LocaleProvider};
use zenui_presentation::{SnapshotAttr, SnapshotState};
use zenui_runtime::{Code, Intent, Key, Modifiers, Runtime, Signal, signal};
use zenui_style::vocabulary::Role;

use super::mount_range_calendar;
use super::options::{DateRangeHandler, DateRangeValue, RangeCalendarOptions};

type Log = Rc<RefCell<Vec<Option<DateRange>>>>;

fn date(year: i32, month: u8, day: u8) -> CivilDate {
    CivilDate::from_ymd(year, month, day).expect("test date")
}

fn en_label(date: CivilDate) -> String {
    let provider = LocaleProvider::default();
    format!(
        "{}, {}",
        provider.weekday_name(date.weekday()),
        provider.format_date(date)
    )
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

fn mount(range: DateRangeValue, options: RangeCalendarOptions) -> (Runtime, Log) {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let capture = Rc::clone(&log);
    let handler = DateRangeHandler::new(move |range, _| capture.borrow_mut().push(range));
    let mut runtime = Runtime::new();
    runtime
        .mount(move || mount_range_calendar(range, handler.clone(), options.clone()))
        .expect("mount range calendar");
    (runtime, log)
}

fn node_id(runtime: &Runtime, label: &str) -> zenui_presentation::NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("element labelled `{label}`"))
        .id()
}

fn focused(runtime: &Runtime) -> Option<String> {
    let snapshot = runtime.presentation().ok()?;
    let id = snapshot.focus()?;
    snapshot.node(id)?.label().map(str::to_owned)
}

fn focus(runtime: &mut Runtime, label: &str) {
    let id = node_id(runtime, label);
    runtime.focus_node(id).expect("focus cell");
}

fn press(runtime: &mut Runtime, key: Key) {
    let target = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("a focused cell");
    runtime
        .dispatch_intent(Intent::keydown_with(
            target,
            key,
            Code::Other(0),
            mods(),
            false,
        ))
        .expect("keydown");
}

fn cell_state(runtime: &Runtime, date: CivilDate, state: SnapshotState) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| {
            element.semantics().role() == Some(Role::Cell)
                && element.label() == Some(en_label(date).as_str())
        })
        .and_then(|element| element.semantics().state(state))
}

fn selected_count(runtime: &Runtime) -> usize {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .filter(|element| {
            element.semantics().role() == Some(Role::Cell)
                && element.semantics().state(SnapshotState::Selected) == Some(true)
        })
        .count()
}

#[test]
fn the_grid_publishes_selected_cells_and_multi_selectable_container() {
    let (runtime, log) = mount(
        DateRange::new(date(2026, 3, 10), date(2026, 3, 14)).into(),
        RangeCalendarOptions::new().today(date(2026, 3, 14)),
    );
    assert!(log.borrow().is_empty());
    assert_eq!(selected_count(&runtime), 5);
    for day in 10..=14 {
        assert_eq!(
            cell_state(&runtime, date(2026, 3, day), SnapshotState::Selected),
            Some(true),
            "3/{day}"
        );
    }
    assert_eq!(
        cell_state(&runtime, date(2026, 3, 15), SnapshotState::Selected),
        Some(false)
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let table = snapshot
        .elements()
        .find(|element| element.semantics().role() == Some(Role::Table))
        .expect("table");
    assert_eq!(
        table.semantics().state(SnapshotState::MultiSelectable),
        Some(true)
    );
    let cells = snapshot
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Cell))
        .filter(|element| element.semantics().state(SnapshotState::Selected).is_some())
        .count();
    assert_eq!(cells, 42, "every grid cell is a SelectionItem");
}

#[test]
fn two_commits_order_the_range_and_ignore_disabled_endpoints() {
    let (mut runtime, log) = mount(
        DateRangeValue::Uncontrolled(None),
        RangeCalendarOptions::new()
            .today(date(2026, 3, 1))
            .min(date(2026, 3, 10))
            .max(date(2026, 3, 20)),
    );
    assert_eq!(
        cell_state(&runtime, date(2026, 3, 9), SnapshotState::Selected),
        Some(false)
    );

    runtime
        .click_node(node_id(&runtime, &en_label(date(2026, 3, 25))))
        .expect("click an out-of-range cell");
    assert!(log.borrow().is_empty(), "a disabled endpoint is ignored");

    runtime
        .click_node(node_id(&runtime, &en_label(date(2026, 3, 20))))
        .expect("click the first endpoint");
    assert_eq!(
        *log.borrow(),
        [Some(DateRange::single(date(2026, 3, 20)))],
        "the first click commits a single-day range"
    );

    runtime
        .click_node(node_id(&runtime, &en_label(date(2026, 3, 15))))
        .expect("click the second endpoint");
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::new(date(2026, 3, 15), date(2026, 3, 20)))),
        "the second endpoint orders the interval"
    );
    assert_eq!(selected_count(&runtime), 6);
}

#[test]
fn keyboard_preview_marks_the_pending_interval_and_escape_cancels_it() {
    let (mut runtime, log) = mount(
        DateRangeValue::Uncontrolled(None),
        RangeCalendarOptions::new().today(date(2026, 3, 1)),
    );
    focus(&mut runtime, &en_label(date(2026, 3, 10)));
    press(&mut runtime, Key::Enter);
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::single(date(2026, 3, 10))))
    );

    press(&mut runtime, Key::ArrowRight);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 11))));
    assert_eq!(
        cell_state(&runtime, date(2026, 3, 11), SnapshotState::Highlighted),
        Some(true),
        "the pending endpoint is a preview, not a selection"
    );
    assert_eq!(
        cell_state(&runtime, date(2026, 3, 11), SnapshotState::Selected),
        Some(false)
    );
    press(&mut runtime, Key::Enter);
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::new(date(2026, 3, 10), date(2026, 3, 11))))
    );
    assert_eq!(
        cell_state(&runtime, date(2026, 3, 11), SnapshotState::Selected),
        Some(true)
    );

    // Escape 取消未完成的锚点；已提交范围保持不变。
    let before = log.borrow().len();
    press(&mut runtime, Key::Enter);
    press(&mut runtime, Key::ArrowRight);
    press(&mut runtime, Key::Escape);
    assert_eq!(
        log.borrow().len(),
        before + 1,
        "only the anchor click commits"
    );
    assert_eq!(
        cell_state(&runtime, date(2026, 3, 13), SnapshotState::Highlighted),
        Some(false),
        "Escape clears the preview"
    );
}

#[test]
fn controlled_ranges_only_propose_and_follow_the_parent() {
    let slot: Rc<RefCell<Option<Signal<Option<DateRange>>>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&log);
    let handler = DateRangeHandler::new(move |range, _| record.borrow_mut().push(range));
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let parent = signal(None::<DateRange>);
            *capture.borrow_mut() = Some(parent);
            let mut nodes = mount_range_calendar(
                DateRangeValue::Controlled(parent),
                handler.clone(),
                RangeCalendarOptions::new().today(date(2026, 3, 1)),
            )?
            .into_nodes();
            nodes.push(crate::ui_element(
                "button",
                vec![
                    zenui_view::semantic_label("Write the range"),
                    zenui_view::on_click0(move || {
                        parent.set(Some(DateRange::new(date(2026, 3, 10), date(2026, 3, 12))));
                    }),
                ],
                &zenui_style::cascade::Sheet::EMPTY,
                Vec::new(),
                vec![zenui_view::PlanNode::Text(zenui_view::Read::Static(
                    "Write".to_owned(),
                ))],
            ));
            Ok(zenui_runtime::MountPlan::new(nodes))
        })
        .expect("mount");

    runtime
        .click_node(node_id(&runtime, &en_label(date(2026, 3, 10))))
        .expect("propose a start");
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::single(date(2026, 3, 10))))
    );
    assert_eq!(
        selected_count(&runtime),
        0,
        "a rejected proposal leaves the display on the parent value"
    );

    runtime
        .click_node(node_id(&runtime, &en_label(date(2026, 3, 12))))
        .expect("propose an end");
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::new(date(2026, 3, 10), date(2026, 3, 12))))
    );
    assert_eq!(selected_count(&runtime), 0);

    // 父级写回后同一份显示收敛。
    let write = node_id(&runtime, "Write the range");
    runtime
        .click_node(write)
        .expect("write the controlled range");
    assert_eq!(selected_count(&runtime), 3);
    assert_eq!(
        cell_state(&runtime, date(2026, 3, 10), SnapshotState::Selected),
        Some(true)
    );
    let _ = slot;
}

#[test]
fn no_uncontrolled_range_renders_the_first_enabled_cell_as_the_tab_stop() {
    let (runtime, _) = mount(
        DateRangeValue::Uncontrolled(None),
        RangeCalendarOptions::new()
            .today(date(2026, 3, 1))
            .min(date(2026, 2, 25))
            .max(date(2026, 3, 5)),
    );
    let presenting = runtime.presentation().expect("snapshot");
    let tab_stops: Vec<&zenui_presentation::SnapshotElement> = presenting
        .elements()
        .filter(|element| element.attr("tab-index").and_then(SnapshotAttr::as_bool) == Some(true))
        .collect();
    assert_eq!(tab_stops.len(), 1);
    assert_eq!(
        tab_stops[0].label(),
        Some(en_label(date(2026, 3, 1)).as_str()),
        "the active date starts at today when it is usable"
    );
}
