//! DatePicker 的组件级矩阵：打开/关闭、文本提交策略、受控值与焦点。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::locale::CivilDate;
use zenui_presentation::{SnapshotAttr, SnapshotState};
use zenui_runtime::{Code, Intent, Key, Modifiers, MountError, MountPlan, Runtime, Signal, signal};
use zenui_view::{PlanNode, Read, on_click0, semantic_label};

use super::mount::mount_date_picker;
use super::options::{
    DatePickerHandler, DatePickerOpen, DatePickerOpenChange, DatePickerOptions, DatePickerValue,
};
use crate::calendar::controller::date_enabled;

type Log = Rc<RefCell<Vec<Option<CivilDate>>>>;

fn date(year: i32, month: u8, day: u8) -> CivilDate {
    CivilDate::from_ymd(year, month, day).expect("test date")
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

fn alt() -> Modifiers {
    Modifiers::new(false, false, true, false)
}

fn mount(date_value: DatePickerValue, options: DatePickerOptions) -> (Runtime, Log) {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let capture = Rc::clone(&log);
    let handler = DatePickerHandler::new(move |date, _| capture.borrow_mut().push(date));
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            mount_date_picker(
                String::from("Release date"),
                date_value,
                handler.clone(),
                options.clone(),
            )
        })
        .expect("mount date picker");
    (runtime, log)
}

fn input_id(runtime: &Runtime) -> zenui_presentation::NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "text-input")
        .expect("the date input")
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

fn node_id(runtime: &Runtime, label: &str) -> zenui_presentation::NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("element labelled `{label}`"))
        .id()
}

fn focused_tag(runtime: &Runtime) -> Option<&'static str> {
    let snapshot = runtime.presentation().expect("snapshot");
    let id = snapshot.focus()?;
    snapshot.node(id).map(|element| element.tag())
}

fn focused_label(runtime: &Runtime) -> Option<String> {
    let snapshot = runtime.presentation().expect("snapshot");
    let id = snapshot.focus()?;
    snapshot.node(id)?.label().map(str::to_owned)
}

fn overlay_open(runtime: &Runtime) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

fn expanded(runtime: &Runtime) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label("Open calendar")
        .and_then(|element| element.semantics().state(SnapshotState::Expanded))
}

fn focus_input(runtime: &mut Runtime) {
    let id = input_id(runtime);
    runtime.focus_node(id).expect("focus input");
}

fn type_text(runtime: &mut Runtime, text: &str) {
    let id = input_id(runtime);
    runtime.insert_text_node(id, text).expect("type text");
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

fn replace_text(runtime: &mut Runtime, text: &str) {
    let id = input_id(runtime);
    runtime.select_all_node(id).expect("select all");
    type_text(runtime, text);
}

#[test]
fn a_picker_mounts_closed_with_the_formatted_date() {
    let (runtime, log) = mount(Some(date(2026, 3, 14)).into(), DatePickerOptions::new());
    assert_eq!(input_value(&runtime).as_deref(), Some("3/14/2026"));
    assert_eq!(overlay_open(&runtime), Some(false));
    assert_eq!(expanded(&runtime), Some(false));
    assert!(log.borrow().is_empty());
    let snapshot = runtime.presentation().expect("snapshot");
    let input = snapshot
        .elements()
        .find(|element| element.tag() == "text-input")
        .expect("input");
    assert!(
        input
            .semantics()
            .relations()
            .is_some_and(|relations| relations.labelled_by().is_some()),
        "the field label names the input"
    );
}

#[test]
fn the_trigger_opens_the_calendar_and_escape_closes_and_restores_the_input() {
    let (mut runtime, _) = mount(Some(date(2026, 3, 14)).into(), DatePickerOptions::new());
    let trigger = node_id(&runtime, "Open calendar");
    runtime
        .dispatch_intent(Intent::click(trigger))
        .expect("open the calendar");
    assert_eq!(overlay_open(&runtime), Some(true));
    assert_eq!(expanded(&runtime), Some(true));
    let snapshot = runtime.presentation().expect("snapshot");
    let table = snapshot
        .elements()
        .find(|element| element.semantics().role() == Some(zenui_style::vocabulary::Role::Table))
        .expect("calendar grid");
    assert_eq!(
        snapshot.focus(),
        Some(table.id()),
        "the popup receives initial focus"
    );

    press(&mut runtime, Key::ArrowRight);
    assert_eq!(
        focused_label(&runtime).as_deref(),
        Some("Sunday, 3/15/2026")
    );
    press(&mut runtime, Key::Escape);
    assert_eq!(overlay_open(&runtime), Some(false));
    assert_eq!(expanded(&runtime), Some(false));
    assert_eq!(
        focused_tag(&runtime),
        Some("text-input"),
        "Escape restores focus to the input"
    );
}

#[test]
fn a_typed_locale_date_commits_on_enter() {
    let (mut runtime, log) = mount(None.into(), DatePickerOptions::new());
    focus_input(&mut runtime);
    type_text(&mut runtime, "3/14/2026");
    assert_eq!(input_value(&runtime).as_deref(), Some("3/14/2026"));
    assert!(log.borrow().is_empty(), "typing alone does not commit");
    press(&mut runtime, Key::Enter);
    assert_eq!(log.borrow().as_slice(), [Some(date(2026, 3, 14))]);
    assert_eq!(input_value(&runtime).as_deref(), Some("3/14/2026"));
    assert_eq!(input_invalid(&runtime), Some(false));

    let trigger = node_id(&runtime, "Open calendar");
    runtime
        .dispatch_intent(Intent::click(trigger))
        .expect("open");
    assert!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("March 2026")
            .is_some(),
        "the calendar follows the typed date"
    );
}

