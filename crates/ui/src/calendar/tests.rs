//! Calendar 的组件级矩阵：网格结构、键盘、受控值、范围与 locale。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::locale::{CivilDate, Locale, LocaleProvider, Weekday};
use zenui_behavior::roving::RovingDirection;
use zenui_presentation::{SnapshotAttr, SnapshotState};
use zenui_runtime::{Code, Intent, Key, Modifiers, MountPlan, Runtime, Signal, signal};
use zenui_style::vocabulary::Role;
use zenui_view::{PlanNode, Read, on_click0, semantic_label};

use super::mount_calendar;
use super::options::{CalendarHandler, CalendarMonth, CalendarOptions, CalendarValue};

type Log = Rc<RefCell<Vec<Option<CivilDate>>>>;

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

fn shift() -> Modifiers {
    Modifiers::new(true, false, false, false)
}

fn mount(selected: CalendarValue, options: CalendarOptions) -> (Runtime, Log) {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let capture = Rc::clone(&log);
    let handler = CalendarHandler::new(move |date, _| capture.borrow_mut().push(date));
    let mut runtime = Runtime::new();
    runtime
        .mount(move || mount_calendar(selected, handler.clone(), options.clone()))
        .expect("mount calendar");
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
    press_with(runtime, key, mods());
}

fn press_with(runtime: &mut Runtime, key: Key, modifiers: Modifiers) {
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
            modifiers,
            false,
        ))
        .expect("keydown");
}

fn disabled(runtime: &Runtime, label: &str) -> bool {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("element labelled `{label}`"))
        .disabled()
}

fn selected(runtime: &Runtime, label: &str) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("element labelled `{label}`"))
        .semantics()
        .state(SnapshotState::Selected)
}

#[test]
fn a_calendar_publishes_six_weeks_of_named_cells_and_column_headers() {
    let today = date(2026, 3, 14);
    let (runtime, _) = mount(
        Some(today).into(),
        CalendarOptions::new()
            .week_start(Weekday::Sunday)
            .today(today),
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let table = snapshot
        .elements()
        .find(|element| element.semantics().role() == Some(Role::Table))
        .expect("the grid is a table");
    assert_eq!(table.label(), Some("March 2026"));
    assert_eq!(
        snapshot
            .elements()
            .filter(|element| element.semantics().role() == Some(Role::Cell))
            .count(),
        42,
        "the grid is always six weeks"
    );
    assert_eq!(
        snapshot
            .elements()
            .filter(|element| element.semantics().role() == Some(Role::Row))
            .count(),
        7,
        "one header row plus six day rows"
    );
    let header = snapshot.find_label("Sunday").expect("column header");
    assert_eq!(header.semantics().role(), Some(Role::ColumnHeader));
    let cell = snapshot
        .find_label(&en_label(today))
        .expect("the selected day");
    assert_eq!(cell.semantics().role(), Some(Role::Cell));
    assert_eq!(cell.semantics().state(SnapshotState::Selected), Some(true));
    assert_eq!(
        selected(&runtime, &en_label(date(2026, 3, 15))),
        Some(false)
    );
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label(&en_label(date(2026, 3, 1)))
            .expect("first of month")
            .semantics()
            .role(),
        Some(Role::Cell)
    );
}

#[test]
fn arrow_keys_move_by_day_and_week_and_skip_disabled_dates() {
    let (mut runtime, _) = mount(
        Some(date(2026, 3, 14)).into(),
        CalendarOptions::new().week_start(Weekday::Sunday),
    );
    focus(&mut runtime, &en_label(date(2026, 3, 14)));
    press(&mut runtime, Key::ArrowRight);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 15))));
    press(&mut runtime, Key::ArrowDown);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 22))));
    press(&mut runtime, Key::ArrowUp);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 15))));
    press(&mut runtime, Key::ArrowLeft);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 14))));

    let (mut runtime, _) = mount(
        Some(date(2026, 3, 14)).into(),
        CalendarOptions::new()
            .week_start(Weekday::Sunday)
            .disabled_dates(|day| day == date(2026, 3, 15)),
    );
    focus(&mut runtime, &en_label(date(2026, 3, 14)));
    press(&mut runtime, Key::ArrowRight);
    assert_eq!(
        focused(&runtime),
        Some(en_label(date(2026, 3, 16))),
        "a disabled day is skipped"
    );
}

