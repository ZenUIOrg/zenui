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

fn record_select(key: Option<String>) {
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
                    on_select={|_key: Option<String>| {}}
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
                    on_select={|_key: Option<String>| {}}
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
                    on_select={|_key: Option<String>| {}}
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
                    on_select={|_key: String| {}}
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
