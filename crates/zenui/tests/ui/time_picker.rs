//! `TimePicker` 的公共入口矩阵：locale 格式、严格解析、有界步进与清空。
//!
//! 用例只经 `zenui::ui` 挂载组件，用 runtime 的公开输入入口驱动文本与
//! 键盘；断言读取已提交快照的编辑器值与无效语义。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::{SnapshotAttr, SnapshotState};
use zenui::ui::behavior::locale::{Locale, LocaleProvider, TimeOfDay};
use zenui::ui::{TimePicker, TimePickerHandler, TimePickerOptions, TimePickerValue};

type Log = Rc<RefCell<Vec<Option<TimeOfDay>>>>;

fn time(hour: u8, minute: u8, second: u8) -> TimeOfDay {
    TimeOfDay::new(hour, minute, second).expect("test time")
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

fn input_id(runtime: &Runtime) -> NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "text-input")
        .expect("a time input")
        .id()
}

fn input_value(runtime: &Runtime) -> Option<String> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "text-input")
        .and_then(|element| element.text_value().map(str::to_owned))
}

fn input_invalid(runtime: &Runtime) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "text-input")
        .and_then(|element| element.semantics().state(SnapshotState::Invalid))
}

fn type_text(runtime: &mut Runtime, text: &str) {
    let id = input_id(runtime);
    runtime.insert_text_node(id, text).expect("type text");
}

fn replace_text(runtime: &mut Runtime, text: &str) {
    let id = input_id(runtime);
    runtime.select_all_node(id).expect("select all");
    type_text(runtime, text);
}

fn focus_input(runtime: &mut Runtime) {
    let id = input_id(runtime);
    runtime.focus_node(id).expect("focus input");
}

fn press(runtime: &mut Runtime, key: Key) {
    let target = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("a focused node");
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

fn mount(value: TimePickerValue, options: TimePickerOptions) -> (Runtime, Log) {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let capture = Rc::clone(&log);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            view! {
                <TimePicker
                    label="Starts at"
                    time={value.clone()}
                    on_change={TimePickerHandler::new(move |next: Option<TimeOfDay>| {
                        capture.borrow_mut().push(next)
                    })}
                    options={options.clone()}
                />
            }
        })
        .expect("mount time picker");
    (runtime, log)
}

fn bounded() -> TimePickerOptions {
    TimePickerOptions::new()
        .min(time(8, 0, 0))
        .max(time(17, 0, 0))
        .step_minutes(15)
}

#[test]
fn the_input_uses_the_locale_pattern_and_steps_within_bounds() {
    let (mut runtime, log) = mount(Some(time(9, 30, 0)).into(), bounded());
    assert_eq!(input_value(&runtime).as_deref(), Some("9:30 AM"));

    focus_input(&mut runtime);
    press(&mut runtime, Key::ArrowUp);
    assert_eq!(input_value(&runtime).as_deref(), Some("9:45 AM"));
    assert_eq!(log.borrow().last().cloned(), Some(Some(time(9, 45, 0))));
    press(&mut runtime, Key::ArrowUp);
    assert_eq!(input_value(&runtime).as_deref(), Some("10:00 AM"));

    press(&mut runtime, Key::End);
    assert_eq!(input_value(&runtime).as_deref(), Some("5:00 PM"));
    press(&mut runtime, Key::ArrowUp);
    assert_eq!(
        input_value(&runtime).as_deref(),
        Some("5:00 PM"),
        "stepping past the upper bound stays on the bound"
    );
    press(&mut runtime, Key::Home);
    assert_eq!(input_value(&runtime).as_deref(), Some("8:00 AM"));
    press(&mut runtime, Key::ArrowDown);
    assert_eq!(input_value(&runtime).as_deref(), Some("8:00 AM"));
    assert_eq!(
        log.borrow().len(),
        4,
        "steps that stay on a bound do not fire another change"
    );
}

#[test]
fn typed_times_are_strict_and_out_of_bounds_or_partial_input_is_rejected() {
    let (mut runtime, log) = mount(Some(time(9, 30, 0)).into(), bounded());
    focus_input(&mut runtime);

    replace_text(&mut runtime, "11:45 PM");
    press(&mut runtime, Key::Enter);
    assert_eq!(input_invalid(&runtime), Some(true));
    assert_eq!(
        input_value(&runtime).as_deref(),
        Some("11:45 PM"),
        "invalid text is preserved"
    );
    assert!(log.borrow().is_empty());

    replace_text(&mut runtime, "4:15 PM");
    press(&mut runtime, Key::Enter);
    assert_eq!(input_invalid(&runtime), Some(false));
    assert_eq!(input_value(&runtime).as_deref(), Some("4:15 PM"));
    assert_eq!(log.borrow().last().cloned(), Some(Some(time(16, 15, 0))));

    for text in ["1:00", "23:00", "07:05", "25:00"] {
        replace_text(&mut runtime, text);
        press(&mut runtime, Key::Enter);
        assert_eq!(input_invalid(&runtime), Some(true), "`{text}`");
        assert_eq!(input_value(&runtime).as_deref(), Some(text));
    }
    assert_eq!(log.borrow().len(), 1);

    // 空文本清除时间；字段回到有效。
    replace_text(&mut runtime, "");
    press(&mut runtime, Key::Enter);
    assert_eq!(input_value(&runtime).as_deref(), Some(""));
    assert_eq!(log.borrow().last().cloned(), Some(None));
}

