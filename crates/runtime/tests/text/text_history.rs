#![allow(dead_code, unused_braces)]

use std::cell::Cell;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

#[component]
fn HistoryEditor(inputs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("abcd"));
    let count = inputs.clone();

    view! {
        <text-input
            aria:label="editor"
            value={draft}
            on:input={move |value: String| {
                count.set(count.get() + 1);
                draft.set(value);
            }}
        />
    }
}

fn editor() -> (Runtime, Rc<Cell<u32>>, NodeId) {
    let inputs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let inputs = inputs.clone();
        move || view! { <HistoryEditor inputs={inputs} /> }
    })
    .expect("mount");
    let editor = node(&app, "editor");
    (app, inputs, editor)
}

/// 空值、空历史且 caret 在 0 的编辑器；外部替换后计数清零。
fn empty_editor() -> (Runtime, Rc<Cell<u32>>, NodeId) {
    let (mut app, inputs, editor) = editor();
    app.input("editor", "").expect("clear the value");
    app.set_caret_node(editor, 0).expect("caret at the start");
    inputs.set(0);
    (app, inputs, editor)
}

/// 逐字符键入，模拟宿主的每次 `WM_CHAR`。
fn type_scalars(app: &mut Runtime, editor: NodeId, text: &str) {
    for scalar in text.chars() {
        app.insert_text_node(editor, &scalar.to_string())
            .expect("type one scalar");
    }
}

fn node(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .id()
}

fn value(app: &Runtime, label: &str) -> String {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .text_value()
        .unwrap_or_default()
        .to_owned()
}

fn text_of(app: &Runtime, label: &str) -> String {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .text()
}

fn edit_state(
    app: &Runtime,
    label: &str,
) -> (usize, usize, Option<(usize, usize)>, Option<String>) {
    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .edit()
        .expect("a text input carries edit state");
    (
        edit.caret(),
        edit.anchor(),
        edit.selection(),
        edit.preedit().map(str::to_owned),
    )
}

#[test]
fn one_edit_undoes_and_redoes_with_caret_anchor_and_selection() {
    let (mut app, inputs, editor) = editor();
    app.set_caret_node(editor, 2).expect("place the caret");
    app.insert_text_node(editor, "XY").expect("insert");
    assert_eq!(value(&app, "editor"), "abXYcd");
    assert_eq!(inputs.get(), 1);

    app.undo_node(editor).expect("undo the insert");
    assert_eq!(value(&app, "editor"), "abcd");
    assert_eq!(
        edit_state(&app, "editor"),
        (2, 2, Some((2, 2)), None),
        "undo restores the pre-edit caret and selection"
    );
    assert_eq!(inputs.get(), 2, "one undo dispatches exactly one on:input");

    app.redo_node(editor).expect("redo the insert");
    assert_eq!(value(&app, "editor"), "abXYcd");
    assert_eq!(
        edit_state(&app, "editor"),
        (4, 4, None, None),
        "redo restores the post-edit state"
    );
    assert_eq!(inputs.get(), 3);

    app.undo_node(editor).expect("undo again");
    assert_eq!(value(&app, "editor"), "abcd");
}

#[test]
fn selection_direction_survives_undo_and_redo() {
    let (mut app, inputs, editor) = editor();
    app.set_selection_node(editor, 3, 1)
        .expect("anchor 3, caret 1");
    app.insert_text_node(editor, "Z")
        .expect("replace the range");
    assert_eq!(value(&app, "editor"), "aZd");
    assert_eq!(edit_state(&app, "editor"), (2, 2, None, None));

    app.undo_node(editor).expect("undo");
    assert_eq!(value(&app, "editor"), "abcd");
    assert_eq!(
        edit_state(&app, "editor"),
        (1, 3, Some((1, 3)), None),
        "the anchor keeps the selection direction"
    );

    app.redo_node(editor).expect("redo");
    assert_eq!(value(&app, "editor"), "aZd");
    assert_eq!(edit_state(&app, "editor"), (2, 2, None, None));
    assert_eq!(inputs.get(), 3);
}

#[test]
fn backspace_and_delete_forward_each_undo_as_one_edit() {
    let (mut app, inputs, editor) = editor();
    app.set_caret_node(editor, 2).expect("caret");
    app.backspace_node(editor).expect("backspace");
    assert_eq!(value(&app, "editor"), "acd");

    app.undo_node(editor).expect("undo the backspace");
    assert_eq!(value(&app, "editor"), "abcd");
    assert_eq!(edit_state(&app, "editor"), (2, 2, Some((2, 2)), None));

    app.redo_node(editor).expect("redo the backspace");
    assert_eq!(value(&app, "editor"), "acd");
    assert_eq!(inputs.get(), 3);

    app.delete_forward_node(editor).expect("delete forward");
    assert_eq!(value(&app, "editor"), "ad");
    app.undo_node(editor).expect("undo delete forward");
    assert_eq!(value(&app, "editor"), "acd");
    assert_eq!(edit_state(&app, "editor"), (1, 1, None, None));
    assert_eq!(inputs.get(), 5);
}

#[test]
fn empty_stacks_are_silent_no_ops() {
    let (mut app, inputs, editor) = editor();
    app.undo_node(editor).expect("undo with no history");
    app.redo_node(editor).expect("redo with no history");
    assert_eq!(inputs.get(), 0, "empty stacks dispatch no on:input");
    assert_eq!(value(&app, "editor"), "abcd");
    assert_eq!(edit_state(&app, "editor"), (0, 0, None, None));

    app.insert_text_node(editor, "x").expect("insert");
    app.undo_node(editor).expect("undo");
    app.undo_node(editor).expect("the undo stack is empty");
    assert_eq!(inputs.get(), 2, "the second undo is a silent no-op");
}

#[test]
fn a_new_edit_clears_redo() {
    let (mut app, inputs, editor) = editor();
    app.set_caret_node(editor, 2).expect("caret");
    app.insert_text_node(editor, "X").expect("first edit");
    app.undo_node(editor).expect("undo");
    assert_eq!(value(&app, "editor"), "abcd");

    app.insert_text_node(editor, "Y")
        .expect("a new committed edit");
    assert_eq!(value(&app, "editor"), "abYcd");
    let before_redo = inputs.get();
    app.redo_node(editor)
        .expect("redo after a new edit is a no-op");
    assert_eq!(value(&app, "editor"), "abYcd");
    assert_eq!(inputs.get(), before_redo, "the stale redo runs nothing");
}

