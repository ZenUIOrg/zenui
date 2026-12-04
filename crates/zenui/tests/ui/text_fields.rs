//! `TextField`、`PasswordInput`、`NumberInput` 与 `Field` 的公共入口矩阵。
//!
//! 这些用例只经 facade 的 `zenui::ui` 挂载组件，用运行时公开的编辑原语
//! 注入文本、组合与按键，再读取同一份已提交快照。辅助功能树与场景几何
//! 由 `zenui-test` 的宿主用例覆盖；这里断言组件拥有的关系、状态、值与
//! 回调契约。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::{NodeId, PresentationSnapshot, SnapshotElement, SnapshotState};
use zenui::style::vocabulary::Role;
use zenui::ui::behavior::locale::{Locale, LocaleProvider};
use zenui::ui::{
    Field, FieldContext, FieldOptions, NumberInput, NumberInputInitial, NumberInputOptions,
    PasswordInput, TextField, TextFieldOptions, TextFieldValue,
};

fn snapshot(runtime: &Runtime) -> PresentationSnapshot {
    runtime.presentation().expect("snapshot")
}

fn elements_with_tag<'a>(
    snapshot: &'a PresentationSnapshot,
    tag: &'static str,
) -> Vec<&'a SnapshotElement> {
    snapshot
        .elements()
        .filter(|element| element.tag() == tag)
        .collect()
}

fn only_input(snapshot: &PresentationSnapshot) -> NodeId {
    let inputs = elements_with_tag(snapshot, "text-input");
    assert_eq!(inputs.len(), 1, "exactly one text input");
    inputs[0].id()
}

fn node_text(snapshot: &PresentationSnapshot, node: NodeId) -> String {
    snapshot.node(node).expect("node").text()
}

fn relation_text(
    snapshot: &PresentationSnapshot,
    node: NodeId,
    relation: fn(&zenui::presentation::SnapshotRelations) -> Option<NodeId>,
) -> Option<String> {
    let target = snapshot
        .node(node)
        .expect("control")
        .semantics()
        .relations()
        .and_then(relation)?;
    Some(node_text(snapshot, target))
}

fn labelled_by_text(snapshot: &PresentationSnapshot, node: NodeId) -> Option<String> {
    relation_text(snapshot, node, |relations| relations.labelled_by())
}

fn described_by_text(snapshot: &PresentationSnapshot, node: NodeId) -> Option<String> {
    relation_text(snapshot, node, |relations| relations.described_by())
}

fn state(snapshot: &PresentationSnapshot, node: NodeId, key: SnapshotState) -> Option<bool> {
    snapshot.node(node).expect("node").semantics().state(key)
}

fn value_of(snapshot: &PresentationSnapshot, node: NodeId) -> String {
    snapshot
        .node(node)
        .expect("node")
        .text_value()
        .unwrap_or("")
        .to_owned()
}

fn text_of_role(snapshot: &PresentationSnapshot, role: Role) -> Option<String> {
    snapshot
        .elements()
        .find(|element| element.semantics().role() == Some(role))
        .map(|element| node_text(snapshot, element.id()))
}

fn error_text(snapshot: &PresentationSnapshot) -> Option<String> {
    text_of_role(snapshot, Role::Alert).or_else(|| text_of_role(snapshot, Role::Status))
}

fn focus(runtime: &mut Runtime, node: NodeId) {
    runtime.focus_node(node).expect("focus");
}

fn press_enter(runtime: &mut Runtime, node: NodeId) {
    runtime
        .dispatch_intent(Intent::keydown(node, Key::Enter, Modifiers::default()))
        .expect("enter turn");
}

fn key(runtime: &mut Runtime, node: NodeId, key: Key, modifiers: Modifiers) {
    runtime
        .dispatch_intent(Intent::keydown(node, key, modifiers))
        .expect("keydown turn");
}

fn alt_key(runtime: &mut Runtime, node: NodeId, character: char) {
    key(
        runtime,
        node,
        Key::Character(character),
        Modifiers::new(false, false, true, false),
    );
}

fn replace(runtime: &mut Runtime, node: NodeId, text: &str) {
    runtime.select_all_node(node).expect("select all");
    runtime.type_text_node(node, text).expect("type text");
}

