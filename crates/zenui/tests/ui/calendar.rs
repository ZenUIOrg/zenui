//! Calendar 与 DatePicker 的公共入口 harness：只经 `zenui::ui` 挂载。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::SnapshotState;
use zenui::ui::behavior::locale::calendar::{MonthGrid, YearMonth, iso_week};
use zenui::ui::behavior::locale::{CivilDate, Weekday};
use zenui::ui::{Calendar, CalendarOptions, CalendarValue, DatePicker, DatePickerOptions};

fn date(year: i32, month: u8, day: u8) -> CivilDate {
    CivilDate::from_ymd(year, month, day).expect("test date")
}

#[test]
fn the_calendar_mounts_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <Calendar
                        selected={CalendarValue::Uncontrolled(Some(date(2026, 3, 14)))}
                        on_change={|_date: Option<CivilDate>, _| {}}
                        options={CalendarOptions::new()
                            .week_start(Weekday::Monday)
                            .today(date(2026, 3, 14))}
                    />
                </view>
            }
        })
        .expect("mount calendar");
    let snapshot = runtime.presentation().expect("snapshot");
    assert!(
        snapshot.find_label("March 2026").is_some(),
        "the grid publishes its month name"
    );
    assert_eq!(
        snapshot
            .find_label("Saturday, 3/14/2026")
            .expect("the selected day")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true)
    );
}

#[test]
fn the_date_picker_mounts_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <DatePicker
                        label="Release date"
                        date={Some(date(2026, 3, 14))}
                        on_change={|_date: Option<CivilDate>, _| {}}
                        options={DatePickerOptions::new().today(date(2026, 3, 14))}
                    />
                </view>
            }
        })
        .expect("mount date picker");
    let snapshot = runtime.presentation().expect("snapshot");
    let input = snapshot
        .elements()
        .find(|element| element.tag() == "text-input")
        .expect("input");
    assert_eq!(input.text_value(), Some("3/14/2026"));
    assert_eq!(
        snapshot
            .find_label("Open calendar")
            .expect("trigger")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(false)
    );
}

#[test]
fn the_calendar_date_math_is_reachable_through_the_public_path() {
    let month = YearMonth::from_ym(2026, 3).expect("month");
    let grid = MonthGrid::new(month, Weekday::Monday);
    assert_eq!(grid.cell(0, 0), Some(date(2026, 2, 23)));
    let week = iso_week(date(2026, 3, 14)).expect("ISO week");
    assert_eq!((week.year(), week.week()), (2026, 11));
}

fn press_pointer(runtime: &mut Runtime, node: NodeId, pointer_type: PointerType) {
    let rect = Rect::new(0.0, 0.0, 40.0, 32.0);
    let path = HitPath::new(vec![HitLevel::new(node, rect)]);
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        runtime
            .dispatch_pointer(
                PointerInput::new(kind, 1, pointer_type, Point::new(10.0, 10.0))
                    .with_button(Some(MouseButton::Primary))
                    .with_buttons(if kind == PointerEventKind::Down {
                        PointerButtons::new(true, false, false)
                    } else {
                        PointerButtons::NONE
                    })
                    .with_hit_path(Some(path.clone())),
            )
            .expect("pointer turn");
    }
}