#[test]
fn canonical_iso_is_accepted_and_normalized() {
    let (mut runtime, log) = mount(None.into(), DatePickerOptions::new());
    focus_input(&mut runtime);
    type_text(&mut runtime, "2026-03-14");
    press(&mut runtime, Key::Enter);
    assert_eq!(log.borrow().as_slice(), [Some(date(2026, 3, 14))]);
    assert_eq!(input_value(&runtime).as_deref(), Some("3/14/2026"));
}

#[test]
fn invalid_text_is_rejected_and_escape_reverts() {
    let (mut runtime, log) = mount(Some(date(2026, 3, 14)).into(), DatePickerOptions::new());
    focus_input(&mut runtime);
    replace_text(&mut runtime, "2026-02-30");
    press(&mut runtime, Key::Enter);
    assert!(log.borrow().is_empty(), "a rejected date never commits");
    assert_eq!(input_value(&runtime).as_deref(), Some("2026-02-30"));
    assert_eq!(input_invalid(&runtime), Some(true));
    assert!(
        runtime
            .texts()
            .iter()
            .any(|text| text == "Enter a date as YYYY-MM-DD."),
        "the documented error text is visible"
    );

    press(&mut runtime, Key::Escape);
    assert_eq!(input_value(&runtime).as_deref(), Some("3/14/2026"));
    assert_eq!(input_invalid(&runtime), Some(false));
}

#[test]
fn clearing_the_text_clears_the_date() {
    let (mut runtime, log) = mount(Some(date(2026, 3, 14)).into(), DatePickerOptions::new());
    focus_input(&mut runtime);
    replace_text(&mut runtime, "");
    let id = input_id(&runtime);
    runtime.select_all_node(id).expect("select all");
    runtime
        .dispatch_intent(Intent::keydown_with(
            id,
            Key::Backspace,
            Code::Backspace,
            mods(),
            false,
        ))
        .expect("clear");
    press(&mut runtime, Key::Enter);
    assert_eq!(log.borrow().as_slice(), [None]);
    assert_eq!(input_value(&runtime).as_deref(), Some(""));
}

