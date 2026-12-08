//! `DateRangePicker` 的公共入口矩阵：两个日期输入、有序提交、弹层日历与
//! 边界裁剪。范围日历本身的键盘与预览矩阵在 `zenui-ui` 的内部目标里覆盖；
//! 这里验证组件组合与 UIA 投影。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::{SnapshotAttr, SnapshotState};
use zenui::style::vocabulary::Role;
use zenui::ui::behavior::locale::CivilDate;
use zenui::ui::behavior::locale::calendar::DateRange;
use zenui::ui::{DateRangePicker, DateRangePickerOptions, DateRangeValue};

type Log = Rc<RefCell<Vec<Option<DateRange>>>>;

fn date(year: i32, month: u8, day: u8) -> CivilDate {
    CivilDate::from_ymd(year, month, day).expect("test date")
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

fn node_id(runtime: &Runtime, label: &str) -> NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("element labelled `{label}`"))
        .id()
}

fn input_value(runtime: &Runtime, label: &str) -> Option<String> {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .and_then(|element| element.text_value().map(str::to_owned))
}

fn invalid_text(runtime: &Runtime, text: &str) -> bool {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .any(|element| element.semantics().role() == Some(Role::Alert) && element.text() == text)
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
        .find_label("Open range calendar")
        .and_then(|element| element.semantics().state(SnapshotState::Expanded))
}

fn focused_label(runtime: &Runtime) -> Option<String> {
    let snapshot = runtime.presentation().expect("snapshot");
    let id = snapshot.focus()?;
    snapshot.node(id)?.label().map(str::to_owned)
}

fn replace_input(runtime: &mut Runtime, label: &str, text: &str) {
    let id = node_id(runtime, label);
    runtime.focus_node(id).expect("focus input");
    runtime.select_all_node(id).expect("select all");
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

fn mount(range: DateRangeValue, options: DateRangePickerOptions) -> (Runtime, Log) {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let capture = Rc::clone(&log);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            view! {
                <DateRangePicker
                    label="Report period"
                    range={range.clone()}
                    on_change={move |next: Option<DateRange>, _| {
                        capture.borrow_mut().push(next)
                    }}
                    options={options.clone()}
                />
            }
        })
        .expect("mount date range picker");
    (runtime, log)
}

fn bounded() -> DateRangePickerOptions {
    DateRangePickerOptions::new()
        .today(date(2026, 3, 14))
        .min(date(2026, 3, 10))
        .max(date(2026, 3, 20))
}

#[test]
fn both_inputs_show_the_committed_range_in_the_locale_pattern() {
    let initial = DateRange::new(date(2026, 3, 10), date(2026, 3, 14));
    let (runtime, log) = mount(initial.into(), bounded());
    assert_eq!(
        input_value(&runtime, "Start date").as_deref(),
        Some("3/10/2026")
    );
    assert_eq!(
        input_value(&runtime, "End date").as_deref(),
        Some("3/14/2026")
    );
    assert!(log.borrow().is_empty());
    assert_eq!(overlay_open(&runtime), Some(false));
    assert_eq!(expanded(&runtime), Some(false));
}

#[test]
fn editing_one_endpoint_clamps_the_other_and_keeps_the_range_ordered() {
    let initial = DateRange::new(date(2026, 3, 10), date(2026, 3, 14));
    let (mut runtime, log) = mount(initial.into(), bounded());

    // 先放宽结束端点，再移动起始端点：范围保持有序且两端都收敛。
    replace_input(&mut runtime, "End date", "3/20/2026");
    press(&mut runtime, Key::Enter);
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::new(date(2026, 3, 10), date(2026, 3, 20))))
    );
    replace_input(&mut runtime, "Start date", "3/15/2026");
    press(&mut runtime, Key::Enter);
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::new(date(2026, 3, 15), date(2026, 3, 20))))
    );
    assert_eq!(
        input_value(&runtime, "Start date").as_deref(),
        Some("3/15/2026")
    );
    assert_eq!(
        input_value(&runtime, "End date").as_deref(),
        Some("3/20/2026")
    );
}

