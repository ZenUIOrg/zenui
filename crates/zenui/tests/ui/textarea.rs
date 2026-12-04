//! `Textarea` 的公共入口矩阵。
//!
//! 这些用例只经 facade 的 `zenui::ui` 挂载组件，用运行时公开的编辑原语
//! 注入文本、组合、按键与宿主视觉行目标，再读取同一份已提交快照。真实
//! 布局后的内部滚动、显隐几何与辅助功能树由 `zenui-test` 的宿主用例覆盖；
//! 这里断言组件拥有的多行属性、字段关系、值、导航与回调契约。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::{NodeId, PresentationSnapshot, SnapshotAttr, SnapshotState};
use zenui::style::vocabulary::Role;
use zenui::ui::{Textarea, TextareaOptions, TextareaValue};

fn snapshot(runtime: &Runtime) -> PresentationSnapshot {
    runtime.presentation().expect("snapshot")
}

fn only_input(snapshot: &PresentationSnapshot) -> NodeId {
    let inputs: Vec<&zenui::presentation::SnapshotElement> = snapshot
        .elements()
        .filter(|element| element.tag() == "text-input")
        .collect();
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

fn attr_text(snapshot: &PresentationSnapshot, node: NodeId, name: &str) -> Option<String> {
    snapshot
        .node(node)
        .expect("node")
        .attr(name)
        .and_then(SnapshotAttr::as_text)
        .map(str::to_owned)
}

fn attr_bool(snapshot: &PresentationSnapshot, node: NodeId, name: &str) -> Option<bool> {
    snapshot
        .node(node)
        .expect("node")
        .attr(name)
        .and_then(SnapshotAttr::as_bool)
}

fn value_of(snapshot: &PresentationSnapshot, node: NodeId) -> String {
    snapshot
        .node(node)
        .expect("node")
        .text_value()
        .unwrap_or("")
        .to_owned()
}

fn caret(snapshot: &PresentationSnapshot, node: NodeId) -> usize {
    snapshot
        .node(node)
        .expect("node")
        .edit()
        .expect("edit state")
        .caret()
}

fn selection(snapshot: &PresentationSnapshot, node: NodeId) -> Option<(usize, usize)> {
    snapshot
        .node(node)
        .expect("node")
        .edit()
        .expect("edit")
        .selection()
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

fn form_node(snapshot: &PresentationSnapshot) -> NodeId {
    snapshot
        .elements()
        .find(|element| element.tag() == "form")
        .expect("the field form")
        .id()
}

fn focus(runtime: &mut Runtime, node: NodeId) {
    runtime.focus_node(node).expect("focus");
}

fn key(runtime: &mut Runtime, node: NodeId, key: Key, modifiers: Modifiers) {
    runtime
        .dispatch_intent(Intent::keydown(node, key, modifiers))
        .expect("keydown turn");
}

fn key_with_caret(
    runtime: &mut Runtime,
    node: NodeId,
    key: Key,
    modifiers: Modifiers,
    target: Option<usize>,
) {
    runtime
        .dispatch_intent(Intent::keydown_with_caret(
            node,
            key,
            Code::Other(0),
            modifiers,
            false,
            target,
        ))
        .expect("keydown turn");
}

fn mount_textarea(
    value: TextareaValue,
    options: TextareaOptions,
    log: Rc<RefCell<Vec<String>>>,
) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let handler_log = Rc::clone(&log);
            view! {
                <Textarea
                    label="Notes"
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
fn a_textarea_projects_multiline_rows_relations_and_placeholder() {
    let mut runtime = mount_textarea(
        TextareaValue::Uncontrolled(String::from("first\nsecond")),
        TextareaOptions::new()
            .rows(4)
            .placeholder("Write a note")
            .description("Shared with the team.")
            .required(true)
            .max_length(10),
        Rc::new(RefCell::new(Vec::new())),
    );
    let presenting = snapshot(&runtime);
    let input = only_input(&presenting);
    assert_eq!(value_of(&presenting, input), "first\nsecond");
    assert_eq!(attr_bool(&presenting, input, "multiline"), Some(true));
    assert_eq!(attr_text(&presenting, input, "rows").as_deref(), Some("4"));
    assert_eq!(
        attr_text(&presenting, input, "placeholder").as_deref(),
        Some("Write a note")
    );
    assert_eq!(
        attr_text(&presenting, input, "max-length").as_deref(),
        Some("10")
    );
    assert_eq!(
        labelled_by_text(&presenting, input).as_deref(),
        Some("Notes")
    );
    assert_eq!(
        described_by_text(&presenting, input).as_deref(),
        Some("Shared with the team.")
    );
    assert_eq!(
        state(&presenting, input, SnapshotState::Required),
        Some(true)
    );
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(false)
    );

    // 换行参与必填的“已填写”判定：进入的换行让空文本变成已填写。
    runtime
        .replace_text_node(input, "\n")
        .expect("newline value");
    assert_eq!(value_of(&snapshot(&runtime), input), "\n");
}

#[test]
fn enter_inserts_a_newline_and_the_field_form_only_submits_explicitly() {
    let submits = Rc::new(Cell::new(0));
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let kept_submits = Rc::clone(&submits);
    let kept_log = Rc::clone(&log);
    runtime
        .mount(move || {
            let draft = signal(String::from("ab"));
            let submits = Rc::clone(&kept_submits);
            let log = Rc::clone(&kept_log);
            view! {
                <Textarea
                    label="Notes"
                    value={draft}
                    on_input={move |next: String| {
                        log.borrow_mut().push(next.clone());
                        draft.set(next);
                    }}
                    options={TextareaOptions::new().on_submit(move || {
                        submits.set(submits.get() + 1);
                    })}
                />
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    runtime.set_caret_node(input, 1).expect("caret");
    key(&mut runtime, input, Key::Enter, Modifiers::default());
    let presenting = snapshot(&runtime);
    assert_eq!(value_of(&presenting, input), "a\nb");
    assert_eq!(caret(&presenting, input), 2);
    assert_eq!(*log.borrow(), ["a\nb"], "Enter is one local edit");
    assert_eq!(submits.get(), 0, "multiline Enter never submits");

    // 表单入口仍然存在：显式提交拒绝空必填值或调用回调都由字段组合拥有。
    let form = form_node(&presenting);
    runtime.submit_node(form).expect("explicit submit");
    assert_eq!(submits.get(), 1, "explicit submit reaches the field form");
    assert_eq!(*log.borrow(), ["a\nb"], "submitting is not an edit");
}

#[test]
fn line_and_document_navigation_follow_host_visual_targets() {
    let mut runtime = mount_textarea(
        TextareaValue::Uncontrolled(String::from("abc\ndef\nghi")),
        TextareaOptions::new().rows(2),
        Rc::new(RefCell::new(Vec::new())),
    );
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
    runtime.set_caret_node(input, 1).expect("caret");

    // 宿主按视觉行算好的目标：Home/End 只到当前行，Up/Down 保持视觉列。
    key_with_caret(
        &mut runtime,
        input,
        Key::Home,
        Modifiers::default(),
        Some(0),
    );
    assert_eq!(caret(&snapshot(&runtime), input), 0);
    key_with_caret(&mut runtime, input, Key::End, Modifiers::default(), Some(3));
    assert_eq!(caret(&snapshot(&runtime), input), 3);
    key_with_caret(
        &mut runtime,
        input,
        Key::ArrowDown,
        Modifiers::default(),
        Some(5),
    );
    assert_eq!(caret(&snapshot(&runtime), input), 5);

    // Shift 扩展保留 anchor，selection 跨过换行。
    key_with_caret(
        &mut runtime,
        input,
        Key::ArrowDown,
        Modifiers::new(true, false, false, false),
        Some(9),
    );
    let presenting = snapshot(&runtime);
    assert_eq!(selection(&presenting, input), Some((5, 9)));
    assert_eq!(caret(&presenting, input), 9);

    key_with_caret(
        &mut runtime,
        input,
        Key::PageDown,
        Modifiers::default(),
        Some(10),
    );
    assert_eq!(caret(&snapshot(&runtime), input), 10);
    key_with_caret(
        &mut runtime,
        input,
        Key::PageUp,
        Modifiers::default(),
        Some(2),
    );
    assert_eq!(caret(&snapshot(&runtime), input), 2);

    // 没有宿主目标时行导航不移动；Ctrl+Home/End 落到文档端点。
    key_with_caret(&mut runtime, input, Key::Home, Modifiers::default(), None);
    assert_eq!(caret(&snapshot(&runtime), input), 2);
    key_with_caret(
        &mut runtime,
        input,
        Key::ArrowUp,
        Modifiers::default(),
        None,
    );
    assert_eq!(caret(&snapshot(&runtime), input), 2);
    let ctrl = Modifiers::new(false, true, false, false);
    key(&mut runtime, input, Key::Home, ctrl);
    assert_eq!(caret(&snapshot(&runtime), input), 0);
    key(&mut runtime, input, Key::End, ctrl);
    assert_eq!(caret(&snapshot(&runtime), input), 11);
}

#[test]
fn multiline_typing_paste_and_composition_dispatch_one_input_each() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_textarea(
        TextareaValue::Uncontrolled(String::new()),
        TextareaOptions::new(),
        Rc::clone(&log),
    );
    let input = only_input(&snapshot(&runtime));

    // 粘贴/输入里的 CRLF 与孤立 CR 归一为 LF。
    runtime
        .type_text_node(input, "a\r\nb\rc")
        .expect("multiline insert");
    assert_eq!(value_of(&snapshot(&runtime), input), "a\nb\nc");
    assert_eq!(log.borrow().as_slice(), ["a\nb\nc"]);

    runtime.set_caret_node(input, 1).expect("caret");
    runtime.type_text_node(input, "X\nY").expect("insert");
    assert_eq!(value_of(&snapshot(&runtime), input), "aX\nY\nb\nc");
    assert_eq!(
        log.borrow().as_slice(),
        ["a\nb\nc", "aX\nY\nb\nc"],
        "one callback per edit"
    );

    // 跨行选择上的 IME 提交替换整段选区，只派发一次。
    runtime.set_selection_node(input, 0, 3).expect("selection");
    runtime.compose_start_node(input).expect("compose");
    runtime.compose_update_node(input, "k").expect("preedit");
    assert_eq!(
        value_of(&snapshot(&runtime), input),
        "aX\nY\nb\nc",
        "preedit is local until commit"
    );
    runtime
        .compose_commit_node(input, "你\n好")
        .expect("commit");
    let presenting = snapshot(&runtime);
    assert_eq!(value_of(&presenting, input), "你\n好Y\nb\nc");
    assert_eq!(caret(&presenting, input), 3);
    assert_eq!(
        log.borrow().as_slice(),
        ["a\nb\nc", "aX\nY\nb\nc", "你\n好Y\nb\nc"],
        "the composition commit is exactly one input"
    );
}

#[test]
fn max_length_keeps_graphemes_whole_and_caps_composition() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_textarea(
        TextareaValue::Uncontrolled(String::new()),
        TextareaOptions::new().max_length(2),
        Rc::clone(&log),
    );
    let input = only_input(&snapshot(&runtime));

    // "a" + 组合尖音符是两字符的一个 grapheme：刚好放下时整体进入。
    runtime
        .type_text_node(input, "a\u{0301}")
        .expect("composed insert");
    assert_eq!(value_of(&snapshot(&runtime), input), "a\u{0301}");
    assert_eq!(log.borrow().len(), 1);
    // 上限已满：emoji 插入被拒绝，不会只留下半个代理对或替换字符。
    runtime.type_text_node(input, "🙂").expect("no room");
    assert_eq!(value_of(&snapshot(&runtime), input), "a\u{0301}");
    assert_eq!(log.borrow().len(), 1, "rejected insert emits nothing");

    runtime.select_all_node(input).expect("select all");
    runtime.backspace_node(input).expect("delete selection");
    assert_eq!(value_of(&snapshot(&runtime), input), "");
    // 组合提交 "a◌́b" 有 3 个字符：只接受完整的第一个 grapheme，绝不拆开
    // 组合标记。
    runtime.compose_start_node(input).expect("compose");
    runtime
        .compose_commit_node(input, "a\u{0301}b")
        .expect("commit");
    assert_eq!(value_of(&snapshot(&runtime), input), "a\u{0301}");
    assert_eq!(log.borrow().last().map(String::as_str), Some("a\u{0301}"));

    // 单个 emoji 是一个字符；上限为 1 时正好占满，之后不再接受增长。
    let mut runtime = mount_textarea(
        TextareaValue::Uncontrolled(String::new()),
        TextareaOptions::new().max_length(1),
        Rc::new(RefCell::new(Vec::new())),
    );
    let input = only_input(&snapshot(&runtime));
    runtime.type_text_node(input, "🙂").expect("emoji");
    assert_eq!(value_of(&snapshot(&runtime), input), "🙂");
    runtime.type_text_node(input, "x").expect("no room");
    assert_eq!(value_of(&snapshot(&runtime), input), "🙂");
}

#[test]
fn a_controlled_textarea_settles_proposals_without_double_emit() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let kept_log = Rc::clone(&log);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let draft = signal(String::from("a"));
            let log = Rc::clone(&kept_log);
            view! {
                <Textarea
                    label="Notes"
                    value={draft}
                    on_input={move |next: String| {
                        log.borrow_mut().push(next.clone());
                        draft.set(next.to_uppercase());
                    }}
                    options={TextareaOptions::new()}
                />
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    runtime.set_caret_node(input, 1).expect("caret");
    runtime.type_text_node(input, "\nb").expect("insert");
    let presenting = snapshot(&runtime);
    assert_eq!(
        value_of(&presenting, input),
        "A\nB",
        "the normalizing model settles the edit"
    );
    assert_eq!(
        log.borrow().as_slice(),
        ["a\nb"],
        "the proposal is emitted exactly once"
    );

    // 应用忽略一次提案：编辑器保留本地文本，直到下一次外部替换。
    let calls = Rc::new(Cell::new(0));
    let kept_calls = Rc::clone(&calls);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let draft = signal(String::from("seed"));
            let calls = Rc::clone(&kept_calls);
            view! {
                <view>
                    <Textarea
                        label="Notes"
                        value={draft}
                        on_input={move |_next: String| calls.set(calls.get() + 1)}
                        options={TextareaOptions::new()}
                    />
                    <button aria:label="external" on:click={move |_| {
                        draft.set(String::from("model\nvalue"));
                    }}>"External"</button>
                </view>
            }
        })
        .expect("mount");
    let input = only_input(&snapshot(&runtime));
    runtime.set_caret_node(input, 4).expect("caret to end");
    runtime.type_text_node(input, "\nmore").expect("edit");
    assert_eq!(
        value_of(&snapshot(&runtime), input),
        "seed\nmore",
        "an unsettled local edit keeps its text"
    );
    assert_eq!(calls.get(), 1, "the proposal is emitted exactly once");
    runtime
        .click_label("external")
        .expect("external replacement");
    assert_eq!(value_of(&snapshot(&runtime), input), "model\nvalue");
    assert_eq!(calls.get(), 1, "external writes are not proposals");
}

#[test]
fn read_only_and_disabled_textareas_never_edit() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_textarea(
        TextareaValue::Uncontrolled(String::from("locked\nvalue")),
        TextareaOptions::new().read_only(true),
        Rc::clone(&log),
    );
    let input = only_input(&snapshot(&runtime));
    assert_eq!(
        state(&snapshot(&runtime), input, SnapshotState::ReadOnly),
        Some(true)
    );
    focus(&mut runtime, input);
    assert!(runtime.type_text_node(input, "x").is_err());
    assert!(
        runtime
            .dispatch_intent(Intent::keydown(input, Key::Backspace, Modifiers::default()))
            .is_err()
    );
    runtime.set_caret_node(input, 2).expect("caret moves");
    runtime.set_selection_node(input, 0, 5).expect("selection");
    assert_eq!(
        selection(&snapshot(&runtime), input),
        Some((0, 5)),
        "read-only keeps selection"
    );
    assert_eq!(
        value_of(&snapshot(&runtime), input),
        "locked\nvalue",
        "read-only never edits"
    );
    assert!(log.borrow().is_empty());

    let mut runtime = mount_textarea(
        TextareaValue::Uncontrolled(String::from("frozen")),
        TextareaOptions::new().disabled(true),
        Rc::new(RefCell::new(Vec::new())),
    );
    let input = only_input(&snapshot(&runtime));
    assert_eq!(
        attr_bool(&snapshot(&runtime), input, "disabled"),
        Some(true)
    );
    assert!(runtime.focus_node(input).is_err());
    assert!(runtime.type_text_node(input, "x").is_err());
    assert_eq!(value_of(&snapshot(&runtime), input), "frozen");
}

