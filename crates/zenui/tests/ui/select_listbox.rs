//! listbox 与 select 组件经 facade 公共路径挂载的结构与语义。

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::listbox::{
    ListEntry, ListGroup, ListOption, ListSelection, ListSelectionChange, Listbox, ListboxOptions,
};
use zenui::ui::select::{Select, SelectHandle, SelectOpen, SelectOptions};

fn entries() -> Vec<ListEntry> {
    vec![
        ListEntry::option(ListOption::new("alpha", "Alpha")),
        ListEntry::option(ListOption::new("beta", "Beta").disabled(true)),
        ListEntry::option(ListOption::new("gamma", "Gamma")),
        ListEntry::separator(),
        ListEntry::group(ListGroup::new(
            "CJK",
            [
                ListOption::new("xin", "新建"),
                ListOption::new("kai", "开始"),
            ],
        )),
        ListEntry::option(ListOption::new("delta", "Delta")),
    ]
}

#[test]
fn a_listbox_mounts_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Listbox
                    items={entries()}
                    selected={ListSelection::single("gamma")}
                    label="Items"
                    options={ListboxOptions::new().multiple(true)}
                    on_change={|_keys: Vec<String>, _details: ChangeDetails| {}}
                />
            }
        })
        .expect("mount the listbox");

    let snapshot = runtime.presentation().expect("snapshot");
    let list = snapshot
        .elements()
        .find(|element| element.label() == Some("Items"))
        .expect("the named list");
    assert_eq!(list.semantics().role(), Some(Role::List));
    assert_eq!(
        list.semantics().state(SnapshotState::MultiSelectable),
        Some(true)
    );

    let gamma = snapshot
        .elements()
        .find(|element| element.label() == Some("Gamma"))
        .expect("an option");
    assert_eq!(gamma.semantics().role(), Some(Role::ListItem));
    assert_eq!(gamma.semantics().state(SnapshotState::Selected), Some(true));
    let alpha = snapshot
        .elements()
        .find(|element| element.label() == Some("Alpha"))
        .expect("an option");
    assert_eq!(
        alpha.semantics().state(SnapshotState::Selected),
        Some(false)
    );
    let beta = snapshot
        .elements()
        .find(|element| element.label() == Some("Beta"))
        .expect("a disabled option");
    assert!(beta.disabled());
    assert!(
        snapshot
            .elements()
            .any(|element| element.label() == Some("新建")),
        "an option with CJK text mounts"
    );
}

#[test]
fn a_select_mounts_with_combobox_list_and_value_semantics() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("gamma")}
                    label="Choice"
                    on_change={|_keys: Vec<String>, _details: ChangeDetails| {}}
                    options={SelectOptions::new()}
                    handle={SelectHandle::new()}
                />
            }
        })
        .expect("mount the select");

    let snapshot = runtime.presentation().expect("snapshot");
    let trigger = snapshot
        .elements()
        .find(|element| element.label() == Some("Choice"))
        .expect("the combobox trigger");
    assert_eq!(trigger.semantics().role(), Some(Role::Combobox));
    assert_eq!(
        trigger.semantics().state(SnapshotState::Expanded),
        Some(false)
    );
    assert_eq!(
        trigger.attr("value").and_then(|value| value.as_text()),
        Some("Gamma")
    );

    let list = snapshot
        .elements()
        .find(|element| element.label() == Some("Choice options"))
        .expect("the popup list");
    assert_eq!(list.semantics().role(), Some(Role::List));
    assert_eq!(
        list.semantics().state(SnapshotState::MultiSelectable),
        Some(false)
    );
    assert_eq!(
        trigger
            .semantics()
            .relations()
            .and_then(|relations| relations.controls()),
        Some(list.id()),
        "the combobox controls the popup list"
    );
    let overlay = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the popup overlay");
    assert_eq!(
        overlay.attr("open").and_then(|open| open.as_bool()),
        Some(false)
    );
    assert_eq!(
        overlay
            .semantics()
            .relations()
            .and_then(|relations| relations.anchor()),
        Some(trigger.id()),
        "the popup is anchored to the trigger"
    );
    let item = snapshot
        .elements()
        .find(|element| element.label() == Some("Gamma"))
        .expect("a selected list item");
    assert_eq!(item.semantics().state(SnapshotState::Selected), Some(true));
}

#[test]
fn the_component_types_are_reachable_from_the_facade_root() {
    // 类型与回调别名在 `zenui::ui` 根上也可达，模块路径不是唯一入口。
    fn assert_root_aliases(_: Option<zenui::ui::ListSelection>) {}
    assert_root_aliases(None::<ListSelection>);
    let _: Option<ListSelectionChange> = None;
    let _: Option<zenui::ui::SelectOptions> = None;
}

type SeenOpen = Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>>;
type SeenValues = Rc<RefCell<Vec<(Vec<String>, ChangeReason, ChangeSource)>>>;

fn label_id(runtime: &Runtime, label: &str) -> NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