#[test]
fn a_typed_word_undoes_as_one_step_and_the_next_word_is_separate() {
    let (mut app, inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "hello world");
    assert_eq!(value(&app, "editor"), "hello world");
    assert_eq!(inputs.get(), 11);

    app.undo_node(editor).expect("undo the second word");
    assert_eq!(value(&app, "editor"), "hello ");
    assert_eq!(
        edit_state(&app, "editor"),
        (6, 6, None, None),
        "the run restores the state after the first word"
    );

    app.undo_node(editor)
        .expect("undo the first word and its space");
    assert_eq!(value(&app, "editor"), "");
    assert_eq!(
        edit_state(&app, "editor"),
        (0, 0, None, None),
        "the run restores the state before typing started"
    );
    assert_eq!(inputs.get(), 13, "each undo dispatches exactly once");

    app.redo_node(editor).expect("redo the first run");
    assert_eq!(value(&app, "editor"), "hello ");
    assert_eq!(inputs.get(), 14, "redo remains one step");
    app.redo_node(editor).expect("redo the second run");
    assert_eq!(value(&app, "editor"), "hello world");
    assert_eq!(inputs.get(), 15);
}

#[test]
fn movement_starts_a_new_run() {
    let (mut app, _inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "ab");
    app.set_caret_node(editor, 0).expect("move the caret");
    type_scalars(&mut app, editor, "cd");
    assert_eq!(value(&app, "editor"), "cdab");

    app.undo_node(editor).expect("undo after the movement");
    assert_eq!(value(&app, "editor"), "ab");
    app.undo_node(editor).expect("undo the first run");
    assert_eq!(value(&app, "editor"), "");

    let (mut app, _inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "ab");
    app.set_selection_node(editor, 0, 2)
        .expect("select both characters");
    type_scalars(&mut app, editor, "cd");
    assert_eq!(value(&app, "editor"), "cd");
    app.undo_node(editor)
        .expect("undo the run that replaced the selection");
    assert_eq!(value(&app, "editor"), "ab");
    assert_eq!(
        edit_state(&app, "editor"),
        (2, 0, Some((0, 2)), None),
        "undo restores the selection that existed before the run"
    );
    app.undo_node(editor).expect("undo the first run");
    assert_eq!(value(&app, "editor"), "");
}

#[test]
fn backspace_and_multi_scalar_inserts_start_new_runs() {
    let (mut app, _inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "ab");
    app.backspace_node(editor).expect("delete the b");
    type_scalars(&mut app, editor, "c");
    assert_eq!(value(&app, "editor"), "ac");

    app.undo_node(editor).expect("undo c");
    assert_eq!(value(&app, "editor"), "a");
    app.undo_node(editor).expect("undo the backspace");
    assert_eq!(value(&app, "editor"), "ab");
    app.undo_node(editor).expect("undo the typed run");
    assert_eq!(value(&app, "editor"), "");

    let (mut app, _inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "ab");
    app.insert_text_node(editor, "XY")
        .expect("a paste-shaped insert");
    type_scalars(&mut app, editor, "c");
    assert_eq!(value(&app, "editor"), "abXYc");

    app.undo_node(editor).expect("undo c");
    assert_eq!(value(&app, "editor"), "abXY");
    app.undo_node(editor).expect("undo the multi-scalar insert");
    assert_eq!(value(&app, "editor"), "ab");
    app.undo_node(editor).expect("undo the typed run");
    assert_eq!(value(&app, "editor"), "");
}

#[test]
fn whitespace_attaches_to_the_word_before_it() {
    let (mut app, _inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "a  b");
    assert_eq!(value(&app, "editor"), "a  b");

    app.undo_node(editor).expect("undo b");
    assert_eq!(value(&app, "editor"), "a  ");
    app.undo_node(editor).expect("undo a and the spaces");
    assert_eq!(value(&app, "editor"), "");

    app.redo_node(editor).expect("redo the first run");
    assert_eq!(value(&app, "editor"), "a  ");
    app.redo_node(editor).expect("redo b");
    assert_eq!(value(&app, "editor"), "a  b");
}

#[test]
fn leading_whitespace_is_its_own_run() {
    let (mut app, _inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "  a");
    app.undo_node(editor).expect("undo a");
    assert_eq!(value(&app, "editor"), "  ");
    app.undo_node(editor).expect("undo the leading spaces");
    assert_eq!(value(&app, "editor"), "");
}

#[test]
fn a_run_stops_at_the_documented_scalar_bound() {
    let (mut app, _inputs, editor) = empty_editor();
    let typed = "x".repeat(65);
    type_scalars(&mut app, editor, &typed);
    assert_eq!(value(&app, "editor"), typed);

    app.undo_node(editor).expect("undo the final scalar");
    assert_eq!(value(&app, "editor"), "x".repeat(64));
    app.undo_node(editor).expect("undo the bounded run");
    assert_eq!(value(&app, "editor"), "");
}

#[test]
fn cjk_and_emoji_typing_coalesce_by_scalar() {
    let (mut app, _inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "你好🙂世界");
    assert_eq!(value(&app, "editor"), "你好🙂世界");

    app.undo_node(editor).expect("undo the whole run");
    assert_eq!(value(&app, "editor"), "");
    assert_eq!(
        edit_state(&app, "editor"),
        (0, 0, None, None),
        "a non-BMP emoji is one scalar"
    );
    app.redo_node(editor).expect("redo the whole run");
    assert_eq!(value(&app, "editor"), "你好🙂世界");
    assert_eq!(edit_state(&app, "editor"), (5, 5, None, None));
}

#[test]
fn composition_commit_and_focus_changes_start_new_runs() {
    let (mut app, _inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "ab");
    app.compose_start_node(editor).expect("start");
    app.compose_update_node(editor, "ni").expect("preedit");
    app.compose_commit_node(editor, "你").expect("commit");
    type_scalars(&mut app, editor, "c");
    assert_eq!(value(&app, "editor"), "ab你c");

    app.undo_node(editor).expect("undo c");
    assert_eq!(value(&app, "editor"), "ab你");
    app.undo_node(editor).expect("undo the composition commit");
    assert_eq!(value(&app, "editor"), "ab");
    app.undo_node(editor).expect("undo the typed run");
    assert_eq!(value(&app, "editor"), "");

    let (mut app, _inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "ab");
    app.focus_node(editor).expect("focus ends the run");
    type_scalars(&mut app, editor, "cd");
    assert_eq!(value(&app, "editor"), "abcd");
    app.undo_node(editor).expect("undo after focus");
    assert_eq!(value(&app, "editor"), "ab");
    app.undo_node(editor).expect("undo before focus");
    assert_eq!(value(&app, "editor"), "");
}

