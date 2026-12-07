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
    // 清除按钮触发 Press + Mouse。
    let clear = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Clear value")
        .expect("Clear value")
        .id();
    press_pointer(&mut runtime, clear, PointerType::Mouse);
    // 键盘 Enter 提交触发 ItemPress + Keyboard，随后 cancel() 阻止二次选择。
    runtime.keydown_node(input, Key::ArrowDown).expect("open");
    runtime
        .keydown_node(input, Key::Enter)
        .expect("enter commit");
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
            (None, ChangeReason::Press, ChangeSource::Mouse),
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
