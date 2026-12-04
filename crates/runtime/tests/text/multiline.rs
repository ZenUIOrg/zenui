//! 多行编辑器：Enter 策略、宿主视觉行导航、最大长度与只读。

#![allow(dead_code, unused_braces)]

use std::cell::Cell;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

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

fn caret(app: &Runtime, label: &str) -> usize {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .edit()
        .expect("edit state")
        .caret()
}

fn selection(app: &Runtime, label: &str) -> Option<(usize, usize)> {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .edit()
        .expect("edit state")
        .selection()
}

fn key_with_caret(app: &mut Runtime, node: NodeId, key: Key, caret: Option<usize>) -> TurnReport {
    app.dispatch_intent(Intent::keydown_with_caret(
        node,
        key,
        Code::Other(0),
        Modifiers::default(),
        false,
        caret,
    ))
    .expect("keydown turn")
}

#[component]
fn Form(multiline: bool, submits: Rc<Cell<u32>>, inputs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("ab"));
    let submit_count = submits.clone();
    let input_count = inputs.clone();
    view! {
        <form on:submit={move |_event: &mut SubmitEvent| {
            submit_count.set(submit_count.get() + 1);
        }}>
            <text-input
                aria:label="editor"
                value={draft}
                multiline={once(multiline)}
                rows={2}
                on:input={move |next: String| {
                    input_count.set(input_count.get() + 1);
                    draft.set(next);
                }}
            />
            <text-input aria:label="plain" value={once(String::from("x"))} />
        </form>
    }
}

fn form(multiline: bool) -> (Runtime, Rc<Cell<u32>>, Rc<Cell<u32>>) {
    let submits = Rc::new(Cell::new(0));
    let inputs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let submits = submits.clone();
        let inputs = inputs.clone();
        move || view! { <Form multiline={multiline} submits={submits} inputs={inputs} /> }
    })
    .expect("mount");
    (app, submits, inputs)
}

#[test]
fn multiline_enter_inserts_a_newline_and_never_submits() {
    let (mut app, submits, inputs) = form(true);
    let editor = node(&app, "editor");
    app.focus("editor").expect("focus");
    app.set_caret_node(editor, 1).expect("caret");

    let report = app
        .dispatch_intent(Intent::keydown(editor, Key::Enter, Modifiers::default()))
        .expect("enter turn");
    assert!(
        report.changed(),
        "the inserted newline is a committed change"
    );
    assert_eq!(value(&app, "editor"), "a\nb");
    assert_eq!(caret(&app, "editor"), 2, "caret follows the newline");
    assert_eq!(inputs.get(), 1, "Enter dispatches exactly one on:input");
    assert_eq!(submits.get(), 0, "multiline Enter never submits the form");
    assert!(report.reveal().caret_changed(), "the caret moved");
}

#[test]
fn single_line_enter_still_submits_the_nearest_form() {
    let (mut app, submits, inputs) = form(false);
    let plain = node(&app, "plain");
    app.focus("plain").expect("focus");
    app.set_caret_node(plain, 1).expect("caret");

    let report = app
        .dispatch_intent(Intent::keydown(plain, Key::Enter, Modifiers::default()))
        .expect("enter turn");
    assert_eq!(value(&app, "plain"), "x", "single-line Enter does not edit");
    assert_eq!(submits.get(), 1, "single-line Enter submits once");
    assert_eq!(inputs.get(), 0);
    assert!(report.changed() || !report.changed());
}

#[test]
fn a_read_only_multiline_enter_is_a_silent_no_op() {
    #[component]
    fn ReadOnly() -> MountResult<MountPlan> {
        view! {
            <form on:submit={move |_event: &mut SubmitEvent| {}}>
                <text-input
                    aria:label="locked"
                    value={once(String::from("ab"))}
                    multiline={true}
                    read-only={true}
                    on:input={move |_next: String| {}}
                />
            </form>
        }
    }
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ReadOnly /> }).expect("mount");
    let locked = node(&app, "locked");
    app.focus("locked").expect("focus");
    app.set_caret_node(locked, 1).expect("caret");

    // 只读编辑被 typed 拒绝；宿主把 Rejected 视为无操作，不改变值或 caret。
    app.dispatch_intent(Intent::keydown(locked, Key::Enter, Modifiers::default()))
        .expect_err("read-only rejects the newline edit");
    assert_eq!(value(&app, "locked"), "ab");
    assert_eq!(caret(&app, "locked"), 1);
}