#[test]
fn typing_after_undo_does_not_merge_into_the_older_run() {
    let (mut app, _inputs, editor) = empty_editor();
    type_scalars(&mut app, editor, "ab");
    app.focus_node(editor).expect("focus ends the first run");
    type_scalars(&mut app, editor, "cd");
    app.undo_node(editor).expect("undo the second run");
    assert_eq!(value(&app, "editor"), "ab");

    type_scalars(&mut app, editor, "e");
    assert_eq!(value(&app, "editor"), "abe");
    app.undo_node(editor).expect("undo the new run only");
    assert_eq!(
        value(&app, "editor"),
        "ab",
        "typing after undo must not extend the older run"
    );
}

#[test]
fn movement_and_focus_record_nothing() {
    let (mut app, inputs, editor) = editor();
    app.set_caret_node(editor, 2).expect("caret");
    app.insert_text_node(editor, "X").expect("edit");
    let after_edit = inputs.get();

    app.set_caret_node(editor, 0).expect("move the caret");
    app.set_selection_node(editor, 0, 3)
        .expect("select a range");
    app.select_all_node(editor).expect("select all");
    app.focus_node(editor).expect("focus");
    app.blur_node(editor).expect("blur");
    assert_eq!(inputs.get(), after_edit, "movement dispatches no on:input");

    app.undo_node(editor).expect("undo the edit");
    assert_eq!(value(&app, "editor"), "abcd");
    assert_eq!(
        edit_state(&app, "editor"),
        (2, 2, Some((2, 2)), None),
        "undo restores the pre-edit state, not the later movement"
    );

    app.redo_node(editor).expect("redo the edit");
    assert_eq!(value(&app, "editor"), "abXcd");
    assert_eq!(
        edit_state(&app, "editor"),
        (3, 3, None, None),
        "redo restores the recorded post-edit state, not the later movement"
    );
}

#[test]
fn cjk_and_emoji_offsets_are_restored_at_character_boundaries() {
    let (mut app, inputs, editor) = editor();
    app.input("editor", "你好世界")
        .expect("replace the value with CJK text");
    app.set_caret_node(editor, 2)
        .expect("caret between 好 and 世");
    app.insert_text_node(editor, "🙂").expect("insert an emoji");
    assert_eq!(value(&app, "editor"), "你好🙂世界");
    assert_eq!(edit_state(&app, "editor"), (3, 3, None, None));

    app.undo_node(editor).expect("undo the emoji");
    assert_eq!(value(&app, "editor"), "你好世界");
    assert_eq!(edit_state(&app, "editor"), (2, 2, Some((2, 2)), None));
    assert_eq!(
        inputs.get(),
        3,
        "external replacement, insert and undo each dispatch once"
    );
}

#[test]
fn composition_commit_is_one_entry_and_other_phases_record_nothing() {
    let (mut app, inputs, editor) = editor();
    app.set_selection_node(editor, 1, 3)
        .expect("select a range");

    app.compose_start_node(editor).expect("start");
    app.compose_update_node(editor, "ni").expect("preedit");
    assert_eq!(inputs.get(), 0, "preedit writes no model");
    app.compose_cancel_node(editor).expect("cancel");
    assert_eq!(inputs.get(), 0);
    app.undo_node(editor)
        .expect("cancelled composition records nothing");
    assert_eq!(inputs.get(), 0);
    assert_eq!(value(&app, "editor"), "abcd");

    app.compose_start_node(editor).expect("start again");
    app.compose_update_node(editor, "ni").expect("preedit");
    app.compose_commit_node(editor, "你").expect("commit");
    assert_eq!(value(&app, "editor"), "a你d");
    assert_eq!(inputs.get(), 1, "the commit is exactly one edit");

    app.undo_node(editor).expect("undo the commit");
    assert_eq!(value(&app, "editor"), "abcd");
    assert_eq!(
        edit_state(&app, "editor"),
        (3, 1, Some((1, 3)), None),
        "undo restores the state before composition started"
    );
    assert_eq!(inputs.get(), 2);

    app.redo_node(editor).expect("redo the commit");
    assert_eq!(value(&app, "editor"), "a你d");
    assert_eq!(edit_state(&app, "editor"), (2, 2, None, None));
    assert_eq!(inputs.get(), 3);

    app.compose_start_node(editor).expect("start");
    app.compose_update_node(editor, "x").expect("preedit");
    app.compose_cancel_node(editor).expect("cancel");
    app.undo_node(editor)
        .expect("composition lifecycle adds no entries");
    assert_eq!(value(&app, "editor"), "abcd");
    assert_eq!(inputs.get(), 4);
}

#[test]
fn undo_is_rejected_during_composition() {
    let (mut app, inputs, editor) = editor();
    app.compose_start_node(editor).expect("start");
    assert_eq!(
        app.undo_node(editor),
        Err(DispatchError::Rejected {
            node: editor,
            operation: NodeOperation::Undo,
            reason: "text input is composing",
        })
    );
    assert_eq!(
        app.redo_node(editor),
        Err(DispatchError::Rejected {
            node: editor,
            operation: NodeOperation::Redo,
            reason: "text input is composing",
        })
    );
    app.compose_cancel_node(editor).expect("cancel");
    assert_eq!(inputs.get(), 0);
}

#[component]
fn ExternalEditor(inputs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("abcd"));
    let count = inputs.clone();

    view! {
        <view>
            <text-input
                aria:label="editor"
                value={draft}
                on:input={move |value: String| {
                    count.set(count.get() + 1);
                    draft.set(value);
                }}
            />
            <button
                aria:label="external"
                on:click={move || draft.set(String::from("external"))}
            >"External"</button>
        </view>
    }
}

#[test]
fn external_value_changes_clear_both_stacks() {
    let inputs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let inputs = inputs.clone();
        move || view! { <ExternalEditor inputs={inputs} /> }
    })
    .expect("mount");
    let editor = node(&app, "editor");

    app.set_caret_node(editor, 2).expect("caret");
    app.insert_text_node(editor, "X").expect("edit");
    app.click_label("external")
        .expect("replace the value externally");
    assert_eq!(value(&app, "editor"), "external");
    let after_external = inputs.get();
    app.undo_node(editor)
        .expect("the external change cleared the history");
    assert_eq!(
        inputs.get(),
        after_external,
        "no on:input for a silent undo"
    );
    assert_eq!(value(&app, "editor"), "external");

    app.set_caret_node(editor, 8).expect("caret at the end");
    app.insert_text_node(editor, "!").expect("edit again");
    app.input("editor", "replaced")
        .expect("the label helper replaces the whole value");
    assert_eq!(value(&app, "editor"), "replaced");
    let after_replace = inputs.get();
    app.undo_node(editor)
        .expect("an external whole-value replacement clears history");
    assert_eq!(inputs.get(), after_replace);
    assert_eq!(value(&app, "editor"), "replaced");
}