#[test]
fn canonical_24_hour_text_is_locale_independent() {
    let (mut runtime, log) = mount(
        TimePickerValue::Uncontrolled(None),
        TimePickerOptions::new()
            .min(time(8, 0, 0))
            .max(time(18, 0, 0)),
    );
    focus_input(&mut runtime);
    replace_text(&mut runtime, "13:30");
    press(&mut runtime, Key::Enter);
    assert_eq!(log.borrow().last().cloned(), Some(Some(time(13, 30, 0))));
    assert_eq!(input_value(&runtime).as_deref(), Some("1:30 PM"));
}

#[test]
fn a_zh_cn_picker_uses_24_hour_display_and_parsing() {
    let (mut runtime, log) = mount(
        TimePickerValue::Uncontrolled(None),
        TimePickerOptions::new()
            .locale(LocaleProvider::new(Locale::ZhCn))
            .min(time(9, 0, 0)),
    );
    focus_input(&mut runtime);
    press(&mut runtime, Key::ArrowUp);
    assert_eq!(
        input_value(&runtime).as_deref(),
        Some("09:00"),
        "up from empty starts at the lower bound in the locale pattern"
    );
    replace_text(&mut runtime, "13:30");
    press(&mut runtime, Key::Enter);
    assert_eq!(input_value(&runtime).as_deref(), Some("13:30"));
    assert_eq!(log.borrow().last().cloned(), Some(Some(time(13, 30, 0))));
}

#[test]
fn without_bounds_steps_wrap_at_midnight() {
    let (mut runtime, _) = mount(
        Some(time(23, 50, 0)).into(),
        TimePickerOptions::new().step_minutes(15),
    );
    focus_input(&mut runtime);
    press(&mut runtime, Key::ArrowUp);
    assert_eq!(input_value(&runtime).as_deref(), Some("12:05 AM"));
    press(&mut runtime, Key::ArrowDown);
    assert_eq!(input_value(&runtime).as_deref(), Some("11:50 PM"));
}

#[test]
fn readonly_and_disabled_pickers_refuse_edits() {
    let (mut runtime, log) = mount(
        Some(time(9, 30, 0)).into(),
        TimePickerOptions::new().read_only(true),
    );
    focus_input(&mut runtime);
    press(&mut runtime, Key::ArrowUp);
    assert_eq!(input_value(&runtime).as_deref(), Some("9:30 AM"));
    assert!(log.borrow().is_empty(), "read-only refuses stepping");

    let (mut runtime, log) = mount(
        Some(time(9, 30, 0)).into(),
        TimePickerOptions::new().disabled(true),
    );
    let input = input_id(&runtime);
    let presenting = runtime.presentation().expect("snapshot");
    let element = presenting.node(input).expect("input");
    assert_eq!(
        element.attr("disabled").and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    let _ = runtime.insert_text_node(input, "10:00 AM");
    assert_eq!(input_value(&runtime).as_deref(), Some("9:30 AM"));
    assert!(log.borrow().is_empty(), "disabled refuses edits");
}

#[test]
fn a_zero_step_or_inverted_bounds_is_a_mount_error() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let zero = runtime.mount(|| {
        view! {
            <TimePicker
                label="Starts at"
                time={Option::<TimeOfDay>::None}
                on_change={|_: Option<TimeOfDay>| {}}
                options={TimePickerOptions::new().step_minutes(0)}
            />
        }
    });
    assert!(zero.is_err(), "a zero step is rejected");

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let inverted = runtime.mount(|| {
        view! {
            <TimePicker
                label="Starts at"
                time={Option::<TimeOfDay>::None}
                on_change={|_: Option<TimeOfDay>| {}}
                options={TimePickerOptions::new()
                    .min(time(17, 0, 0))
                    .max(time(9, 0, 0))}
            />
        }
    });
    assert!(inverted.is_err(), "min > max is rejected");

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let outside = runtime.mount(|| {
        view! {
            <TimePicker
                label="Starts at"
                time={time(7, 0, 0)}
                on_change={|_: Option<TimeOfDay>| {}}
                options={TimePickerOptions::new().min(time(9, 0, 0))}
            />
        }
    });
    assert!(
        outside.is_err(),
        "an initial time outside the bounds is rejected like DatePicker"
    );
}
