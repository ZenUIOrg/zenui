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

#[test]
fn date_picker_open_change_details_trigger_enter_sources_and_cancel() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use zenui::presentation::SnapshotAttr;
    use zenui::ui::DatePickerOpen;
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
                    <DatePicker
                        label="Release date"
                        date={Some(date(2026, 3, 14))}
                        on_change={|_date: Option<CivilDate>, _| {}}
                        options={DatePickerOptions::new()
                            .today(date(2026, 3, 14))
                            .on_open_change(move |open: bool, details: ChangeDetails| {
                                seen.borrow_mut().push((
                                    open,
                                    details.reason(),
                                    details.source(),
                                ));
                                if cancel_next.get() {
                                    details.cancel();
                                }
                            })}
                    />
                }
            }
        })
        .expect("mount date picker");

    let overlay_open = |rt: &Runtime| {
        rt.presentation()
            .expect("snapshot")
            .elements()
            .find(|el| el.tag() == "overlay")
            .and_then(|el| el.attr("open"))
            .and_then(SnapshotAttr::as_bool)
    };

    // 1. 触控点击触发器打开 -> (true, TriggerPress, Touch)；
    //    在输入框按 Enter 提交关闭 -> (false, InputCommit, Keyboard)。
    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Open calendar")
        .expect("trigger")
        .id();
    press_pointer(&mut runtime, trigger, PointerType::Touch);
    assert_eq!(overlay_open(&runtime), Some(true));
    let input = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|el| el.tag() == "text-input")
        .expect("input")
        .id();
    runtime.focus_node(input).expect("focus input");
    runtime
        .keydown_node(input, Key::Enter)
        .expect("enter close");
    assert_eq!(overlay_open(&runtime), Some(false));

    // 2. Alt+Down 打开 -> (true, TriggerPress, Keyboard)；
    //    日历点击选一天关闭 -> (false, ItemPress, Mouse)。
    let alt = Modifiers::new(false, false, true, false);
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::ArrowDown,
            Code::Other(0),
            alt,
            false,
        ))
        .expect("alt+down open");
    assert_eq!(overlay_open(&runtime), Some(true));
    let day15 = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Sunday, 3/15/2026")
        .expect("day 15")
        .id();
    press_pointer(&mut runtime, day15, PointerType::Mouse);
    assert_eq!(overlay_open(&runtime), Some(false));

    // 3. 非受控 cancel() 阻止触发器打开。
    cancel_next.set(true);
    press_pointer(&mut runtime, trigger, PointerType::Pen);
    assert_eq!(
        overlay_open(&runtime),
        Some(false),
        "canceled trigger press keeps DatePicker closed"
    );

    assert_eq!(
        *seen.borrow(),
        vec![
            (true, ChangeReason::TriggerPress, ChangeSource::Touch),
            (false, ChangeReason::InputCommit, ChangeSource::Keyboard),
            (true, ChangeReason::TriggerPress, ChangeSource::Keyboard),
            (false, ChangeReason::ItemPress, ChangeSource::Mouse),
            (true, ChangeReason::TriggerPress, ChangeSource::Pen),
        ]
    );

    // 受控模式：cancel() 撤回提案，父级写入 signal + settle_observations 仍收敛。
    let controlled_seen: OpenLog = Rc::new(RefCell::new(Vec::new()));
    let mut controlled_rt = Runtime::with_clock(FakeClock::new());
    controlled_rt
        .mount({
            let seen = Rc::clone(&controlled_seen);
            move || {
                let open_sig = signal(false);
                let write = open_sig;
                view! {
                    <view>
                        <DatePicker
                            label="Release date"
                            date={Some(date(2026, 3, 14))}
                            on_change={|_date: Option<CivilDate>, _| {}}
                            options={DatePickerOptions::new()
                                .today(date(2026, 3, 14))
                                .open(DatePickerOpen::Controlled(open_sig))
                                .on_open_change(move |open: bool, details: ChangeDetails| {
                                    seen.borrow_mut().push((
                                        open,
                                        details.reason(),
                                        details.source(),
                                    ));
                                    details.cancel();
                                })}
                        />
                        <button aria:label="Force open" on:click={move || write.set(true)}>"Force"</button>
                    </view>
                }
            }
        })
        .expect("mount controlled picker");
    let trigger = controlled_rt
        .presentation()
        .expect("snapshot")
        .find_label("Open calendar")
        .expect("trigger")
        .id();
    press_pointer(&mut controlled_rt, trigger, PointerType::Mouse);
    assert_eq!(overlay_open(&controlled_rt), Some(false));
    controlled_rt.click_label("Force open").expect("force open");
    controlled_rt
        .settle_observations()
        .expect("settle controlled date picker open");
    assert_eq!(overlay_open(&controlled_rt), Some(true));
    assert_eq!(
        *controlled_seen.borrow(),
        vec![(true, ChangeReason::TriggerPress, ChangeSource::Mouse)]
    );
}