#[test]
fn a_start_beyond_the_end_clamps_the_end_to_the_start() {
    let initial = DateRange::new(date(2026, 3, 10), date(2026, 3, 14));
    let (mut runtime, log) = mount(initial.into(), bounded());
    replace_input(&mut runtime, "Start date", "3/18/2026");
    press(&mut runtime, Key::Enter);
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::new(date(2026, 3, 18), date(2026, 3, 18)))),
        "a start beyond the end lifts the end instead of producing a reversed range"
    );
    assert_eq!(
        input_value(&runtime, "End date").as_deref(),
        Some("3/18/2026")
    );

    // 终点早于起点时把起点压到终点。
    replace_input(&mut runtime, "End date", "3/12/2026");
    press(&mut runtime, Key::Enter);
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::new(date(2026, 3, 12), date(2026, 3, 12))))
    );
    assert_eq!(
        input_value(&runtime, "Start date").as_deref(),
        Some("3/12/2026")
    );
}

#[test]
fn simultaneous_drafts_are_sorted_at_commit() {
    let initial = DateRange::new(date(2026, 3, 10), date(2026, 3, 14));
    let (mut runtime, log) = mount(initial.into(), bounded());
    let start = node_id(&runtime, "Start date");
    let end = node_id(&runtime, "End date");
    runtime.focus_node(start).expect("focus start");
    runtime.select_all_node(start).expect("select all");
    runtime
        .insert_text_node(start, "3/20/2026")
        .expect("start draft");
    runtime.select_all_node(end).expect("select end");
    runtime
        .insert_text_node(end, "3/15/2026")
        .expect("end draft");
    runtime.focus_node(start).expect("focus start again");
    press(&mut runtime, Key::Enter);
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::new(date(2026, 3, 15), date(2026, 3, 20)))),
        "two pending drafts are ordered at the type boundary"
    );
    assert_eq!(
        input_value(&runtime, "Start date").as_deref(),
        Some("3/15/2026")
    );
    assert_eq!(
        input_value(&runtime, "End date").as_deref(),
        Some("3/20/2026")
    );
}

#[test]
fn a_single_endpoint_or_an_out_of_bounds_endpoint_is_rejected() {
    let initial = DateRange::new(date(2026, 3, 10), date(2026, 3, 14));
    let (mut runtime, log) = mount(initial.into(), bounded());

    replace_input(&mut runtime, "End date", "");
    press(&mut runtime, Key::Enter);
    assert!(invalid_text(&runtime, "Enter each date as YYYY-MM-DD."));
    assert_eq!(input_value(&runtime, "End date").as_deref(), Some(""));
    assert!(log.borrow().is_empty(), "a half range is not committed");

    replace_input(&mut runtime, "End date", "3/25/2026");
    press(&mut runtime, Key::Enter);
    assert!(invalid_text(&runtime, "Enter each date as YYYY-MM-DD."));
    assert!(
        log.borrow().is_empty(),
        "an endpoint outside min/max is rejected"
    );

    replace_input(&mut runtime, "End date", "tomorrow");
    press(&mut runtime, Key::Enter);
    assert!(invalid_text(&runtime, "Enter each date as YYYY-MM-DD."));
    assert_eq!(
        input_value(&runtime, "End date").as_deref(),
        Some("tomorrow")
    );

    replace_input(&mut runtime, "End date", "3/18/2026");
    press(&mut runtime, Key::Enter);
    assert!(!invalid_text(&runtime, "Enter each date as YYYY-MM-DD."));
    assert_eq!(
        log.borrow().last().cloned(),
        Some(Some(DateRange::new(date(2026, 3, 10), date(2026, 3, 18))))
    );
}

#[test]
fn the_trigger_opens_the_range_calendar_and_escape_restores_focus() {
    let initial = DateRange::new(date(2026, 3, 10), date(2026, 3, 14));
    let (mut runtime, _) = mount(initial.into(), bounded());

    let trigger = node_id(&runtime, "Open range calendar");
    runtime.click_node(trigger).expect("open the calendar");
    assert_eq!(overlay_open(&runtime), Some(true));
    assert_eq!(expanded(&runtime), Some(true));

    let presenting = runtime.presentation().expect("snapshot");
    let table = presenting
        .elements()
        .find(|element| element.semantics().role() == Some(Role::Table))
        .expect("the range grid");
    assert_eq!(
        table.semantics().state(SnapshotState::MultiSelectable),
        Some(true)
    );
    let selected = presenting
        .elements()
        .filter(|element| {
            element.semantics().role() == Some(Role::Cell)
                && element.semantics().state(SnapshotState::Selected) == Some(true)
        })
        .count();
    assert_eq!(selected, 5);

    press(&mut runtime, Key::Escape);
    assert_eq!(overlay_open(&runtime), Some(false));
    assert_eq!(expanded(&runtime), Some(false));
    assert_eq!(
        focused_label(&runtime).as_deref(),
        Some("Start date"),
        "Escape restores focus to the attached input"
    );
}