fn press_pointer(runtime: &mut Runtime, node: NodeId, pointer_type: PointerType) {
    let rect = Rect::new(0.0, 0.0, 120.0, 40.0);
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
fn select_open_and_value_callbacks_report_reason_and_source() {
    let open_log: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let value_log: SeenValues = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let open_log = Rc::clone(&open_log);
            let value_log = Rc::clone(&value_log);
            move || {
                let handle = SelectHandle::new();
                let outside = handle.clone();
                view! {
                    <view>
                        <Select
                            items={entries()}
                            selected={ListSelection::single("alpha")}
                            label="Choice"
                            on_change={move |keys: Vec<String>, details: ChangeDetails| {
                                value_log
                                    .borrow_mut()
                                    .push((keys, details.reason(), details.source()));
                            }}
                            options={SelectOptions::new().on_open_change(move |open: bool, details: ChangeDetails| {
                                open_log
                                    .borrow_mut()
                                    .push((open, details.reason(), details.source()));
                            })}
                            handle={handle}
                        />
                        <button
                            aria:label="Outside"
                            on:click={move |event: &mut ClickEvent| {
                                let source =
                                    ChangeSource::of_input(event.source(), event.pointer_type());
                                outside.outside_press_with_source(source);
                            }}
                        >"Outside"</button>
                    </view>
                }
            }
        })
        .expect("mount select");

    // 鼠标点击 trigger 打开，触控点击选项提交并关闭。
    let trigger = label_id(&runtime, "Choice");
    press_pointer(&mut runtime, trigger, PointerType::Mouse);
    let gamma = label_id(&runtime, "Gamma");
    press_pointer(&mut runtime, gamma, PointerType::Touch);

    // 键盘打开 + Escape 关闭。
    let trigger = label_id(&runtime, "Choice");
    runtime.focus_node(trigger).expect("focus trigger");
    runtime
        .keydown_node(trigger, Key::ArrowDown)
        .expect("open via arrow");
    let focused = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("focused row");
    runtime.keydown_node(focused, Key::Escape).expect("escape");

    // UIA ExpandCollapse 打开 + 真实鼠标外点关闭。
    let trigger = label_id(&runtime, "Choice");
    runtime
        .change_node_with_subject(trigger, true, ChangeSubject::Expanded)
        .expect("UIA expand");
    let outside = label_id(&runtime, "Outside");
    press_pointer(&mut runtime, outside, PointerType::Mouse);

    // 键盘 Delete 清空已选项，报告 ClearPress + Keyboard。
    let trigger = label_id(&runtime, "Choice");
    runtime.focus_node(trigger).expect("focus trigger");
    runtime
        .keydown_node(trigger, Key::Delete)
        .expect("clear via delete");

    // 再次鼠标选中后，通过清空按钮清空，报告 ClearPress + Mouse。
    let trigger = label_id(&runtime, "Choice");
    press_pointer(&mut runtime, trigger, PointerType::Mouse);
    let delta = label_id(&runtime, "Delta");
    press_pointer(&mut runtime, delta, PointerType::Mouse);
    let clear = label_id(&runtime, "Clear selection");
    press_pointer(&mut runtime, clear, PointerType::Mouse);

    assert_eq!(
        *open_log.borrow(),
        vec![
            (true, ChangeReason::TriggerPress, ChangeSource::Mouse),
            (false, ChangeReason::ItemPress, ChangeSource::Touch),
            (true, ChangeReason::TriggerPress, ChangeSource::Keyboard),
            (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
            (true, ChangeReason::TriggerPress, ChangeSource::Virtual),
            (false, ChangeReason::OutsidePress, ChangeSource::Mouse),
            (true, ChangeReason::TriggerPress, ChangeSource::Mouse),
            (false, ChangeReason::ItemPress, ChangeSource::Mouse),
        ]
    );
    assert_eq!(
        *value_log.borrow(),
        vec![
            (
                vec!["gamma".to_owned()],
                ChangeReason::ItemPress,
                ChangeSource::Touch
            ),
            (Vec::new(), ChangeReason::ClearPress, ChangeSource::Keyboard),
            (
                vec!["delta".to_owned()],
                ChangeReason::ItemPress,
                ChangeSource::Mouse
            ),
            (Vec::new(), ChangeReason::ClearPress, ChangeSource::Mouse),
        ]
    );
}