#[component]
fn TwoEditors(inputs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let left = signal(String::from("left"));
    let right = signal(String::from("right"));
    let left_count = inputs.clone();
    let right_count = inputs.clone();

    view! {
        <view>
            <text-input
                aria:label="left"
                value={left}
                on:input={move |value: String| {
                    left_count.set(left_count.get() + 1);
                    left.set(value);
                }}
            />
            <text-input
                aria:label="right"
                value={right}
                on:input={move |value: String| {
                    right_count.set(right_count.get() + 1);
                    right.set(value);
                }}
            />
        </view>
    }
}

#[test]
fn histories_are_per_input() {
    let inputs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let inputs = inputs.clone();
        move || view! { <TwoEditors inputs={inputs} /> }
    })
    .expect("mount");
    let left = node(&app, "left");
    let right = node(&app, "right");

    app.set_caret_node(left, 4).expect("left caret");
    app.insert_text_node(left, "L").expect("edit left");
    app.set_caret_node(right, 5).expect("right caret");
    app.insert_text_node(right, "R").expect("edit right");

    app.undo_node(left).expect("undo left only");
    assert_eq!(value(&app, "left"), "left");
    assert_eq!(value(&app, "right"), "rightR");
    app.undo_node(right).expect("undo right only");
    assert_eq!(value(&app, "right"), "right");
    assert_eq!(inputs.get(), 4);
}

#[test]
fn a_shared_signal_edit_invalidates_the_other_windows_history() {
    let counts = Rc::new([Cell::new(0), Cell::new(0)]);
    let a_count = counts.clone();
    let b_count = counts.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    let shared = app
        .setup(|| signal(String::from("abcd")))
        .expect("application setup");
    app.declare_windows(move |catalog| {
        let a_count = a_count.clone();
        catalog.window(WindowSpec::new("a").primary(), move |_| {
            let count = a_count.clone();
            view! {
                <text-input
                    aria:label="a-input"
                    value={shared}
                    on:input={move |value: String| {
                        count[0].set(count[0].get() + 1);
                        shared.set(value);
                    }}
                />
            }
        })?;
        let b_count = b_count.clone();
        catalog.window(WindowSpec::new("b"), move |_| {
            let count = b_count.clone();
            view! {
                <text-input
                    aria:label="b-input"
                    value={shared}
                    on:input={move |value: String| {
                        count[1].set(count[1].get() + 1);
                        shared.set(value);
                    }}
                />
            }
        })?;
        Ok(())
    })
    .expect("catalog");

    let a = app.show("a").expect("show a");
    let b = app.show("b").expect("show b");
    let a_input = app
        .presentation_of(a)
        .expect("a snapshot")
        .find_label("a-input")
        .expect("a input")
        .id();
    let b_input = app
        .presentation_of(b)
        .expect("b snapshot")
        .find_label("b-input")
        .expect("b input")
        .id();

    app.set_caret_node(b_input, 4).expect("caret in b");
    app.insert_text_node(b_input, "B").expect("edit in b");
    assert_eq!(
        app.presentation_of(a)
            .expect("a snapshot")
            .find_label("a-input")
            .expect("a input")
            .text_value(),
        Some("abcdB"),
        "a shared Signal reaches the other window"
    );

    app.set_caret_node(a_input, 0).expect("caret in a");
    app.insert_text_node(a_input, "A").expect("edit in a");
    assert_eq!(counts[0].get(), 1);
    assert_eq!(counts[1].get(), 1);

    let b_before = counts[1].get();
    app.undo_node(b_input)
        .expect("a shared edit cleared b's history");
    assert_eq!(
        counts[1].get(),
        b_before,
        "a silent undo dispatches no on:input in b"
    );

    app.undo_node(a_input).expect("undo a");
    assert_eq!(
        app.presentation_of(a)
            .expect("a snapshot")
            .find_label("a-input")
            .expect("a input")
            .text_value(),
        Some("abcdB")
    );
    assert_eq!(counts[0].get(), 2);
    let a_before = counts[0].get();
    app.undo_node(a_input).expect("a's stack is empty");
    assert_eq!(counts[0].get(), a_before);
}

#[test]
fn hidden_windows_keep_history_but_reject_dispatch() {
    let inputs = Rc::new(Cell::new(0));
    let count = inputs.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let draft = signal(String::from("abcd"));
            let count = count.clone();
            view! {
                <text-input
                    aria:label="hidden-input"
                    value={draft}
                    on:input={move |value: String| {
                        count.set(count.get() + 1);
                        draft.set(value);
                    }}
                />
            }
        })?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    let input = app
        .presentation_of(main)
        .expect("snapshot")
        .find_label("hidden-input")
        .expect("input")
        .id();
    app.set_caret_node(input, 4).expect("caret");
    app.insert_text_node(input, "X").expect("edit");
    assert_eq!(inputs.get(), 1);

    app.hide(main).expect("hide");
    assert_eq!(app.undo_node(input), Err(DispatchError::Hidden(input)));
    assert_eq!(inputs.get(), 1, "a rejected undo writes no model");

    app.show("main").expect("show the same activation");
    app.undo_node(input).expect("history survives hiding");
    assert_eq!(inputs.get(), 2);
}

#[component]
fn ErrorKinds() -> MountResult<MountPlan> {
    let disabled = signal(true);
    let shown = memo(move || disabled.get());

    view! {
        <view>
            <text-input
                aria:label="off"
                value={once(String::from("off"))}
                disabled={shown}
                on:input={move |_value: String| {}}
            />
            <button aria:label="plain">"Plain"</button>
        </view>
    }
}