fn append(runtime: &mut Runtime, node: NodeId, text: &str) {
    runtime
        .set_caret_node(node, usize::MAX)
        .expect("caret to end");
    runtime.type_text_node(node, text).expect("type text");
}

fn mount_text_field(
    value: TextFieldValue,
    options: TextFieldOptions,
    log: Rc<RefCell<Vec<String>>>,
) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let handler_log = Rc::clone(&log);
            view! {
                <TextField
                    label="Email"
                    value={value}
                    on_input={move |next: String| handler_log.borrow_mut().push(next)}
                    options={options}
                />
            }
        })
        .expect("mount");
    runtime
}

#[test]
fn a_text_field_projects_relations_state_and_placeholder() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_text_field(
        TextFieldValue::Uncontrolled(String::from("draft")),
        TextFieldOptions::new()
            .placeholder("name@example.com")
            .description("We never share it.")
            .required(true)
            .max_length(8),
        Rc::clone(&log),
    );
    let presenting = snapshot(&runtime);
    let input = only_input(&presenting);
    assert_eq!(value_of(&presenting, input), "draft");
    assert_eq!(
        labelled_by_text(&presenting, input).as_deref(),
        Some("Email")
    );
    assert_eq!(
        described_by_text(&presenting, input).as_deref(),
        Some("We never share it.")
    );
    assert_eq!(
        state(&presenting, input, SnapshotState::Required),
        Some(true)
    );
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(false)
    );
    assert_eq!(
        presenting
            .node(input)
            .expect("input")
            .attr("placeholder")
            .and_then(zenui::presentation::SnapshotAttr::as_text),
        Some("name@example.com")
    );
    assert_eq!(
        presenting
            .node(input)
            .expect("input")
            .attr("max-length")
            .and_then(zenui::presentation::SnapshotAttr::as_text),
        Some("8")
    );

    append(&mut runtime, input, "!");
    let presenting = snapshot(&runtime);
    assert_eq!(value_of(&presenting, input), "draft!");
    assert_eq!(*log.borrow(), ["draft!"]);
}

#[test]
fn text_editing_is_capped_by_max_length_and_composes_once() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_text_field(
        TextFieldValue::Uncontrolled(String::new()),
        TextFieldOptions::new().max_length(4),
        Rc::clone(&log),
    );
    let input = only_input(&snapshot(&runtime));
    runtime.type_text_node(input, "abc").expect("type");
    runtime
        .type_text_node(input, "def")
        .expect("type past the cap");
    let presenting = snapshot(&runtime);
    assert_eq!(value_of(&presenting, input), "abcd");
    assert_eq!(*log.borrow(), ["abc", "abcd"], "one callback per edit");

    runtime.replace_text_node(input, "").expect("clear");
    runtime
        .compose_start_node(input)
        .expect("start composition");
    runtime
        .compose_update_node(input, "にほん")
        .expect("update composition");
    runtime
        .compose_commit_node(input, "日本")
        .expect("commit composition");
    let presenting = snapshot(&runtime);
    assert_eq!(value_of(&presenting, input), "日本");
    assert_eq!(
        log.borrow().last().map(String::as_str),
        Some("日本"),
        "the committed composition dispatches one input"
    );
}

#[test]
fn an_uncontrolled_field_keeps_its_own_value() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_text_field(
        TextFieldValue::Uncontrolled(String::from("a")),
        TextFieldOptions::new(),
        Rc::clone(&log),
    );
    let input = only_input(&snapshot(&runtime));
    append(&mut runtime, input, "b");
    assert_eq!(value_of(&snapshot(&runtime), input), "ab");
    assert_eq!(*log.borrow(), ["ab"]);
}

#[test]
fn a_controlled_field_settles_app_writes_and_programmatic_replacements() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let kept_log = Rc::clone(&log);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let draft = signal(String::from("a"));
            let log = Rc::clone(&kept_log);
            view! {
                <view>
                    <TextField
                        label="Email"
                        value={draft}
                        on_input={move |next: String| {
                            log.borrow_mut().push(next.clone());
                            draft.set(next);
                        }}
                        options={TextFieldOptions::new()}
                    />
                    <button aria:label="external" on:click={move |_| {
                        draft.set(String::from("external"));
                    }}>"External"</button>
                </view>
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    append(&mut runtime, input, "b");
    assert_eq!(value_of(&snapshot(&runtime), input), "ab");
    assert_eq!(*log.borrow(), ["ab"]);

    // 应用在回调之外整体替换模型：编辑器收敛到新值，不产生 on_input。
    runtime.click_label("external").expect("external write");
    assert_eq!(value_of(&snapshot(&runtime), input), "external");
    assert_eq!(*log.borrow(), ["ab"], "external writes are not proposals");
}