#[test]
fn select_cancel_blocks_uncontrolled_commit_and_withdraws_controlled_proposal() {
    // 非受控下取消打开与取消值变化都不提交状态。
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("alpha")}
                    label="Choice"
                    on_change={|_keys: Vec<String>, details: ChangeDetails| details.cancel()}
                    options={SelectOptions::new().on_open_change(|open: bool, details: ChangeDetails| {
                        if !open {
                            details.cancel();
                        }
                    })}
                    handle={SelectHandle::new()}
                />
            }
        })
        .expect("mount select");

    let trigger = label_id(&runtime, "Choice");
    press_pointer(&mut runtime, trigger, PointerType::Mouse);
    let gamma = label_id(&runtime, "Gamma");
    press_pointer(&mut runtime, gamma, PointerType::Mouse);
    let snapshot = runtime.presentation().expect("snapshot");
    let trigger_el = snapshot.find_label("Choice").expect("trigger");
    assert_eq!(
        trigger_el.attr("value").and_then(|v| v.as_text()),
        Some("Alpha"),
        "canceling the value callback keeps the previous selection"
    );
    assert_eq!(
        trigger_el.semantics().state(SnapshotState::Expanded),
        Some(true),
        "canceling the value change also avoids closing the popup"
    );
    let focused = snapshot.focus().expect("focus");
    runtime
        .keydown_node(focused, Key::Escape)
        .expect("canceled escape");
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("Choice")
            .expect("trigger")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(true),
        "canceling on_open_change keeps the uncontrolled popup open"
    );
    // 取消 ClearPress（点击清空按钮）同样保留原选中项。
    let clear = label_id(&runtime, "Clear selection");
    press_pointer(&mut runtime, clear, PointerType::Mouse);
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("Choice")
            .expect("trigger")
            .attr("value")
            .and_then(|v| v.as_text()),
        Some("Alpha"),
        "canceling ClearPress keeps the previous selection"
    );

    // 受控下取消只撤回本次提案，重复请求仍可提出，父级直接写入仍然生效。
    let open_log: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let value_log: SeenValues = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let open_log = Rc::clone(&open_log);
            let value_log = Rc::clone(&value_log);
            move || {
                let open = signal(false);
                let selected = signal(vec!["alpha".to_owned()]);
                view! {
                    <view>
                        <Select
                            items={entries()}
                            selected={selected}
                            label="Choice"
                            on_change={move |keys: Vec<String>, details: ChangeDetails| {
                                value_log
                                    .borrow_mut()
                                    .push((keys, details.reason(), details.source()));
                                details.cancel();
                            }}
                            options={SelectOptions::new()
                                .open(SelectOpen::Controlled(open))
                                .on_open_change(move |value: bool, details: ChangeDetails| {
                                    open_log
                                        .borrow_mut()
                                        .push((value, details.reason(), details.source()));
                                    details.cancel();
                                })}
                            handle={SelectHandle::new()}
                        />
                        <button aria:label="Force open" on:click={move || open.set(true)}>"Force open"</button>
                        <button aria:label="Force gamma" on:click={move || selected.set(vec!["gamma".to_owned()])}>"Force gamma"</button>
                    </view>
                }
            }
        })
        .expect("mount controlled select");

    let trigger = label_id(&runtime, "Choice");
    press_pointer(&mut runtime, trigger, PointerType::Mouse);
    press_pointer(&mut runtime, trigger, PointerType::Mouse);
    assert_eq!(open_log.borrow().len(), 2);
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("Choice")
            .expect("trigger")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(false)
    );

    runtime.click_label("Force open").expect("parent opens");
    runtime.settle_observations().expect("settle observations");
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("Choice")
            .expect("trigger")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(true)
    );

    let gamma = label_id(&runtime, "Gamma");
    press_pointer(&mut runtime, gamma, PointerType::Pen);
    press_pointer(&mut runtime, gamma, PointerType::Pen);
    let clear = label_id(&runtime, "Clear selection");
    press_pointer(&mut runtime, clear, PointerType::Mouse);
    press_pointer(&mut runtime, clear, PointerType::Mouse);
    assert_eq!(
        *value_log.borrow(),
        vec![
            (
                vec!["gamma".to_owned()],
                ChangeReason::ItemPress,
                ChangeSource::Pen
            ),
            (
                vec!["gamma".to_owned()],
                ChangeReason::ItemPress,
                ChangeSource::Pen
            ),
            (Vec::new(), ChangeReason::ClearPress, ChangeSource::Mouse),
            (Vec::new(), ChangeReason::ClearPress, ChangeSource::Mouse),
        ]
    );
    runtime
        .click_label("Force gamma")
        .expect("parent sets gamma");
    runtime.focus("Force gamma").expect("leave option focus");
    runtime.focus("Alpha").expect("converge controlled write");
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("Choice")
            .expect("trigger")
            .attr("value")
            .and_then(|v| v.as_text()),
        Some("Gamma")
    );
}