#[test]
fn undo_rejects_disabled_non_text_foreign_and_stale_targets() {
    let mut disabled = {
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount(|| view! { <ErrorKinds /> }).expect("mount");
        assert!(
            app.take_diagnostics().is_empty(),
            "a Memo on disabled is not a Memo value binding"
        );
        app
    };
    let off = node(&disabled, "off");
    assert_eq!(
        disabled.undo_node(off),
        Err(DispatchError::Rejected {
            node: off,
            operation: NodeOperation::Undo,
            reason: "text input is disabled",
        })
    );
    let plain = node(&disabled, "plain");
    assert_eq!(
        disabled.undo_node(plain),
        Err(DispatchError::WrongKind {
            node: plain,
            operation: NodeOperation::Undo,
        })
    );
    assert_eq!(
        disabled.redo_node(plain),
        Err(DispatchError::WrongKind {
            node: plain,
            operation: NodeOperation::Redo,
        })
    );

    let (mut app, _inputs, _editor) = editor();
    let mut other = Runtime::with_clock(FakeClock::new());
    other
        .mount(|| view! { <HistoryEditor inputs={Rc::new(Cell::new(0))} /> })
        .expect("mount another runtime");
    let foreign = node(&other, "editor");
    assert_eq!(
        app.undo_node(foreign),
        Err(DispatchError::UnknownNode(foreign))
    );
}

#[component]
fn ToggleEditor() -> MountResult<MountPlan> {
    let visible = signal(true);
    let draft = signal(String::from("abcd"));
    let edits = signal(0u32);
    let edit_text = memo(move || edits.get().to_string());
    let shown = memo(move || visible.get());

    view! {
        <view>
            <Show when={shown}>
                <text-input
                    aria:label="toggle"
                    value={draft}
                    on:input={move |value: String| {
                        edits.set(edits.get() + 1);
                        draft.set(value);
                    }}
                />
            </Show>
            <text aria:label="edits">{edit_text}</text>
            <button aria:label="hide-toggle" on:click={move || visible.set(false)}>"Hide"</button>
            <button aria:label="show-toggle" on:click={move || visible.set(true)}>"Show"</button>
        </view>
    }
}

#[test]
fn unmounting_an_input_drops_its_history() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ToggleEditor /> }).expect("mount");

    let first = node(&app, "toggle");
    app.set_caret_node(first, 4).expect("caret");
    app.insert_text_node(first, "X").expect("edit");
    assert_eq!(text_of(&app, "edits"), "1");
    assert_eq!(app.unmounts(), 0);

    app.click_label("hide-toggle").expect("unmount the input");
    assert_eq!(app.node_status(first), NodeStatus::Stale);
    assert_eq!(app.undo_node(first), Err(DispatchError::StaleNode(first)));

    app.click_label("show-toggle").expect("mount a fresh input");
    let second = node(&app, "toggle");
    assert_ne!(first, second, "a remount is a new node identity");
    app.undo_node(second)
        .expect("the new element starts with no history");
    assert_eq!(
        text_of(&app, "edits"),
        "1",
        "a silent undo dispatches no on:input"
    );
}

#[component]
fn HandlerKinds(inputs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let short = signal(String::from("ab"));
    let three = signal(String::from("abc"));
    let upper = signal(String::from("ab"));
    let short_count = inputs.clone();
    let three_count = inputs.clone();
    let upper_count = inputs.clone();

    view! {
        <view>
            <text-input
                aria:label="short"
                value={short}
                on:input={move |value: String| {
                    short_count.set(short_count.get() + 1);
                    short.set(value.chars().take(2).collect());
                }}
            />
            <text-input
                aria:label="three"
                value={three}
                on:input={move |value: String| {
                    three_count.set(three_count.get() + 1);
                    three.set(value.chars().take(2).collect());
                }}
            />
            <text-input
                aria:label="upper"
                value={upper}
                on:input={move |value: String| {
                    upper_count.set(upper_count.get() + 1);
                    upper.set(value.to_uppercase());
                }}
            />
        </view>
    }
}

fn handler_kinds() -> (Runtime, Rc<Cell<u32>>) {
    let inputs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let inputs = inputs.clone();
        move || view! { <HandlerKinds inputs={inputs} /> }
    })
    .expect("mount");
    (app, inputs)
}

#[test]
fn rewritten_values_are_recorded_as_committed() {
    let (mut app, inputs) = handler_kinds();
    let short = node(&app, "short");
    app.set_caret_node(short, 2).expect("caret");
    app.insert_text_node(short, "XYZ")
        .expect("the handler truncates to the current value");
    assert_eq!(value(&app, "short"), "ab");
    assert_eq!(inputs.get(), 1);
    app.undo_node(short)
        .expect("before and after values are equal");
    assert_eq!(inputs.get(), 1, "no entry was recorded");
    assert_eq!(value(&app, "short"), "ab");

    let three = node(&app, "three");
    app.set_caret_node(three, 3).expect("caret");
    app.insert_text_node(three, "Z")
        .expect("the handler commits a shorter value");
    assert_eq!(value(&app, "three"), "ab");
    assert_eq!(inputs.get(), 2);
    app.undo_node(three)
        .expect("the committed value differs from the pre-edit value");
    assert_eq!(inputs.get(), 3, "undo dispatches exactly once");
    assert_eq!(
        value(&app, "three"),
        "ab",
        "a truncating handler keeps model authority during undo"
    );
    app.redo_node(three).expect("redo");
    assert_eq!(inputs.get(), 4);
    assert_eq!(value(&app, "three"), "ab");

    let upper = node(&app, "upper");
    app.set_caret_node(upper, 2).expect("caret");
    app.insert_text_node(upper, "c").expect("uppercase edit");
    assert_eq!(value(&app, "upper"), "ABC");
    assert_eq!(inputs.get(), 5);
    app.undo_node(upper).expect("undo the committed value");
    assert_eq!(
        value(&app, "upper"),
        "AB",
        "exact restoration is only promised for identity handlers"
    );
    assert_eq!(inputs.get(), 6);
    app.redo_node(upper).expect("redo the committed value");
    assert_eq!(value(&app, "upper"), "ABC");
    assert_eq!(inputs.get(), 7);
}

#[component]
fn EntryCapEditor(inputs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let draft = signal(String::new());
    let count = inputs.clone();

    view! {
        <text-input
            aria:label="cap"
            value={draft}
            on:input={move |value: String| {
                count.set(count.get() + 1);
                draft.set(value);
            }}
        />
    }
}