#[test]
fn date_picker_blur_commit_reports_keyboard_and_mouse_origin() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type DateLog = Rc<RefCell<Vec<(Option<CivilDate>, ChangeReason, ChangeSource)>>>;
    let seen: DateLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            move || {
                view! {
                    <view>
                        <DatePicker
                            label="Release date"
                            date={Some(date(2026, 3, 14))}
                            on_change={move |next: Option<CivilDate>, details: ChangeDetails| {
                                seen.borrow_mut().push((
                                    next,
                                    details.reason(),
                                    details.source(),
                                ));
                            }}
                            options={DatePickerOptions::new().today(date(2026, 3, 14))}
                        />
                        <button aria:label="Outside target">"Outside"</button>
                    </view>
                }
            }
        })
        .expect("mount date picker");

    let input = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|el| el.tag() == "text-input")
        .expect("input")
        .id();
    let outside = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Outside target")
        .expect("outside")
        .id();

    // 1. 键入新日期后按 Tab 失焦提交 -> InputCommit + Keyboard。
    runtime.focus_node(input).expect("focus input");
    runtime.select_all_node(input).expect("select all");
    runtime
        .insert_text_node(input, "3/20/2026")
        .expect("type date 1");
    runtime.focus_next().expect("tab away");

    // 2. 再次键入新日期后鼠标按压外部控件失焦提交 -> InputCommit + Mouse。
    runtime.focus_node(input).expect("focus input 2");
    runtime.select_all_node(input).expect("select all 2");
    runtime
        .insert_text_node(input, "3/21/2026")
        .expect("type date 2");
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
                Some(date(2026, 3, 20)),
                ChangeReason::InputCommit,
                ChangeSource::Keyboard,
            ),
            (
                Some(date(2026, 3, 21)),
                ChangeReason::InputCommit,
                ChangeSource::Mouse,
            ),
        ]
    );
}

#[test]
fn controlled_date_picker_presyncs_before_trigger_escape_and_enter_branches() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use zenui::presentation::SnapshotAttr;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason};

    let overlay_open = |runtime: &Runtime| -> Option<bool> {
        runtime
            .presentation()
            .expect("snapshot")
            .elements()
            .find(|element| element.tag() == "overlay")
            .and_then(|element| element.attr("open"))
            .and_then(SnapshotAttr::as_bool)
    };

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
                <DatePicker
                    label="SyncDate"
                    date={Some(date(2026, 3, 14))}
                    on_change={|_date: Option<CivilDate>, _| {}}
                    options={DatePickerOptions::new()
                        .today(date(2026, 3, 14))
                        .open(open_sig)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            seen_cb.borrow_mut().push((open, details.reason()));
                            open_sig.set(open);
                        })}
                />
            }
        }
    })
    .expect("mount controlled sync date picker");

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
    let input = rt
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|el| el.tag() == "text-input")
        .expect("input")
        .id();
    let trigger = rt
        .presentation()
        .expect("snapshot")
        .find_label("Open calendar")
        .expect("trigger")
        .id();

    // 1. 外部置 `open_sig = true` 后未 `settle_observations()` 直接点击触发器 -> 必须同步并提议关闭。
    set_open(&mut rt, true);
    rt.click_node(trigger).expect("click trigger");
    rt.settle_observations().expect("obs 1");
    assert_eq!(overlay_open(&rt), Some(false));

    // 2. 外部置 `open_sig = true` 后未 `settle_observations()` 直接按 Escape -> 必须同步并提议关闭，不误清草稿。
    rt.focus_node(input).expect("focus input");
    rt.insert_text_node(input, "draft").expect("type draft");
    set_open(&mut rt, true);
    rt.keydown_node(input, Key::Escape).expect("escape");
    rt.settle_observations().expect("obs 2");
    assert_eq!(overlay_open(&rt), Some(false));

    // 3. 外部置 `open_sig = true` 后未 `settle_observations()` 直接按 Enter -> 必须同步并提议关闭。
    set_open(&mut rt, true);
    rt.keydown_node(input, Key::Enter).expect("enter");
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
}