#[test]
fn a_normalizing_controlled_handler_settles_to_the_model_value() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let draft = signal(String::new());
            view! {
                <TextField
                    label="Code"
                    value={draft}
                    on_input={move |next: String| draft.set(next.to_uppercase())}
                    options={TextFieldOptions::new()}
                />
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    append(&mut runtime, input, "ab");
    assert_eq!(value_of(&snapshot(&runtime), input), "AB");
}

#[test]
fn an_ignored_controlled_proposal_waits_for_the_next_external_value() {
    let calls = Rc::new(Cell::new(0));
    let kept_calls = Rc::clone(&calls);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let draft = signal(String::from("a"));
            let calls = Rc::clone(&kept_calls);
            view! {
                <view>
                    <TextField
                        label="Email"
                        value={draft}
                        on_input={move |_next: String| calls.set(calls.get() + 1)}
                        options={TextFieldOptions::new()}
                    />
                    <button aria:label="external" on:click={move |_| {
                        draft.set(String::from("zzz"));
                    }}>"External"</button>
                </view>
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    append(&mut runtime, input, "b");
    assert_eq!(calls.get(), 1, "the proposal is emitted exactly once");
    assert_eq!(
        value_of(&snapshot(&runtime), input),
        "ab",
        "an unsettled local edit keeps its text until the model answers"
    );
    runtime
        .click_label("external")
        .expect("external replacement");
    assert_eq!(value_of(&snapshot(&runtime), input), "zzz");
    assert_eq!(calls.get(), 1, "no second callback for the same edit");
}

#[test]
fn read_only_allows_navigation_but_never_edits() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_text_field(
        TextFieldValue::Uncontrolled(String::from("locked")),
        TextFieldOptions::new().read_only(true),
        Rc::clone(&log),
    );
    let input = only_input(&snapshot(&runtime));
    assert_eq!(
        state(&snapshot(&runtime), input, SnapshotState::ReadOnly),
        Some(true)
    );
    focus(&mut runtime, input);
    assert!(runtime.type_text_node(input, "x").is_err());
    key(&mut runtime, input, Key::ArrowLeft, Modifiers::default());
    assert_eq!(value_of(&snapshot(&runtime), input), "locked");
    assert!(log.borrow().is_empty());
}

#[test]
fn disabled_inputs_are_not_focusable_and_reject_edits() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_text_field(
        TextFieldValue::Uncontrolled(String::from("frozen")),
        TextFieldOptions::new().disabled(true),
        Rc::clone(&log),
    );
    let input = only_input(&snapshot(&runtime));
    assert_eq!(
        snapshot(&runtime)
            .node(input)
            .expect("input")
            .attr("disabled")
            .and_then(zenui::presentation::SnapshotAttr::as_bool),
        Some(true)
    );
    assert!(runtime.focus_node(input).is_err());
    assert!(runtime.type_text_node(input, "x").is_err());
    assert_eq!(value_of(&snapshot(&runtime), input), "frozen");
    assert!(log.borrow().is_empty());
}