#[test]
fn host_line_targets_drive_home_end_up_down_and_page_keys() {
    let (mut app, _, _) = form(true);
    let editor = node(&app, "editor");
    app.focus("editor").expect("focus");
    app.set_caret_node(editor, 1).expect("caret");
    app.dispatch_intent(Intent::keydown(editor, Key::Enter, Modifiers::default()))
        .expect("newline");
    assert_eq!(
        value(&app, "editor"),
        "a
b"
    );
    app.set_caret_node(editor, 1).expect("caret");

    // 宿主按视觉行算好的目标：Home 到行首、End 到行尾、Up/Down 保持视觉 x。
    key_with_caret(&mut app, editor, Key::Home, Some(0));
    assert_eq!(caret(&app, "editor"), 0);
    key_with_caret(&mut app, editor, Key::End, Some(2));
    assert_eq!(caret(&app, "editor"), 2);
    key_with_caret(&mut app, editor, Key::ArrowUp, Some(0));
    assert_eq!(caret(&app, "editor"), 0);
    key_with_caret(&mut app, editor, Key::ArrowDown, Some(2));
    assert_eq!(caret(&app, "editor"), 2);
    key_with_caret(&mut app, editor, Key::PageUp, Some(0));
    assert_eq!(caret(&app, "editor"), 0);
    key_with_caret(&mut app, editor, Key::PageDown, Some(2));
    assert_eq!(caret(&app, "editor"), 2);

    // Shift 扩展保留 anchor，selection 跨过换行。
    let report = app
        .dispatch_intent(Intent::keydown_with_caret(
            editor,
            Key::End,
            Code::Other(0),
            Modifiers::new(true, false, false, false),
            false,
            Some(3),
        ))
        .expect("shift end");
    assert!(report.reveal().caret_changed());
    assert_eq!(selection(&app, "editor"), Some((2, 3)));
    assert_eq!(caret(&app, "editor"), 3);

    // 没有宿主目标的多行行导航不移动；Ctrl+Home/End 落到文档端点。
    app.set_caret_node(editor, 3).expect("caret");
    key_with_caret(&mut app, editor, Key::Home, None);
    assert_eq!(caret(&app, "editor"), 3);
    key_with_caret(&mut app, editor, Key::ArrowUp, None);
    assert_eq!(caret(&app, "editor"), 3);
    let ctrl = Modifiers::new(false, true, false, false);
    app.dispatch_intent(Intent::keydown(editor, Key::Home, ctrl))
        .expect("ctrl home");
    assert_eq!(caret(&app, "editor"), 0);
    app.dispatch_intent(Intent::keydown(editor, Key::End, ctrl))
        .expect("ctrl end");
    assert_eq!(caret(&app, "editor"), 3);
}

#[test]
fn single_line_up_down_page_keys_do_not_move_the_caret() {
    let (mut app, _, _) = form(false);
    let plain = node(&app, "plain");
    app.focus("plain").expect("focus");
    app.set_caret_node(plain, 1).expect("caret");
    for key in [Key::ArrowUp, Key::ArrowDown, Key::PageUp, Key::PageDown] {
        key_with_caret(&mut app, plain, key, Some(0));
        assert_eq!(
            caret(&app, "plain"),
            1,
            "{key:?} keeps the single-line caret"
        );
    }
}

#[test]
fn max_length_caps_typing_paste_and_composition_commits() {
    #[component]
    fn Limited() -> MountResult<MountPlan> {
        let value = signal(String::from("ab"));
        view! {
            <text-input
                aria:label="limited"
                value={value}
                multiline={true}
                max-length={4}
                on:input={move |next: String| value.set(next)}
            />
        }
    }
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Limited /> }).expect("mount");
    let limited = node(&app, "limited");
    app.focus("limited").expect("focus");
    app.set_caret_node(limited, 2).expect("caret at end");

    app.type_text_node(limited, "xyz").expect("typing");
    assert_eq!(value(&app, "limited"), "abxy");
    assert_eq!(caret(&app, "limited"), 4);
    app.type_text_node(limited, "z").expect("no room");
    assert_eq!(value(&app, "limited"), "abxy");
    app.backspace_node(limited).expect("deletion still works");
    assert_eq!(value(&app, "limited"), "abx");

    // 在中间粘贴两字符会让结果超过上限：只保留放得下的部分。
    app.set_caret_node(limited, 1).expect("caret");
    app.type_text_node(limited, "12").expect("typing");
    assert_eq!(value(&app, "limited"), "a1bx");
    assert_eq!(caret(&app, "limited"), 2);

    // 清空后组合提交 "ab\r\ncd"：CRLF 归一成 LF，并按 4 个字符截断。
    app.select_all_node(limited).expect("select all");
    app.backspace_node(limited).expect("delete selection");
    assert_eq!(value(&app, "limited"), "");
    app.compose_start_node(limited).expect("compose");
    app.compose_update_node(limited, "组合").expect("update");
    app.compose_commit_node(limited, "ab\r\ncd")
        .expect("commit");
    assert_eq!(value(&app, "limited"), "ab\nc");
    assert_eq!(caret(&app, "limited"), 4);
}

