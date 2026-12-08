//! combobox 与 autocomplete 经 facade 公共路径挂载的结构、语义与 IME 边界。

use std::cell::RefCell;

use zenui::prelude::*;
use zenui::presentation::SnapshotState;
use zenui::ui::autocomplete::{Autocomplete, AutocompleteHandle, AutocompleteOptions};
use zenui::ui::combobox::{
    Combobox, ComboboxHandle, ComboboxInputHandler, ComboboxOptions, ComboboxSelectHandler,
    ComboboxText,
};
use zenui::ui::{ListEntry, ListOption};

thread_local! {
    static INPUTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static SELECTS: RefCell<Vec<Option<String>>> = const { RefCell::new(Vec::new()) };
}

fn record_select(key: Option<String>, _details: zenui::ui::behavior::kernel::ChangeDetails) {
    SELECTS.with(|log| log.borrow_mut().push(key));
}

fn selects() -> Vec<Option<String>> {
    SELECTS.with(|log| log.borrow().clone())
}

fn reset_selects() {
    SELECTS.with(|log| log.borrow_mut().clear());
}

fn record_input(text: String) {
    INPUTS.with(|log| log.borrow_mut().push(text));
}

fn inputs() -> Vec<String> {
    INPUTS.with(|log| log.borrow().clone())
}

fn reset_log() {
    INPUTS.with(|log| log.borrow_mut().clear());
}

fn items() -> Vec<ListEntry> {
    vec![
        ListEntry::option(ListOption::new("apple", "Apple")),
        ListEntry::option(ListOption::new("apricot", "Apricot")),
        ListEntry::option(ListOption::new("banana", "Banana")),
        ListEntry::option(ListOption::new("你好", "你好 World")),
    ]
}

#[test]
fn a_combobox_mounts_combobox_value_and_list_semantics() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            reset_log();
            view! {
                <Combobox
                    label="Fruit"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={record_input}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new()}
                    handle={ComboboxHandle::new()}
                />
            }
        })
        .expect("mount the combobox");

    let snapshot = runtime.presentation().expect("snapshot");
    let input = snapshot
        .elements()
        .find(|element| element.label() == Some("Fruit"))
        .expect("the combobox input");
    assert_eq!(input.semantics().role(), Some(Role::Combobox));
    assert_eq!(
        input.semantics().state(SnapshotState::Expanded),
        Some(false)
    );
    let list = snapshot
        .elements()
        .find(|element| element.label() == Some("Fruit options"))
        .expect("the popup list");
    assert_eq!(list.semantics().role(), Some(Role::List));
    assert_eq!(
        list.semantics().state(SnapshotState::MultiSelectable),
        Some(false)
    );
    assert_eq!(
        input
            .semantics()
            .relations()
            .and_then(|relations| relations.controls()),
        Some(list.id()),
        "the input controls the popup list"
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
        Some(input.id()),
        "the popup is anchored to the input"
    );
    assert!(inputs().is_empty(), "mounting does not call on_input");
}

#[test]
fn ime_composition_filters_and_opens_only_after_commit() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            reset_log();
            view! {
                <Combobox
                    label="Fruit"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={record_input}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().min_length(1)}
                    handle={ComboboxHandle::new()}
                />
            }
        })
        .expect("mount the combobox");
    let id = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.label() == Some("Fruit"))
        .expect("the combobox input")
        .id();
    runtime.focus_node(id).expect("focus the input");

    runtime.compose_start_node(id).expect("start composition");
    runtime
        .compose_update_node(id, "ni")
        .expect("update preedit");
    let snapshot = runtime.presentation().expect("snapshot");
    let input = snapshot.node(id).expect("the input");
    assert_eq!(
        input.text_value(),
        Some(""),
        "preedit stays out of the committed value"
    );
    assert_eq!(
        input.semantics().state(SnapshotState::Expanded),
        Some(false),
        "preedit does not open the popup"
    );
    assert!(inputs().is_empty(), "preedit does not call on_input");

    runtime
        .compose_commit_node(id, "你")
        .expect("commit the candidate");
    let snapshot = runtime.presentation().expect("snapshot");
    let input = snapshot.node(id).expect("the input");
    assert_eq!(input.text_value(), Some("你"));
    assert_eq!(
        input.semantics().state(SnapshotState::Expanded),
        Some(true),
        "committed text opens the popup"
    );
    assert_eq!(inputs(), vec![String::from("你")]);
    assert!(
        snapshot
            .elements()
            .any(|element| element.label() == Some("你好 World")),
        "the composed text filters the visible options"
    );
    assert!(
        snapshot
            .elements()
            .all(|element| element.label() != Some("Banana")),
        "non-matching options leave the tree"
    );
}

#[test]
fn escape_during_composition_cancels_without_closing_the_popup() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            reset_log();
            view! {
                <Combobox
                    label="Fruit"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={record_input}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new()}
                    handle={ComboboxHandle::new()}
                />
            }
        })
        .expect("mount the combobox");
    let id = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.label() == Some("Fruit"))
        .expect("the combobox input")
        .id();
    runtime.activate_node(id).expect("open by click");
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .node(id)
            .expect("input")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(true)
    );

    runtime.compose_start_node(id).expect("start composition");
    runtime
        .compose_update_node(id, "ni")
        .expect("update preedit");
    runtime.keydown_node(id, Key::Escape).expect("cancel");
    let snapshot = runtime.presentation().expect("snapshot");
    let input = snapshot.node(id).expect("the input");
    assert_eq!(input.edit().and_then(|edit| edit.composition()), None);
    assert_eq!(
        input.semantics().state(SnapshotState::Expanded),
        Some(true),
        "Escape cancels the composition, not the popup"
    );
}

#[test]
fn an_autocomplete_mounts_combobox_semantics_without_selection() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            reset_log();
            view! {
                <Autocomplete
                    label="Search"
                    value={ComboboxText::Uncontrolled(String::from("ap"))}
                    items={items()}
                    on_input={ComboboxInputHandler::new(record_input)}
                    on_select={|_key: String, _| {}}
                    options={AutocompleteOptions::new()}
                    handle={AutocompleteHandle::new()}
                />
            }
        })
        .expect("mount the autocomplete");

    let snapshot = runtime.presentation().expect("snapshot");
    let input = snapshot
        .elements()
        .find(|element| element.label() == Some("Search"))
        .expect("the autocomplete input");
    assert_eq!(input.semantics().role(), Some(Role::Combobox));
    assert_eq!(input.text_value(), Some("ap"));
    assert!(
        snapshot
            .elements()
            .any(|element| element.label() == Some("Apple")),
        "a matching suggestion is mounted"
    );
    assert!(
        snapshot
            .elements()
            .all(|element| element.label() != Some("Banana")),
        "non-matching suggestions are filtered"
    );
    assert!(
        snapshot
            .elements()
            .all(|element| element.semantics().state(SnapshotState::Selected).is_none()),
        "an autocomplete never publishes option selection"
    );
}

#[test]
fn uia_expand_collapse_and_selection_writes_use_the_same_paths() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            reset_log();
            reset_selects();
            view! {
                <Combobox
                    label="Fruit"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={record_input}
                    on_select={record_select}
                    options={ComboboxOptions::new()}
                    handle={ComboboxHandle::new()}
                />
            }
        })
        .expect("mount the combobox");
    let snapshot = runtime.presentation().expect("snapshot");
    let input = snapshot
        .elements()
        .find(|element| element.label() == Some("Fruit"))
        .expect("the combobox input")
        .id();
    let apple = snapshot
        .elements()
        .find(|element| element.label() == Some("Apple"))
        .expect("the first option")
        .id();

    runtime
        .change_node_with_subject(input, true, ChangeSubject::Expanded)
        .expect("expand by accessibility");
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(true)
    );

    runtime
        .change_node_with_subject(apple, true, ChangeSubject::Selected)
        .expect("select by accessibility");
    assert_eq!(selects(), vec![Some(String::from("apple"))]);
    let snapshot = runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot
            .node(apple)
            .expect("apple")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true)
    );
    assert_eq!(
        snapshot.node(input).expect("input").text_value(),
        Some("Apple"),
        "the committed selection fills the input text"
    );

    runtime
        .change_node_with_subject(input, false, ChangeSubject::Expanded)
        .expect("collapse by accessibility");
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(false)
    );
}

