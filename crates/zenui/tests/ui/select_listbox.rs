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

    // 键盘 Delete 清空已选项（`clear-press` 暂映射到 `Press`，保留键盘来源）。
    let trigger = label_id(&runtime, "Choice");
    runtime.focus_node(trigger).expect("focus trigger");
    runtime
        .keydown_node(trigger, Key::Delete)
        .expect("clear via delete");

    assert_eq!(
        *open_log.borrow(),
        vec![
            (true, ChangeReason::TriggerPress, ChangeSource::Mouse),
            (false, ChangeReason::ItemPress, ChangeSource::Touch),
            (true, ChangeReason::TriggerPress, ChangeSource::Keyboard),
            (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
            (true, ChangeReason::TriggerPress, ChangeSource::Virtual),
            (false, ChangeReason::OutsidePress, ChangeSource::Mouse),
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
            (Vec::new(), ChangeReason::Press, ChangeSource::Keyboard),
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