#[test]
fn read_only_date_picker_does_not_commit_draft_on_enter() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let ro_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let committed: Rc<RefCell<Vec<Option<CivilDate>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let ro_slot = Rc::clone(&ro_slot);
        let committed = Rc::clone(&committed);
        move || {
            let ro_sig = signal(false);
            *ro_slot.borrow_mut() = Some(ro_sig);
            let committed_cb = Rc::clone(&committed);
            view! {
                <DatePicker
                    label="ReadOnlyEnterDate"
                    date={Some(date(2026, 3, 14))}
                    on_change={move |next: Option<CivilDate>, _| {
                        committed_cb.borrow_mut().push(next);
                    }}
                    options={DatePickerOptions::new()
                        .today(date(2026, 3, 14))
                        .read_only(ro_sig)}
                />
            }
        }
    })
    .expect("mount read_only date picker");

    let input = rt
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|el| el.tag() == "text-input")
        .expect("input")
        .id();
    // 可编辑时输入一个未提交的新日期草稿。
    rt.focus_node(input).expect("focus");
    rt.select_all_node(input).expect("select all");
    rt.insert_text_node(input, "3/25/2026").expect("type draft");

    // 切换为只读后再按 Enter：绝不可提交草稿或调用 on_change。
    let ro_sig = ro_slot.borrow().expect("ro_sig");
    let scope = rt.task_scope();
    let t = rt.spawn_task(scope, |_| ()).expect("spawn ro");
    rt.task_done(t, move |_| {
        ro_sig.set(true);
        Ok(())
    })
    .expect("task ro");
    rt.settle_tasks().expect("settle ro");

    rt.keydown_node(input, Key::Enter)
        .expect("enter while read-only");
    assert!(
        committed.borrow().is_empty(),
        "read-only DatePicker must not commit drafts or fire on_change on Enter"
    );

    // 取消 `on_change` 提交时，已打开的 DatePicker 弹层在按 Enter 后必须保持打开。
    use zenui::presentation::SnapshotAttr;
    use zenui::ui::behavior::kernel::ChangeDetails;
    let mut rt_cancel = Runtime::with_clock(FakeClock::new());
    rt_cancel
        .mount(|| {
            view! {
                <DatePicker
                    label="CancelEnterDate"
                    date={Some(date(2026, 3, 14))}
                    on_change={|_next: Option<CivilDate>, details: ChangeDetails| {
                        details.cancel();
                    }}
                    options={DatePickerOptions::new()
                        .today(date(2026, 3, 14))
                        .open(true)}
                />
            }
        })
        .expect("mount cancel enter date picker");
    let cancel_input = rt_cancel
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|el| el.tag() == "text-input")
        .expect("cancel input")
        .id();
    rt_cancel.focus_node(cancel_input).expect("focus");
    rt_cancel.select_all_node(cancel_input).expect("select all");
    rt_cancel
        .insert_text_node(cancel_input, "3/25/2026")
        .expect("type draft");
    rt_cancel
        .keydown_node(cancel_input, Key::Enter)
        .expect("enter canceled");
    let is_open = rt_cancel
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|el| el.tag() == "overlay")
        .and_then(|el| el.attr("open"))
        .and_then(SnapshotAttr::as_bool);
    assert_eq!(
        is_open,
        Some(true),
        "DatePicker Enter must keep popup open when on_change cancels commit"
    );
}