#[test]
fn the_combobox_and_autocomplete_types_are_reachable_from_the_facade_root() {
    fn root_combobox(_: Option<zenui::ui::ComboboxOptions>) {}
    fn root_autocomplete(_: Option<zenui::ui::AutocompleteOptions>) {}
    root_combobox(None);
    root_autocomplete(None);
    let _: Option<zenui::ui::ComboboxFilter> = None;
    let _: Option<zenui::ui::ComboboxMatches> = None;
    let _: Option<ComboboxSelectHandler> = None;
    let _ = ComboboxText::Uncontrolled(String::new());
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
fn combobox_and_autocomplete_select_change_details_and_cancel() {
    use std::cell::Cell;
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type SelectLog = Rc<RefCell<Vec<(Option<String>, ChangeReason, ChangeSource)>>>;
    let seen: SelectLog = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                view! {
                    <Combobox
                        label="Fruit"
                        value={ComboboxText::Uncontrolled(String::new())}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={|_text: String| {}}
                        on_select={move |key: Option<String>, details: ChangeDetails| {
                            seen.borrow_mut()
                                .push((key, details.reason(), details.source()));
                            if cancel_next.get() {
                                details.cancel();
                            }
                        }}
                        options={ComboboxOptions::new().clearable(true)}
                        handle={ComboboxHandle::new()}
                    />
                }
            }
        })
        .expect("mount combobox");

    let input = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Fruit")
        .expect("input")
        .id();
    runtime.focus_node(input).expect("focus input");
    runtime.keydown_node(input, Key::ArrowDown).expect("open");
    let apple = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Apple")
        .expect("Apple")
        .id();
    press_pointer(&mut runtime, apple, PointerType::Touch);
    // 清除按钮触发 ClearPress + Mouse。
    let clear = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Clear value")
        .expect("Clear value")
        .id();
    press_pointer(&mut runtime, clear, PointerType::Mouse);
    // 键盘 Enter 提交触发 ItemPress + Keyboard，随后 UIA 取消选中选项报告 ItemPress + Virtual。
    runtime.keydown_node(input, Key::ArrowDown).expect("open");
    runtime
        .keydown_node(input, Key::Enter)
        .expect("enter commit");
    runtime.keydown_node(input, Key::ArrowDown).expect("open");
    let apple_row = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Apple")
        .expect("Apple")
        .id();
    runtime
        .change_node_with_subject(apple_row, false, ChangeSubject::Selected)
        .expect("uia deselect");
    // 重新选中 Apple 后，cancel() 阻止二次选择。
    runtime
        .keydown_node(input, Key::Enter)
        .expect("recommit apple");
    cancel_next.set(true);
    runtime.keydown_node(input, Key::ArrowDown).expect("open");
    let banana = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Banana")
        .expect("Banana")
        .id();
    press_pointer(&mut runtime, banana, PointerType::Mouse);
    assert_eq!(
        *seen.borrow(),
        vec![
            (
                Some("apple".into()),
                ChangeReason::ItemPress,
                ChangeSource::Touch
            ),
            (None, ChangeReason::ClearPress, ChangeSource::Mouse),
            (
                Some("apple".into()),
                ChangeReason::ItemPress,
                ChangeSource::Keyboard
            ),
            (None, ChangeReason::ItemPress, ChangeSource::Virtual),
            (
                Some("apple".into()),
                ChangeReason::ItemPress,
                ChangeSource::Keyboard
            ),
            (
                Some("banana".into()),
                ChangeReason::ItemPress,
                ChangeSource::Mouse
            ),
        ]
    );
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("Fruit")
            .expect("input")
            .text_value(),
        Some("Apple"),
        "canceled selection keeps Apple"
    );

    // 取消 ClearPress 时同时保留原选择与输入文本；UIA 取消选中未选中行或禁用行是无操作，
    // 取消选中的行时支持 cancel()。
    let guarded_seen: SelectLog = Rc::new(RefCell::new(Vec::new()));
    let guarded_cancel = Rc::new(Cell::new(false));
    let mut guarded_rt = Runtime::with_clock(FakeClock::new());
    guarded_rt
        .mount({
            let seen = Rc::clone(&guarded_seen);
            let cancel = Rc::clone(&guarded_cancel);
            move || {
                view! {
                    <Combobox
                        label="Fruit"
                        value={ComboboxText::Uncontrolled(String::new())}
                        selected={vec!["apple".to_owned()]}
                        items={vec![
                            ListEntry::option(ListOption::new("apple", "Apple")),
                            ListEntry::option(ListOption::new("banana", "Banana")),
                            ListEntry::option(ListOption::new("cherry", "Cherry").disabled(true)),
                        ]}
                        on_input={|_text: String| {}}
                        on_select={move |key: Option<String>, details: ChangeDetails| {
                            seen.borrow_mut()
                                .push((key, details.reason(), details.source()));
                            if cancel.get() {
                                details.cancel();
                            }
                        }}
                        options={ComboboxOptions::new().clearable(true)}
                        handle={ComboboxHandle::new()}
                    />
                }
            }
        })
        .expect("mount guarded combobox");

    let guarded_input = guarded_rt
        .presentation()
        .expect("snapshot")
        .find_label("Fruit")
        .expect("input")
        .id();
    guarded_rt
        .keydown_node(guarded_input, Key::ArrowDown)
        .expect("open guarded");
    let banana_row = guarded_rt
        .presentation()
        .expect("snapshot")
        .find_label("Banana")
        .expect("Banana")
        .id();
    let cherry_row = guarded_rt
        .presentation()
        .expect("snapshot")
        .find_label("Cherry")
        .expect("Cherry")
        .id();
    let apple_row = guarded_rt
        .presentation()
        .expect("snapshot")
        .find_label("Apple")
        .expect("Apple")
        .id();
    // 对未选中行与禁用行发送 Selected(false) 不得误清 Apple，也不触发 on_select。
    guarded_rt
        .change_node_with_subject(banana_row, false, ChangeSubject::Selected)
        .expect("deselect unselected banana");
    guarded_rt
        .change_node_with_subject(cherry_row, false, ChangeSubject::Selected)
        .expect("deselect disabled cherry");
    assert!(
        guarded_seen.borrow().is_empty(),
        "deselecting an unselected or disabled row must be a no-op"
    );
    // 对已选中行取消选中且回调 cancel() 时保留 Apple 选中态。
    guarded_cancel.set(true);
    guarded_rt
        .change_node_with_subject(apple_row, false, ChangeSubject::Selected)
        .expect("canceled deselect apple");
    assert_eq!(
        guarded_rt
            .presentation()
            .expect("snapshot")
            .find_label("Apple")
            .expect("Apple")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true),
        "canceled UIA deselect keeps Apple selected"
    );
    // 点击清空按钮且回调 cancel() 时同时保留选择与输入框文本。
    let clear_btn = guarded_rt
        .presentation()
        .expect("snapshot")
        .find_label("Clear value")
        .expect("Clear value")
        .id();
    press_pointer(&mut guarded_rt, clear_btn, PointerType::Mouse);
    assert_eq!(
        guarded_rt
            .presentation()
            .expect("snapshot")
            .find_label("Fruit")
            .expect("input")
            .text_value(),
        Some("Apple"),
        "canceled ClearPress must keep input text intact"
    );
    assert_eq!(
        *guarded_seen.borrow(),
        vec![
            (None, ChangeReason::ItemPress, ChangeSource::Virtual),
            (None, ChangeReason::ClearPress, ChangeSource::Mouse),
        ]
    );

    // 禁用但已选中的行受 runtime 禁用门控拦截（控制器 `slot.disabled` 亦提供纵深防御），
    // UIA Selected(false) 不触发 on_select 且保留选中态。
    let disabled_sel_seen: SelectLog = Rc::new(RefCell::new(Vec::new()));
    let mut disabled_sel_rt = Runtime::with_clock(FakeClock::new());
    disabled_sel_rt
        .mount({
            let seen = Rc::clone(&disabled_sel_seen);
            move || {
                view! {
                    <Combobox
                        label="Fruit"
                        value={ComboboxText::Uncontrolled(String::new())}
                        selected={vec!["cherry".to_owned()]}
                        items={vec![
                            ListEntry::option(ListOption::new("apple", "Apple")),
                            ListEntry::option(ListOption::new("cherry", "Cherry").disabled(true)),
                        ]}
                        on_input={|_text: String| {}}
                        on_select={move |key: Option<String>, details: ChangeDetails| {
                            seen.borrow_mut()
                                .push((key, details.reason(), details.source()));
                        }}
                        options={ComboboxOptions::new().clearable(true)}
                        handle={ComboboxHandle::new()}
                    />
                }
            }
        })
        .expect("mount disabled-selected combobox");
    let disabled_sel_input = disabled_sel_rt
        .presentation()
        .expect("snapshot")
        .find_label("Fruit")
        .expect("input")
        .id();
    disabled_sel_rt
        .keydown_node(disabled_sel_input, Key::ArrowDown)
        .expect("open disabled-selected");
    let disabled_cherry = disabled_sel_rt
        .presentation()
        .expect("snapshot")
        .find_label("Cherry")
        .expect("Cherry")
        .id();
    disabled_sel_rt
        .change_node_with_subject(disabled_cherry, false, ChangeSubject::Selected)
        .expect("deselect disabled selected cherry");
    assert!(
        disabled_sel_seen.borrow().is_empty(),
        "deselecting a disabled selected row must be a no-op with zero on_select"
    );

    // 受控文本模式下父级拒绝清空文本时，过滤查询保持与受控文本一致（不退化成空查询），
    // 且无已提交选择时纯文本清空不触发 on_select。
    let ctrl_select_log: SelectLog = Rc::new(RefCell::new(Vec::new()));
    let mut ctrl_rt = Runtime::with_clock(FakeClock::new());
    ctrl_rt
        .mount({
            let select_log = Rc::clone(&ctrl_select_log);
            move || {
                let text = signal("ap".to_owned());
                view! {
                    <Combobox
                        label="Fruit"
                        value={ComboboxText::Controlled(text)}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={|_next: String| {}}
                        on_select={move |key: Option<String>, details: ChangeDetails| {
                            select_log
                                .borrow_mut()
                                .push((key, details.reason(), details.source()));
                        }}
                        options={ComboboxOptions::new().clearable(true)}
                        handle={ComboboxHandle::new()}
                    />
                }
            }
        })
        .expect("mount controlled text combobox");

    let ctrl_input = ctrl_rt
        .presentation()
        .expect("snapshot")
        .find_label("Fruit")
        .expect("input")
        .id();
    ctrl_rt
        .keydown_node(ctrl_input, Key::ArrowDown)
        .expect("open controlled");
    assert!(
        ctrl_rt
            .presentation()
            .expect("snapshot")
            .find_label("Banana")
            .is_none(),
        "initial query 'ap' filters out Banana"
    );
    let ctrl_clear = ctrl_rt
        .presentation()
        .expect("snapshot")
        .find_label("Clear value")
        .expect("Clear value")
        .id();
    press_pointer(&mut ctrl_rt, ctrl_clear, PointerType::Mouse);
    let ctrl_snap = ctrl_rt.presentation().expect("snapshot");
    assert_eq!(
        ctrl_snap.find_label("Fruit").expect("input").text_value(),
        Some("ap"),
        "controlled text rejected clear stays 'ap'"
    );
    assert!(
        ctrl_snap.find_label("Banana").is_none(),
        "rejected controlled text clear must keep filter query aligned with 'ap'"
    );
    assert!(
        ctrl_select_log.borrow().is_empty(),
        "text-only clear with no selection must not invoke on_select"
    );

    // 受控文本模式下父级同步采纳清空时，文本、过滤查询与打开弹层的 active_descendant 同步收敛，
    // 且无已提交选择时不触发 on_select。
    let ctrl_accept_select_log: SelectLog = Rc::new(RefCell::new(Vec::new()));
    let mut ctrl_accept_rt = Runtime::with_clock(FakeClock::new());
    ctrl_accept_rt
        .mount({
            let select_log = Rc::clone(&ctrl_accept_select_log);
            move || {
                let text = signal("ap".to_owned());
                view! {
                    <Combobox
                        label="Fruit"
                        value={ComboboxText::Controlled(text)}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={move |next: String| text.set(next)}
                        on_select={move |key: Option<String>, details: ChangeDetails| {
                            select_log
                                .borrow_mut()
                                .push((key, details.reason(), details.source()));
                        }}
                        options={ComboboxOptions::new().clearable(true)}
                        handle={ComboboxHandle::new()}
                    />
                }
            }
        })
        .expect("mount controlled-accept combobox");

    let ctrl_accept_input = ctrl_accept_rt
        .presentation()
        .expect("snapshot")
        .find_label("Fruit")
        .expect("input")
        .id();
    ctrl_accept_rt
        .keydown_node(ctrl_accept_input, Key::ArrowDown)
        .expect("open controlled accept");
    ctrl_accept_rt
        .keydown_node(ctrl_accept_input, Key::ArrowDown)
        .expect("move active to Apricot");
    let before_clear_snap = ctrl_accept_rt.presentation().expect("snapshot");
    let before_clear_active = before_clear_snap
        .node(ctrl_accept_input)
        .expect("input")
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())
        .and_then(|id| before_clear_snap.node(id))
        .and_then(|node| node.label());
    assert_eq!(
        before_clear_active,
        Some("Apricot"),
        "active_descendant moves to Apricot before clear"
    );
    assert!(
        before_clear_snap.find_label("Banana").is_none(),
        "initial query 'ap' filters out Banana"
    );
    let ctrl_accept_clear = before_clear_snap
        .find_label("Clear value")
        .expect("Clear value")
        .id();
    press_pointer(&mut ctrl_accept_rt, ctrl_accept_clear, PointerType::Mouse);
    let ctrl_accept_snap = ctrl_accept_rt.presentation().expect("snapshot");
    assert_eq!(
        ctrl_accept_snap
            .find_label("Fruit")
            .expect("input")
            .text_value(),
        Some(""),
        "accepted controlled text clear empties displayed text"
    );
    assert!(
        ctrl_accept_snap.find_label("Banana").is_some(),
        "accepted controlled text clear resets filter query and restores Banana"
    );
    let after_clear_active = ctrl_accept_snap
        .node(ctrl_accept_input)
        .expect("input")
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())
        .and_then(|id| ctrl_accept_snap.node(id))
        .and_then(|node| node.label());
    assert_eq!(
        after_clear_active,
        Some("Apple"),
        "clearing an open filtered combobox must update active_descendant to the newly highlighted row"
    );
    assert!(
        ctrl_accept_select_log.borrow().is_empty(),
        "text-only clear with no selection must not invoke on_select"
    );

    // 打开并按 "ban" 过滤（仅 Banana 挂载、Apple 尚未挂载）时清空：Apple 成为高亮行，
    // 但在同一 turn 挂载前 `set_active_descendant` 返回 Unbound，必须清除旧的
    // `active_descendant`（不能滞留在未高亮的 Banana 上），随后键盘导航正常指向新行。
    let mut unmounted_rt = Runtime::with_clock(FakeClock::new());
    unmounted_rt
        .mount(move || {
            let text = signal("ban".to_owned());
            view! {
                <Combobox
                    label="Fruit"
                    value={ComboboxText::Controlled(text)}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={move |next: String| text.set(next)}
                    on_select={|_key: Option<String>, _details: ChangeDetails| {}}
                    options={ComboboxOptions::new().clearable(true)}
                    handle={ComboboxHandle::new()}
                />
            }
        })
        .expect("mount unmounted-target combobox");
    let unmounted_input = unmounted_rt
        .presentation()
        .expect("snapshot")
        .find_label("Fruit")
        .expect("input")
        .id();
    unmounted_rt
        .keydown_node(unmounted_input, Key::ArrowDown)
        .expect("open filtered banana");
    let banana_before = unmounted_rt.presentation().expect("snapshot");
    assert!(
        banana_before.find_label("Apple").is_none(),
        "Apple must be unmounted under filter 'ban'"
    );
    let banana_active_before = banana_before
        .node(unmounted_input)
        .expect("input")
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())
        .and_then(|id| banana_before.node(id))
        .and_then(|node| node.label());
    assert_eq!(banana_active_before, Some("Banana"));
    let banana_clear = banana_before
        .find_label("Clear value")
        .expect("Clear value")
        .id();
    press_pointer(&mut unmounted_rt, banana_clear, PointerType::Mouse);
    let banana_after = unmounted_rt.presentation().expect("snapshot");
    assert_eq!(
        banana_after
            .find_label("Apple")
            .expect("Apple mounted after clear")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(true),
        "Apple becomes highlighted after clearing 'ban'"
    );
    assert_eq!(
        banana_after
            .find_label("Banana")
            .expect("Banana still mounted")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(false)
    );
    let banana_active_after = banana_after
        .node(unmounted_input)
        .expect("input")
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())
        .and_then(|id| banana_after.node(id))
        .and_then(|node| node.label());
    assert_eq!(
        banana_active_after, None,
        "stale active_descendant must be cleared instead of pointing at unhighlighted Banana"
    );
    unmounted_rt
        .keydown_node(unmounted_input, Key::ArrowDown)
        .expect("navigate to Apricot");
    let banana_nav = unmounted_rt.presentation().expect("snapshot");
    let banana_active_nav = banana_nav
        .node(unmounted_input)
        .expect("input")
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())
        .and_then(|id| banana_nav.node(id))
        .and_then(|node| node.label());
    assert_eq!(
        banana_active_nav,
        Some("Apricot"),
        "subsequent navigation updates active_descendant to Apricot"
    );

    // 受控选择 × 受控文本：同时采纳清空时报告 ClearPress 并清空文本与选择；
    // allow_custom_value(true) 下清空同样报告 ClearPress 并清空选择与文本。
    let dual_seen: SelectLog = Rc::new(RefCell::new(Vec::new()));
    let mut dual_rt = Runtime::with_clock(FakeClock::new());
    dual_rt
        .mount({
            let seen = Rc::clone(&dual_seen);
            move || {
                let text = signal("Apple".to_owned());
                let selected = signal(vec!["apple".to_owned()]);
                view! {
                    <Combobox
                        label="Fruit"
                        value={ComboboxText::Controlled(text)}
                        selected={selected}
                        items={items()}
                        on_input={move |next: String| text.set(next)}
                        on_select={move |key: Option<String>, details: ChangeDetails| {
                            seen.borrow_mut()
                                .push((key.clone(), details.reason(), details.source()));
                            selected.set(key.into_iter().collect());
                        }}
                        options={ComboboxOptions::new().clearable(true).allow_custom_value(true)}
                        handle={ComboboxHandle::new()}
                    />
                }
            }
        })
        .expect("mount dual controlled custom combobox");
    let dual_clear = dual_rt
        .presentation()
        .expect("snapshot")
        .find_label("Clear value")
        .expect("Clear value")
        .id();
    press_pointer(&mut dual_rt, dual_clear, PointerType::Mouse);
    assert_eq!(
        *dual_seen.borrow(),
        vec![(None, ChangeReason::ClearPress, ChangeSource::Mouse)]
    );
    let dual_snap = dual_rt.presentation().expect("snapshot");
    let dual_input = dual_snap.find_label("Fruit").expect("input").id();
    assert_eq!(
        dual_snap.node(dual_input).expect("input").text_value(),
        Some(""),
        "dual controlled clear empties text when accepted"
    );
    assert!(
        dual_snap.find_label("Clear value").is_none(),
        "clear button disappears once both text and selection are empty"
    );
    dual_rt
        .keydown_node(dual_input, Key::ArrowDown)
        .expect("open dual to inspect selection");
    assert_eq!(
        dual_rt
            .presentation()
            .expect("snapshot")
            .find_label("Apple")
            .expect("Apple")
            .semantics()
            .state(SnapshotState::Selected),
        Some(false),
        "dual controlled clear empties Apple's selected state"
    );

    // Autocomplete：选中与 cancel() 行为一致。
    type AutoLog = Rc<RefCell<Vec<(String, ChangeReason, ChangeSource)>>>;
    let auto_seen: AutoLog = Rc::new(RefCell::new(Vec::new()));
    let auto_cancel = Rc::new(Cell::new(false));
    let mut auto_rt = Runtime::with_clock(FakeClock::new());
    auto_rt
        .mount({
            let seen = Rc::clone(&auto_seen);
            let cancel = Rc::clone(&auto_cancel);
            move || {
                view! {
                    <Autocomplete
                        label="Fruit"
                        value={ComboboxText::Uncontrolled(String::new())}
                        items={items()}
                        on_input={|_text: String| {}}
                        on_select={move |key: String, details: ChangeDetails| {
                            seen.borrow_mut()
                                .push((key, details.reason(), details.source()));
                            if cancel.get() {
                                details.cancel();
                            }
                        }}
                        options={AutocompleteOptions::new()}
                        handle={AutocompleteHandle::new()}
                    />
                }
            }
        })
        .expect("mount autocomplete");
    let input = auto_rt
        .presentation()
        .expect("snapshot")
        .find_label("Fruit")
        .expect("input")
        .id();
    auto_rt.focus_node(input).expect("focus");
    auto_rt.keydown_node(input, Key::ArrowDown).expect("open");
    let apricot = auto_rt
        .presentation()
        .expect("snapshot")
        .find_label("Apricot")
        .expect("Apricot")
        .id();
    auto_cancel.set(true);
    press_pointer(&mut auto_rt, apricot, PointerType::Pen);
    assert_eq!(
        *auto_seen.borrow(),
        vec![(
            String::from("apricot"),
            ChangeReason::ItemPress,
            ChangeSource::Pen
        )]
    );
    assert_eq!(
        auto_rt
            .presentation()
            .expect("snapshot")
            .find_label("Fruit")
            .expect("input")
            .text_value(),
        Some(""),
        "canceled autocomplete selection does not overwrite input"
    );
}