#[test]
fn the_entry_cap_evicts_the_oldest_history() {
    let inputs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let inputs = inputs.clone();
        move || view! { <EntryCapEditor inputs={inputs} /> }
    })
    .expect("mount");
    let cap = node(&app, "cap");

    for index in 0..150 {
        // 每次移动 caret 结束连续输入 run，让每个插入成为独立条目。
        app.set_caret_node(cap, index).expect("caret at the end");
        app.insert_text_node(cap, "x").expect("insert at the end");
    }
    assert_eq!(value(&app, "cap").chars().count(), 150);
    assert_eq!(inputs.get(), 150);

    let mut undos = 0;
    let mut last = 150;
    for _ in 0..150 {
        app.undo_node(cap).expect("undo");
        let length = value(&app, "cap").chars().count();
        if length == last {
            break;
        }
        assert_eq!(length + 1, last, "each undo removes exactly one insert");
        last = length;
        undos += 1;
    }
    assert_eq!(undos, 100, "only the newest 100 edits are retained");
    assert_eq!(last, 50);
    let after_undos = inputs.get();
    app.undo_node(cap).expect("the undo stack is exhausted");
    assert_eq!(inputs.get(), after_undos);

    let mut redos = 0;
    let mut last = 50;
    for _ in 0..150 {
        app.redo_node(cap).expect("redo");
        let length = value(&app, "cap").chars().count();
        if length == last {
            break;
        }
        assert_eq!(length, last + 1);
        last = length;
        redos += 1;
    }
    assert_eq!(redos, 100);
    assert_eq!(last, 150);
}

#[component]
fn ByteCapEditor(inputs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let draft = signal(String::new());
    let count = inputs.clone();

    view! {
        <text-input
            aria:label="bytes"
            value={draft}
            on:input={move |value: String| {
                count.set(count.get() + 1);
                draft.set(value);
            }}
        />
    }
}

#[test]
fn the_byte_cap_evicts_oldest_snapshots() {
    let inputs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let inputs = inputs.clone();
        move || view! { <ByteCapEditor inputs={inputs} /> }
    })
    .expect("mount");
    let bytes = node(&app, "bytes");

    let block = "a".repeat(40 * 1024);
    for _ in 0..3 {
        app.insert_text_node(bytes, &block).expect("append a block");
    }
    assert_eq!(value(&app, "bytes").len(), 120 * 1024);
    assert_eq!(inputs.get(), 3);

    app.undo_node(bytes)
        .expect("the newest snapshot is still within the byte cap");
    assert_eq!(
        value(&app, "bytes").len(),
        80 * 1024,
        "older snapshots were evicted"
    );
    let after_undo = inputs.get();
    app.undo_node(bytes).expect("the byte cap left one entry");
    assert_eq!(inputs.get(), after_undo);

    app.redo_node(bytes).expect("redo the retained entry");
    assert_eq!(value(&app, "bytes").len(), 120 * 1024);
    app.undo_node(bytes)
        .expect("undo after redo must keep the same entry undoable");
    assert_eq!(
        value(&app, "bytes").len(),
        80 * 1024,
        "moving an entry between stacks must release its byte budget"
    );

    app.insert_text_node(bytes, "b").expect("append a new edit");
    assert_eq!(value(&app, "bytes").len(), 80 * 1024 + 1);
    app.undo_node(bytes)
        .expect("a new edit after the cycle must still be undoable");
    assert_eq!(value(&app, "bytes").len(), 80 * 1024);
}

#[test]
fn repeated_undo_redo_cycles_do_not_inflate_the_byte_budget() {
    let (mut app, _inputs, editor) = editor();
    let block = "x".repeat(2_000);
    app.insert_text_node(editor, &block)
        .expect("insert a block");

    for _ in 0..200 {
        app.undo_node(editor).expect("undo");
        app.redo_node(editor).expect("redo");
    }

    app.undo_node(editor)
        .expect("the live entry must survive repeated cycles");
    assert_eq!(
        value(&app, "editor"),
        "abcd",
        "byte accounting must not evict a live entry after cycles"
    );
}

#[test]
fn undo_rejects_a_window_awaiting_close_confirmation() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm")
                            .expect("show the confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! {
                    <text-input
                        aria:label="draft"
                        value={once(String::from("abcd"))}
                        on:input={move |_value: String| {}}
                    />
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |window| {
                window
                    .close_request()
                    .expect("read the pending request")
                    .expect("a pending request exists");
                view! { <view /> }
            },
        )?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    let draft = app
        .presentation_of(main)
        .expect("snapshot")
        .find_label("draft")
        .expect("draft")
        .id();
    app.request_close(main).expect("begin the close epoch");
    assert_eq!(app.undo_node(draft), Err(DispatchError::Suspended(draft)));
}

#[test]
fn rejecting_or_panicking_undo_keeps_the_history_and_the_committed_value() {
    #[component]
    fn GuardedCancellation(reject: Rc<Cell<bool>>, boom: Rc<Cell<bool>>) -> MountResult<MountPlan> {
        let draft = signal(String::from("ab"));
        view! {
            <text-input
                aria:label="guarded"
                value={draft}
                on:input={move |value: String| -> Result<(), HandlerError> {
                    if reject.get() {
                        return Err(HandlerError::new("undo refused"));
                    }
                    if boom.get() {
                        panic!("undo boom");
                    }
                    draft.set(value);
                    Ok(())
                }}
            />
        }
    }

    let reject = Rc::new(Cell::new(false));
    let boom = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let reject = reject.clone();
        let boom = boom.clone();
        move || view! { <GuardedCancellation reject={reject} boom={boom} /> }
    })
    .expect("mount");
    let editor = node(&app, "guarded");
    app.focus("guarded").expect("focus the editor");
    app.set_caret_node(editor, 2).expect("caret at the end");
    app.insert_text_node(editor, "c").expect("type c");
    app.insert_text_node(editor, "d").expect("type d");
    assert_eq!(value(&app, "guarded"), "abcd");

    reject.set(true);
    let report = app.undo_node(editor).expect("the refusal is contained");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerFailed(error)] if error.message() == "undo refused"
    ));
    assert!(
        !report.changed(),
        "a refusal that writes nothing and restores the frame reports no change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a fully restored rejection requests no reveal"
    );
    assert_eq!(value(&app, "guarded"), "abcd", "the undo did not commit");
    reject.set(false);
    let report = app
        .undo_node(editor)
        .expect("the preserved history still undoes");
    assert!(
        report.is_ok(),
        "unexpected second undo: {:?}",
        report.errors()
    );
    assert_eq!(value(&app, "guarded"), "ab");

    boom.set(true);
    let report = app.redo_node(editor).expect("the panic is contained");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "undo boom"
    ));
    assert!(
        !report.changed(),
        "a panicking reducer that writes nothing restores the frame"
    );
    assert!(!report.reveal().needs_reveal());
    assert_eq!(value(&app, "guarded"), "ab", "the redo did not commit");
    boom.set(false);
    app.redo_node(editor)
        .expect("the preserved redo still applies");
    assert_eq!(value(&app, "guarded"), "abcd");
}