#[test]
fn listbox_change_details_report_reason_source_and_honour_cancel() {
    let seen: SeenValues = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(std::cell::Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                view! {
                    <Listbox
                        items={vec![
                            ListEntry::option(ListOption::new("alpha", "Alpha")),
                            ListEntry::option(ListOption::new("beta", "Beta")),
                            ListEntry::option(ListOption::new("gamma", "Gamma")),
                        ]}
                        selected={ListSelection::single("alpha")}
                        label="Items"
                        options={ListboxOptions::new().multiple(true)}
                        on_change={move |keys: Vec<String>, details: ChangeDetails| {
                            seen.borrow_mut()
                                .push((keys, details.reason(), details.source()));
                            if cancel_next.get() {
                                details.cancel();
                            }
                        }}
                    />
                }
            }
        })
        .expect("mount listbox");

    let beta = label_id(&runtime, "Beta");
    press_pointer(&mut runtime, beta, PointerType::Touch);
    // 键盘 Shift+ArrowDown 触发 ListNavigation + Keyboard。
    runtime.focus_node(beta).expect("focus Beta");
    runtime
        .dispatch_intent(Intent::keydown_with(
            beta,
            Key::ArrowDown,
            Code::Other(0),
            Modifiers::new(true, false, false, false),
            false,
        ))
        .expect("shift arrow down");
    // UIA change_node_with_subject(Selected) 触发 ItemPress + Virtual。
    let alpha = label_id(&runtime, "Alpha");
    runtime
        .change_node_with_subject(alpha, true, zenui::view::ChangeSubject::Selected)
        .expect("uia select");

    cancel_next.set(true);
    let gamma = label_id(&runtime, "Gamma");
    press_pointer(&mut runtime, gamma, PointerType::Mouse);
    assert_eq!(
        *seen.borrow(),
        vec![
            (
                vec!["beta".into()],
                ChangeReason::ItemPress,
                ChangeSource::Touch
            ),
            (
                vec!["beta".into(), "gamma".into()],
                ChangeReason::ListNavigation,
                ChangeSource::Keyboard
            ),
            (
                vec!["beta".into(), "gamma".into(), "alpha".into()],
                ChangeReason::ItemPress,
                ChangeSource::Virtual
            ),
            (
                vec!["gamma".into()],
                ChangeReason::ItemPress,
                ChangeSource::Mouse
            ),
        ]
    );
    let snap = runtime.presentation().expect("snapshot");
    assert_eq!(
        snap.find_label("Alpha")
            .expect("Alpha")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true),
        "canceled change keeps previous selection"
    );
    assert_eq!(
        snap.find_label("Beta")
            .expect("Beta")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true),
        "canceled replacement must keep previous multi-selection intact"
    );
}

#[test]
fn single_select_listbox_canceled_typeahead_rolls_back_active_item() {
    let seen: SeenValues = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(std::cell::Cell::new(true));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                view! {
                    <Listbox
                        items={vec![
                            ListEntry::option(ListOption::new("alpha", "Alpha")),
                            ListEntry::option(ListOption::new("beta", "Beta")),
                            ListEntry::option(ListOption::new("gamma", "Gamma")),
                        ]}
                        selected={ListSelection::single("alpha")}
                        label="Items"
                        options={ListboxOptions::new()}
                        on_change={move |keys: Vec<String>, details: ChangeDetails| {
                            seen.borrow_mut()
                                .push((keys, details.reason(), details.source()));
                            if cancel_next.get() {
                                details.cancel();
                            }
                        }}
                    />
                }
            }
        })
        .expect("mount single-select listbox");

    // 聚焦 Alpha 后键入 'g'（匹配 Gamma），但 on_change 取消本次变更。
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");
    runtime
        .dispatch_intent(Intent::keydown_with(
            alpha,
            Key::Character('g'),
            Code::Key('g'),
            Modifiers::default(),
            false,
        ))
        .expect("canceled typeahead g");

    let snap = runtime.presentation().expect("snapshot after cancel");
    assert_eq!(
        snap.find_label("Alpha")
            .expect("Alpha")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true),
        "selection must stay on Alpha after canceled typeahead"
    );

    // 取消限制后按 ArrowDown：因为 active 已回滚到 Alpha，下一步必须移到 Beta（而不是留在 Gamma）。
    cancel_next.set(false);
    let focused = snap.focus().expect("focused item");
    runtime
        .keydown_node(focused, Key::ArrowDown)
        .expect("arrow down after canceled typeahead");
    assert_eq!(
        seen.borrow().last().map(|(keys, _, _)| keys.clone()),
        Some(vec!["beta".into()]),
        "ArrowDown after canceled typeahead must step from rolled-back Alpha to Beta"
    );
}