#[test]
fn combobox_open_change_details_alt_arrow_up_sources_and_cancel() {
    use std::cell::Cell;
    use std::rc::Rc;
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
                    <Combobox
                        label="Fruit"
                        value={ComboboxText::Uncontrolled(String::new())}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={|_text: String| {}}
                        on_select={|_key: Option<String>, _| {}}
                        options={ComboboxOptions::new().on_open_change(
                            move |open: bool, details: ChangeDetails| {
                                seen.borrow_mut()
                                    .push((open, details.reason(), details.source()));
                                if cancel_next.get() {
                                    details.cancel();
                                }
                            },
                        )}
                        handle={ComboboxHandle::new()}
                    />
                }
            }
        })
        .expect("mount combobox");

    let input = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Fruit")
        .expect("input")
        .id();
    // 1. 触控点击输入框打开 -> TriggerPress + Touch。
    press_pointer(&mut runtime, input, PointerType::Touch);
    // 2. 键入草稿后取消 Alt+ArrowUp 关闭 -> 公开回调收到 EscapeKey + Keyboard，取消保留打开与草稿。
    runtime.focus_node(input).expect("focus");
    runtime.insert_text_node(input, "app").expect("type draft");
    cancel_next.set(true);
    let alt = Modifiers::new(false, false, true, false);
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::ArrowUp,
            Code::Other(0),
            alt,
            false,
        ))
        .expect("canceled alt+up");
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(true),
        "canceled Alt+ArrowUp keeps combobox open"
    );
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .text_value(),
        Some("app"),
        "canceled Alt+ArrowUp does not wipe pending draft"
    );

    // 3. 放开 cancel 后再按 Alt+ArrowUp -> EscapeKey + Keyboard 关闭并还原文本。
    cancel_next.set(false);
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::ArrowUp,
            Code::Other(0),
            alt,
            false,
        ))
        .expect("alt+up close");
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(false)
    );

    // 4. 键盘 ArrowDown 打开 -> TriggerPress + Keyboard；选项触控点击关闭 -> ItemPress + Touch。
    runtime.keydown_node(input, Key::ArrowDown).expect("open");
    let apple = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Apple")
        .expect("Apple")
        .id();
    press_pointer(&mut runtime, apple, PointerType::Touch);

    // 5. 展开按钮鼠标点击打开 -> TriggerPress + Mouse；Tab 离开关闭 -> FocusOut + Keyboard。
    let chevron = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Show options")
        .expect("chevron")
        .id();
    press_pointer(&mut runtime, chevron, PointerType::Mouse);
    runtime.focus_node(input).expect("focus");
    runtime.keydown_node(input, Key::Tab).expect("tab close");

    assert_eq!(
        *seen.borrow(),
        vec![
            (true, ChangeReason::TriggerPress, ChangeSource::Touch),
            (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
            (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
            (true, ChangeReason::TriggerPress, ChangeSource::Keyboard),
            (false, ChangeReason::ItemPress, ChangeSource::Touch),
            (true, ChangeReason::TriggerPress, ChangeSource::Mouse),
            (false, ChangeReason::FocusOut, ChangeSource::Keyboard),
        ]
    );

    // 受控模式：cancel() 撤回本次打开提案，外部 signal 写入 + settle_observations 仍可收敛。
    let controlled_log: OpenLog = Rc::new(RefCell::new(Vec::new()));
    let mut controlled_rt = Runtime::with_clock(FakeClock::new());
    controlled_rt
        .mount({
            let log = Rc::clone(&controlled_log);
            move || {
                let open = signal(false);
                let write = open;
                view! {
                    <view>
                        <Combobox
                            label="Fruit"
                            value={ComboboxText::Uncontrolled(String::new())}
                            selected={Vec::<String>::new()}
                            items={items()}
                            on_input={|_text: String| {}}
                            on_select={|_key: Option<String>, _| {}}
                            options={ComboboxOptions::new().open(open).on_open_change(
                                move |next: bool, details: ChangeDetails| {
                                    log.borrow_mut().push((
                                        next,
                                        details.reason(),
                                        details.source(),
                                    ));
                                    details.cancel();
                                },
                            )}
                            handle={ComboboxHandle::new()}
                        />
                        <button aria:label="Force open" on:click={move || write.set(true)}>"Force"</button>
                    </view>
                }
            }
        })
        .expect("mount controlled combobox");
    let input = controlled_rt
        .presentation()
        .expect("snapshot")
        .find_label("Fruit")
        .expect("input")
        .id();
    press_pointer(&mut controlled_rt, input, PointerType::Pen);
    assert_eq!(
        *controlled_log.borrow(),
        vec![(true, ChangeReason::TriggerPress, ChangeSource::Pen)]
    );
    assert_eq!(
        controlled_rt
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(false)
    );
    controlled_rt.click_label("Force open").expect("force open");
    controlled_rt
        .settle_observations()
        .expect("settle controlled open");
    assert_eq!(
        controlled_rt
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(true)
    );
}

#[test]
fn combobox_reentrant_focus_left_inside_open_change_supersedes_outer_open() {
    let handle = ComboboxHandle::new();
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let handle = handle.clone();
            move || {
                let re_handle = handle.clone();
                view! {
                    <Combobox
                        label="FruitReentrant"
                        value={ComboboxText::Uncontrolled(String::new())}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={|_text: String| {}}
                        on_select={|_key: Option<String>, _| {}}
                        options={ComboboxOptions::new().on_open_change(
                            move |open: bool, _details| {
                                if open {
                                    re_handle.focus_left();
                                }
                            },
                        )}
                        handle={handle}
                    />
                }
            }
        })
        .expect("mount reentrant combobox");

    let scope = runtime.task_scope();
    let t = runtime.spawn_task(scope, |_| ()).expect("spawn open");
    runtime
        .task_done(t, {
            let handle = handle.clone();
            move |_| {
                handle.open();
                Ok(())
            }
        })
        .expect("task open");
    runtime.settle_tasks().expect("settle open");
    assert!(
        !handle.is_open(),
        "re-entrant focus_left() inside on_open_change(true) must supersede outer open()"
    );
}

