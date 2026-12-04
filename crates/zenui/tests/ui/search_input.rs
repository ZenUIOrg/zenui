//! `SearchInput` 的搜索语义、清除动作、Enter 提交与受控提案。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::{PresentationSnapshot, SnapshotElement};
use zenui::ui::{SearchInput, SearchInputOptions, TextFieldValue};

fn snapshot(runtime: &Runtime) -> PresentationSnapshot {
    runtime.presentation().expect("snapshot")
}

fn text_input(presenting: &PresentationSnapshot) -> &SnapshotElement {
    presenting
        .elements()
        .find(|element| element.tag() == "text-input")
        .expect("the search input")
}

fn value_of(presenting: &PresentationSnapshot) -> String {
    text_input(presenting).text_value().unwrap_or("").to_owned()
}

fn label_for(presenting: &PresentationSnapshot) -> &SnapshotElement {
    text_input(presenting)
        .semantics()
        .relations()
        .and_then(|relations| relations.labelled_by())
        .and_then(|target| presenting.node(target))
        .expect("the visible label")
}

fn press_enter(runtime: &mut Runtime, node: NodeId) {
    runtime
        .dispatch_intent(Intent::keydown(node, Key::Enter, Modifiers::default()))
        .expect("enter turn");
}

#[test]
fn the_input_publishes_search_semantics_and_an_uncontrolled_clear_path() {
    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    let searches = Rc::new(Cell::new(0_u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let kept_log = Rc::clone(&log);
    let kept_searches = Rc::clone(&searches);
    runtime
        .mount(move || {
            let log = Rc::clone(&kept_log);
            let searches = Rc::clone(&kept_searches);
            view! {
                <SearchInput
                    label="Search"
                    value={TextFieldValue::Uncontrolled(String::from("rust"))}
                    on_input={move |next: String| log.borrow_mut().push(next)}
                    options={SearchInputOptions::new()
                        .placeholder("Search the docs")
                        .access_key('f')
                        .on_search(move || searches.set(searches.get() + 1))}
                />
            }
        })
        .expect("mount");

    let presenting = snapshot(&runtime);
    let input = text_input(&presenting);
    assert_eq!(input.semantics().role(), Some(Role::SearchBox));
    assert_eq!(
        input.attr("type").and_then(|attr| attr.as_text()),
        Some("search")
    );
    assert_eq!(
        input.attr("placeholder").and_then(|attr| attr.as_text()),
        Some("Search the docs")
    );
    assert_eq!(value_of(&presenting), "rust");
    assert_eq!(label_for(&presenting).text(), "Search");
    assert_eq!(
        label_for(&presenting).access_key(),
        Some('f'),
        "the label carries the mnemonic"
    );
    assert!(presenting.find_label("Clear search").is_some());

    let input_node = input.id();
    focus(&mut runtime, input_node);
    press_enter(&mut runtime, input_node);
    assert_eq!(searches.get(), 1, "Enter submits the field form once");

    let clear = snapshot(&runtime)
        .find_label("Clear search")
        .expect("clear button")
        .id();
    runtime.click_node(clear).expect("clear");
    assert_eq!(
        log.borrow().as_slice(),
        &[String::new()],
        "one clear click is one empty proposal"
    );
    assert_eq!(searches.get(), 1, "clearing is not a submit");
    let presenting = snapshot(&runtime);
    assert_eq!(value_of(&presenting), "");
    assert!(presenting.find_label("Clear search").is_none());
    assert_eq!(
        runtime.focused().as_ref().map(|focus| focus.tag),
        Some("text-input"),
        "clearing returns focus to the field"
    );

    let label_node = label_for(&presenting).id();
    alt_key(&mut runtime, label_node, 'f');
    assert_eq!(
        runtime.focused().as_ref().map(|focus| focus.tag),
        Some("text-input"),
        "the Alt mnemonic focuses the search box"
    );
}

#[component]
fn ControlledSearch(log: Rc<RefCell<Vec<String>>>) -> MountResult<MountPlan> {
    let text = signal(String::from("abc"));
    view! {
        <view>
            <SearchInput
                label="Search"
                value={TextFieldValue::Controlled(text)}
                on_input={move |next: String| log.borrow_mut().push(next)}
                options={SearchInputOptions::new()}
            />
            <button aria:label="reset" on:click={move || text.set(String::new())}>"r"</button>
        </view>
    }
}

#[test]
fn a_controlled_clear_is_only_a_proposal_and_follows_the_external_authority() {
    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let kept = Rc::clone(&log);
    runtime
        .mount(move || view! { <ControlledSearch log={kept} /> })
        .expect("mount");
    let presenting = snapshot(&runtime);
    assert_eq!(value_of(&presenting), "abc");

    let clear = presenting.find_label("Clear search").expect("clear").id();
    runtime.click_node(clear).expect("clear");
    assert_eq!(log.borrow().as_slice(), &[String::new()]);
    let presenting = snapshot(&runtime);
    assert_eq!(
        value_of(&presenting),
        "abc",
        "the component never writes the external signal"
    );
    assert!(
        presenting.find_label("Clear search").is_some(),
        "the action stays while the authority still has text"
    );

    let reset = snapshot(&runtime).find_label("reset").expect("reset").id();
    runtime.click_node(reset).expect("reset");
    let presenting = snapshot(&runtime);
    assert_eq!(value_of(&presenting), "");
    assert!(presenting.find_label("Clear search").is_none());
}

#[test]
fn disabled_read_only_and_blank_labels_never_mount_a_clear_action() {
    for options in [
        SearchInputOptions::new().disabled(true),
        SearchInputOptions::new().read_only(true),
    ] {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || {
                view! {
                    <SearchInput
                        label="Search"
                        value={TextFieldValue::Uncontrolled(String::from("abc"))}
                        on_input={|_next: String| {}}
                        options={options.clone()}
                    />
                }
            })
            .expect("mount");
        let presenting = snapshot(&runtime);
        assert!(
            presenting.find_label("Clear search").is_none(),
            "a non-editable field has nothing to clear"
        );
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <SearchInput
                    label="Search"
                    value={TextFieldValue::Uncontrolled(String::new())}
                    on_input={|_next: String| {}}
                    options={SearchInputOptions::new().clear_label("  ")}
                />
            }
        })
        .expect_err("blank clear label");
    assert!(
        matches!(error, MountError::Component("SearchInput")),
        "{error:?}"
    );
}

fn focus(runtime: &mut Runtime, node: NodeId) {
    runtime.focus_node(node).expect("focus");
}

fn alt_key(runtime: &mut Runtime, node: NodeId, character: char) {
    runtime
        .dispatch_intent(Intent::keydown(
            node,
            Key::Character(character),
            Modifiers::new(false, false, true, false),
        ))
        .expect("access-key turn");
}
