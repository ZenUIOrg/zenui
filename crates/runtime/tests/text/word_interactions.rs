//! 词级与指针编辑交互：词移动/选择/删除、双击/三击、Shift-click、拖选。
//!
//! 几何与词边界由宿主按已提交场景提供；这里直接给出同一形状的提示，验证
//! runtime 只消费字符偏移并维护唯一一份 selection 状态。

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

#[component]
fn Phrase(inputs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let text = signal(String::from("Hello world 你好世界"));
    let count = inputs.clone();
    view! {
        <view>
            <text-input
                aria:label="editor"
                value={text}
                on:input={move |next: String| {
                    count.set(count.get() + 1);
                    text.set(next);
                }}
            />
            <button aria:label="elsewhere">"Elsewhere"</button>
        </view>
    }
}

fn phrase() -> (Runtime, Rc<Cell<u32>>, NodeId) {
    let inputs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let inputs = inputs.clone();
        move || view! { <Phrase inputs={inputs} /> }
    })
    .expect("mount");
    let editor = node(&app, "editor");
    (app, inputs, editor)
}

fn key_with_hint(
    app: &mut Runtime,
    node: NodeId,
    key: Key,
    modifiers: Modifiers,
    hint: TextKeyHint,
) -> TurnReport {
    app.dispatch_intent(Intent::keydown_with_hint(
        node,
        key,
        Code::Other(0),
        modifiers,
        false,
        hint,
    ))
    .expect("keydown turn")
}

fn trailing() -> Modifiers {
    Modifiers::default()
}

fn control() -> Modifiers {
    Modifiers::new(false, true, false, false)
}

fn shift_control() -> Modifiers {
    Modifiers::new(true, true, false, false)
}

#[test]
fn ctrl_arrows_follow_host_word_targets_and_shift_extends() {
    let (mut app, _, editor) = phrase();
    app.focus("editor").expect("focus");
    app.set_caret_node(editor, 8).expect("caret");

    let report = key_with_hint(
        &mut app,
        editor,
        Key::ArrowLeft,
        control(),
        TextKeyHint::new(Some(6), None),
    );
    assert_eq!(
        caret(&app, "editor"),
        6,
        "Ctrl+Left lands on the word start"
    );
    assert!(
        report.reveal().caret_changed(),
        "the caret move requests reveal"
    );

    key_with_hint(
        &mut app,
        editor,
        Key::ArrowRight,
        control(),
        TextKeyHint::new(Some(11), None),
    );
    assert_eq!(
        caret(&app, "editor"),
        11,
        "Ctrl+Right lands on the word end"
    );

    // CJK 词目标使用同一份宿主提示：你好 | 世界。
    app.set_caret_node(editor, 14).expect("caret");
    key_with_hint(
        &mut app,
        editor,
        Key::ArrowLeft,
        control(),
        TextKeyHint::new(Some(12), None),
    );
    assert_eq!(caret(&app, "editor"), 12);
    key_with_hint(
        &mut app,
        editor,
        Key::ArrowRight,
        control(),
        TextKeyHint::new(Some(16), None),
    );
    assert_eq!(caret(&app, "editor"), 16);

    // Ctrl+Shift 保留 anchor，词级扩展 selection。
    app.set_caret_node(editor, 14).expect("caret");
    key_with_hint(
        &mut app,
        editor,
        Key::ArrowLeft,
        shift_control(),
        TextKeyHint::new(Some(12), None),
    );
    assert_eq!(selection(&app, "editor"), Some((12, 14)));
    assert_eq!(caret(&app, "editor"), 12);
}