#[test]
fn controlled_combobox_toggle_keeps_draft_when_parent_ignores_close() {
    let handle = ComboboxHandle::new();
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let handle = handle.clone();
            move || {
                // 父级保持 open_sig = true（忽略关闭提案）。
                let open_sig = signal(true);
                view! {
                    <Combobox
                        label="ControlledToggle"
                        value={ComboboxText::Uncontrolled(String::new())}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={|_text: String| {}}
                        on_select={|_key: Option<String>, _| {}}
                        options={ComboboxOptions::new().open(open_sig)}
                        handle={handle}
                    />
                }
            }
        })
        .expect("mount controlled toggle combobox");

    let input = runtime
        .presentation()
        .expect("snapshot")
        .find_label("ControlledToggle")
        .expect("input")
        .id();
    runtime.focus_node(input).expect("focus");
    runtime.insert_text_node(input, "ban").expect("type draft");

    // 1. 点击展开/收起按钮：父级忽略关闭，弹层保持打开，草稿文本不得被清掉。
    let chevron = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Hide options")
        .expect("chevron")
        .id();
    press_pointer(&mut runtime, chevron, PointerType::Mouse);
    assert!(handle.is_open());
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .text_value(),
        Some("ban"),
        "controlled combobox toggle must not revert pending draft when parent keeps popup open"
    );

    // 2. Alt+ArrowUp：父级忽略关闭，草稿保留。
    let alt = Modifiers::new(false, false, true, false);
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::ArrowUp,
            Code::Other(0),
            alt,
            false,
        ))
        .expect("alt+up ignored by parent");
    assert!(handle.is_open());
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .text_value(),
        Some("ban"),
        "controlled combobox Alt+ArrowUp must not revert draft when parent keeps popup open"
    );

    // 3. UIA ExpandCollapse(false)：父级忽略关闭，草稿保留。
    runtime
        .change_node_with_subject(input, false, ChangeSubject::Expanded)
        .expect("uia collapse ignored by parent");
    assert!(handle.is_open());
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .text_value(),
        Some("ban"),
        "controlled combobox UIA collapse must not revert draft when parent keeps popup open"
    );

    // 4. 输入无匹配草稿后按 Enter（allow_custom = false）：父级忽略关闭，无匹配草稿保留。
    runtime
        .insert_text_node(input, "zzz")
        .expect("unmatched draft");
    runtime
        .keydown_node(input, Key::Enter)
        .expect("enter with no match ignored by parent");
    assert!(handle.is_open());
    assert_eq!(
        runtime
            .presentation()
            .expect("snapshot")
            .node(input)
            .expect("input")
            .text_value(),
        Some("banzzz"),
        "controlled combobox Enter with no match must not revert draft when parent keeps popup open"
    );
}

#[test]
fn combobox_deferred_controlled_close_cancels_draft_and_disabled_combobox_allows_close() {
    use std::cell::RefCell;
    use std::rc::Rc;

    // 1. 受控 Combobox 的延迟写回关闭：经 toggle / UIA collapse / 无匹配 Enter 提议关闭，
    //    父级不在本回合同步写回、而在后续回合把 `open_sig` 置 `false` 时，提交关闭必须还原未提交草稿。
    for mode in ["toggle", "uia_collapse", "enter_no_match"] {
        let handle = ComboboxHandle::new();
        let open_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
        let mut rt = Runtime::with_clock(FakeClock::new());
        rt.mount({
            let handle = handle.clone();
            let open_sig_slot = Rc::clone(&open_sig_slot);
            move || {
                let open_sig = signal(true);
                *open_sig_slot.borrow_mut() = Some(open_sig);
                view! {
                    <Combobox
                        label="DeferredClose"
                        value={ComboboxText::Uncontrolled(String::new())}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={|_text: String| {}}
                        on_select={|_key: Option<String>, _| {}}
                        options={ComboboxOptions::new().open(open_sig)}
                        handle={handle}
                    />
                }
            }
        })
        .expect("mount deferred close combobox");

        let input = rt
            .presentation()
            .expect("snapshot")
            .find_label("DeferredClose")
            .expect("input")
            .id();
        rt.focus_node(input).expect("focus");
        rt.insert_text_node(input, "zzz")
            .expect("type unmatched draft");

        match mode {
            "toggle" => {
                let chevron = rt
                    .presentation()
                    .expect("snapshot")
                    .find_label("Hide options")
                    .expect("chevron")
                    .id();
                press_pointer(&mut rt, chevron, PointerType::Mouse);
            }
            "uia_collapse" => {
                rt.change_node_with_subject(input, false, ChangeSubject::Expanded)
                    .expect("uia collapse");
            }
            "enter_no_match" => {
                rt.keydown_node(input, Key::Enter).expect("enter");
            }
            _ => unreachable!(),
        }
        assert!(
            handle.is_open(),
            "{mode}: still open before parent writeback"
        );
        assert_eq!(
            rt.presentation()
                .expect("snapshot")
                .node(input)
                .expect("input")
                .text_value(),
            Some("zzz"),
            "{mode}: draft kept while popup remains open"
        );

        // 父级在后续独立回合写回 open = false。
        let open_sig = open_sig_slot.borrow().expect("open_sig");
        let scope = rt.task_scope();
        let t = rt.spawn_task(scope, |_| ()).expect("spawn close writeback");
        rt.task_done(t, move |_| {
            open_sig.set(false);
            Ok(())
        })
        .expect("task close writeback");
        rt.settle_tasks().expect("settle writeback");
        rt.settle_observations().expect("settle observations");
        assert!(!handle.is_open(), "{mode}: closed after deferred writeback");
        assert_eq!(
            rt.presentation()
                .expect("snapshot")
                .node(input)
                .expect("input")
                .text_value(),
            Some(""),
            "{mode}: deferred controlled close must restore uncommitted draft"
        );
    }

    // 2. 已打开的 Combobox 随后被禁用：仍必须允许经句柄与浮层 dismiss 路径关闭
    //    （并还原未提交草稿），而禁止在禁用态重新打开（包括受控模式下的关闭/重开提案）。
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason};
    for close_way in ["handle_close", "outside_press", "controlled_handle_close"] {
        let handle = ComboboxHandle::new();
        let disabled_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
        let open_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
        let open_events: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
        let controlled = close_way == "controlled_handle_close";
        let mut rt = Runtime::with_clock(FakeClock::new());
        rt.mount({
            let handle = handle.clone();
            let disabled_slot = Rc::clone(&disabled_slot);
            let open_slot = Rc::clone(&open_slot);
            let open_events = Rc::clone(&open_events);
            move || {
                let disabled = signal(false);
                *disabled_slot.borrow_mut() = Some(disabled);
                let mut options = ComboboxOptions::new().disabled(disabled);
                if controlled {
                    let open_sig = signal(true);
                    *open_slot.borrow_mut() = Some(open_sig);
                    let events = Rc::clone(&open_events);
                    options = options.open(open_sig).on_open_change(
                        move |next: bool, details: ChangeDetails| {
                            events.borrow_mut().push((next, details.reason()));
                            open_sig.set(next);
                        },
                    );
                } else {
                    options = options.open(true);
                }
                view! {
                    <Combobox
                        label="DisableWhileOpen"
                        value={ComboboxText::Uncontrolled(String::new())}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={|_text: String| {}}
                        on_select={|_key: Option<String>, _| {}}
                        options={options}
                        handle={handle}
                    />
                }
            }
        })
        .expect("mount disable-while-open combobox");

        let input = rt
            .presentation()
            .expect("snapshot")
            .find_label("DisableWhileOpen")
            .expect("input")
            .id();
        rt.focus_node(input).expect("focus input");
        rt.input("DisableWhileOpen", "draft-before-disable")
            .expect("type draft before disable");
        assert!(handle.is_open());

        let disabled = disabled_slot.borrow().expect("disabled signal");
        let scope = rt.task_scope();
        let t_dis = rt.spawn_task(scope, |_| ()).expect("spawn disable");
        rt.task_done(t_dis, move |_| {
            disabled.set(true);
            Ok(())
        })
        .expect("task disable");
        rt.settle_tasks().expect("settle disable");
        assert!(handle.is_open());

        match close_way {
            "handle_close" | "controlled_handle_close" => {
                let t_close = rt.spawn_task(scope, |_| ()).expect("spawn close");
                let h = handle.clone();
                rt.task_done(t_close, move |_| {
                    h.close();
                    Ok(())
                })
                .expect("task close");
                rt.settle_tasks().expect("settle close");
            }
            "outside_press" => {
                let t_close = rt.spawn_task(scope, |_| ()).expect("spawn outside");
                let h = handle.clone();
                rt.task_done(t_close, move |_| {
                    h.outside_press();
                    Ok(())
                })
                .expect("task outside");
                rt.settle_tasks().expect("settle outside");
            }
            _ => unreachable!(),
        }
        assert!(
            !handle.is_open(),
            "{close_way}: disabled Combobox must still allow close intents"
        );
        assert_eq!(
            rt.presentation()
                .expect("snapshot")
                .node(input)
                .expect("input")
                .text_value(),
            Some(""),
            "{close_way}: closing disabled Combobox must restore uncommitted draft"
        );
        if controlled {
            assert_eq!(
                *open_events.borrow(),
                vec![(false, ChangeReason::Imperative)],
                "controlled disabled close must deliver on_open_change(false)"
            );
        }

        // 禁用态下不得重新打开。
        let t_open = rt.spawn_task(scope, |_| ()).expect("spawn reopen");
        let h = handle.clone();
        rt.task_done(t_open, move |_| {
            h.open();
            Ok(())
        })
        .expect("task reopen");
        rt.settle_tasks().expect("settle reopen");
        assert!(
            !handle.is_open(),
            "{close_way}: disabled Combobox must continue blocking open intents"
        );
        if controlled {
            assert_eq!(
                *open_events.borrow(),
                vec![(false, ChangeReason::Imperative)],
                "controlled disabled open must not emit on_open_change(true)"
            );
        }
    }
}