#[test]
fn typed_dates_respect_min_max_and_disabled_dates() {
    let options = DatePickerOptions::new()
        .min(date(2026, 3, 10))
        .max(date(2026, 3, 20))
        .disabled_dates(|day| day == date(2026, 3, 15));
    let (mut runtime, log) = mount(None.into(), options);
    focus_input(&mut runtime);
    type_text(&mut runtime, "2026-03-09");
    press(&mut runtime, Key::Enter);
    assert!(log.borrow().is_empty());
    assert_eq!(input_invalid(&runtime), Some(true));

    replace_text(&mut runtime, "2026-03-15");
    press(&mut runtime, Key::Enter);
    assert!(log.borrow().is_empty(), "a disabled date never commits");

    replace_text(&mut runtime, "2026-03-16");
    press(&mut runtime, Key::Enter);
    assert_eq!(log.borrow().as_slice(), [Some(date(2026, 3, 16))]);
    assert_eq!(input_invalid(&runtime), Some(false));
}

#[test]
fn a_controlled_date_waits_for_the_parent() {
    let slot: Rc<RefCell<Option<Signal<Option<CivilDate>>>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&log);
    let handler = DatePickerHandler::new(move |date, _| record.borrow_mut().push(date));
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let selected = signal(None);
            *capture.borrow_mut() = Some(selected);
            let mut nodes = mount_date_picker(
                String::from("Release date"),
                DatePickerValue::Controlled(selected),
                handler.clone(),
                DatePickerOptions::new(),
            )?
            .into_nodes();
            nodes.push(crate::ui_element(
                "button",
                vec![
                    semantic_label("Write March 14"),
                    on_click0(move || selected.set(Some(date(2026, 3, 14)))),
                ],
                &zenui_style::cascade::Sheet::EMPTY,
                Vec::new(),
                vec![PlanNode::Text(Read::Static("Write".to_owned()))],
            ));
            Ok(MountPlan::new(nodes))
        })
        .expect("mount controlled picker");
    focus_input(&mut runtime);
    type_text(&mut runtime, "3/14/2026");
    press(&mut runtime, Key::Enter);
    assert_eq!(log.borrow().as_slice(), [Some(date(2026, 3, 14))]);
    assert_eq!(
        input_value(&runtime).as_deref(),
        Some(""),
        "the rejected proposal reverts to the controlled value"
    );

    let write = node_id(&runtime, "Write March 14");
    runtime
        .dispatch_intent(Intent::click(write))
        .expect("write the controlled date");
    assert_eq!(input_value(&runtime).as_deref(), Some("3/14/2026"));
}

#[test]
fn a_controlled_open_only_reports_the_proposal() {
    let slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let changes: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&changes);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let open = signal(false);
            *capture.borrow_mut() = Some(open);
            let mut nodes = mount_date_picker(
                String::from("Release date"),
                Some(date(2026, 3, 14)).into(),
                DatePickerHandler::new(|_, _| {}),
                DatePickerOptions::new()
                    .open(DatePickerOpen::Controlled(open))
                    .on_open_change(DatePickerOpenChange::new(move |value, _| {
                        record.borrow_mut().push(value);
                    })),
            )?
            .into_nodes();
            nodes.push(crate::ui_element(
                "button",
                vec![
                    semantic_label("Write open"),
                    on_click0(move || open.set(true)),
                ],
                &zenui_style::cascade::Sheet::EMPTY,
                Vec::new(),
                vec![PlanNode::Text(Read::Static("Write".to_owned()))],
            ));
            Ok(MountPlan::new(nodes))
        })
        .expect("mount controlled open");
    let trigger = node_id(&runtime, "Open calendar");
    runtime
        .dispatch_intent(Intent::click(trigger))
        .expect("propose open");
    assert_eq!(changes.borrow().as_slice(), [true]);
    assert_eq!(
        overlay_open(&runtime),
        Some(false),
        "the controlled source still says closed"
    );
    let write = node_id(&runtime, "Write open");
    runtime
        .dispatch_intent(Intent::click(write))
        .expect("write open");
    // 直接使用 Runtime 的嵌入方与宿主一样显式驱动提交观察。
    runtime
        .settle_observations()
        .expect("settle the controlled observation");
    assert_eq!(overlay_open(&runtime), Some(true));
    assert_eq!(expanded(&runtime), Some(true));
}