#[test]
fn invalid_state_displays_the_error_and_a_submit_attempt_reveals_required_errors() {
    let submits = Rc::new(Cell::new(0));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let kept_submits = Rc::clone(&submits);
    runtime
        .mount(move || {
            let submits = Rc::clone(&kept_submits);
            view! {
                <TextField
                    label="Email"
                    value={TextFieldValue::Uncontrolled(String::new())}
                    on_input={|_next: String| {}}
                    options={TextFieldOptions::new()
                        .required(true)
                        .error("Enter an email address")
                        .on_submit(move || submits.set(submits.get() + 1))}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let input = only_input(&presenting);
    assert_eq!(error_text(&presenting), None, "no error before an attempt");
    focus(&mut runtime, input);
    press_enter(&mut runtime, input);
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(true)
    );
    assert_eq!(
        error_text(&presenting).as_deref(),
        Some("Enter an email address")
    );
    assert_eq!(submits.get(), 0, "the invalid submit is rejected");

    runtime.type_text_node(input, "a@b").expect("type");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(false)
    );
    assert_eq!(error_text(&presenting), None, "the error region unmounts");
    press_enter(&mut runtime, input);
    assert_eq!(submits.get(), 1, "the valid submit runs once");
}

#[test]
fn an_app_reported_invalid_value_shows_the_error_without_a_submit() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let invalid = signal(false);
            view! {
                <view>
                    <TextField
                        label="Email"
                        value={TextFieldValue::Uncontrolled(String::from("a"))}
                        on_input={|_next: String| {}}
                        options={TextFieldOptions::new()
                            .invalid(invalid)
                            .error("Already registered")}
                    />
                    <button aria:label="mark-invalid" on:click={move |_| invalid.set(true)}>
                        "Invalid"
                    </button>
                    <button aria:label="mark-valid" on:click={move |_| invalid.set(false)}>
                        "Valid"
                    </button>
                </view>
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    assert_eq!(error_text(&snapshot(&runtime)), None);
    runtime.click_label("mark-invalid").expect("mark invalid");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(true)
    );
    assert_eq!(
        error_text(&presenting).as_deref(),
        Some("Already registered")
    );
    runtime.click_label("mark-valid").expect("clear validity");
    assert_eq!(error_text(&snapshot(&runtime)), None);
}

#[test]
fn the_label_access_key_focuses_the_control() {
    let mut runtime = mount_text_field(
        TextFieldValue::Uncontrolled(String::new()),
        TextFieldOptions::new().access_key('e'),
        Rc::new(RefCell::new(Vec::new())),
    );
    let input = only_input(&snapshot(&runtime));
    let label = snapshot(&runtime)
        .node(input)
        .expect("input")
        .semantics()
        .relations()
        .and_then(|relations| relations.labelled_by())
        .expect("label relation");
    alt_key(&mut runtime, input, 'e');
    assert_eq!(
        snapshot(&runtime).focus(),
        Some(input),
        "the mnemonic click path focuses the control"
    );
    runtime
        .focus_node(input)
        .expect("blur by focusing elsewhere");
    runtime.activate_node(label).expect("click the label");
    assert_eq!(
        snapshot(&runtime).focus(),
        Some(input),
        "a label click uses the same focus path"
    );
}

#[test]
fn word_navigation_and_the_builtin_menu_come_from_the_editor() {
    let mut runtime = mount_text_field(
        TextFieldValue::Uncontrolled(String::from("hello world")),
        TextFieldOptions::new(),
        Rc::new(RefCell::new(Vec::new())),
    );
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    runtime.set_caret_node(input, 0).expect("caret to start");
    runtime
        .dispatch_intent(Intent::keydown_with_hint(
            input,
            Key::ArrowRight,
            Code::Other(0),
            Modifiers::new(false, true, false, false),
            false,
            TextKeyHint::new(Some(6), None),
        ))
        .expect("ctrl+right");
    let presenting = snapshot(&runtime);
    assert_eq!(
        presenting
            .node(input)
            .expect("input")
            .edit()
            .expect("edit")
            .caret(),
        6,
        "the host's word boundary moves the shared editor caret"
    );

    let menu = runtime.text_menu(input).expect("built-in text menu");
    let ids: Vec<&str> = menu
        .items()
        .iter()
        .filter_map(zenui::MenuItem::command_id)
        .collect();
    for id in [
        "zenui.text.undo",
        "zenui.text.redo",
        "zenui.text.cut",
        "zenui.text.copy",
        "zenui.text.paste",
        "zenui.text.select-all",
    ] {
        assert!(ids.contains(&id), "missing `{id}` in {ids:?}");
    }
}