#[test]
fn an_uncontrolled_initial_range_is_clamped_to_the_bounds() {
    let initial = DateRange::new(date(2026, 3, 1), date(2026, 3, 25));
    let (runtime, _) = mount(initial.into(), bounded());
    assert_eq!(
        input_value(&runtime, "Start date").as_deref(),
        Some("3/10/2026")
    );
    assert_eq!(
        input_value(&runtime, "End date").as_deref(),
        Some("3/20/2026")
    );
}

#[test]
fn alt_down_opens_from_the_start_input() {
    let initial = DateRange::new(date(2026, 3, 10), date(2026, 3, 14));
    let (mut runtime, _) = mount(initial.into(), bounded());
    let start = node_id(&runtime, "Start date");
    runtime.focus_node(start).expect("focus start");
    let alt_down = Modifiers::new(false, false, true, false);
    runtime
        .dispatch_intent(Intent::keydown_with(
            start,
            Key::ArrowDown,
            Code::Other(0),
            alt_down,
            false,
        ))
        .expect("alt+down");
    assert_eq!(overlay_open(&runtime), Some(true));
}

#[test]
fn date_range_picker_change_details_and_cancel() {
    use std::cell::Cell;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type RangeLog = Rc<RefCell<Vec<(Option<DateRange>, ChangeReason, ChangeSource)>>>;
    let seen: RangeLog = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(Cell::new(true));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                view! {
                    <DateRangePicker
                        label="Report period"
                        range={DateRangeValue::Uncontrolled(Some(DateRange::new(
                            date(2026, 3, 10),
                            date(2026, 3, 14),
                        )))}
                        on_change={move |next: Option<DateRange>, details: ChangeDetails| {
                            seen.borrow_mut().push((
                                next,
                                details.reason(),
                                details.source(),
                            ));
                            if cancel_next.get() {
                                details.cancel();
                            }
                        }}
                        options={bounded()}
                    />
                }
            }
        })
        .expect("mount date range picker");

    replace_input(&mut runtime, "End date", "3/18/2026");
    press(&mut runtime, Key::Enter);
    assert_eq!(
        *seen.borrow(),
        vec![(
            Some(DateRange::new(date(2026, 3, 10), date(2026, 3, 18))),
            ChangeReason::InputCommit,
            ChangeSource::Keyboard
        )]
    );
    // 被取消后 Escape 还原为原已提交终点 3/14/2026。
    press(&mut runtime, Key::Escape);
    assert_eq!(
        input_value(&runtime, "End date").as_deref(),
        Some("3/14/2026")
    );

    cancel_next.set(false);
    let trigger = node_id(&runtime, "Open range calendar");
    runtime.click_node(trigger).expect("open range popup");
    let day12 = node_id(&runtime, "Thursday, 3/12/2026");
    let day15 = node_id(&runtime, "Sunday, 3/15/2026");
    for day in [day12, day15] {
        let rect = Rect::new(0.0, 0.0, 40.0, 32.0);
        let path = HitPath::new(vec![HitLevel::new(day, rect)]);
        for kind in [PointerEventKind::Down, PointerEventKind::Up] {
            runtime
                .dispatch_pointer(
                    PointerInput::new(kind, 1, PointerType::Touch, Point::new(10.0, 10.0))
                        .with_button(Some(MouseButton::Primary))
                        .with_buttons(if kind == PointerEventKind::Down {
                            PointerButtons::new(true, false, false)
                        } else {
                            PointerButtons::NONE
                        })
                        .with_hit_path(Some(path.clone())),
                )
                .expect("touch day");
        }
    }
    assert_eq!(
        seen.borrow().last().cloned(),
        Some((
            Some(DateRange::new(date(2026, 3, 12), date(2026, 3, 15))),
            ChangeReason::ItemPress,
            ChangeSource::Touch
        ))
    );
}