#[test]
fn invalid_and_required_textareas_reveal_field_errors_and_submit_attempts() {
    let submits = Rc::new(Cell::new(0));
    let kept_submits = Rc::clone(&submits);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let draft = signal(String::new());
            let submits = Rc::clone(&kept_submits);
            view! {
                <Textarea
                    label="Notes"
                    value={draft}
                    on_input={move |next: String| draft.set(next)}
                    options={TextareaOptions::new()
                        .required(true)
                        .error("Write a note")
                        .on_submit(move || submits.set(submits.get() + 1))}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let input = only_input(&presenting);
    assert_eq!(error_text(&presenting), None, "no error before an attempt");
    let form = form_node(&presenting);
    runtime.submit_node(form).expect("rejected submit");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(true)
    );
    assert_eq!(error_text(&presenting).as_deref(), Some("Write a note"));
    assert_eq!(submits.get(), 0, "the invalid submit is rejected");
    assert_eq!(
        presenting.focus(),
        Some(input),
        "a rejected submit focuses the control"
    );

    runtime.type_text_node(input, "note").expect("type");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(&presenting, input, SnapshotState::Invalid),
        Some(false)
    );
    assert_eq!(error_text(&presenting), None, "the error region unmounts");
    runtime.submit_node(form).expect("valid submit");
    assert_eq!(submits.get(), 1, "the valid submit runs once");
}