#[test]
fn a_password_field_masks_accessibility_text_but_keeps_the_plain_value() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let kept_log = Rc::clone(&log);
    runtime
        .mount(move || {
            let log = Rc::clone(&kept_log);
            view! {
                <PasswordInput
                    label="Password"
                    value={TextFieldValue::Uncontrolled(String::new())}
                    on_input={move |next: String| log.borrow_mut().push(next)}
                    options={TextFieldOptions::new()}
                />
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    runtime.type_text_node(input, "s3cret").expect("type");
    let presenting = snapshot(&runtime);
    assert_eq!(
        value_of(&presenting, input),
        "s3cret",
        "the committed value is plain"
    );
    assert_eq!(
        presenting
            .node(input)
            .expect("input")
            .attr("password")
            .and_then(zenui::presentation::SnapshotAttr::as_bool),
        Some(true)
    );
    assert_eq!(*log.borrow(), ["s3cret"]);
}

fn mount_number(
    initial: Option<f64>,
    options: NumberInputOptions,
    changes: Rc<RefCell<Vec<Option<f64>>>>,
) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let changes = Rc::clone(&changes);
            view! {
                <view>
                    <NumberInput
                        label="Quantity"
                        value={initial}
                        on_change={move |next: Option<f64>| changes.borrow_mut().push(next)}
                        options={options}
                    />
                    <button aria:label="other">"Other"</button>
                </view>
            }
        })
        .expect("mount");
    runtime
}

fn other_id(runtime: &Runtime) -> NodeId {
    snapshot(runtime)
        .find_label("other")
        .expect("other button")
        .id()
}

#[test]
fn number_steppers_commit_bounded_values() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_number(
        Some(5.0),
        NumberInputOptions::new()
            .min(0.0)
            .max(10.0)
            .step(1.0)
            .page_steps(2),
        Rc::clone(&changes),
    );
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    key(&mut runtime, input, Key::ArrowUp, Modifiers::default());
    assert_eq!(value_of(&snapshot(&runtime), input), "6");
    key(&mut runtime, input, Key::PageDown, Modifiers::default());
    assert_eq!(value_of(&snapshot(&runtime), input), "4");
    key(&mut runtime, input, Key::PageUp, Modifiers::default());
    assert_eq!(value_of(&snapshot(&runtime), input), "6");
    // Ctrl+Arrow 是词级导航，不步进。
    key(
        &mut runtime,
        input,
        Key::ArrowUp,
        Modifiers::new(false, true, false, false),
    );
    assert_eq!(value_of(&snapshot(&runtime), input), "6");
    assert_eq!(*changes.borrow(), [Some(6.0), Some(4.0), Some(6.0)]);
}

#[test]
fn number_commits_clamp_and_reject_invalid_text() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_number(
        Some(5.0),
        NumberInputOptions::new().min(0.0).max(10.0),
        Rc::clone(&changes),
    );
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);

    replace(&mut runtime, input, "abc");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(true),
        "invalid text is visible as invalid state"
    );
    press_enter(&mut runtime, input);
    assert_eq!(
        value_of(&snapshot(&runtime), input),
        "abc",
        "invalid text is kept"
    );
    assert!(changes.borrow().is_empty(), "invalid text never commits");

    replace(&mut runtime, input, "50");
    assert_eq!(
        state(&snapshot(&runtime), input, SnapshotState::Invalid),
        Some(true),
        "out-of-range text is invalid before commit"
    );
    press_enter(&mut runtime, input);
    let presenting = snapshot(&runtime);
    assert_eq!(value_of(&presenting, input), "10", "commit clamps to max");
    assert_eq!(*changes.borrow(), [Some(10.0)]);

    replace(&mut runtime, input, "-4");
    press_enter(&mut runtime, input);
    assert_eq!(value_of(&snapshot(&runtime), input), "0");
    assert_eq!(*changes.borrow(), [Some(10.0), Some(0.0)]);

    replace(&mut runtime, input, "3");
    press_enter(&mut runtime, input);
    assert_eq!(value_of(&snapshot(&runtime), input), "3");
    // 同一数值的重复提交不产生第二次回调。
    press_enter(&mut runtime, input);
    assert_eq!(*changes.borrow(), [Some(10.0), Some(0.0), Some(3.0)]);

    replace(&mut runtime, input, "");
    press_enter(&mut runtime, input);
    assert_eq!(value_of(&snapshot(&runtime), input), "");
    assert_eq!(changes.borrow().last().copied().flatten(), None);
    assert_eq!(*changes.borrow(), [Some(10.0), Some(0.0), Some(3.0), None]);
}