#[test]
fn an_access_key_focuses_the_input() {
    let (mut runtime, _) = mount(
        Some(date(2026, 3, 14)).into(),
        DatePickerOptions::new().access_key('d'),
    );
    let input = input_id(&runtime);
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::Character('d'),
            Code::Key('d'),
            alt(),
            false,
        ))
        .expect("access key");
    assert_eq!(focused_tag(&runtime), Some("text-input"));
}

#[test]
fn an_initial_date_outside_the_range_is_a_mount_error() {
    let mut runtime = Runtime::new();
    let result = runtime.mount(|| {
        mount_date_picker(
            String::from("Release date"),
            Some(date(2026, 3, 1)).into(),
            DatePickerHandler::new(|_, _| {}),
            DatePickerOptions::new().min(date(2026, 3, 10)),
        )
    });
    assert!(matches!(result, Err(MountError::Component("DatePicker"))));
}

#[test]
fn the_range_helpers_are_shared_with_the_calendar() {
    assert!(date_enabled(date(2026, 3, 14), None, None, &None));
    assert!(date_enabled(
        date(2026, 3, 14),
        Some(date(2026, 3, 14)),
        Some(date(2026, 3, 14)),
        &None
    ));
    assert!(!date_enabled(
        date(2026, 3, 13),
        Some(date(2026, 3, 14)),
        None,
        &None
    ));
}

#[test]
fn committing_an_unchanged_date_does_not_notify() {
    let (mut runtime, log) = mount(Some(date(2026, 3, 14)).into(), DatePickerOptions::new());
    focus_input(&mut runtime);
    press(&mut runtime, Key::Enter);
    assert!(
        log.borrow().is_empty(),
        "the committed text already matches the date"
    );
    assert_eq!(input_value(&runtime).as_deref(), Some("3/14/2026"));
}

#[test]
fn a_controlled_date_converges_on_a_synchronous_parent_write() {
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let selected = signal(None);
            let write = selected;
            mount_date_picker(
                String::from("Release date"),
                DatePickerValue::Controlled(selected),
                DatePickerHandler::new(move |date, _| write.set(date)),
                DatePickerOptions::new(),
            )
        })
        .expect("mount the synchronously controlled picker");
    focus_input(&mut runtime);
    type_text(&mut runtime, "3/14/2026");
    press(&mut runtime, Key::Enter);
    assert_eq!(input_value(&runtime).as_deref(), Some("3/14/2026"));
    let trigger = node_id(&runtime, "Open calendar");
    runtime
        .dispatch_intent(Intent::click(trigger))
        .expect("open");
    assert!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("March 2026")
            .is_some()
    );
}

#[test]
fn the_trigger_opens_with_a_trigger_press_and_enter_commits_with_input_commit() {
    crate::test_seam::take();
    let (mut runtime, _) = mount(Some(date(2026, 3, 14)).into(), DatePickerOptions::new());

    // 触发按钮是 trigger 激活：不是控制器调用。
    let trigger = node_id(&runtime, "Open calendar");
    runtime
        .dispatch_intent(Intent::click(trigger))
        .expect("open the calendar");
    assert!(
        crate::test_seam::saw_open(ChangeReason::TriggerPress),
        "the DatePicker trigger must open with `trigger-press`"
    );

    // Enter 提交了已输入的内容：关闭原因不是程序化调用。
    crate::test_seam::take();
    let input = input_id(&runtime);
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
        "Enter in the DatePicker input must close with `input-commit`"
    );
}

#[test]
fn picking_a_day_in_the_calendar_closes_with_an_item_press_reason() {
    crate::test_seam::take();
    let (mut runtime, _) = mount(Some(date(2026, 3, 14)).into(), DatePickerOptions::new());
    let trigger = node_id(&runtime, "Open calendar");
    runtime
        .dispatch_intent(Intent::click(trigger))
        .expect("open the calendar");
    crate::test_seam::take();

    let day = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Saturday, 3/21/2026")
        .expect("a day cell")
        .id();
    runtime
        .dispatch_intent(Intent::click(day))
        .expect("pick a day");

    assert!(
        crate::test_seam::saw_closed(ChangeReason::ItemPress),
        "picking a date in the calendar must close with `item-press`"
    );
}