#[test]
fn an_app_reported_invalid_textarea_shows_the_error_without_a_submit() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let invalid = signal(false);
            view! {
                <view>
                    <Textarea
                        label="Notes"
                        value={TextareaValue::Uncontrolled(String::from("draft"))}
                        on_input={|_next: String| {}}
                        options={TextareaOptions::new()
                            .invalid(invalid)
                            .error("Too long for the archive")}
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
        Some("Too long for the archive")
    );
    runtime.click_label("mark-valid").expect("clear validity");
    assert_eq!(error_text(&snapshot(&runtime)), None);
}

#[test]
fn the_builtin_edit_menu_is_shared_with_the_multiline_editor() {
    let mut runtime = mount_textarea(
        TextareaValue::Uncontrolled(String::from("first line\nsecond line")),
        TextareaOptions::new(),
        Rc::new(RefCell::new(Vec::new())),
    );
    let input = only_input(&snapshot(&runtime));
    focus(&mut runtime, input);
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
fn textarea_mount_rejects_zero_rows_blank_labels_and_whitespace_mnemonics() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Textarea
                    label="Notes"
                    value={TextareaValue::Uncontrolled(String::new())}
                    on_input={|_next: String| {}}
                    options={TextareaOptions::new().rows(0)}
                />
            }
        })
        .expect_err("zero rows");
    assert!(matches!(error, MountError::Component("Textarea")));

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Textarea
                    label="  "
                    value={TextareaValue::Uncontrolled(String::new())}
                    on_input={|_next: String| {}}
                    options={TextareaOptions::new()}
                />
            }
        })
        .expect_err("blank label");
    assert!(matches!(error, MountError::Component("Textarea")));

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Textarea
                    label="Notes"
                    value={TextareaValue::Uncontrolled(String::new())}
                    on_input={|_next: String| {}}
                    options={TextareaOptions::new().access_key(' ')}
                />
            }
        })
        .expect_err("whitespace mnemonic");
    assert!(matches!(error, MountError::Component("Textarea")));
}