#[test]
fn calendar_and_date_picker_change_details_and_cancel() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type DateLog = Rc<RefCell<Vec<(Option<CivilDate>, ChangeReason, ChangeSource)>>>;
    type MonthLog = Rc<RefCell<Vec<(YearMonth, ChangeReason, ChangeSource)>>>;

    let date_log: DateLog = Rc::new(RefCell::new(Vec::new()));
    let month_log: MonthLog = Rc::new(RefCell::new(Vec::new()));
    let cancel_date = Rc::new(Cell::new(false));
    let cancel_month = Rc::new(Cell::new(false));

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let date_log = Rc::clone(&date_log);
            let month_log = Rc::clone(&month_log);
            let cancel_date = Rc::clone(&cancel_date);
            let cancel_month = Rc::clone(&cancel_month);
            move || {
                view! {
                    <Calendar
                        selected={CalendarValue::Uncontrolled(Some(date(2026, 3, 14)))}
                        on_change={move |selected: Option<CivilDate>, details: ChangeDetails| {
                            date_log.borrow_mut().push((
                                selected,
                                details.reason(),
                                details.source(),
                            ));
                            if cancel_date.get() {
                                details.cancel();
                            }
                        }}
                        options={CalendarOptions::new()
                            .today(date(2026, 3, 14))
                            .on_month_change(move |month: YearMonth, details: ChangeDetails| {
                                month_log.borrow_mut().push((
                                    month,
                                    details.reason(),
                                    details.source(),
                                ));
                                if cancel_month.get() {
                                    details.cancel();
                                }
                            })}
                    />
                }
            }
        })
        .expect("mount calendar");

    let day15 = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Sunday, 3/15/2026")
        .expect("day 15")
        .id();
    press_pointer(&mut runtime, day15, PointerType::Touch);

    // 取消下一次日期选择。
    cancel_date.set(true);
    let day16 = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Monday, 3/16/2026")
        .expect("day 16")
        .id();
    press_pointer(&mut runtime, day16, PointerType::Mouse);
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("Sunday, 3/15/2026")
            .expect("day 15")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true),
        "canceled calendar change keeps March 15 selected"
    );

    // 月份切换按钮：NextPress + Mouse，取消 PreviousPress + Pen。
    let next_btn = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Next month")
        .expect("next")
        .id();
    press_pointer(&mut runtime, next_btn, PointerType::Mouse);
    assert!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("April 2026")
            .is_some()
    );
    cancel_month.set(true);
    let prev_btn = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Previous month")
        .expect("prev")
        .id();
    press_pointer(&mut runtime, prev_btn, PointerType::Pen);
    assert!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("April 2026")
            .is_some(),
        "canceled month change keeps April 2026"
    );

    assert_eq!(
        *date_log.borrow(),
        vec![
            (
                Some(date(2026, 3, 15)),
                ChangeReason::ItemPress,
                ChangeSource::Touch
            ),
            (
                Some(date(2026, 3, 16)),
                ChangeReason::ItemPress,
                ChangeSource::Mouse
            ),
        ]
    );
    assert_eq!(
        *month_log.borrow(),
        vec![
            (
                YearMonth::from_ym(2026, 4).expect("April"),
                ChangeReason::NextPress,
                ChangeSource::Mouse
            ),
            (
                YearMonth::from_ym(2026, 3).expect("March"),
                ChangeReason::PreviousPress,
                ChangeSource::Pen
            ),
        ]
    );

    // DatePicker：Enter 提交触发 InputCommit + Keyboard；cancel() 阻止提交。
    let picker_log: DateLog = Rc::new(RefCell::new(Vec::new()));
    let picker_cancel = Rc::new(Cell::new(true));
    let mut picker_rt = Runtime::with_clock(FakeClock::new());
    picker_rt
        .mount({
            let picker_log = Rc::clone(&picker_log);
            let picker_cancel = Rc::clone(&picker_cancel);
            move || {
                view! {
                    <DatePicker
                        label="Release date"
                        date={Some(date(2026, 3, 14))}
                        on_change={move |selected: Option<CivilDate>, details: ChangeDetails| {
                            picker_log.borrow_mut().push((
                                selected,
                                details.reason(),
                                details.source(),
                            ));
                            if picker_cancel.get() {
                                details.cancel();
                            }
                        }}
                        options={DatePickerOptions::new().today(date(2026, 3, 14))}
                    />
                }
            }
        })
        .expect("mount picker");
    let input = picker_rt
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|el| el.tag() == "text-input")
        .expect("input")
        .id();
    picker_rt.focus_node(input).expect("focus");
    picker_rt.select_all_node(input).expect("select all");
    picker_rt
        .insert_text_node(input, "3/20/2026")
        .expect("type");
    picker_rt.keydown_node(input, Key::Enter).expect("enter");
    assert_eq!(
        *picker_log.borrow(),
        vec![(
            Some(date(2026, 3, 20)),
            ChangeReason::InputCommit,
            ChangeSource::Keyboard
        )]
    );
    // 取消后未提交新日期：Escape 还原为原已提交值 3/14/2026。
    picker_rt.keydown_node(input, Key::Escape).expect("escape");
    assert_eq!(
        picker_rt
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .text_value(),
        Some("3/14/2026")
    );
}
