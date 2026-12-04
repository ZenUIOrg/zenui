#![allow(unused_braces)]

use crate::FakeClock;
use crate::runtime::*;
use crate::{component, memo, signal, view};

#[component]
fn Toggle() -> MountResult<MountPlan> {
    let visible = signal(true);
    let draft = signal(String::from("abcd"));
    let shown = memo(move || visible.get());

    view! {
        <view>
            <Show when={shown}>
                <text-input
                    aria:label="toggle"
                    value={draft}
                    on:input={move |value: String| draft.set(value)}
                />
            </Show>
            <button aria:label="hide-toggle" on:click={move || visible.set(false)}>"Hide"</button>
        </view>
    }
}

#[test]
fn unmounting_clears_the_history_snapshot_text() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Toggle /> }).expect("mount");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("toggle")
        .expect("the input")
        .id();
    app.set_caret_node(input, 4).expect("caret");
    app.insert_text_node(input, "secret").expect("edit");

    app.click_label("hide-toggle").expect("unmount the input");

    let state = app.state.borrow();
    let slot = state
        .elements
        .iter()
        .position(|element| element.id == input)
        .expect("the retired element keeps its identity tombstone");
    let element = &state.elements[slot];
    assert_eq!(element.id, input, "the dead slot keeps the stale NodeId");
    assert!(
        element.children.is_empty() && state.element_aux_opt(slot).is_none(),
        "the dead slot releases its children and auxiliary payload"
    );
    assert!(
        state.nodes.get(input.node()).is_err(),
        "the arena node rejects the stale identity"
    );
    assert!(
        state.free_elements.contains(&slot),
        "the dead slot is available for reuse"
    );
}

#[test]
fn replacing_the_value_dispatches_one_input_and_records_one_undo_entry() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    let calls = Rc::new(Cell::new(0));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let input_calls = Rc::clone(&calls);
    let input_seen = Rc::clone(&seen);
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let draft = signal(String::from("old"));
        view! {
            <text-input
                aria:label="field"
                value={draft}
                on:input={move |value: String| {
                    input_calls.set(input_calls.get() + 1);
                    input_seen.borrow_mut().push(value.clone());
                    draft.set(value);
                }}
            />
        }
    })
    .expect("mount");

    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("field")
        .expect("the input")
        .id();
    app.replace_text_node(input, "new").expect("replace");
    assert_eq!(calls.get(), 1);
    assert_eq!(seen.borrow().as_slice(), ["new"]);
    let edited = app.presentation().expect("snapshot");
    let field = edited.find_label("field").expect("the input");
    assert_eq!(field.text_value(), Some("new"));
    assert_eq!(field.edit().expect("edit state").caret(), 3);

    app.undo_node(input).expect("undo");
    assert_eq!(calls.get(), 2);
    assert_eq!(seen.borrow().as_slice(), ["new", "old"]);
    app.redo_node(input).expect("redo");
    assert_eq!(calls.get(), 3);
    assert_eq!(seen.borrow().as_slice(), ["new", "old", "new"]);
}