#[test]
fn date_range_picker_open_change_details_trigger_enter_and_cancel() {
    use std::cell::Cell;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type OpenLog = Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>>;
    let seen: OpenLog = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                view! {
                    <DateRangePicker
                        label="Report period"
                        range={DateRangeValue::Uncontrolled(Some(DateRange::new(
                            date(2026, 3, 10),
                            date(2026, 3, 14),
                        )))}
                        on_change={|_next: Option<DateRange>, _| {}}
                        options={bounded().on_open_change(
                            move |open: bool, details: ChangeDetails| {
                                seen.borrow_mut().push((
                                    open,
                                    details.reason(),
                                    details.source(),
                                ));
                                if cancel_next.get() {
                                    details.cancel();
                                }
                            },
                        )}
                    />
                }
            }
        })
        .expect("mount date range picker");

    // 1. 触控点击触发器打开 -> (true, TriggerPress, Touch)；
    //    在输入框按 Enter 提交关闭 -> (false, InputCommit, Keyboard)。
    let trigger = node_id(&runtime, "Open range calendar");
    let rect = Rect::new(0.0, 0.0, 40.0, 32.0);
    let path = HitPath::new(vec![HitLevel::new(trigger, rect)]);
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        runtime
            .dispatch_pointer(
                PointerInput::new(kind, 1, PointerType::Touch, Point::new(10.0, 10.0))
                    .with_button(Some(MouseButton::Primary))
                    .with_buttons(if kind == PointerEventKind::Down {
                        PointerButtons::new(true, false, false)
                    } else {
                        PointerButtons::NONE
                    })
                    .with_hit_path(Some(path.clone())),
            )
            .expect("touch trigger");
    }
    assert_eq!(overlay_open(&runtime), Some(true));

    let start = node_id(&runtime, "Start date");
    runtime.focus_node(start).expect("focus start");
    press(&mut runtime, Key::Enter);
    assert_eq!(overlay_open(&runtime), Some(false));

    // 2. 非受控 cancel() 阻止 Alt+Down 打开。
    cancel_next.set(true);
    let alt = Modifiers::new(false, false, true, false);
    runtime
        .dispatch_intent(Intent::keydown_with(
            start,
            Key::ArrowDown,
            Code::Other(0),
            alt,
            false,
        ))
        .expect("canceled alt+down");
    assert_eq!(
        overlay_open(&runtime),
        Some(false),
        "canceled Alt+Down keeps DateRangePicker closed"
    );

    assert_eq!(
        *seen.borrow(),
        vec![
            (true, ChangeReason::TriggerPress, ChangeSource::Touch),
            (false, ChangeReason::InputCommit, ChangeSource::Keyboard),
            (true, ChangeReason::TriggerPress, ChangeSource::Keyboard),
        ]
    );
}

#[test]
fn date_range_picker_blur_commit_reports_keyboard_and_mouse_origin() {
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type RangeLog = Rc<RefCell<Vec<(Option<DateRange>, ChangeReason, ChangeSource)>>>;
    let seen: RangeLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            move || {
                view! {
                    <view>
                        <DateRangePicker
                            label="Report period"
                            range={DateRangeValue::Uncontrolled(Some(DateRange::new(
                                date(2026, 3, 10),
                                date(2026, 3, 14),
                            )))}
                            on_change={move |next: Option<DateRange>, details: ChangeDetails| {
                                seen.borrow_mut().push((
                                    next,
                                    details.reason(),
                                    details.source(),
                                ));
                            }}
                            options={bounded()}
                        />
                        <button aria:label="Outside range">"Outside"</button>
                    </view>
                }
            }
        })
        .expect("mount date range picker");

    let outside = node_id(&runtime, "Outside range");

    // 1. 修改 Start date 后 Tab 失焦提交 -> InputCommit + Keyboard。
    replace_input(&mut runtime, "Start date", "3/11/2026");
    runtime.focus_next().expect("tab away from start date");

    // 2. 修改 Start date 后鼠标按压外部按钮失焦提交 -> InputCommit + Mouse。
    replace_input(&mut runtime, "Start date", "3/12/2026");
    runtime
        .dispatch_intent(Intent::press_with_pointer(
            outside,
            TextPressHint::default(),
            Modifiers::default(),
            Some(PointerType::Mouse),
        ))
        .expect("mouse press outside");

    assert_eq!(
        *seen.borrow(),
        vec![
            (
                Some(DateRange::new(date(2026, 3, 11), date(2026, 3, 14))),
                ChangeReason::InputCommit,
                ChangeSource::Keyboard,
            ),
            (
                Some(DateRange::new(date(2026, 3, 12), date(2026, 3, 14))),
                ChangeReason::InputCommit,
                ChangeSource::Mouse,
            ),
        ]
    );
}