#[test]
fn number_commits_on_blur_and_formats_canonical_decimal() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_number(None, NumberInputOptions::new(), Rc::clone(&changes));
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    replace(&mut runtime, input, "007.50");
    let other = other_id(&runtime);
    focus(&mut runtime, other);
    assert_eq!(value_of(&snapshot(&runtime), input), "7.5");
    assert_eq!(*changes.borrow(), [Some(7.5)]);
}

#[test]
fn number_locale_formatting_and_parsing_follow_the_provider() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let provider = LocaleProvider::new(Locale::ArEg);
    let mut runtime = mount_number(
        Some(1234.5),
        NumberInputOptions::new().locale(provider),
        Rc::clone(&changes),
    );
    let input = only_input(&snapshot(&runtime));
    assert_eq!(value_of(&snapshot(&runtime), input), "١٬٢٣٤٫٥");
    focus(&mut runtime, input);
    replace(&mut runtime, input, "١٢");
    press_enter(&mut runtime, input);
    assert_eq!(value_of(&snapshot(&runtime), input), "١٢");
    assert_eq!(*changes.borrow(), [Some(12.0)]);
    // ASCII 数字不是该 locale 的字形，提交被拒绝。
    replace(&mut runtime, input, "12");
    press_enter(&mut runtime, input);
    assert_eq!(*changes.borrow(), [Some(12.0)]);
}

#[test]
fn decimal_steppers_show_a_clean_decimal() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_number(
        Some(0.2),
        NumberInputOptions::new().step(0.1),
        Rc::clone(&changes),
    );
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    key(&mut runtime, input, Key::ArrowUp, Modifiers::default());
    assert_eq!(value_of(&snapshot(&runtime), input), "0.3");
    assert_eq!(*changes.borrow(), [Some(0.3)]);
}

#[test]
fn a_required_number_field_rejects_an_empty_submit_and_commits_before_submitting() {
    let submits = Rc::new(Cell::new(0));
    let changes = Rc::new(RefCell::new(Vec::new()));
    let kept_submits = Rc::clone(&submits);
    let kept_changes = Rc::clone(&changes);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let changes = Rc::clone(&kept_changes);
            let submits = Rc::clone(&kept_submits);
            view! {
                <NumberInput
                    label="Quantity"
                    value={None}
                    on_change={move |next: Option<f64>| changes.borrow_mut().push(next)}
                    options={NumberInputOptions::new()
                        .required(true)
                        .error("Enter a quantity")
                        .on_submit(move || submits.set(submits.get() + 1))}
                />
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    press_enter(&mut runtime, input);
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(true)
    );
    assert_eq!(error_text(&presenting).as_deref(), Some("Enter a quantity"));
    assert_eq!(submits.get(), 0);
    replace(&mut runtime, input, "5");
    press_enter(&mut runtime, input);
    assert_eq!(submits.get(), 1, "Enter commits the value and then submits");
    assert_eq!(*changes.borrow(), [Some(5.0)]);
}

#[test]
fn number_read_only_and_disabled_never_change() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_number(
        Some(5.0),
        NumberInputOptions::new().read_only(true),
        Rc::clone(&changes),
    );
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    key(&mut runtime, input, Key::ArrowUp, Modifiers::default());
    assert_eq!(value_of(&snapshot(&runtime), input), "5");
    assert!(changes.borrow().is_empty());

    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_number(
        Some(5.0),
        NumberInputOptions::new().disabled(true),
        Rc::clone(&changes),
    );
    let input = only_input(&snapshot(&runtime));
    assert!(runtime.focus_node(input).is_err());
    key(&mut runtime, input, Key::ArrowUp, Modifiers::default());
    assert_eq!(value_of(&snapshot(&runtime), input), "5");
    assert!(changes.borrow().is_empty());
}