#[test]
fn ctrl_backspace_and_delete_consume_word_ranges_and_selection_wins() {
    let (mut app, inputs, editor) = phrase();
    app.focus("editor").expect("focus");
    app.set_caret_node(editor, 11).expect("caret");

    key_with_hint(
        &mut app,
        editor,
        Key::Backspace,
        control(),
        TextKeyHint::new(None, Some((6, 11))),
    );
    assert_eq!(value(&app, "editor"), "Hello  你好世界");
    assert_eq!(caret(&app, "editor"), 6);
    assert_eq!(inputs.get(), 1, "the word deletion dispatches one on:input");

    // Ctrl+Delete 删除 caret 之后的词；删除之后 CJK 词位置左移。
    app.set_caret_node(editor, 7).expect("caret");
    key_with_hint(
        &mut app,
        editor,
        Key::Delete,
        control(),
        TextKeyHint::new(None, Some((7, 9))),
    );
    assert_eq!(value(&app, "editor"), "Hello  世界");
    assert_eq!(caret(&app, "editor"), 7);
    assert_eq!(inputs.get(), 2);

    // 有 selection 时 Ctrl+Backspace 仍先删除选区，忽略词区间。
    app.set_selection_node(editor, 0, 5).expect("selection");
    key_with_hint(
        &mut app,
        editor,
        Key::Backspace,
        control(),
        TextKeyHint::new(None, Some((6, 11))),
    );
    assert_eq!(value(&app, "editor"), "  世界");
    assert_eq!(caret(&app, "editor"), 0);
}

#[test]
fn grapheme_clusters_are_deleted_as_one_unit() {
    #[component]
    fn Emoji() -> MountResult<MountPlan> {
        let text = signal(String::from("a👍🏽b👨‍👩‍👧c"));
        view! {
            <text-input
                aria:label="emoji"
                value={text}
                on:input={move |next: String| text.set(next)}
            />
        }
    }
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Emoji /> }).expect("mount");
    let emoji = node(&app, "emoji");
    app.focus("emoji").expect("focus");

    // 肤色修饰符与 ZWJ 家族都是一个扩展 grapheme，Backspace 不切开。
    app.set_caret_node(emoji, 3).expect("after the thumbs up");
    app.backspace_node(emoji).expect("backspace");
    assert_eq!(value(&app, "emoji"), "ab👨‍👩‍👧c");
    assert_eq!(caret(&app, "emoji"), 1);

    app.set_caret_node(emoji, 7).expect("after the family");
    app.backspace_node(emoji).expect("backspace");
    assert_eq!(value(&app, "emoji"), "abc");
    assert_eq!(caret(&app, "emoji"), 2);

    // Delete 同样按整个 grapheme 删除。
    app.set_caret_node(emoji, 1).expect("before b");
    app.delete_forward_node(emoji).expect("delete");
    assert_eq!(value(&app, "emoji"), "ac");
    assert_eq!(caret(&app, "emoji"), 1);
}

fn path(node: NodeId) -> HitPath {
    HitPath::new(vec![HitLevel::new(node, Rect::new(0.0, 0.0, 240.0, 40.0))])
}

fn pointer(
    node: Option<NodeId>,
    kind: PointerEventKind,
    caret: Option<usize>,
    buttons: PointerButtons,
) -> PointerInput {
    let mut input = PointerInput::new(kind, 1, PointerType::Mouse, Point::new(10.0, 10.0))
        .with_button(Some(MouseButton::Primary))
        .with_buttons(buttons)
        .with_caret(caret);
    if let Some(node) = node {
        input = input.with_hit_path(Some(path(node)));
    }
    input
}

fn press(app: &mut Runtime, node: NodeId, hint: TextPressHint, modifiers: Modifiers) {
    app.dispatch_intent(Intent::press_hinted(node, hint, modifiers))
        .expect("press");
}

/// 完整的 down + press + up；返回 up turn 的报告（含合成 click）。
fn click_sequence(
    app: &mut Runtime,
    node: NodeId,
    hint: TextPressHint,
    modifiers: Modifiers,
) -> TurnReport {
    app.dispatch_pointer(pointer(
        Some(node),
        PointerEventKind::Down,
        hint.caret(),
        PointerButtons::new(true, false, false),
    ))
    .expect("down");
    press(app, node, hint, modifiers);
    app.dispatch_pointer(pointer(
        Some(node),
        PointerEventKind::Up,
        hint.caret(),
        PointerButtons::NONE,
    ))
    .expect("up")
}