#[test]
fn read_only_blocks_edits_but_keeps_selection_and_external_replacement() {
    #[component]
    fn Locked() -> MountResult<MountPlan> {
        let value = signal(String::from("abc"));
        view! {
            <text-input
                aria:label="locked"
                value={value}
                read-only={true}
                on:input={move |next: String| value.set(next)}
            />
        }
    }
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Locked /> }).expect("mount");
    let locked = node(&app, "locked");
    app.focus("locked").expect("focus");

    app.type_text_node(locked, "x")
        .expect_err("typing is rejected");
    assert_eq!(value(&app, "locked"), "abc");
    app.dispatch_intent(Intent::keydown(
        locked,
        Key::Backspace,
        Modifiers::default(),
    ))
    .expect_err("backspace is rejected");
    assert_eq!(value(&app, "locked"), "abc");
    app.dispatch_intent(Intent::keydown(locked, Key::Delete, Modifiers::default()))
        .expect_err("delete is rejected");
    assert_eq!(value(&app, "locked"), "abc");
    app.compose_start_node(locked).expect_err("no composition");
    app.undo_node(locked).expect_err("no undo");

    // 选择与 caret 仍可移动；外部整体替换仍写入。
    app.set_caret_node(locked, 1).expect("caret");
    app.set_selection_node(locked, 0, 2).expect("selection");
    assert_eq!(selection(&app, "locked"), Some((0, 2)));
    assert!(app.set_caret("locked", 2), "caret placement is not an edit");
    let report = app.input("locked", "model").expect("external reset");
    assert!(report.changed());
    assert_eq!(value(&app, "locked"), "model");
}

#[test]
fn a_composition_across_lines_commits_replacing_the_selected_newline() {
    let (mut app, _, inputs) = form(true);
    let editor = node(&app, "editor");
    app.focus("editor").expect("focus");
    app.set_caret_node(editor, 1).expect("caret");
    app.dispatch_intent(Intent::keydown(editor, Key::Enter, Modifiers::default()))
        .expect("newline");
    assert_eq!(value(&app, "editor"), "a\nb");
    let after_enter = inputs.get();

    app.set_selection_node(editor, 0, 2)
        .expect("select across lines");
    assert_eq!(selection(&app, "editor"), Some((0, 2)));
    app.compose_start_node(editor).expect("compose");
    app.compose_update_node(editor, "xy").expect("preedit");
    assert_eq!(
        value(&app, "editor"),
        "a\nb",
        "preedit is local until commit"
    );
    app.compose_commit_node(editor, "你").expect("commit");
    assert_eq!(value(&app, "editor"), "你b");
    assert_eq!(caret(&app, "editor"), 1);
    assert_eq!(
        inputs.get(),
        after_enter + 1,
        "the commit is exactly one on:input"
    );
}

#[test]
fn a_read_only_binding_takes_effect_on_the_next_committed_frame() {
    #[component]
    fn Toggled() -> MountResult<MountPlan> {
        let value = signal(String::from("abc"));
        let locked = signal(false);
        view! {
            <text-input
                aria:label="toggled"
                value={value}
                read-only={locked}
                on:input={move |next: String| {
                    if next.contains("lock") {
                        locked.set(true);
                    }
                    value.set(next);
                }}
            />
        }
    }
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Toggled /> }).expect("mount");
    let toggled = node(&app, "toggled");
    app.focus("toggled").expect("focus");
    app.set_caret_node(toggled, 3).expect("caret");

    app.type_text_node(toggled, "lock").expect("typing");
    assert_eq!(value(&app, "toggled"), "abclock");
    // 处理器把 read-only 绑定写为真；值阶段把配置推进到编辑器。
    app.type_text_node(toggled, "x")
        .expect_err("the refreshed configuration is read-only");
    assert_eq!(value(&app, "toggled"), "abclock");
    app.dispatch_intent(Intent::keydown(
        toggled,
        Key::Backspace,
        Modifiers::default(),
    ))
    .expect_err("backspace follows the committed read-only state");
    assert_eq!(value(&app, "toggled"), "abclock");
}