#[test]
fn controlled_date_range_picker_presyncs_before_trigger_escape_and_enter_branches() {
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason};

    let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let seen: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let sig_slot = Rc::clone(&sig_slot);
        let seen = Rc::clone(&seen);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let seen_cb = Rc::clone(&seen);
            view! {
                <DateRangePicker
                    label="SyncRange"
                    range={DateRangeValue::Uncontrolled(Some(DateRange::new(
                        date(2026, 3, 10),
                        date(2026, 3, 14),
                    )))}
                    on_change={|_next: Option<DateRange>, _| {}}
                    options={bounded()
                        .open(open_sig)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            seen_cb.borrow_mut().push((open, details.reason()));
                            open_sig.set(open);
                        })}
                />
            }
        }
    })
    .expect("mount controlled sync date range picker");

    let open_sig = sig_slot.borrow().expect("open_sig");
    let scope = rt.task_scope();
    let set_open = |rt: &mut Runtime, value: bool| {
        let t = rt.spawn_task(scope, |_| ()).expect("spawn set_open");
        rt.task_done(t, move |_| {
            open_sig.set(value);
            Ok(())
        })
        .expect("task set_open");
        rt.settle_tasks().expect("settle set_open");
    };
    let start = node_id(&rt, "Start date");
    let trigger = node_id(&rt, "Open range calendar");

    // 1. 触发器点击预同步。
    set_open(&mut rt, true);
    rt.click_node(trigger).expect("click trigger");
    rt.settle_observations().expect("obs 1");
    assert_eq!(overlay_open(&rt), Some(false));

    // 2. Escape 预同步。
    rt.focus_node(start).expect("focus start");
    set_open(&mut rt, true);
    rt.keydown_node(start, Key::Escape).expect("escape");
    rt.settle_observations().expect("obs 2");
    assert_eq!(overlay_open(&rt), Some(false));

    // 3. Enter 预同步。
    set_open(&mut rt, true);
    rt.keydown_node(start, Key::Enter).expect("enter");
    rt.settle_observations().expect("obs 3");
    assert_eq!(overlay_open(&rt), Some(false));

    assert_eq!(
        *seen.borrow(),
        vec![
            (false, ChangeReason::TriggerPress),
            (false, ChangeReason::EscapeKey),
            (false, ChangeReason::InputCommit),
        ]
    );

    // 取消 `on_change` 提交时，已打开的 DateRangePicker 弹层在按 Enter 后必须保持打开。
    let mut rt_cancel = Runtime::with_clock(FakeClock::new());
    rt_cancel
        .mount(|| {
            view! {
                <DateRangePicker
                    label="CancelEnterRange"
                    range={DateRangeValue::Uncontrolled(Some(DateRange::new(
                        date(2026, 3, 10),
                        date(2026, 3, 14),
                    )))}
                    on_change={|_next: Option<DateRange>, details: ChangeDetails| {
                        details.cancel();
                    }}
                    options={bounded().open(true)}
                />
            }
        })
        .expect("mount cancel enter range picker");
    let cancel_start = node_id(&rt_cancel, "Start date");
    rt_cancel.focus_node(cancel_start).expect("focus start");
    rt_cancel.select_all_node(cancel_start).expect("select all");
    rt_cancel
        .insert_text_node(cancel_start, "3/11/2026")
        .expect("type draft");
    rt_cancel
        .keydown_node(cancel_start, Key::Enter)
        .expect("enter canceled");
    assert_eq!(
        overlay_open(&rt_cancel),
        Some(true),
        "DateRangePicker Enter must keep popup open when on_change cancels commit"
    );
}