/// 撤销/重做的 handler 可以先写绑定再返回 `Err`/panic；收尾把它提交进
/// 呈现时 changed/reveal 必须报告，即使本地派发已经恢复到 turn 前。
#[component]
fn HistoryFailureWriter(mode: Rc<Cell<u8>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("ab"));
    let status = signal(String::from("idle"));
    let shown = memo(move || status.get());
    view! {
        <view>
            <text aria:label="status">{shown}</text>
            <text-input
                aria:label="guarded-write"
                value={draft}
                on:input={move |value: String| -> Result<(), HandlerError> {
                    match mode.get() {
                        1 => {
                            draft.set(value);
                            panic!("write then panic");
                        }
                        2 => {
                            status.set(String::from("failed"));
                            Err(HandlerError::new("status refused"))
                        }
                        3 => {
                            draft.set(value);
                            Err(HandlerError::new("write refused"))
                        }
                        _ => {
                            draft.set(value);
                            Ok(())
                        }
                    }
                }}
            />
        </view>
    }
}

fn history_failure_app(mode: &Rc<Cell<u8>>) -> (Runtime, NodeId) {
    let mut app = Runtime::with_clock(FakeClock::new());
    let cell = mode.clone();
    app.mount(move || view! { <HistoryFailureWriter mode={cell} /> })
        .expect("mount");
    let editor = node(&app, "guarded-write");
    mode.set(0);
    app.focus("guarded-write").expect("focus the input");
    app.set_caret_node(editor, 2).expect("caret at the end");
    app.insert_text_node(editor, "c").expect("type c");
    app.insert_text_node(editor, "d").expect("type d");
    assert_eq!(value(&app, "guarded-write"), "abcd");
    (app, editor)
}

#[test]
fn an_undo_handler_write_before_its_error_reports_the_committed_frame() {
    let mode = Rc::new(Cell::new(3_u8));
    let (mut app, editor) = history_failure_app(&mode);
    mode.set(3);

    let report = app.undo_node(editor).expect("the refusal is contained");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerFailed(error)] if error.message() == "write refused"
    ));
    assert!(
        report.changed(),
        "the binding write before the Err committed the undo target"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed frame moved the caret with the text"
    );
    assert_eq!(value(&app, "guarded-write"), "ab");
}

#[test]
fn an_undo_handler_panic_after_a_write_reports_the_committed_frame() {
    let mode = Rc::new(Cell::new(1_u8));
    let (mut app, editor) = history_failure_app(&mode);
    mode.set(1);

    let report = app.undo_node(editor).expect("the panic is contained");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "write then panic"
    ));
    assert!(
        report.changed(),
        "the binding write before the panic committed the undo target"
    );
    assert_eq!(value(&app, "guarded-write"), "ab");
}

#[test]
fn a_redo_handler_write_before_its_error_reports_the_committed_frame() {
    let mode = Rc::new(Cell::new(0_u8));
    let (mut app, editor) = history_failure_app(&mode);
    app.undo_node(editor).expect("undo to abc");
    assert_eq!(value(&app, "guarded-write"), "ab");

    mode.set(3);
    let report = app.redo_node(editor).expect("the refusal is contained");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerFailed(error)] if error.message() == "write refused"
    ));
    assert!(
        report.changed(),
        "the binding write before the Err committed the redo target"
    );
    assert_eq!(value(&app, "guarded-write"), "abcd");
}

#[test]
fn an_undo_handler_status_write_before_its_error_reports_the_visible_write() {
    let mode = Rc::new(Cell::new(2_u8));
    let (mut app, editor) = history_failure_app(&mode);
    mode.set(2);

    let report = app.undo_node(editor).expect("the refusal is contained");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerFailed(error)] if error.message() == "status refused"
    ));
    assert!(
        report.changed(),
        "the status write committed visible presentation even though the undo was refused"
    );
    assert_eq!(app.texts(), ["failed"]);
    assert_eq!(
        value(&app, "guarded-write"),
        "abcd",
        "the refused undo keeps the committed input text"
    );
}

/// 一次性的 Memo 阶段写故障：撤销/重做的 handler 先写绑定，再读取一个在
/// 计算里写信号的 memo。收尾在值阶段之前停住，什么都不提交。
#[component]
fn HistoryFault(mode: Rc<Cell<u8>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("ab"));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="history-fault"
            value={draft}
            on:input={move |value: String| {
                draft.set(value);
                if mode.get() == 1 {
                    let _ = lazy.get();
                }
            }}
        />
    }
}

fn history_fault_app(mode: &Rc<Cell<u8>>) -> (Runtime, NodeId) {
    let mut app = Runtime::with_clock(FakeClock::new());
    let cell = mode.clone();
    app.mount(move || view! { <HistoryFault mode={cell} /> })
        .expect("mount");
    let editor = node(&app, "history-fault");
    app.focus("history-fault").expect("focus the editor");
    app.set_caret_node(editor, 2).expect("caret at the end");
    app.insert_text_node(editor, "X").expect("type X");
    app.insert_text_node(editor, "YY")
        .expect("insert YY as its own step");
    assert_eq!(value(&app, "history-fault"), "abXYY");
    (app, editor)
}

#[test]
fn a_failed_undo_keeps_the_entry_for_the_next_undo() {
    let mode = Rc::new(Cell::new(0_u8));
    let (mut app, editor) = history_fault_app(&mode);
    let committed = edit_state(&app, "history-fault");
    assert_eq!(committed, (5, 5, None, None));

    mode.set(1);
    let report = app.undo_node(editor).expect("the fault is contained");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the handler's Memo fault is the turn's typed error"
    );
    assert!(
        !report.changed(),
        "an undo whose finalize never commits publishes no change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the unpublished undo requests no reveal"
    );
    assert_eq!(
        value(&app, "history-fault"),
        "abXYY",
        "the failed undo leaves the committed text in place"
    );
    assert_eq!(
        edit_state(&app, "history-fault"),
        committed,
        "the local frame returns to the turn start"
    );

    // 失败的一步仍留在撤销栈顶：下一次撤销必须落在仍已提交的 "abX"，
    // 不能跳过它直接回到 "ab"。
    mode.set(0);
    app.undo_node(editor)
        .expect("the preserved undo entry applies");
    assert_eq!(value(&app, "history-fault"), "abX");
    app.undo_node(editor)
        .expect("the older entry still applies");
    assert_eq!(value(&app, "history-fault"), "ab");
}