#[test]
fn a_field_composes_arbitrary_controls() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let submits = Rc::new(Cell::new(0));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let kept_log = Rc::clone(&log);
    let kept_submits = Rc::clone(&submits);
    runtime
        .mount(move || {
            let log = Rc::clone(&kept_log);
            let submits = Rc::clone(&kept_submits);
            let draft = signal(String::new());
            let filled = memo(move || !draft.get().is_empty());
            view! {
                <Field
                    label="Email"
                    options={FieldOptions::new()
                        .description("We never share it.")
                        .required(true)
                        .filled(filled)
                        .error("Enter an email address")
                        .access_key('e')
                        .on_submit(move || submits.set(submits.get() + 1))}
                    control={move |field: FieldContext| view! {
                        <text-input
                            ref={field.control()}
                            labelled-by={field.label()}
                            described-by={field.description()}
                            required={field.required()}
                            invalid={field.invalid()}
                            read-only={field.read_only()}
                            disabled={field.disabled()}
                            value={draft}
                            on:input={move |next: String| {
                                log.borrow_mut().push(next.clone());
                                draft.set(next);
                            }}
                        />
                    }}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let input = only_input(&presenting);
    assert_eq!(
        labelled_by_text(&presenting, input).as_deref(),
        Some("Email")
    );
    assert_eq!(
        described_by_text(&presenting, input).as_deref(),
        Some("We never share it.")
    );
    assert_eq!(
        state(&presenting, input, SnapshotState::Required),
        Some(true)
    );

    focus(&mut runtime, input);
    press_enter(&mut runtime, input);
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(true)
    );
    assert_eq!(
        error_text(&presenting).as_deref(),
        Some("Enter an email address")
    );
    assert_eq!(submits.get(), 0);
    runtime.type_text_node(input, "a@b").expect("type");
    press_enter(&mut runtime, input);
    assert_eq!(submits.get(), 1);
}

#[test]
fn a_polite_error_uses_the_status_live_region_and_disabled_hides_it() {
    use zenui::ui::behavior::field::FieldPoliteness;

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let disabled = signal(false);
            view! {
                <view>
                    <TextField
                        label="Email"
                        value={TextFieldValue::Uncontrolled(String::from("a"))}
                        on_input={|_next: String| {}}
                        options={TextFieldOptions::new()
                            .invalid(true)
                            .disabled(disabled)
                            .error("Already registered")
                            .error_politeness(FieldPoliteness::Polite)}
                    />
                    <button aria:label="disable" on:click={move |_| disabled.set(true)}>
                        "Disable"
                    </button>
                </view>
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    let presenting = snapshot(&runtime);
    assert_eq!(
        text_of_role(&presenting, Role::Status).as_deref(),
        Some("Already registered"),
        "polite errors use the status region"
    );
    assert_eq!(text_of_role(&presenting, Role::Alert), None);
    runtime.click_label("disable").expect("disable the field");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(false),
        "a disabled field is temporarily valid"
    );
    assert_eq!(error_text(&presenting), None, "the error region unmounts");
}

#[test]
fn a_disabled_field_never_activates_its_access_key() {
    let mut runtime = mount_text_field(
        TextFieldValue::Uncontrolled(String::new()),
        TextFieldOptions::new().disabled(true).access_key('e'),
        Rc::new(RefCell::new(Vec::new())),
    );
    let input = only_input(&snapshot(&runtime));
    alt_key(&mut runtime, input, 'e');
    assert_eq!(
        snapshot(&runtime).focus(),
        None,
        "a disabled field stays unfocused"
    );
}

#[test]
fn a_number_input_accepts_a_bare_none_initial() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <NumberInput
                    label="Quantity"
                    value={None}
                    on_change={|_value: Option<f64>| {}}
                    options={NumberInputOptions::new()}
                />
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    assert_eq!(value_of(&snapshot(&runtime), input), "");
}

#[test]
fn number_edge_options_do_not_step_or_emit() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_number(
        Some(5.0),
        NumberInputOptions::new()
            .min(5.0)
            .max(5.0)
            .step(0.5)
            .page_steps(0),
        Rc::clone(&changes),
    );
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    key(&mut runtime, input, Key::ArrowUp, Modifiers::default());
    key(&mut runtime, input, Key::PageDown, Modifiers::default());
    assert_eq!(
        value_of(&snapshot(&runtime), input),
        "5",
        "the degenerate range clamps"
    );
    assert!(changes.borrow().is_empty(), "no value change, no callback");

    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_number(
        Some(1.0),
        NumberInputOptions::new().step(0.5),
        Rc::clone(&changes),
    );
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    key(&mut runtime, input, Key::ArrowUp, Modifiers::default());
    assert_eq!(value_of(&snapshot(&runtime), input), "1.5");
    assert_eq!(*changes.borrow(), [Some(1.5)]);
}