#[test]
fn combobox_deferred_item_press_external_selection_and_opposite_reentry() {
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason};

    // 1. 受控 open + 受控 selected 且父级异步延迟回写（甚至 open.set(false) 先于 selected.set 落盘）：
    //    项提交关闭绝不能误触发 `cancel_pending()` 把刚选中的 `"Alpha"` 清回空字符串。
    let handle1 = ComboboxHandle::new();
    let open_slot1: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let sel_slot1: Rc<RefCell<Option<Signal<Vec<String>>>>> = Rc::new(RefCell::new(None));
    let inputs1: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt1 = Runtime::with_clock(FakeClock::new());
    rt1.mount({
        let handle = handle1.clone();
        let open_slot = Rc::clone(&open_slot1);
        let sel_slot = Rc::clone(&sel_slot1);
        let inputs = Rc::clone(&inputs1);
        move || {
            let open_sig = signal(true);
            let sel_sig = signal(Vec::<String>::new());
            *open_slot.borrow_mut() = Some(open_sig);
            *sel_slot.borrow_mut() = Some(sel_sig);
            let inputs_cb = Rc::clone(&inputs);
            view! {
                <Combobox
                    label="DeferredSelect"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={sel_sig}
                    items={items()}
                    on_input={move |text: String| inputs_cb.borrow_mut().push(text)}
                    on_select={|_key: Option<String>, _details| {
                        // 故意延迟写回 selected 与 open
                    }}
                    options={ComboboxOptions::new()
                        .open(open_sig)
                        .on_open_change(|_open: bool, _details: ChangeDetails| {})}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount deferred item press combobox");

    let input1 = rt1
        .presentation()
        .expect("snapshot")
        .find_label("DeferredSelect")
        .expect("input")
        .id();
    let apple_row = rt1
        .presentation()
        .expect("snapshot")
        .find_label("Apple")
        .expect("Apple option")
        .id();
    rt1.click_node(apple_row).expect("click Apple");
    assert_eq!(
        rt1.presentation()
            .expect("snapshot")
            .node(input1)
            .expect("input")
            .text_value(),
        Some("Apple")
    );

    // 模拟异步延迟提交：先写 open = false，再写 selected = ["apple"]。
    let open_sig1 = open_slot1.borrow().expect("open_sig");
    let sel_sig1 = sel_slot1.borrow().expect("sel_sig");
    let scope1 = rt1.task_scope();
    let t1 = rt1.spawn_task(scope1, |_| ()).expect("spawn close");
    rt1.task_done(t1, move |_| {
        open_sig1.set(false);
        Ok(())
    })
    .expect("task close");
    rt1.settle_tasks().expect("settle close");
    rt1.settle_observations().expect("settle obs");
    let t2 = rt1.spawn_task(scope1, |_| ()).expect("spawn select");
    rt1.task_done(t2, move |_| {
        sel_sig1.set(vec!["apple".to_owned()]);
        Ok(())
    })
    .expect("task select");
    rt1.settle_tasks().expect("settle select");
    assert!(!handle1.is_open());
    assert_eq!(
        rt1.presentation()
            .expect("snapshot")
            .node(input1)
            .expect("input")
            .text_value(),
        Some("Apple"),
        "deferred controlled ItemPress close must not erase the selected label"
    );
    assert_eq!(
        *inputs1.borrow(),
        vec![String::from("Apple")],
        "must not emit spurious on_input(\"\") on deferred ItemPress close"
    );

    // 2. 外部更新受控 `selected` 后按 Escape 关闭：`cancel_pending()` 必须先同步受控选择并恢复到新标签 `"Banana"`。
    let handle2 = ComboboxHandle::new();
    let sel_slot2: Rc<RefCell<Option<Signal<Vec<String>>>>> = Rc::new(RefCell::new(None));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let handle = handle2.clone();
        let sel_slot = Rc::clone(&sel_slot2);
        move || {
            let sel_sig = signal(vec!["apple".to_owned()]);
            *sel_slot.borrow_mut() = Some(sel_sig);
            view! {
                <Combobox
                    label="ExternalSelect"
                    value={ComboboxText::Uncontrolled(String::from("Apple"))}
                    selected={sel_sig}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(true)}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount external selection combobox");
    let input2 = rt2
        .presentation()
        .expect("snapshot")
        .find_label("ExternalSelect")
        .expect("input")
        .id();
    rt2.input("ExternalSelect", "draft").expect("type draft");
    let sel_sig2 = sel_slot2.borrow().expect("sel_sig2");
    let scope2 = rt2.task_scope();
    let t_ext = rt2.spawn_task(scope2, |_| ()).expect("spawn ext select");
    rt2.task_done(t_ext, move |_| {
        sel_sig2.set(vec!["banana".to_owned()]);
        Ok(())
    })
    .expect("task ext select");
    rt2.settle_tasks().expect("settle ext select");
    rt2.keydown_node(input2, Key::Escape).expect("escape");
    assert!(!handle2.is_open());
    assert_eq!(
        rt2.presentation()
            .expect("snapshot")
            .node(input2)
            .expect("input")
            .text_value(),
        Some("Banana"),
        "cancel_pending must sync external controlled selected before restoring text"
    );

    // 3. 受控反向重入：`open=true` 时关闭回调内调用 `handle.open()`，必须交付内层回调且不触发 RefCell panic。
    let handle3 = ComboboxHandle::new();
    let seen3: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt3 = Runtime::with_clock(FakeClock::new());
    rt3.mount({
        let handle = handle3.clone();
        let seen = Rc::clone(&seen3);
        move || {
            let open_sig = signal(true);
            let re_handle = handle.clone();
            let seen_cb = Rc::clone(&seen);
            view! {
                <Combobox
                    label="OppositeReentry"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(open_sig).on_open_change(
                        move |open: bool, details: ChangeDetails| {
                            seen_cb.borrow_mut().push((open, details.reason()));
                            if !open {
                                re_handle.open();
                            }
                        },
                    )}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount opposite reentry combobox");

    let scope3 = rt3.task_scope();
    let t3 = rt3.spawn_task(scope3, |_| ()).expect("spawn close");
    rt3.task_done(t3, {
        let h = handle3.clone();
        move |_| {
            h.close();
            Ok(())
        }
    })
    .expect("task close");
    rt3.settle_tasks().expect("settle close");
    assert_eq!(
        *seen3.borrow(),
        vec![
            (false, ChangeReason::Imperative),
            (true, ChangeReason::Imperative),
        ],
        "opposite-target controlled re-entry in Combobox must deliver nested callback without RefCell panic"
    );
}

#[test]
fn controlled_combobox_presyncs_before_close_and_callback_writeback_reentry() {
    use std::cell::Cell;
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason};

    let handle = ComboboxHandle::new();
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
                <Combobox
                    label="SyncCombobox"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(open_sig).on_open_change(
                        move |open: bool, details: ChangeDetails| {
                            seen_cb.borrow_mut().push((open, details.reason()));
                            open_sig.set(open);
                            if open && veto_cb.get() {
                                re_handle.close();
                            }
                        },
                    )}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount sync controlled combobox");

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
fn controlled_combobox_arrow_up_async_open_positions_active_item() {
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::ChangeDetails;

    // 1. 无已提交选择：关闭态 ArrowUp 后父级异步写回 `open_sig = true` -> 活动项落到末项 `"你好 World"`。
    let handle1 = ComboboxHandle::new();
    let sig1_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt1 = Runtime::with_clock(FakeClock::new());
    rt1.mount({
        let handle = handle1.clone();
        let sig_slot = Rc::clone(&sig1_slot);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            view! {
                <Combobox
                    label="AsyncArrowUpNone"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(open_sig).on_open_change(
                        |_open: bool, _details: ChangeDetails| {
                            // 异步写回：不在此处同步改信号。
                        },
                    )}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount async arrow-up combobox 1");

    let open_sig1 = sig1_slot.borrow().expect("open_sig1");
    let input1 = rt1
        .presentation()
        .expect("snapshot")
        .find_label("AsyncArrowUpNone")
        .expect("input1")
        .id();
    rt1.focus_node(input1).expect("focus input1");
    rt1.keydown_node(input1, Key::ArrowUp)
        .expect("arrow up open 1");
    assert!(!handle1.is_open());

    let scope1 = rt1.task_scope();
    let t1 = rt1.spawn_task(scope1, |_| ()).expect("spawn open 1");
    rt1.task_done(t1, move |_| {
        open_sig1.set(true);
        Ok(())
    })
    .expect("task open 1");
    rt1.settle_tasks().expect("settle open 1");
    rt1.settle_observations().expect("obs open 1");
    assert!(handle1.is_open());
    let snap1 = rt1.presentation().expect("snapshot 1");
    let active1 = snap1
        .node(input1)
        .expect("input1")
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())
        .and_then(|id| snap1.node(id))
        .and_then(|node| node.label());
    assert_eq!(
        active1,
        Some("你好 World"),
        "controlled Combobox with no selection opened asynchronously via ArrowUp must activate last item"
    );

    // 2. 已有已提交选择 `"banana"`：关闭态 ArrowUp 后异步打开 -> 活动项落在其上一项 `"Apricot"`。
    let handle2 = ComboboxHandle::new();
    let sig2_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let handle = handle2.clone();
        let sig_slot = Rc::clone(&sig2_slot);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            view! {
                <Combobox
                    label="AsyncArrowUpSelected"
                    value={ComboboxText::Uncontrolled(String::from("Banana"))}
                    selected={vec![String::from("banana")]}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(open_sig).on_open_change(
                        |_open: bool, _details: ChangeDetails| {},
                    )}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount async arrow-up combobox 2");

    let open_sig2 = sig2_slot.borrow().expect("open_sig2");
    let input2 = rt2
        .presentation()
        .expect("snapshot")
        .find_label("AsyncArrowUpSelected")
        .expect("input2")
        .id();
    rt2.focus_node(input2).expect("focus input2");
    rt2.keydown_node(input2, Key::ArrowUp)
        .expect("arrow up open 2");
    assert!(!handle2.is_open());

    let scope2 = rt2.task_scope();
    let t2 = rt2.spawn_task(scope2, |_| ()).expect("spawn open 2");
    rt2.task_done(t2, move |_| {
        open_sig2.set(true);
        Ok(())
    })
    .expect("task open 2");
    rt2.settle_tasks().expect("settle open 2");
    rt2.settle_observations().expect("obs open 2");
    assert!(handle2.is_open());
    let snap2 = rt2.presentation().expect("snapshot 2");
    let active2 = snap2
        .node(input2)
        .expect("input2")
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())
        .and_then(|id| snap2.node(id))
        .and_then(|node| node.label());
    assert_eq!(
        active2,
        Some("Apricot"),
        "controlled Combobox with selection opened asynchronously via ArrowUp must activate previous item"
    );
}

#[test]
fn controlled_combobox_refused_arrow_up_deferred_item_label_and_handle_input_presync() {
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason};

    // 1. 拒绝受控 ArrowUp 后跨过观察结算，再由父级被动打开：不得残留末项定位意图。
    let handle1 = ComboboxHandle::new();
    let sig1_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt1 = Runtime::with_clock(FakeClock::new());
    rt1.mount({
        let handle = handle1.clone();
        let sig_slot = Rc::clone(&sig1_slot);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            view! {
                <Combobox
                    label="RefusedArrowUpCombo"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(open_sig).on_open_change(
                        |_open: bool, _details: ChangeDetails| {},
                    )}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount refused arrow up combobox");

    let open_sig1 = sig1_slot.borrow().expect("open_sig1");
    let input1 = rt1
        .presentation()
        .expect("snapshot")
        .find_label("RefusedArrowUpCombo")
        .expect("input1")
        .id();
    rt1.focus_node(input1).expect("focus input1");
    rt1.keydown_node(input1, Key::ArrowUp)
        .expect("refused arrow up");
    rt1.settle_observations().expect("obs refused arrow up");
    assert!(!handle1.is_open());

    let scope1 = rt1.task_scope();
    let t_open1 = rt1.spawn_task(scope1, |_| ()).expect("spawn passive open");
    rt1.task_done(t_open1, move |_| {
        open_sig1.set(true);
        Ok(())
    })
    .expect("task passive open");
    rt1.settle_tasks().expect("settle passive open");
    rt1.settle_observations().expect("obs passive open");
    assert!(handle1.is_open());
    let snap1 = rt1.presentation().expect("snap 1");
    let active1 = snap1
        .node(input1)
        .expect("input1")
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())
        .and_then(|id| snap1.node(id))
        .and_then(|node| node.label());
    assert_ne!(
        active1,
        Some("你好 World"),
        "refused ArrowUp must not leak last-item positioning into a later passive open"
    );

    // 2. 受控选择已有 `"apple"` 且父级保持打开/未改写 `selected` 时点击 `"Banana"`：
    //    文本保持已提交标签 `"Apple"` 且不重复触发 `on_input("Apple")`；
    //    接着用户在保持打开期间键入无效草稿 `"zzz"`，再由父级命令式关闭：
    //    `handle_input` 必须预同步清掉旧 `ItemPress` 关闭原因，关闭后把草稿回退为 `"Apple"`。
    let handle2 = ComboboxHandle::new();
    let open2_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let inputs2: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let handle = handle2.clone();
        let open_slot = Rc::clone(&open2_slot);
        let inputs = Rc::clone(&inputs2);
        move || {
            let sel_sig = signal(vec!["apple".to_owned()]);
            let open_sig = signal(true);
            *open_slot.borrow_mut() = Some(open_sig);
            let inputs_cb = Rc::clone(&inputs);
            view! {
                <Combobox
                    label="DeferredItemAndInput"
                    value={ComboboxText::Uncontrolled(String::from("Apple"))}
                    selected={sel_sig}
                    items={items()}
                    on_input={move |text: String| inputs_cb.borrow_mut().push(text)}
                    on_select={|_key: Option<String>, _| {
                        // 父级拒绝切换 selected，保持 ["apple"]。
                    }}
                    options={ComboboxOptions::new().open(open_sig).on_open_change(
                        |_open: bool, _details: ChangeDetails| {
                            // 故意保持打开，不立即关闭。
                        },
                    )}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount deferred item + input combobox");

    let open_sig2 = open2_slot.borrow().expect("open_sig2");
    let input2 = rt2
        .presentation()
        .expect("snapshot")
        .find_label("DeferredItemAndInput")
        .expect("input2")
        .id();
    let banana = rt2
        .presentation()
        .expect("snapshot")
        .find_label("Banana")
        .expect("Banana option")
        .id();
    rt2.click_node(banana).expect("click Banana");
    assert!(
        inputs2.borrow().is_empty(),
        "rejected controlled selection must keep committed label without emitting redundant on_input"
    );
    assert_eq!(
        rt2.presentation()
            .expect("snapshot")
            .node(input2)
            .expect("input2")
            .text_value(),
        Some("Apple")
    );

    // 键入无效草稿 `"zzz"`（必须清掉弹层栈残留的 `ItemPress` 关闭原因）。
    rt2.input("DeferredItemAndInput", "zzz")
        .expect("type invalid draft");
    assert_eq!(
        rt2.presentation()
            .expect("snapshot")
            .node(input2)
            .expect("input2")
            .text_value(),
        Some("zzz")
    );

    // 父级命令式关闭：严格非自定义 Combobox 必须触发 `cancel_pending()` 回退为已提交的 `"Apple"`。
    let scope2 = rt2.task_scope();
    let t_close2 = rt2.spawn_task(scope2, |_| ()).expect("spawn close 2");
    rt2.task_done(t_close2, move |_| {
        open_sig2.set(false);
        Ok(())
    })
    .expect("task close 2");
    rt2.settle_tasks().expect("settle close 2");
    rt2.settle_observations().expect("obs close 2");
    assert!(!handle2.is_open());
    assert_eq!(
        rt2.presentation()
            .expect("snapshot")
            .node(input2)
            .expect("input2")
            .text_value(),
        Some("Apple"),
        "typing after a deferred ItemPress close must clear stale ItemPress reason so imperative close reverts invalid draft"
    );

    // 3. `on_input` 回调内同步置 `open_sig = true` 时，`handle_input` 必须预同步而不发出多余的 `on_open_change(true, InputChange)`。
    let handle3 = ComboboxHandle::new();
    let open_events3: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt3 = Runtime::with_clock(FakeClock::new());
    rt3.mount({
        let handle = handle3.clone();
        let open_events = Rc::clone(&open_events3);
        move || {
            let open_sig = signal(false);
            let ev_cb = Rc::clone(&open_events);
            view! {
                <Combobox
                    label="SyncOpenInOnInput"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={move |_text: String| {
                        open_sig.set(true);
                    }}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(open_sig).on_open_change(
                        move |open: bool, details: ChangeDetails| {
                            ev_cb.borrow_mut().push((open, details.reason()));
                        },
                    )}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount sync open in on_input combobox");

    rt3.input("SyncOpenInOnInput", "a")
        .expect("type to trigger on_input");
    rt3.settle_observations().expect("obs 3");
    assert!(handle3.is_open());
    assert!(
        open_events3.borrow().is_empty(),
        "synchronously setting controlled open=true inside on_input must not trigger a spurious on_open_change(true, InputChange)"
    );

    // 4. 在途异步 `ItemPress` 关闭期间到达 `anchor_visibility(true)`：
    //    不得清掉 `pending_item_commit` / `pending_async_close`，延迟关闭后保持提交文本不回退。
    let handle4 = ComboboxHandle::new();
    let open4_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt4 = Runtime::with_clock(FakeClock::new());
    rt4.mount({
        let handle = handle4.clone();
        let open_slot = Rc::clone(&open4_slot);
        move || {
            let sel_sig = signal(Vec::<String>::new());
            let open_sig = signal(true);
            *open_slot.borrow_mut() = Some(open_sig);
            view! {
                <Combobox
                    label="AnchorVisCombo"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={sel_sig}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(open_sig).on_open_change(
                        |_open: bool, _details: ChangeDetails| {},
                    )}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount anchor vis combobox");

    let open_sig4 = open4_slot.borrow().expect("open_sig4");
    let input4 = rt4
        .presentation()
        .expect("snapshot")
        .find_label("AnchorVisCombo")
        .expect("input4")
        .id();
    let apple4 = rt4
        .presentation()
        .expect("snapshot")
        .find_label("Apple")
        .expect("Apple 4")
        .id();
    rt4.click_node(apple4).expect("click Apple 4");
    assert_eq!(
        rt4.presentation()
            .expect("snapshot")
            .node(input4)
            .expect("input4")
            .text_value(),
        Some("Apple")
    );
    let scope4 = rt4.task_scope();
    let t_vis4 = rt4.spawn_task(scope4, |_| ()).expect("spawn vis4");
    rt4.task_done(t_vis4, {
        let h = handle4.clone();
        move |_| {
            h.anchor_visibility(true);
            Ok(())
        }
    })
    .expect("task vis4");
    rt4.settle_tasks().expect("settle vis4");
    rt4.settle_observations().expect("obs while pending vis4");
    let t_wb4 = rt4.spawn_task(scope4, |_| ()).expect("spawn wb4");
    rt4.task_done(t_wb4, move |_| {
        open_sig4.set(false);
        Ok(())
    })
    .expect("task wb4");
    rt4.settle_tasks().expect("settle wb4");
    rt4.settle_observations().expect("obs wb4");
    assert!(!handle4.is_open());
    assert_eq!(
        rt4.presentation()
            .expect("snapshot")
            .node(input4)
            .expect("input4")
            .text_value(),
        Some("Apple"),
        "anchor_visibility(true) during pending async ItemPress close must not revert committed text"
    );

    // 5. 关闭态 ArrowUp 后父级异步写回 `open_sig = true`（未 settle_observations）立即按 Enter：
    //    `sync_open_unless_preempted` 必须先同步打开并消费 `pending_open_arrow_up`，提交末项 `"你好"`。
    let handle5 = ComboboxHandle::new();
    let open5_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let selected5: Rc<RefCell<Vec<Option<String>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt5 = Runtime::with_clock(FakeClock::new());
    rt5.mount({
        let handle = handle5.clone();
        let open_slot = Rc::clone(&open5_slot);
        let selected = Rc::clone(&selected5);
        move || {
            let open_sig = signal(false);
            *open_slot.borrow_mut() = Some(open_sig);
            let sel_cb = Rc::clone(&selected);
            view! {
                <Combobox
                    label="PresyncArrowUpCombo"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={move |key: Option<String>, _| sel_cb.borrow_mut().push(key)}
                    options={ComboboxOptions::new().open(open_sig).on_open_change(
                        |_open: bool, _details: ChangeDetails| {},
                    )}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount presync arrow-up combobox");

    let open_sig5 = open5_slot.borrow().expect("open_sig5");
    let input5 = rt5
        .presentation()
        .expect("snapshot")
        .find_label("PresyncArrowUpCombo")
        .expect("input5")
        .id();
    let scope5 = rt5.task_scope();
    // 5a. 关闭态 `ArrowUp` 后收到 `anchor_visibility(false)`：必须清除 `pending_open_arrow_up`，
    //     恢复可见并命令式打开后不得停在过期末项 `"你好 World"`。
    rt5.focus_node(input5).expect("focus input5");
    rt5.keydown_node(input5, Key::ArrowUp)
        .expect("arrow up before anchor hidden 5");
    let t_hidden5 = rt5.spawn_task(scope5, |_| ()).expect("spawn hidden 5");
    rt5.task_done(t_hidden5, {
        let h = handle5.clone();
        move |_| {
            h.anchor_visibility(false);
            h.anchor_visibility(true);
            open_sig5.set(true);
            Ok(())
        }
    })
    .expect("task hidden 5");
    rt5.settle_tasks().expect("settle hidden 5");
    rt5.settle_observations().expect("obs hidden 5");
    assert!(handle5.is_open());
    let snap5 = rt5.presentation().expect("snap 5");
    let active5 = snap5
        .node(input5)
        .expect("input5")
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())
        .and_then(|id| snap5.node(id))
        .and_then(|node| node.label());
    assert_ne!(
        active5,
        Some("你好 World"),
        "closed anchor_visibility(false) must clear pending_open_arrow_up so later imperative open does not highlight last item"
    );

    // 5b. 关闭后再次 `ArrowUp` + 关闭态无操作按键 + `anchor_visibility(true)` + 异步写回 `open_sig = true`
    //     （未 settle_observations）立即按 Enter：`sync_open_unless_preempted` 必须先同步打开并消费 `pending_open_arrow_up`，提交末项 `"你好"`。
    let t_close5 = rt5.spawn_task(scope5, |_| ()).expect("spawn close 5");
    rt5.task_done(t_close5, move |_| {
        open_sig5.set(false);
        Ok(())
    })
    .expect("task close 5");
    rt5.settle_tasks().expect("settle close 5");
    rt5.settle_observations().expect("obs close 5");
    rt5.focus_node(input5).expect("focus input5 again");
    rt5.keydown_node(input5, Key::ArrowUp).expect("arrow up 5");
    // 关闭态下的无操作按键（Escape、Home、Alt+ArrowUp）不得清除在途 `pending_open_arrow_up`。
    rt5.keydown_node(input5, Key::Escape)
        .expect("closed escape noop 5");
    rt5.keydown_node(input5, Key::Home)
        .expect("closed home noop 5");
    rt5.dispatch_intent(zenui_runtime::Intent::keydown_with(
        input5,
        Key::ArrowUp,
        zenui_runtime::Code::ArrowUp,
        zenui_runtime::Modifiers::new(false, false, true, false),
        false,
    ))
    .expect("closed alt+arrow_up noop 5");
    let t_open5 = rt5.spawn_task(scope5, |_| ()).expect("spawn open 5");
    rt5.task_done(t_open5, {
        let h = handle5.clone();
        move |_| {
            // 关闭态下的 `anchor_visibility(true)` 不应抹掉在途异步 `ArrowUp` 的末项定位标志。
            h.anchor_visibility(true);
            open_sig5.set(true);
            Ok(())
        }
    })
    .expect("task open 5");
    rt5.settle_tasks().expect("settle open 5");
    rt5.keydown_node(input5, Key::Enter).expect("enter 5");
    assert_eq!(
        *selected5.borrow(),
        vec![Some(String::from("你好"))],
        "anchor_visibility(true) + sync_open_unless_preempted must preserve and consume pending_open_arrow_up"
    );

    // 6. 受控 Combobox 经 `window_hidden()` 生命周期关闭后，若父级 signal 仍保持旧 `true`（已失效）：
    //    点击输入框、`Alt+ArrowDown` 与 UIA `Expanded = true` 仍必须能重新打开，不得误判为已打开。
    let open_events6: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let handle6 = ComboboxHandle::new();
    let mut rt6 = Runtime::with_clock(FakeClock::new());
    rt6.mount({
        let handle = handle6.clone();
        let events = Rc::clone(&open_events6);
        move || {
            let open_sig = signal(true);
            let ev_cb = Rc::clone(&events);
            view! {
                <Combobox
                    label="InvalidatedReopenCombo"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(open_sig).on_open_change(
                        move |open: bool, details: ChangeDetails| {
                            ev_cb.borrow_mut().push((open, details.reason()));
                        },
                    )}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount invalidated reopen combobox");
    assert!(handle6.is_open());
    let scope6 = rt6.task_scope();
    let input6 = rt6
        .presentation()
        .expect("snapshot")
        .find_label("InvalidatedReopenCombo")
        .expect("input6")
        .id();
    let hide6 = |rt: &mut Runtime| {
        let t = rt.spawn_task(scope6, |_| ()).expect("spawn hide6");
        rt.task_done(t, {
            let h = handle6.clone();
            move |_| {
                h.window_hidden();
                Ok(())
            }
        })
        .expect("task hide6");
        rt.settle_tasks().expect("settle hide6");
        assert!(!handle6.is_open());
    };

    hide6(&mut rt6);
    rt6.click_node(input6)
        .expect("click input after window_hidden");
    assert!(
        handle6.is_open(),
        "input_click must reopen invalidated controlled Combobox when parent signal still holds stale true"
    );

    hide6(&mut rt6);
    rt6.focus_node(input6).expect("focus input6");
    rt6.dispatch_intent(zenui_runtime::Intent::keydown_with(
        input6,
        Key::ArrowDown,
        zenui_runtime::Code::ArrowDown,
        zenui_runtime::Modifiers::new(false, false, true, false),
        false,
    ))
    .expect("alt+arrow_down after window_hidden");
    assert!(
        handle6.is_open(),
        "Alt+ArrowDown must reopen invalidated controlled Combobox when parent signal still holds stale true"
    );

    hide6(&mut rt6);
    rt6.change_node_with_subject(input6, true, zenui_runtime::ChangeSubject::Expanded)
        .expect("AT expand after window_hidden");
    assert!(
        handle6.is_open(),
        "AT Expanded=true must reopen invalidated controlled Combobox when parent signal still holds stale true"
    );
}

fn combo_active_descendant_label(runtime: &Runtime, input: NodeId) -> Option<String> {
    let snapshot = runtime.presentation().expect("snapshot");
    let target = snapshot
        .node(input)?
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())?;
    snapshot.node(target)?.label().map(str::to_owned)
}

#[test]
fn combobox_active_descendant_tracks_open_typing_widening_and_boundary_navigation() {
    // 1. 已打开的 Combobox 键入、退格清空、放宽后边界键恢复与观察结算恢复。
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount(move || {
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={items()}
                on_input={|_text: String| {}}
                on_select={|_key: Option<String>, _| {}}
                options={ComboboxOptions::new()}
                handle={ComboboxHandle::new()}
            />
        }
    })
    .expect("mount combobox");

    let input = rt
        .presentation()
        .expect("snapshot")
        .find_label("Fruit")
        .expect("input")
        .id();
    rt.keydown_node(input, Key::ArrowDown)
        .expect("open combobox");
    rt.settle_observations().expect("obs baseline");
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Apple")
    );
    rt.keydown_node(input, Key::ArrowDown)
        .expect("move to Apricot");
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Apricot")
    );

    rt.type_text_node(input, "ap")
        .expect("filter to Apple/Apricot while open");
    let snap_ap = rt.presentation().expect("snapshot");
    assert_eq!(
        snap_ap
            .find_label("Apple")
            .expect("Apple")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(true)
    );
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Apple"),
        "typing into an open Combobox must update active_descendant to newly highlighted Apple"
    );

    rt.select_all_node(input).expect("select all");
    rt.backspace_node(input).expect("backspace to empty");
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Apple"),
        "backspacing below min_length while Apple is mounted keeps active_descendant aligned"
    );

    rt.keydown_node(input, Key::ArrowDown)
        .expect("move to Apricot again");
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Apricot")
    );
    rt.type_text_node(input, "ban")
        .expect("filter to Banana while open");
    let snap_ban = rt.presentation().expect("snapshot");
    assert!(snap_ban.find_label("Apple").is_none());
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Banana"),
        "narrowing an open Combobox to already-mounted Banana must update active_descendant"
    );

    // 刻意不调用 settle_observations，测试放宽后同 turn 清空 + 边界键 Home（visible_changed=false）恢复。
    rt.select_all_node(input).expect("select all ban");
    rt.backspace_node(input)
        .expect("backspace ban to empty below min_length");
    let snap_widened = rt.presentation().expect("snapshot");
    assert_eq!(
        snap_widened
            .find_label("Apple")
            .expect("Apple remounted")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(true)
    );
    assert_eq!(
        snap_widened
            .find_label("Banana")
            .expect("Banana still mounted")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(false)
    );
    assert_eq!(
        combo_active_descendant_label(&rt, input),
        None,
        "backspacing below min_length to an unmounted row must clear stale Banana active_descendant"
    );
    rt.keydown_node(input, Key::Home)
        .expect("boundary Home after widen");
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Apple"),
        "boundary Home after widening must restore active_descendant even when visible_changed is false"
    );

    // 再次收窄并放宽，测试预约的 settle_observations 自动绑定到新挂载的 Apple。
    rt.type_text_node(input, "ban").expect("narrow again");
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Banana")
    );
    rt.select_all_node(input).expect("select all ban 2");
    rt.backspace_node(input).expect("widen 2");
    assert_eq!(combo_active_descendant_label(&rt, input), None);
    rt.settle_observations().expect("obs after widen");
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Apple"),
        "observation settlement after widening must bind active_descendant to newly mounted Apple"
    );

    // 2. on_input 内经 handle.open() 抢占打开（open_gate 分支）：active_descendant 必须反映新查询。
    let gate_handle = ComboboxHandle::new();
    let mut gate_rt = Runtime::with_clock(FakeClock::new());
    gate_rt
        .mount({
            let handle = gate_handle.clone();
            let open_in_cb = gate_handle.clone();
            move || {
                view! {
                    <Combobox
                        label="GateCombo"
                        value={ComboboxText::Uncontrolled(String::new())}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={move |_text: String| open_in_cb.open()}
                        on_select={|_key: Option<String>, _| {}}
                        options={ComboboxOptions::new()}
                        handle={handle}
                    />
                }
            }
        })
        .expect("mount open_gate combobox");
    let gate_input = gate_rt
        .presentation()
        .expect("snapshot")
        .find_label("GateCombo")
        .expect("gate input")
        .id();
    gate_rt
        .type_text_node(gate_input, "ban")
        .expect("type ban triggering handle.open in on_input");
    assert_eq!(
        combo_active_descendant_label(&gate_rt, gate_input).as_deref(),
        Some("Banana"),
        "handle.open() inside on_input must still reveal active_descendant for the new query"
    );

    // 3. 初始 open(true) 的 Combobox：首次观察结算或首次边界键 Home 均可发布 active_descendant。
    let mut init_obs_rt = Runtime::with_clock(FakeClock::new());
    init_obs_rt
        .mount(move || {
            view! {
                <Combobox
                    label="InitOpenObs"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(true)}
                    handle={ComboboxHandle::new()}
                />
            }
        })
        .expect("mount init open obs");
    let init_obs_input = init_obs_rt
        .presentation()
        .expect("snapshot")
        .find_label("InitOpenObs")
        .expect("input")
        .id();
    init_obs_rt.settle_observations().expect("init obs");
    assert_eq!(
        combo_active_descendant_label(&init_obs_rt, init_obs_input).as_deref(),
        Some("Apple")
    );

    let mut init_key_rt = Runtime::with_clock(FakeClock::new());
    init_key_rt
        .mount(move || {
            view! {
                <Combobox
                    label="InitOpenKey"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().open(true)}
                    handle={ComboboxHandle::new()}
                />
            }
        })
        .expect("mount init open key");
    let init_key_input = init_key_rt
        .presentation()
        .expect("snapshot")
        .find_label("InitOpenKey")
        .expect("input")
        .id();
    init_key_rt
        .keydown_node(init_key_input, Key::Home)
        .expect("boundary Home on initial open");
    assert_eq!(
        combo_active_descendant_label(&init_key_rt, init_key_input).as_deref(),
        Some("Apple")
    );
}

#[test]
fn combobox_and_autocomplete_active_descendant_tracks_canceled_close_and_canceled_select() {
    use std::cell::Cell;
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::ChangeDetails;
    use zenui::ui::combobox::{ComboboxFilter, ComboboxMatches};

    // 1. Combobox 提交选项但 on_open_change 取消关闭：保持打开时同步可见集、roving 与 active_descendant。
    let cancel_close = Rc::new(Cell::new(true));
    let mut stay_rt = Runtime::with_clock(FakeClock::new());
    stay_rt
        .mount({
            let cancel_close = Rc::clone(&cancel_close);
            move || {
                view! {
                    <Combobox
                        label="StayCombo"
                        value={ComboboxText::Uncontrolled(String::new())}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={|_text: String| {}}
                        on_select={|_key: Option<String>, _| {}}
                        options={ComboboxOptions::new().on_open_change(
                            move |next: bool, details: ChangeDetails| {
                                if !next && cancel_close.get() {
                                    details.cancel();
                                }
                            },
                        )}
                        handle={ComboboxHandle::new()}
                    />
                }
            }
        })
        .expect("mount stay-open combobox");

    let stay_input = stay_rt
        .presentation()
        .expect("snapshot")
        .find_label("StayCombo")
        .expect("stay input")
        .id();
    stay_rt
        .keydown_node(stay_input, Key::ArrowDown)
        .expect("open stay combobox");
    assert_eq!(
        combo_active_descendant_label(&stay_rt, stay_input).as_deref(),
        Some("Apple")
    );
    let apricot = stay_rt
        .presentation()
        .expect("snapshot")
        .find_label("Apricot")
        .expect("Apricot")
        .id();
    stay_rt
        .click_node(apricot)
        .expect("click Apricot with close canceled");
    let stay_snap = stay_rt.presentation().expect("snapshot");
    assert_eq!(
        stay_snap
            .find_label("Apricot")
            .expect("Apricot")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(true)
    );
    assert_eq!(
        combo_active_descendant_label(&stay_rt, stay_input).as_deref(),
        Some("Apricot"),
        "committing Apricot while close is canceled must move active_descendant to Apricot"
    );
    stay_rt
        .keydown_node(stay_input, Key::ArrowDown)
        .expect("next after committed Apricot");
    assert_eq!(
        combo_active_descendant_label(&stay_rt, stay_input).as_deref(),
        Some("Banana"),
        "roving cursor stays aligned with Apricot so ArrowDown advances directly to Banana"
    );

    // 2. Autocomplete（CommitPolicy::Text）：打开过滤态 Enter 提交但取消关闭 + 观察结算升级 + 退格放宽。
    let mut auto_rt = Runtime::with_clock(FakeClock::new());
    auto_rt
        .mount(move || {
            view! {
                <Autocomplete
                    label="StayAuto"
                    value={ComboboxText::Uncontrolled(String::new())}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: String, _| {}}
                    options={AutocompleteOptions::new().on_open_change(
                        move |next: bool, details: ChangeDetails| {
                            if !next {
                                details.cancel();
                            }
                        },
                    )}
                    handle={AutocompleteHandle::new()}
                />
            }
        })
        .expect("mount stay-open autocomplete");

    let auto_input = auto_rt
        .presentation()
        .expect("snapshot")
        .find_label("StayAuto")
        .expect("auto input")
        .id();
    auto_rt
        .type_text_node(auto_input, "ban")
        .expect("open autocomplete with ban");
    assert_eq!(
        combo_active_descendant_label(&auto_rt, auto_input).as_deref(),
        Some("Banana")
    );
    auto_rt
        .keydown_node(auto_input, Key::Enter)
        .expect("commit Banana with close canceled");
    let auto_after_commit = auto_rt.presentation().expect("snapshot");
    assert_eq!(
        auto_after_commit
            .find_label("Apple")
            .expect("Apple remounted after query reset")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(true)
    );
    assert_eq!(
        combo_active_descendant_label(&auto_rt, auto_input),
        None,
        "Autocomplete commit that stays open and resets query must clear stale Banana active_descendant"
    );
    auto_rt
        .settle_observations()
        .expect("obs after autocomplete commit");
    assert_eq!(
        combo_active_descendant_label(&auto_rt, auto_input).as_deref(),
        Some("Apple"),
        "observation settlement after Autocomplete commit binds active_descendant to Apple"
    );

    auto_rt.select_all_node(auto_input).expect("select all");
    auto_rt
        .type_text_node(auto_input, "ban")
        .expect("narrow open autocomplete to Banana");
    assert_eq!(
        combo_active_descendant_label(&auto_rt, auto_input).as_deref(),
        Some("Banana")
    );
    auto_rt.select_all_node(auto_input).expect("select all");
    auto_rt
        .backspace_node(auto_input)
        .expect("widen open autocomplete back to empty");
    assert_eq!(
        combo_active_descendant_label(&auto_rt, auto_input),
        None,
        "widening open Autocomplete to unmounted Apple must clear stale Banana active_descendant"
    );

    // 3. 外部过滤更新 + on_select 取消提交（Combobox 与 Autocomplete 的 Enter / click / UIA），
    //    以及边界 ArrowDown 与无按键 settle_observations 同步。
    let matches_slot: Rc<RefCell<Option<Signal<Option<ComboboxMatches>>>>> =
        Rc::new(RefCell::new(None));
    let mut ext_rt = Runtime::with_clock(FakeClock::new());
    ext_rt
        .mount({
            let matches_slot = Rc::clone(&matches_slot);
            move || {
                let matches = signal(Some(ComboboxMatches::new("fr", ["apple", "apricot"])));
                *matches_slot.borrow_mut() = Some(matches);
                view! {
                    <Combobox
                        label="ExtCancelCombo"
                        value={ComboboxText::Uncontrolled(String::from("fr"))}
                        selected={Vec::<String>::new()}
                        items={items()}
                        on_input={|_text: String| {}}
                        on_select={|_key: Option<String>, details: ChangeDetails| {
                            details.cancel();
                        }}
                        options={ComboboxOptions::new().filter(ComboboxFilter::external(matches))}
                        handle={ComboboxHandle::new()}
                    />
                }
            }
        })
        .expect("mount external cancel combobox");

    let ext_input = ext_rt
        .presentation()
        .expect("snapshot")
        .find_label("ExtCancelCombo")
        .expect("ext input")
        .id();
    let matches_sig = matches_slot.borrow().expect("matches signal");
    let ext_scope = ext_rt.task_scope();
    let set_matches = |rt: &mut Runtime, keys: &'static [&'static str]| {
        let task = rt.spawn_task(ext_scope, |_| ()).expect("spawn ext");
        rt.task_done(task, move |_| {
            matches_sig.set(Some(ComboboxMatches::new("fr", keys.iter().copied())));
            Ok(())
        })
        .expect("set matches");
        rt.settle_tasks().expect("settle ext");
    };

    ext_rt
        .keydown_node(ext_input, Key::ArrowDown)
        .expect("open ext cancel combo");
    ext_rt
        .keydown_node(ext_input, Key::ArrowDown)
        .expect("move active to Apricot");
    assert_eq!(
        combo_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Apricot")
    );

    // 外部过滤扩展为 ["apple", "apricot", "banana"]，不经 settle_observations 直接 Enter（on_select 取消）：
    // sync_visible 把高亮切回 Apple，取消分支必须刷新 active_descendant 到 Apple。
    set_matches(&mut ext_rt, &["apple", "apricot", "banana"]);
    ext_rt
        .keydown_node(ext_input, Key::Enter)
        .expect("enter with canceled on_select");
    assert_eq!(
        combo_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Apple"),
        "Combobox canceled Enter commit after sync_visible must update active_descendant to Apple"
    );

    // 再次移到 Apricot -> 外部过滤收窄到 ["apple", "apricot"] -> 点击 Apple（on_select 取消）。
    ext_rt
        .keydown_node(ext_input, Key::ArrowDown)
        .expect("move to Apricot 2");
    assert_eq!(
        combo_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Apricot")
    );
    set_matches(&mut ext_rt, &["apple", "apricot"]);
    let apple_id = ext_rt
        .presentation()
        .expect("snapshot")
        .find_label("Apple")
        .expect("Apple")
        .id();
    ext_rt
        .click_node(apple_id)
        .expect("click Apple with canceled on_select");
    assert_eq!(
        combo_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Apple"),
        "Combobox canceled row_click after sync_visible must update active_descendant to Apple"
    );

    // 再次移到 Apricot -> 外部过滤扩展 -> UIA Selected 写入（on_select 取消）。
    ext_rt
        .keydown_node(ext_input, Key::ArrowDown)
        .expect("move to Apricot 3");
    assert_eq!(
        combo_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Apricot")
    );
    set_matches(&mut ext_rt, &["apple", "apricot", "banana"]);
    let apple_id = ext_rt
        .presentation()
        .expect("snapshot")
        .find_label("Apple")
        .expect("Apple")
        .id();
    ext_rt
        .change_node_with_subject(apple_id, true, zenui_runtime::ChangeSubject::Selected)
        .expect("uia select Apple with canceled on_select");
    assert_eq!(
        combo_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Apple"),
        "Combobox canceled UIA row_change after sync_visible must update active_descendant to Apple"
    );

    // 外部过滤收窄到单项 ["banana"]：不走观察结算时按 ArrowDown 同步，再通过观察结算无按键同步。
    set_matches(&mut ext_rt, &["banana"]);
    ext_rt
        .keydown_node(ext_input, Key::ArrowDown)
        .expect("arrow down on single external match");
    assert_eq!(
        combo_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Banana"),
        "boundary ArrowDown on single external match must update active_descendant"
    );
    ext_rt.settle_observations().expect("obs baseline ext");
    set_matches(&mut ext_rt, &["apple", "banana"]);
    ext_rt
        .settle_observations()
        .expect("obs widen external without keypress");
    assert_eq!(
        combo_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Apple"),
        "external match change syncs active_descendant on settle_observations without keypress"
    );

    // Autocomplete（CommitPolicy::Text）外部过滤 + on_select 取消提交。
    let auto_matches_slot: Rc<RefCell<Option<Signal<Option<ComboboxMatches>>>>> =
        Rc::new(RefCell::new(None));
    let mut ext_auto_rt = Runtime::with_clock(FakeClock::new());
    ext_auto_rt
        .mount({
            let matches_slot = Rc::clone(&auto_matches_slot);
            move || {
                let matches = signal(Some(ComboboxMatches::new("fr", ["apple", "apricot"])));
                *matches_slot.borrow_mut() = Some(matches);
                view! {
                    <Autocomplete
                        label="ExtCancelAuto"
                        value={ComboboxText::Uncontrolled(String::from("fr"))}
                        items={items()}
                        on_input={|_text: String| {}}
                        on_select={|_key: String, details: ChangeDetails| {
                            details.cancel();
                        }}
                        options={AutocompleteOptions::new().filter(ComboboxFilter::external(matches))}
                        handle={AutocompleteHandle::new()}
                    />
                }
            }
        })
        .expect("mount external cancel autocomplete");

    let ext_auto_input = ext_auto_rt
        .presentation()
        .expect("snapshot")
        .find_label("ExtCancelAuto")
        .expect("ext auto input")
        .id();
    let auto_matches_sig = auto_matches_slot.borrow().expect("auto matches");
    ext_auto_rt
        .keydown_node(ext_auto_input, Key::ArrowDown)
        .expect("open ext auto");
    ext_auto_rt
        .keydown_node(ext_auto_input, Key::ArrowDown)
        .expect("move ext auto to Apricot");
    assert_eq!(
        combo_active_descendant_label(&ext_auto_rt, ext_auto_input).as_deref(),
        Some("Apricot")
    );
    let auto_scope = ext_auto_rt.task_scope();
    let t_auto_ext = ext_auto_rt.spawn_task(auto_scope, |_| ()).expect("spawn");
    ext_auto_rt
        .task_done(t_auto_ext, move |_| {
            auto_matches_sig.set(Some(ComboboxMatches::new(
                "fr",
                ["apple", "apricot", "banana"],
            )));
            Ok(())
        })
        .expect("task");
    ext_auto_rt.settle_tasks().expect("settle");
    ext_auto_rt
        .keydown_node(ext_auto_input, Key::Enter)
        .expect("enter canceled on_select on autocomplete");
    assert_eq!(
        combo_active_descendant_label(&ext_auto_rt, ext_auto_input).as_deref(),
        Some("Apple"),
        "Autocomplete canceled Enter commit after sync_visible must update active_descendant to Apple"
    );
}

#[test]
fn combobox_active_descendant_survives_external_round_trips_and_closed_idle() {
    use std::rc::Rc;
    use zenui::ui::combobox::{ComboboxFilter, ComboboxMatches};

    // 1. 关闭态初始观察结算必须无错误、无树修订（零闲置副作用）。
    let mut idle_rt = Runtime::with_clock(FakeClock::new());
    idle_rt
        .mount(move || {
            view! {
                <Combobox
                    label="IdleCombo"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new()}
                    handle={ComboboxHandle::new()}
                />
            }
        })
        .expect("mount idle combobox");
    let idle_report = idle_rt.settle_observations().expect("idle obs");
    assert!(idle_report.errors().is_empty());
    assert!(
        !idle_report.changed(),
        "closed idle Combobox must not dirty the presentation tree on settle_observations"
    );

    // 2. 外部匹配 signal 两回合往返（["apple","apricot","banana"] -> ["banana"] -> ["apple","apricot","banana"]
    //    以及 Some -> None -> Some，中间不调 settle_observations）：Apple 卸载后重挂载为新代际 NodeId，
    //    随后的 settle_observations 必须重绑到 Apple 且无 TurnError。
    let matches_slot: Rc<RefCell<Option<Signal<Option<ComboboxMatches>>>>> =
        Rc::new(RefCell::new(None));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let matches_slot = Rc::clone(&matches_slot);
        move || {
            let matches = signal(Some(ComboboxMatches::new(
                "fr",
                ["apple", "apricot", "banana"],
            )));
            *matches_slot.borrow_mut() = Some(matches);
            view! {
                <Combobox
                    label="RoundTripCombo"
                    value={ComboboxText::Uncontrolled(String::from("fr"))}
                    selected={Vec::<String>::new()}
                    items={items()}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::new().filter(ComboboxFilter::external(matches))}
                    handle={ComboboxHandle::new()}
                />
            }
        }
    })
    .expect("mount external round-trip combobox");

    let input = rt
        .presentation()
        .expect("snapshot")
        .find_label("RoundTripCombo")
        .expect("input")
        .id();
    let matches_sig = matches_slot.borrow().expect("matches_sig");
    let scope = rt.task_scope();
    let set_matches = |rt: &mut Runtime, next: Option<&'static [&'static str]>| {
        let task = rt.spawn_task(scope, |_| ()).expect("spawn");
        rt.task_done(task, move |_| {
            matches_sig.set(next.map(|keys| ComboboxMatches::new("fr", keys.iter().copied())));
            Ok(())
        })
        .expect("task_done");
        rt.settle_tasks().expect("settle_tasks");
    };

    rt.keydown_node(input, Key::ArrowDown)
        .expect("open round-trip combobox");
    let base_obs = rt.settle_observations().expect("base obs");
    assert!(base_obs.errors().is_empty());
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Apple")
    );

    set_matches(&mut rt, Some(&["banana"]));
    set_matches(&mut rt, Some(&["apple", "apricot", "banana"]));
    let rt_obs1 = rt.settle_observations().expect("round-trip obs 1");
    assert!(rt_obs1.errors().is_empty());
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Apple"),
        "external match round-trip without intermediate settle_observations must rebind remounted Apple"
    );

    set_matches(&mut rt, None);
    set_matches(&mut rt, Some(&["apple", "apricot", "banana"]));
    let rt_obs2 = rt.settle_observations().expect("round-trip obs 2");
    assert!(rt_obs2.errors().is_empty());
    assert_eq!(
        combo_active_descendant_label(&rt, input).as_deref(),
        Some("Apple"),
        "external match Some->None->Some bounce must rebind remounted Apple on settle_observations"
    );
}
