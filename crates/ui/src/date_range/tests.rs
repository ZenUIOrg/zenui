//! DateRangePicker 控制器派发的原因：经 `test_seam` 观察，不改变公开回调。

#![allow(unused_braces)]

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::locale::CivilDate;
use zenui_behavior::locale::calendar::DateRange;
use zenui_runtime::{Code, Intent, Key, Modifiers, Runtime};

use super::mount::mount_date_range_picker;
use super::options::DateRangePickerOptions;
use crate::calendar::{DateRangeHandler, DateRangeValue};

fn date(year: i32, month: u8, day: u8) -> CivilDate {
    CivilDate::from_ymd(year, month, day).expect("test date")
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

#[test]
fn the_trigger_opens_with_a_trigger_press_and_enter_commits_with_input_commit() {
    crate::test_seam::take();
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            mount_date_range_picker(
                String::from("Report period"),
                DateRangeValue::from(DateRange::new(date(2026, 3, 1), date(2026, 3, 14))),
                DateRangeHandler::new(|_range, _| {}),
                DateRangePickerOptions::new(),
            )
        })
        .expect("mount date range picker");

    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Open range calendar")
        .expect("the trigger")
        .id();
    runtime
        .dispatch_intent(Intent::click(trigger))
        .expect("open the calendar");
    assert!(
        crate::test_seam::saw_open(ChangeReason::TriggerPress),
        "the DateRangePicker trigger must open with `trigger-press`"
    );

    crate::test_seam::take();
    let input = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "text-input")
        .expect("the start input")
        .id();
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::Enter,
            Code::Other(0),
            mods(),
            false,
        ))
        .expect("enter commits");
    assert!(
        crate::test_seam::saw_closed(ChangeReason::InputCommit),
        "Enter in the DateRangePicker input must close with `input-commit`"
    );
}