#[test]
fn rtl_swaps_the_horizontal_arrows() {
    let (mut runtime, _) = mount(
        Some(date(2026, 3, 14)).into(),
        CalendarOptions::new()
            .week_start(Weekday::Sunday)
            .direction(RovingDirection::Rtl),
    );
    focus(&mut runtime, &en_label(date(2026, 3, 14)));
    press(&mut runtime, Key::ArrowRight);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 13))));
    press(&mut runtime, Key::ArrowLeft);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 14))));
    press(&mut runtime, Key::ArrowDown);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 21))));
}

#[test]
fn home_and_end_move_to_the_visible_month_edges() {
    let (mut runtime, _) = mount(
        Some(date(2026, 3, 14)).into(),
        CalendarOptions::new().week_start(Weekday::Sunday),
    );
    focus(&mut runtime, &en_label(date(2026, 3, 14)));
    press(&mut runtime, Key::Home);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 1))));
    press(&mut runtime, Key::End);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 31))));
}

#[test]
fn page_keys_page_months_and_shift_pages_years_with_day_clamping() {
    let (mut runtime, _) = mount(
        Some(date(2026, 3, 14)).into(),
        CalendarOptions::new().week_start(Weekday::Sunday),
    );
    focus(&mut runtime, &en_label(date(2026, 3, 14)));
    press(&mut runtime, Key::PageDown);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 4, 14))));
    press_with(&mut runtime, Key::PageDown, shift());
    assert_eq!(focused(&runtime), Some(en_label(date(2027, 4, 14))));

    let (mut runtime, _) = mount(
        Some(date(2026, 1, 31)).into(),
        CalendarOptions::new().week_start(Weekday::Sunday),
    );
    focus(&mut runtime, &en_label(date(2026, 1, 31)));
    press(&mut runtime, Key::PageDown);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 2, 28))));
    press(&mut runtime, Key::PageUp);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 1, 28))));

    let (mut runtime, _) = mount(
        Some(date(2024, 2, 29)).into(),
        CalendarOptions::new().week_start(Weekday::Sunday),
    );
    focus(&mut runtime, &en_label(date(2024, 2, 29)));
    press_with(&mut runtime, Key::PageDown, shift());
    assert_eq!(
        focused(&runtime),
        Some(en_label(date(2025, 2, 28))),
        "29 February clamps to 28 February in a common year"
    );
}

#[test]
fn min_max_disable_cells_and_month_navigation() {
    let options = CalendarOptions::new()
        .week_start(Weekday::Sunday)
        .min(date(2026, 3, 10))
        .max(date(2026, 3, 20));
    let (mut runtime, log) = mount(Some(date(2026, 3, 14)).into(), options);
    assert!(disabled(&runtime, &en_label(date(2026, 3, 9))));
    assert!(disabled(&runtime, &en_label(date(2026, 3, 21))));
    assert!(!disabled(&runtime, &en_label(date(2026, 3, 10))));
    assert!(disabled(&runtime, "Previous month"));
    assert!(disabled(&runtime, "Next month"));

    focus(&mut runtime, &en_label(date(2026, 3, 14)));
    press(&mut runtime, Key::Home);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 10))));
    press(&mut runtime, Key::End);
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 20))));
    press(&mut runtime, Key::ArrowRight);
    assert_eq!(
        focused(&runtime),
        Some(en_label(date(2026, 3, 20))),
        "past max the focus stays"
    );
    press(&mut runtime, Key::PageDown);
    assert_eq!(
        focused(&runtime),
        Some(en_label(date(2026, 3, 20))),
        "a month outside the range is not shown"
    );
    assert!(log.borrow().is_empty(), "focus movement does not select");
}