#[test]
fn double_click_selects_the_word_and_triple_click_the_line() {
    let (mut app, _, editor) = phrase();
    app.focus("editor").expect("focus");
    let hint = TextPressHint::new(Some(8), Some((6, 11)), Some((0, 11)));

    let first = click_sequence(&mut app, editor, hint, trailing());
    assert!(first.is_ok());
    assert_eq!(caret(&app, "editor"), 8);
    assert_eq!(selection(&app, "editor"), Some((8, 8)));

    let second = click_sequence(&mut app, editor, hint, trailing());
    assert!(second.changed(), "word selection is a committed change");
    assert!(second.reveal().caret_changed());
    assert_eq!(selection(&app, "editor"), Some((6, 11)));
    assert_eq!(caret(&app, "editor"), 11);

    click_sequence(&mut app, editor, hint, trailing());
    assert_eq!(selection(&app, "editor"), Some((0, 11)));
    assert_eq!(caret(&app, "editor"), 11);

    // 双击目标处理器消费事件时选择被抑制。
    #[component]
    fn Consuming() -> MountResult<MountPlan> {
        let text = signal(String::from("Hello world"));
        view! {
            <text-input
                aria:label="editor"
                value={text}
                on:input={move |next: String| text.set(next)}
                on:dblclick={move |event: &mut ClickEvent| event.consume()}
            />
        }
    }
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Consuming /> }).expect("mount");
    let editor = node(&app, "editor");
    let hint = TextPressHint::new(Some(8), Some((6, 11)), None);
    click_sequence(&mut app, editor, hint, trailing());
    click_sequence(&mut app, editor, hint, trailing());
    assert_eq!(
        selection(&app, "editor"),
        Some((8, 8)),
        "a consuming double-click handler blocks the word default"
    );
}

#[test]
fn shift_click_extends_only_when_the_input_was_already_focused() {
    let (mut app, _, editor) = phrase();
    app.focus("editor").expect("focus");
    app.set_caret_node(editor, 2).expect("caret");

    press(
        &mut app,
        editor,
        TextPressHint::new(Some(8), None, None),
        Modifiers::new(true, false, false, false),
    );
    assert_eq!(selection(&app, "editor"), Some((2, 8)));
    assert_eq!(caret(&app, "editor"), 8);

    // 普通按下折叠 selection。
    press(
        &mut app,
        editor,
        TextPressHint::with_caret(Some(4)),
        trailing(),
    );
    assert_eq!(selection(&app, "editor"), Some((4, 4)));
    assert_eq!(caret(&app, "editor"), 4);

    // 焦点从别处移入时 Shift 不保留旧 anchor：仍折叠到按下位置。
    app.focus("elsewhere").expect("focus the button");
    press(
        &mut app,
        editor,
        TextPressHint::with_caret(Some(8)),
        Modifiers::new(true, false, false, false),
    );
    assert_eq!(selection(&app, "editor"), Some((8, 8)));
    assert_eq!(caret(&app, "editor"), 8);
}