#[test]
fn a_failed_redo_keeps_the_entry_for_the_next_redo() {
    let mode = Rc::new(Cell::new(0_u8));
    let (mut app, editor) = history_fault_app(&mode);
    app.undo_node(editor).expect("undo YY");
    app.undo_node(editor).expect("undo X");
    assert_eq!(value(&app, "history-fault"), "ab");

    mode.set(1);
    let report = app.redo_node(editor).expect("the fault is contained");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the handler's Memo fault is the turn's typed error"
    );
    assert!(
        !report.changed(),
        "a redo whose finalize never commits publishes no change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the unpublished redo requests no reveal"
    );
    assert_eq!(value(&app, "history-fault"), "ab");

    // 失败的一步仍留在重做栈顶：下一次重做必须恢复 "abX"，而不是跳过
    // 它直接恢复更新的一步。
    mode.set(0);
    app.redo_node(editor)
        .expect("the preserved redo entry applies");
    assert_eq!(value(&app, "history-fault"), "abX");
    app.redo_node(editor)
        .expect("the newer entry still applies");
    assert_eq!(value(&app, "history-fault"), "abXYY");
}

/// 撤销/重做的 handler 在故障模式下只读故障 memo、不写模型：收尾在刷新
/// 之前停住，本地目标值恢复到 turn 前，模型保持已提交值。
#[component]
fn HistoryFaultNoWrite(mode: Rc<Cell<u8>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("ab"));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="history-idle"
            value={draft}
            on:input={move |value: String| match mode.get() {
                0 => draft.set(value),
                1 => {
                    let _ = lazy.get();
                }
                _ => {}
            }}
        />
    }
}

#[test]
fn an_empty_click_after_a_failed_undo_reports_no_change() {
    let mode = Rc::new(Cell::new(0_u8));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let mode = mode.clone();
        move || view! { <HistoryFaultNoWrite mode={mode.clone()} /> }
    })
    .expect("mount");
    let editor = node(&app, "history-idle");
    app.focus("history-idle").expect("focus the editor");
    app.set_caret_node(editor, 2).expect("caret at the end");
    app.insert_text_node(editor, "X").expect("type X");
    assert_eq!(value(&app, "history-idle"), "abX");

    mode.set(1);
    let failed = app.undo_node(editor).expect("the fault is contained");
    assert!(
        !failed.changed(),
        "the unpublished undo publishes no change"
    );
    assert_eq!(
        value(&app, "history-idle"),
        "abX",
        "the failed undo restores the committed frame"
    );

    // 失败的撤销已经回到已提交帧：树级脏标记也必须回滚。已提交影子相同
    // 使等值提交不谎报 changed，但会推进 revision；空的 click 必须连
    // revision 都不推进。
    let revision = app.presentation_revision();
    let report = app
        .dispatch_intent(Intent::click(editor))
        .expect("an empty click");
    assert!(
        !report.changed(),
        "an empty click after a failed undo commits no identical frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the empty click requests no reveal"
    );
    assert_eq!(
        app.presentation_revision(),
        revision,
        "an empty click after a failed undo commits no identical revision"
    );
    assert_eq!(value(&app, "history-idle"), "abX");
}

/// 同一棵树里两个文本输入：`history-b` 的编辑在 handler 读到 Memo 阶段
/// 故障后保留在本地，已提交帧停在旧文本。撤销/重做落在兄弟输入上，收尾
/// flush 在同一个提交里发布保留帧；changed 与已提交 caret 显露必须报告
/// 被处理元素之外的变化。
///
/// `mode` 选择两个各自只故障一次的 memo：每次失败的编辑都必须读到新的
/// memo，否则第二次读取会命中已计算的值而不留下故障。
#[component]
fn KeptHistorySibling(mode: Rc<Cell<u8>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy_one = memo(move || {
        sink.set(1);
        1_i32
    });
    let lazy_two = memo(move || {
        sink.set(1);
        2_i32
    });
    view! {
        <view>
            <text-input
                aria:label="history-a"
                on:input={move |_next: String| {}}
            />
            <text-input
                aria:label="history-b"
                on:input={move |_next: String| match mode.get() {
                    1 => {
                        let _ = lazy_one.get();
                    }
                    2 => {
                        let _ = lazy_two.get();
                    }
                    _ => {}
                }}
            />
        </view>
    }
}

#[test]
fn undo_and_redo_report_kept_sibling_frames_their_flush_publishes() {
    let mode = Rc::new(Cell::new(0_u8));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let mode = mode.clone();
        move || view! { <KeptHistorySibling mode={mode.clone()} /> }
    })
    .expect("mount");
    let history = node(&app, "history-a");
    let kept = node(&app, "history-b");
    app.type_text_node(history, "cd")
        .expect("type the undo step");
    app.focus("history-b").expect("focus the kept input");
    app.type_text_node(kept, "ab").expect("type the base text");
    assert_eq!(app.caret("history-b"), Some(2));
    // 在失败的编辑之前固定已提交快照；失败的 turn 不推进 revision。
    assert_eq!(value(&app, "history-b"), "ab");

    mode.set(1);
    let failed = app
        .type_text_node(kept, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed edit publishes no frame");
    assert_eq!(value(&app, "history-b"), "ab");
    assert_eq!(app.caret("history-b"), Some(3));

    mode.set(0);
    let undo = app.undo_node(history).expect("the undo applies");
    assert!(
        undo.changed(),
        "the undo's flush publishes the kept sibling frame"
    );
    assert!(
        undo.reveal().caret_changed(),
        "the focused sibling's committed caret moved from 2 to 3"
    );
    assert_eq!(value(&app, "history-a"), "");
    assert_eq!(value(&app, "history-b"), "abX");

    // 再制造一次未发布的编辑，让重做成为发布它的那次提交；第二次故障
    // 必须来自新的 memo，已计算的 memo 不会再写信号。
    mode.set(2);
    let failed = app
        .type_text_node(kept, "Y")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed());
    assert_eq!(value(&app, "history-b"), "abX");
    assert_eq!(app.caret("history-b"), Some(4));

    mode.set(0);
    let redo = app.redo_node(history).expect("the redo applies");
    assert!(
        redo.changed(),
        "the redo's flush publishes the newly kept sibling frame"
    );
    assert!(
        redo.reveal().caret_changed(),
        "the committed caret moved from 3 to 4"
    );
    assert_eq!(value(&app, "history-a"), "cd");
    assert_eq!(value(&app, "history-b"), "abXY");
}