#[test]
fn a_single_day_range_has_one_enabled_cell_and_no_navigation() {
    let (runtime, _) = mount(
        None.into(),
        CalendarOptions::new()
            .month(zenui_behavior::locale::calendar::YearMonth::from_ym(2026, 3).expect("month"))
            .min(date(2026, 3, 15))
            .max(date(2026, 3, 15)),
    );
    assert!(!disabled(&runtime, &en_label(date(2026, 3, 15))));
    assert!(disabled(&runtime, &en_label(date(2026, 3, 14))));
    assert!(disabled(&runtime, &en_label(date(2026, 3, 16))));
    assert!(disabled(&runtime, "Previous month"));
    assert!(disabled(&runtime, "Next month"));
}

#[test]
fn pointer_click_selects_and_reports_once() {
    let (mut runtime, log) = mount(
        Some(date(2026, 3, 14)).into(),
        CalendarOptions::new().week_start(Weekday::Sunday),
    );
    let target = node_id(&runtime, &en_label(date(2026, 3, 20)));
    runtime
        .dispatch_intent(Intent::click(target))
        .expect("click a day");
    assert_eq!(log.borrow().as_slice(), [Some(date(2026, 3, 20))]);
    assert_eq!(selected(&runtime, &en_label(date(2026, 3, 20))), Some(true));
    assert_eq!(
        selected(&runtime, &en_label(date(2026, 3, 14))),
        Some(false)
    );
}

#[test]
fn enter_selects_the_focused_day() {
    let (mut runtime, log) = mount(
        None.into(),
        CalendarOptions::new()
            .month(zenui_behavior::locale::calendar::YearMonth::from_ym(2026, 3).expect("month"))
            .week_start(Weekday::Sunday),
    );
    focus(&mut runtime, &en_label(date(2026, 3, 1)));
    press(&mut runtime, Key::ArrowRight);
    press(&mut runtime, Key::Enter);
    assert_eq!(log.borrow().as_slice(), [Some(date(2026, 3, 2))]);
    assert_eq!(selected(&runtime, &en_label(date(2026, 3, 2))), Some(true));
}

#[test]
fn a_controlled_selection_only_reports_until_the_parent_writes() {
    let slot: Rc<RefCell<Option<Signal<Option<CivilDate>>>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&log);
    let handler = CalendarHandler::new(move |date, _| record.borrow_mut().push(date));
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let selected = signal(Some(date(2026, 3, 14)));
            *capture.borrow_mut() = Some(selected);
            let mut nodes = mount_calendar(
                CalendarValue::Controlled(selected),
                handler.clone(),
                CalendarOptions::new().week_start(Weekday::Sunday),
            )?
            .into_nodes();
            nodes.push(crate::ui_element(
                "button",
                vec![
                    semantic_label("Write March 20"),
                    on_click0(move || selected.set(Some(date(2026, 3, 20)))),
                ],
                &zenui_style::cascade::Sheet::EMPTY,
                Vec::new(),
                vec![PlanNode::Text(Read::Static("Write".to_owned()))],
            ));
            Ok(MountPlan::new(nodes))
        })
        .expect("mount controlled calendar");
    let target = node_id(&runtime, &en_label(date(2026, 3, 20)));
    runtime
        .dispatch_intent(Intent::click(target))
        .expect("propose March 20");
    assert_eq!(log.borrow().as_slice(), [Some(date(2026, 3, 20))]);
    assert_eq!(
        selected(&runtime, &en_label(date(2026, 3, 20))),
        Some(false),
        "the controlled source did not change"
    );
    assert_eq!(selected(&runtime, &en_label(date(2026, 3, 14))), Some(true));

    let write = node_id(&runtime, "Write March 20");
    runtime
        .dispatch_intent(Intent::click(write))
        .expect("write the controlled date");
    assert_eq!(selected(&runtime, &en_label(date(2026, 3, 20))), Some(true));
    assert_eq!(
        selected(&runtime, &en_label(date(2026, 3, 14))),
        Some(false)
    );
}