#[test]
fn select_reentrant_opposite_open_change_supersedes_outer_in_both_modes() {
    use std::cell::Cell;

    // 1. 非受控关闭态：on_open_change(true) 内调用 handle.close() 必须取代外层 open()，保持关闭。
    let handle_uncontrolled = SelectHandle::new();
    let mut rt1 = Runtime::with_clock(FakeClock::new());
    rt1.mount({
        let handle = handle_uncontrolled.clone();
        move || {
            let re_handle = handle.clone();
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("alpha")}
                    label="ChoiceClosed"
                    on_change={|_keys: Vec<String>, _| {}}
                    options={SelectOptions::new().on_open_change(move |open: bool, _details| {
                        if open {
                            re_handle.close();
                        }
                    })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount closed uncontrolled select");

    let scope1 = rt1.task_scope();
    let t1 = rt1.spawn_task(scope1, |_| ()).expect("spawn open");
    rt1.task_done(t1, {
        let handle = handle_uncontrolled.clone();
        move |_| {
            handle.open();
            Ok(())
        }
    })
    .expect("task open");
    rt1.settle_tasks().expect("settle open");
    assert!(
        !handle_uncontrolled.is_open(),
        "re-entrant close() inside on_open_change(true) must supersede outer open()"
    );

    // 2. 非受控打开态：on_open_change(false) 内调用 handle.open() 必须取代外层 close()，保持打开。
    let handle_open = SelectHandle::new();
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let handle = handle_open.clone();
        move || {
            let re_handle = handle.clone();
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("alpha")}
                    label="ChoiceOpen"
                    on_change={|_keys: Vec<String>, _| {}}
                    options={SelectOptions::new()
                        .open(SelectOpen::Uncontrolled(true))
                        .on_open_change(move |open: bool, _details| {
                            if !open {
                                re_handle.open();
                            }
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount open uncontrolled select");
    assert!(handle_open.is_open());

    let scope2 = rt2.task_scope();
    let t2 = rt2.spawn_task(scope2, |_| ()).expect("spawn close");
    rt2.task_done(t2, {
        let handle = handle_open.clone();
        move |_| {
            handle.close();
            Ok(())
        }
    })
    .expect("task close");
    rt2.settle_tasks().expect("settle close");
    assert!(
        handle_open.is_open(),
        "re-entrant open() inside on_open_change(false) must supersede outer close()"
    );

    // 3. 受控关闭态：on_open_change(true) 内调用 handle.close() 必须推进门控取代外层提案，
    //    回调本身只被触发一次且不会留下被提交的打开状态。
    let handle_ctrl = SelectHandle::new();
    let ctrl_calls = Rc::new(Cell::new(0usize));
    let mut rt3 = Runtime::with_clock(FakeClock::new());
    rt3.mount({
        let handle = handle_ctrl.clone();
        let ctrl_calls = Rc::clone(&ctrl_calls);
        move || {
            let open_sig = signal(false);
            let re_handle = handle.clone();
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("alpha")}
                    label="ChoiceControlled"
                    on_change={|_keys: Vec<String>, _| {}}
                    options={SelectOptions::new()
                        .open(SelectOpen::Controlled(open_sig))
                        .on_open_change(move |open: bool, _details| {
                            ctrl_calls.set(ctrl_calls.get() + 1);
                            if open {
                                re_handle.close();
                            }
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount controlled select");

    let scope3 = rt3.task_scope();
    let t3 = rt3.spawn_task(scope3, |_| ()).expect("spawn ctrl open");
    rt3.task_done(t3, {
        let handle = handle_ctrl.clone();
        move |_| {
            handle.open();
            Ok(())
        }
    })
    .expect("task ctrl open");
    rt3.settle_tasks().expect("settle ctrl open");
    assert_eq!(ctrl_calls.get(), 1);
    assert!(!handle_ctrl.is_open());

    // 4. 受控 `open=true` 时在关闭回调内反向调用 `handle.open()`：必须交付内层回调且无 RefCell 借用 panic。
    let handle_opp = SelectHandle::new();
    let opp_events: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt4 = Runtime::with_clock(FakeClock::new());
    rt4.mount({
        let handle = handle_opp.clone();
        let opp_events = Rc::clone(&opp_events);
        move || {
            let open_sig = signal(true);
            let re_handle = handle.clone();
            let log = Rc::clone(&opp_events);
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("alpha")}
                    label="ChoiceOppositeReentry"
                    on_change={|_keys: Vec<String>, _| {}}
                    options={SelectOptions::new()
                        .open(SelectOpen::Controlled(open_sig))
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            log.borrow_mut().push((open, details.reason()));
                            if !open {
                                re_handle.open();
                            }
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount controlled opposite reentry select");

    let scope4 = rt4.task_scope();
    let t4 = rt4.spawn_task(scope4, |_| ()).expect("spawn opp close");
    rt4.task_done(t4, {
        let handle = handle_opp.clone();
        move |_| {
            handle.close();
            Ok(())
        }
    })
    .expect("task opp close");
    rt4.settle_tasks().expect("settle opp close");
    assert_eq!(
        *opp_events.borrow(),
        vec![
            (false, ChangeReason::Imperative),
            (true, ChangeReason::Imperative),
        ],
        "opposite-target controlled re-entry in Select must deliver nested callback without RefCell panic"
    );
}

#[test]
fn controlled_select_presyncs_before_close_and_callback_writeback_reentry() {
    use std::cell::Cell;

    let handle = SelectHandle::new();
    let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let seen: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let veto_open = Rc::new(Cell::new(false));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let handle = handle.clone();
        let sig_slot = Rc::clone(&sig_slot);
        let seen = Rc::clone(&seen);
        let veto_open = Rc::clone(&veto_open);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let re_handle = handle.clone();
            let seen_cb = Rc::clone(&seen);
            let veto_cb = Rc::clone(&veto_open);
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("alpha")}
                    label="SyncSelect"
                    on_change={|_keys: Vec<String>, _| {}}
                    options={SelectOptions::new()
                        .open(SelectOpen::Controlled(open_sig))
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            seen_cb.borrow_mut().push((open, details.reason()));
                            open_sig.set(open);
                            if open && veto_cb.get() {
                                re_handle.close();
                            }
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount sync controlled select");

    let open_sig = sig_slot.borrow().expect("open_sig");
    let scope = rt.task_scope();

    let t1 = rt.spawn_task(scope, |_| ()).expect("spawn 1a");
    rt.task_done(t1, {
        let h = handle.clone();
        move |_| {
            open_sig.set(true);
            h.close();
            assert!(!open_sig.get());
            Ok(())
        }
    })
    .expect("task 1a");
    rt.settle_tasks().expect("settle 1a");
    rt.settle_observations().expect("obs 1a");
    assert!(!handle.is_open());
    assert_eq!(*seen.borrow(), vec![(false, ChangeReason::Imperative)]);

    seen.borrow_mut().clear();
    veto_open.set(true);
    let t2 = rt.spawn_task(scope, |_| ()).expect("spawn 1b");
    rt.task_done(t2, {
        let h = handle.clone();
        move |_| {
            h.open();
            assert!(!open_sig.get());
            Ok(())
        }
    })
    .expect("task 1b");
    rt.settle_tasks().expect("settle 1b");
    rt.settle_observations().expect("obs 1b");
    assert!(!handle.is_open());
    assert_eq!(
        *seen.borrow(),
        vec![
            (true, ChangeReason::Imperative),
            (false, ChangeReason::Imperative),
        ]
    );
}

#[test]
fn controlled_select_arrow_up_async_open_activates_last_item() {
    use std::cell::Cell;

    let handle = SelectHandle::new();
    let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let cancel_next = Rc::new(Cell::new(false));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let handle = handle.clone();
        let sig_slot = Rc::clone(&sig_slot);
        let cancel_next = Rc::clone(&cancel_next);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let cancel_cb = Rc::clone(&cancel_next);
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("alpha")}
                    label="AsyncArrowUpSelect"
                    on_change={|_keys: Vec<String>, _| {}}
                    options={SelectOptions::new()
                        .open(SelectOpen::Controlled(open_sig))
                        .on_open_change(move |_open: bool, details: ChangeDetails| {
                            // 故意延迟写回：不在此处同步修改 `open_sig`。
                            if cancel_cb.get() {
                                details.cancel();
                            }
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount async arrow-up select");

    let open_sig = sig_slot.borrow().expect("open_sig");
    let scope = rt.task_scope();
    let trigger = rt
        .presentation()
        .expect("snapshot")
        .find_label("AsyncArrowUpSelect")
        .expect("trigger")
        .id();

    // 1. 先取消一次 ArrowUp 再由 ArrowDown 异步打开：不得残留被取消的 ArrowUp 末项意图，应保持首项 `"Alpha"`。
    cancel_next.set(true);
    rt.focus_node(trigger).expect("focus trigger 1");
    rt.keydown_node(trigger, Key::ArrowUp)
        .expect("canceled arrow up");
    assert!(!handle.is_open());
    cancel_next.set(false);
    rt.keydown_node(trigger, Key::ArrowDown)
        .expect("arrow down open");
    assert!(!handle.is_open());

    let t1 = rt.spawn_task(scope, |_| ()).expect("spawn async open 1");
    rt.task_done(t1, move |_| {
        open_sig.set(true);
        Ok(())
    })
    .expect("task async open 1");
    rt.settle_tasks().expect("settle async open 1");
    rt.settle_observations().expect("obs async open 1");
    assert!(handle.is_open());
    let snap1 = rt.presentation().expect("snapshot 1");
    let focused1 = snap1
        .focus()
        .and_then(|id| snap1.node(id))
        .and_then(|node| node.label());
    assert_eq!(
        focused1,
        Some("Alpha"),
        "canceled ArrowUp must not leak last-item positioning into a subsequent ArrowDown open"
    );

    // 2. 关闭后按 ArrowUp 并异步写回 `open_sig = true`：打开后活动项必须落到末项 `"Delta"`。
    let t_close = rt.spawn_task(scope, |_| ()).expect("spawn close");
    rt.task_done(t_close, move |_| {
        open_sig.set(false);
        Ok(())
    })
    .expect("task close");
    rt.settle_tasks().expect("settle close");
    rt.settle_observations().expect("obs close");
    assert!(!handle.is_open());

    rt.focus_node(trigger).expect("focus trigger 2");
    rt.keydown_node(trigger, Key::ArrowUp)
        .expect("arrow up open");
    assert!(!handle.is_open());

    let t2 = rt.spawn_task(scope, |_| ()).expect("spawn async open 2");
    rt.task_done(t2, move |_| {
        open_sig.set(true);
        Ok(())
    })
    .expect("task async open 2");
    rt.settle_tasks().expect("settle async open 2");
    rt.settle_observations().expect("obs async open 2");
    assert!(handle.is_open());
    let snap2 = rt.presentation().expect("snapshot 2");
    let focused2 = snap2
        .focus()
        .and_then(|id| snap2.node(id))
        .and_then(|node| node.label());
    assert_eq!(
        focused2,
        Some("Delta"),
        "controlled Select opened asynchronously via ArrowUp must activate and focus the last enabled item"
    );

    // 3. 独立受控 Select：父级忽略 ArrowUp（保持 open=false 并结算观察）后再被动打开 ->
    //    不得残留末项定位意图，也不能在单选模式下误改选择或触发 on_change。
    let handle3 = SelectHandle::new();
    let sig3_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let changes3: Rc<RefCell<Vec<Vec<String>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt3 = Runtime::with_clock(FakeClock::new());
    rt3.mount({
        let handle = handle3.clone();
        let sig_slot = Rc::clone(&sig3_slot);
        let changes = Rc::clone(&changes3);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let changes_cb = Rc::clone(&changes);
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("alpha")}
                    label="RefusedArrowUpSelect"
                    on_change={move |keys: Vec<String>, _| changes_cb.borrow_mut().push(keys)}
                    options={SelectOptions::new()
                        .open(SelectOpen::Controlled(open_sig))
                        .on_open_change(|_open: bool, _details: ChangeDetails| {
                            // 故意忽略打开提案。
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount refused arrow-up select");

    let open_sig3 = sig3_slot.borrow().expect("open_sig3");
    let trigger3 = rt3
        .presentation()
        .expect("snapshot")
        .find_label("RefusedArrowUpSelect")
        .expect("trigger3")
        .id();
    rt3.focus_node(trigger3).expect("focus trigger3");
    rt3.keydown_node(trigger3, Key::ArrowUp)
        .expect("refused arrow up");
    rt3.settle_observations().expect("obs refused arrow up");
    assert!(!handle3.is_open());

    let scope3 = rt3.task_scope();
    let t_passive = rt3.spawn_task(scope3, |_| ()).expect("spawn passive open");
    rt3.task_done(t_passive, move |_| {
        open_sig3.set(true);
        Ok(())
    })
    .expect("task passive open");
    rt3.settle_tasks().expect("settle passive open");
    rt3.settle_observations().expect("obs passive open");
    assert!(handle3.is_open());
    let snap3 = rt3.presentation().expect("snapshot 3");
    let focused3 = snap3
        .focus()
        .and_then(|id| snap3.node(id))
        .and_then(|node| node.label());
    assert_eq!(
        focused3,
        Some("Alpha"),
        "refused controlled ArrowUp must not leak last-item positioning into a later passive open"
    );
    assert!(
        changes3.borrow().is_empty(),
        "passive open after refused ArrowUp must not mutate selection or emit on_change"
    );

    // 4. 关闭态 ArrowUp 后父级异步写回 `open_sig = true`（尚未 settle_observations），
    //    在焦点仍在 trigger 时用户立即按 Enter（走 `sync_open_unless_preempted`）：
    //    `sync_open()` 必须先消费 `pending_open_last` 选中并提交末项 `"delta"`，而不是首项 `"alpha"`。
    let handle4 = SelectHandle::new();
    let sig4_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let changes4: Rc<RefCell<Vec<Vec<String>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt4 = Runtime::with_clock(FakeClock::new());
    rt4.mount({
        let handle = handle4.clone();
        let sig_slot = Rc::clone(&sig4_slot);
        let changes = Rc::clone(&changes4);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let changes_cb = Rc::clone(&changes);
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("alpha")}
                    label="PresyncArrowUpSelect"
                    on_change={move |keys: Vec<String>, _| changes_cb.borrow_mut().push(keys)}
                    options={SelectOptions::new()
                        .open(SelectOpen::Controlled(open_sig))
                        .on_open_change(|_open: bool, _details: ChangeDetails| {})}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount presync arrow-up select");

    let open_sig4 = sig4_slot.borrow().expect("open_sig4");
    let trigger4 = rt4
        .presentation()
        .expect("snapshot")
        .find_label("PresyncArrowUpSelect")
        .expect("trigger4")
        .id();
    rt4.focus_node(trigger4).expect("focus trigger4");
    rt4.keydown_node(trigger4, Key::ArrowUp)
        .expect("arrow up 4");
    // 关闭态下的无操作按键（Escape、Home、Ctrl+C）不得清除在途 `pending_open_last`。
    rt4.keydown_node(trigger4, Key::Escape)
        .expect("closed escape noop 4");
    rt4.keydown_node(trigger4, Key::Home)
        .expect("closed home noop 4");
    rt4.dispatch_intent(zenui_runtime::Intent::keydown_with(
        trigger4,
        Key::Character('c'),
        zenui_runtime::Code::Key('c'),
        zenui_runtime::Modifiers::new(false, true, false, false),
        false,
    ))
    .expect("closed ctrl+c noop 4");
    let scope4 = rt4.task_scope();
    let t_open4 = rt4.spawn_task(scope4, |_| ()).expect("spawn open 4");
    rt4.task_done(t_open4, {
        let h = handle4.clone();
        move |_| {
            // 关闭态下的 `anchor_visibility(true)` 不应抹掉在途异步 `ArrowUp` 的末项定位标志。
            h.anchor_visibility(true);
            open_sig4.set(true);
            Ok(())
        }
    })
    .expect("task open 4");
    rt4.settle_tasks().expect("settle open 4");
    // 不调用 settle_observations：直接向 trigger 发送 Enter（经 sync_open_unless_preempted 同步打开）。
    rt4.keydown_node(trigger4, Key::Enter).expect("enter 4");
    assert_eq!(
        handle4.selected_keys(),
        vec![String::from("delta")],
        "anchor_visibility(true) + sync_open_unless_preempted must preserve and consume pending_open_last"
    );

    // 关闭态 `ArrowUp` 后收到 `anchor_visibility(false)`：必须撤销在途 `pending_open_last`，
    // 随后恢复可见并命令式打开时应保持已选首项（而非末项 `"delta"`）。
    let t_reset4 = rt4.spawn_task(scope4, |_| ()).expect("spawn reset 4");
    rt4.task_done(t_reset4, move |_| {
        open_sig4.set(false);
        Ok(())
    })
    .expect("task reset 4");
    rt4.settle_tasks().expect("settle reset 4");
    rt4.settle_observations().expect("obs reset 4");
    rt4.focus_node(trigger4).expect("focus trigger4 again");
    rt4.keydown_node(trigger4, Key::ArrowDown)
        .expect("open via down to reset selection");
    let t_sel_alpha = rt4.spawn_task(scope4, |_| ()).expect("spawn sel alpha");
    rt4.task_done(t_sel_alpha, move |_| {
        open_sig4.set(true);
        Ok(())
    })
    .expect("task sel alpha");
    rt4.settle_tasks().expect("settle sel alpha");
    rt4.settle_observations().expect("obs sel alpha");
    rt4.keydown_node(trigger4, Key::Home).expect("home 4");
    rt4.keydown_node(trigger4, Key::Enter)
        .expect("enter alpha 4");
    let t_close_alpha = rt4.spawn_task(scope4, |_| ()).expect("spawn close alpha");
    rt4.task_done(t_close_alpha, move |_| {
        open_sig4.set(false);
        Ok(())
    })
    .expect("task close alpha");
    rt4.settle_tasks().expect("settle close alpha");
    rt4.settle_observations().expect("obs close alpha");
    assert_eq!(handle4.selected_keys(), vec![String::from("alpha")]);
    rt4.focus_node(trigger4).expect("focus trigger4 for hidden");
    rt4.keydown_node(trigger4, Key::ArrowUp)
        .expect("arrow up before anchor hidden");
    let t_hidden4 = rt4.spawn_task(scope4, |_| ()).expect("spawn hidden 4");
    rt4.task_done(t_hidden4, {
        let h = handle4.clone();
        move |_| {
            h.anchor_visibility(false);
            h.anchor_visibility(true);
            open_sig4.set(true);
            Ok(())
        }
    })
    .expect("task hidden 4");
    rt4.settle_tasks().expect("settle hidden 4");
    rt4.settle_observations().expect("obs hidden 4");
    assert!(handle4.is_open());
    let snap4_hidden = rt4.presentation().expect("snapshot 4 hidden");
    let focused4_hidden = snap4_hidden
        .focus()
        .and_then(|id| snap4_hidden.node(id))
        .and_then(|node| node.label());
    assert_eq!(
        focused4_hidden,
        Some("Alpha"),
        "closed anchor_visibility(false) must clear pending_open_last so later imperative open focuses first/selected item"
    );

    // 5. 受控 clearable Select 经 `window_hidden()` 失效关闭后，若父级 signal 仍保持旧 `true`：
    //    在关闭态触发器按 `Delete` 必须清空选项，且 UIA `Expanded = true` 必须能重新打开。
    let handle5 = SelectHandle::new();
    let mut rt5 = Runtime::with_clock(FakeClock::new());
    rt5.mount({
        let handle = handle5.clone();
        move || {
            let open_sig = signal(true);
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("alpha")}
                    label="InvalidatedClearableSelect"
                    on_change={|_keys: Vec<String>, _| {}}
                    options={SelectOptions::new()
                        .clearable(true)
                        .open(SelectOpen::Controlled(open_sig))
                        .on_open_change(|_open: bool, _details: ChangeDetails| {})}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount invalidated clearable select");
    assert!(handle5.is_open());
    let scope5 = rt5.task_scope();
    let t5_hide = rt5.spawn_task(scope5, |_| ()).expect("spawn hide 5");
    rt5.task_done(t5_hide, {
        let h = handle5.clone();
        move |_| {
            h.window_hidden();
            Ok(())
        }
    })
    .expect("task hide 5");
    rt5.settle_tasks().expect("settle hide 5");
    assert!(!handle5.is_open());

    let trigger5 = rt5
        .presentation()
        .expect("snapshot")
        .find_label("InvalidatedClearableSelect")
        .expect("trigger5")
        .id();
    rt5.focus_node(trigger5).expect("focus trigger5");
    rt5.keydown_node(trigger5, Key::Delete)
        .expect("delete on invalidated closed clearable select");
    assert!(
        handle5.selected_keys().is_empty(),
        "Delete on invalidated closed clearable controlled Select must clear selection even when parent signal still holds stale true"
    );
    rt5.change_node_with_subject(trigger5, true, zenui_runtime::ChangeSubject::Expanded)
        .expect("AT expand on invalidated closed select");
    assert!(
        handle5.is_open(),
        "AT Expanded=true must reopen invalidated controlled Select when parent signal still holds stale true"
    );
}
