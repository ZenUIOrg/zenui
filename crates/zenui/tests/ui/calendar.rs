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
                        on_change={|_date: Option<CivilDate>| {}}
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
                        on_change={|_date: Option<CivilDate>| {}}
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