#[test]
fn a_controlled_month_proposes_and_converges_after_the_parent_writes() {
    let slot: Rc<RefCell<Option<Signal<zenui_behavior::locale::calendar::YearMonth>>>> =
        Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let log = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&log);
    let month_handler = super::options::CalendarMonthHandler::new(move |month, _| {
        record.borrow_mut().push(month);
    });
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let month = signal(
                zenui_behavior::locale::calendar::YearMonth::from_ym(2026, 3).expect("month"),
            );
            *capture.borrow_mut() = Some(month);
            let mut nodes = mount_calendar(
                Some(date(2026, 3, 14)).into(),
                CalendarHandler::new(|_, _| {}),
                CalendarOptions::new()
                    .week_start(Weekday::Sunday)
                    .month(CalendarMonth::Controlled(month))
                    .on_month_change(month_handler.clone()),
            )?
            .into_nodes();
            nodes.push(crate::ui_element(
                "button",
                vec![
                    semantic_label("Write April"),
                    on_click0(move || {
                        month.set(
                            zenui_behavior::locale::calendar::YearMonth::from_ym(2026, 4)
                                .expect("month"),
                        );
                    }),
                ],
                &zenui_style::cascade::Sheet::EMPTY,
                Vec::new(),
                vec![PlanNode::Text(Read::Static("Write".to_owned()))],
            ));
            Ok(MountPlan::new(nodes))
        })
        .expect("mount controlled month");
    focus(&mut runtime, &en_label(date(2026, 3, 14)));
    press(&mut runtime, Key::PageDown);
    assert_eq!(
        log.borrow().as_slice(),
        [zenui_behavior::locale::calendar::YearMonth::from_ym(2026, 4).expect("month")]
    );
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("March 2026")
            .expect("unchanged title")
            .label(),
        Some("March 2026")
    );
    assert_eq!(focused(&runtime), Some(en_label(date(2026, 3, 14))));

    let write = node_id(&runtime, "Write April");
    runtime
        .dispatch_intent(Intent::click(write))
        .expect("write April");
    runtime
        .presentation()
        .expect("snapshot")
        .find_label("April 2026")
        .expect("the grid follows the controlled month");
}

#[test]
fn week_start_and_locale_drive_headers_names_and_digits() {
    let zh = CalendarOptions::new()
        .locale(LocaleProvider::new(Locale::ZhCn))
        .week_start(Weekday::Monday);
    let (runtime, _) = mount(Some(date(2026, 3, 14)).into(), zh);
    let snapshot = runtime.presentation().expect("snapshot");
    assert!(snapshot.find_label("三月 2026").is_some());
    assert_eq!(
        snapshot
            .find_label("星期一")
            .expect("Monday header")
            .semantics()
            .role(),
        Some(Role::ColumnHeader)
    );
    assert!(
        snapshot
            .find_label("星期六, 2026/3/14")
            .expect("the localized selected day")
            .semantics()
            .state(SnapshotState::Selected)
            == Some(true)
    );

    let ar = CalendarOptions::new().locale(LocaleProvider::new(Locale::ArEg));
    let (runtime, _) = mount(Some(date(2026, 3, 14)).into(), ar);
    let snapshot = runtime.presentation().expect("snapshot");
    assert!(snapshot.find_label("مارس ٢٠٢٦").is_some());
    assert!(
        snapshot
            .find_label("السبت, ١٤/٣/٢٠٢٦")
            .expect("the Arabic selected day")
            .semantics()
            .state(SnapshotState::Selected)
            == Some(true)
    );
}

#[test]
fn a_disabled_date_cannot_be_clicked_or_focused() {
    let (runtime, log) = mount(
        Some(date(2026, 3, 14)).into(),
        CalendarOptions::new()
            .week_start(Weekday::Sunday)
            .disabled_dates(|day| day == date(2026, 3, 20)),
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let cell = snapshot
        .find_label(&en_label(date(2026, 3, 20)))
        .expect("disabled cell");
    assert!(cell.disabled());
    assert_eq!(
        cell.attr("tab-index").and_then(SnapshotAttr::as_bool),
        Some(false)
    );
    let target = cell.id();
    let mut runtime = runtime;
    let _ = runtime.dispatch_intent(Intent::click(target));
    assert!(log.borrow().is_empty());
    assert!(
        runtime.focus_node(target).is_err(),
        "disabled is unfocusable"
    );
}