#[test]
fn an_unbounded_step_overflow_is_a_no_op() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_number(
        Some(f64::MAX),
        NumberInputOptions::new().step(f64::MAX),
        Rc::clone(&changes),
    );
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    let before = value_of(&snapshot(&runtime), input);
    key(&mut runtime, input, Key::ArrowUp, Modifiers::default());
    assert_eq!(value_of(&snapshot(&runtime), input), before);
    assert!(changes.borrow().is_empty());
}

#[test]
fn a_field_propagates_read_only_and_disabled_to_arbitrary_controls() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Field
                    label="Locked"
                    options={FieldOptions::new().read_only(true).disabled(true)}
                    control={|field: FieldContext| view! {
                        <text-input
                            ref={field.control()}
                            labelled-by={field.label()}
                            described-by={field.description()}
                            required={field.required()}
                            invalid={field.invalid()}
                            read-only={field.read_only()}
                            disabled={field.disabled()}
                        />
                    }}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let input = only_input(&presenting);
    assert_eq!(
        state(&presenting, input, SnapshotState::ReadOnly),
        Some(true)
    );
    assert_eq!(
        presenting
            .node(input)
            .expect("input")
            .attr("disabled")
            .and_then(zenui::presentation::SnapshotAttr::as_bool),
        Some(true)
    );
    assert!(runtime.focus_node(input).is_err());
    assert!(runtime.type_text_node(input, "x").is_err());
}

#[test]
fn a_field_without_a_label_publishes_no_name_relation() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Field
                    label="   "
                    options={FieldOptions::new().description("Filter the list.")}
                    control={|field: FieldContext| view! {
                        <text-input
                            ref={field.control()}
                            labelled-by={field.label()}
                            described-by={field.description()}
                            required={field.required()}
                            invalid={field.invalid()}
                            read-only={field.read_only()}
                            disabled={field.disabled()}
                        />
                    }}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let input = only_input(&presenting);
    assert_eq!(
        presenting
            .node(input)
            .expect("input")
            .semantics()
            .relations()
            .and_then(|relations| relations.labelled_by()),
        None,
        "an unmounted label target publishes no name relation"
    );
    assert_eq!(
        described_by_text(&presenting, input).as_deref(),
        Some("Filter the list.")
    );
}

#[test]
fn text_field_mount_rejects_blank_labels_and_whitespace_mnemonics() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <TextField
                    label=" "
                    value={TextFieldValue::Uncontrolled(String::new())}
                    on_input={|_next: String| {}}
                    options={TextFieldOptions::new()}
                />
            }
        })
        .expect_err("blank label");
    assert!(matches!(error, MountError::Component("TextField")));

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <PasswordInput
                    label="Code"
                    value={TextFieldValue::Uncontrolled(String::new())}
                    on_input={|_next: String| {}}
                    options={TextFieldOptions::new().access_key(' ')}
                />
            }
        })
        .expect_err("whitespace mnemonic");
    assert!(matches!(error, MountError::Component("PasswordInput")));
}

#[test]
fn number_input_mount_rejects_invalid_bounds_steps_and_initial_values() {
    for options in [
        NumberInputOptions::new().min(5.0).max(1.0),
        NumberInputOptions::new().step(0.0),
        NumberInputOptions::new().min(f64::NAN),
        NumberInputOptions::new().max(f64::INFINITY),
    ] {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let error = runtime
            .mount(move || {
                view! {
                    <NumberInput
                        label="Quantity"
                        value={NumberInputInitial::none()}
                        on_change={|_value: Option<f64>| {}}
                        options={options}
                    />
                }
            })
            .expect_err("invalid options");
        assert!(
            matches!(error, MountError::Component("NumberInput")),
            "{error:?}"
        );
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <NumberInput
                    label="Quantity"
                    value={11.0}
                    on_change={|_value: Option<f64>| {}}
                    options={NumberInputOptions::new().max(10.0)}
                />
            }
        })
        .expect_err("initial value outside the bounds");
    assert!(matches!(error, MountError::Component("NumberInput")));
}