#[test]
fn drag_selection_extends_from_the_press_anchor_until_up_or_cancel() {
    let (mut app, _, editor) = phrase();
    app.focus("editor").expect("focus");
    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Down,
        Some(2),
        PointerButtons::new(true, false, false),
    ))
    .expect("down");
    press(
        &mut app,
        editor,
        TextPressHint::with_caret(Some(2)),
        trailing(),
    );
    assert_eq!(caret(&app, "editor"), 2);

    // 按住主键移动：anchor 保持 2，活动端跟随宿主 caret 提示。
    let report = app
        .dispatch_pointer(pointer(
            None,
            PointerEventKind::Move,
            Some(6),
            PointerButtons::new(true, false, false),
        ))
        .expect("move");
    assert_eq!(selection(&app, "editor"), Some((2, 6)));
    assert_eq!(caret(&app, "editor"), 6);
    assert!(
        report.reveal().caret_changed(),
        "the dragged selection requests reveal for auto-scroll"
    );

    // 指针离开元素（没有命中路径）仍按捕获提示扩展。
    let outside = PointerInput::new(
        PointerEventKind::Move,
        1,
        PointerType::Mouse,
        Point::new(10.0, 200.0),
    )
    .with_button(Some(MouseButton::Primary))
    .with_buttons(PointerButtons::new(true, false, false))
    .with_caret(Some(9));
    app.dispatch_pointer(outside).expect("outside move");
    assert_eq!(selection(&app, "editor"), Some((2, 9)));

    // 宿主只为拖选期间计算 caret；没有 caret 的移动不再扩展。
    app.dispatch_pointer(pointer(
        None,
        PointerEventKind::Move,
        None,
        PointerButtons::NONE,
    ))
    .expect("hover move");
    assert_eq!(selection(&app, "editor"), Some((2, 9)));

    // pointercancel 结束这次拖选；之后的提示不能继续移动 selection。
    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Cancel,
        Some(9),
        PointerButtons::NONE,
    ))
    .expect("cancel");
    app.dispatch_pointer(pointer(
        None,
        PointerEventKind::Move,
        Some(4),
        PointerButtons::new(true, false, false),
    ))
    .expect("move after cancel");
    assert_eq!(selection(&app, "editor"), Some((2, 9)));
}

#[test]
fn read_only_and_disabled_inputs_follow_selection_and_edit_rules() {
    #[component]
    fn Locked() -> MountResult<MountPlan> {
        view! {
            <view>
                <text-input
                    aria:label="locked"
                    value={once(String::from("Hello world"))}
                    read-only={true}
                    on:input={move |_next: String| {}}
                />
                <text-input
                    aria:label="off"
                    value={once(String::from("Hello world"))}
                    disabled={true}
                    on:input={move |_next: String| {}}
                />
            </view>
        }
    }
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Locked /> }).expect("mount");
    let locked = node(&app, "locked");
    let off = node(&app, "off");

    // 只读输入允许词级选择，但编辑被拒绝。
    let hint = TextPressHint::new(Some(8), Some((6, 11)), Some((0, 11)));
    click_sequence(&mut app, locked, hint, trailing());
    click_sequence(&mut app, locked, hint, trailing());
    assert_eq!(selection(&app, "locked"), Some((6, 11)));
    let error = app
        .dispatch_intent(Intent::keydown_with_hint(
            locked,
            Key::Backspace,
            Code::Other(0),
            control(),
            false,
            TextKeyHint::new(None, Some((6, 11))),
        ))
        .expect_err("read-only rejects word deletion");
    assert!(matches!(error, DispatchError::Rejected { .. }));
    assert_eq!(value(&app, "locked"), "Hello world");

    // 禁用输入不获得焦点、不放置 caret、不扩展 selection。
    let report = app
        .dispatch_intent(Intent::press_hinted(
            off,
            TextPressHint::new(Some(8), Some((6, 11)), None),
            Modifiers::new(true, false, false, false),
        ))
        .expect("disabled press is a no-op report");
    assert!(!report.changed());
    assert_ne!(
        app.presentation().expect("snapshot").focus(),
        Some(off),
        "a disabled input never takes focus"
    );
    assert_eq!(caret(&app, "off"), 0);
    assert_eq!(selection(&app, "off"), None);
}

#[test]
fn shift_double_click_extends_the_previous_selection_to_the_word() {
    let (mut app, _, editor) = phrase();
    app.focus("editor").expect("focus");
    app.set_selection_node(editor, 0, 2)
        .expect("seed selection");
    let hint = TextPressHint::new(Some(8), Some((6, 11)), None);
    let shift = Modifiers::new(true, false, false, false);

    // 第一次 Shift 按下扩展到一个 caret 位置；第二次点击合成词选择。
    click_sequence(&mut app, editor, hint, shift);
    assert_eq!(selection(&app, "editor"), Some((0, 8)));
    click_sequence(&mut app, editor, hint, shift);
    assert_eq!(
        selection(&app, "editor"),
        Some((0, 11)),
        "the existing anchor survives Shift+double-click"
    );
    assert_eq!(caret(&app, "editor"), 11);
}
