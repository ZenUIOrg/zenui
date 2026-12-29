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

fn press(app: &mut Runtime, node: NodeId, hint: TextPressHint, modifiers: Modifiers) -> TurnReport {
    app.dispatch_intent(Intent::press_hinted(node, hint, modifiers))
        .expect("press")
}

/// 完整的 down + press + up；返回合并后的完整交互报告（覆盖按下即生效的多击与抬起合成 click）。
fn click_sequence(
    app: &mut Runtime,
    node: NodeId,
    hint: TextPressHint,
    modifiers: Modifiers,
) -> TurnReport {
    let mut report = app
        .dispatch_pointer(pointer(
            Some(node),
            PointerEventKind::Down,
            hint.caret(),
            PointerButtons::new(true, false, false),
        ))
        .expect("down");
    report.merge(press(app, node, hint, modifiers));
    report.merge(
        app.dispatch_pointer(pointer(
            Some(node),
            PointerEventKind::Up,
            hint.caret(),
            PointerButtons::NONE,
        ))
        .expect("up"),
    );
    report
}

#[test]
fn double_click_selects_the_word_and_triple_click_the_paragraph() {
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

#[test]
fn multiclick_selects_immediately_on_down_and_fourth_click_cycles_back_to_caret() {
    let (mut app, _, editor) = phrase();
    app.focus("editor").expect("focus");
    let hint = TextPressHint::new(Some(8), Some((6, 11)), Some((0, 11)));

    // 第 1 击：单点光标。
    click_sequence(&mut app, editor, hint, trailing());
    assert_eq!(selection(&app, "editor"), Some((8, 8)));

    // 第 2 击按下（尚未抬起）立即选中整词，不先闪退成单点光标。
    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Down,
        hint.caret(),
        PointerButtons::new(true, false, false),
    ))
    .expect("2nd down");
    let second_press = press(&mut app, editor, hint, trailing());
    assert!(second_press.changed(), "2nd down commits word selection");
    assert_eq!(selection(&app, "editor"), Some((6, 11)));
    // 按住期间在同词内微抖不应破坏词选区。
    app.dispatch_pointer(
        pointer(
            Some(editor),
            PointerEventKind::Move,
            Some(9),
            PointerButtons::new(true, false, false),
        )
        .with_drag_word(Some((6, 11)))
        .with_drag_line(Some((0, 11))),
    )
    .expect("jitter within word");
    assert_eq!(selection(&app, "editor"), Some((6, 11)));
    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Up,
        hint.caret(),
        PointerButtons::NONE,
    ))
    .expect("2nd up");
    assert_eq!(selection(&app, "editor"), Some((6, 11)));

    // 第 3 击按下立即扩选到整段（无折叠闪烁）。
    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Down,
        hint.caret(),
        PointerButtons::new(true, false, false),
    ))
    .expect("3rd down");
    press(&mut app, editor, hint, trailing());
    assert_eq!(selection(&app, "editor"), Some((0, 11)));
    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Up,
        hint.caret(),
        PointerButtons::NONE,
    ))
    .expect("3rd up");
    assert_eq!(selection(&app, "editor"), Some((0, 11)));

    // 第 4 击按 Chrome 3 档周期循环回单点光标。
    click_sequence(&mut app, editor, hint, trailing());
    assert_eq!(selection(&app, "editor"), Some((8, 8)));
    assert_eq!(caret(&app, "editor"), 8);
}

#[test]
fn double_click_drag_extends_by_word_and_triple_click_drag_extends_by_paragraph() {
    #[component]
    fn MultiPara() -> MountResult<MountPlan> {
        let text = signal(String::from("alpha beta gamma\ndelta epsilon"));
        view! {
            <text-input
                aria:label="editor"
                multiline={true}
                value={text}
                on:input={move |next: String| text.set(next)}
            />
        }
    }
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <MultiPara /> }).expect("mount");
    let editor = node(&app, "editor");
    app.focus("editor").expect("focus");

    // 双击 "beta" (6..10) 后按住向左拖到 "alpha" (0..5)，再向右拖到 "gamma" (11..16)。
    let beta = TextPressHint::new(Some(8), Some((6, 10)), Some((0, 16)));
    click_sequence(&mut app, editor, beta, trailing());
    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Down,
        beta.caret(),
        PointerButtons::new(true, false, false),
    ))
    .expect("2nd down");
    press(&mut app, editor, beta, trailing());
    assert_eq!(selection(&app, "editor"), Some((6, 10)));

    app.dispatch_pointer(
        pointer(
            Some(editor),
            PointerEventKind::Move,
            Some(2),
            PointerButtons::new(true, false, false),
        )
        .with_drag_word(Some((0, 5)))
        .with_drag_line(Some((0, 16))),
    )
    .expect("word drag left");
    assert_eq!(selection(&app, "editor"), Some((0, 10)));
    assert_eq!(caret(&app, "editor"), 0);

    app.dispatch_pointer(
        pointer(
            Some(editor),
            PointerEventKind::Move,
            Some(13),
            PointerButtons::new(true, false, false),
        )
        .with_drag_word(Some((11, 16)))
        .with_drag_line(Some((0, 16))),
    )
    .expect("word drag right");
    assert_eq!(selection(&app, "editor"), Some((6, 16)));
    assert_eq!(caret(&app, "editor"), 16);

    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Up,
        Some(13),
        PointerButtons::NONE,
    ))
    .expect("word drag up");
    assert_eq!(selection(&app, "editor"), Some((6, 16)));

    // 三击首段 (0..16) 后按住向下拖到第二段 (17..30)：整段扩选。
    click_sequence(&mut app, editor, beta, trailing());
    click_sequence(&mut app, editor, beta, trailing());
    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Down,
        beta.caret(),
        PointerButtons::new(true, false, false),
    ))
    .expect("3rd down");
    press(&mut app, editor, beta, trailing());
    assert_eq!(selection(&app, "editor"), Some((0, 16)));

    app.dispatch_pointer(
        pointer(
            Some(editor),
            PointerEventKind::Move,
            Some(20),
            PointerButtons::new(true, false, false),
        )
        .with_drag_word(Some((17, 22)))
        .with_drag_line(Some((17, 30))),
    )
    .expect("paragraph drag down");
    assert_eq!(selection(&app, "editor"), Some((0, 30)));
    assert_eq!(caret(&app, "editor"), 30);
    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Up,
        Some(20),
        PointerButtons::NONE,
    ))
    .expect("paragraph drag up");
    assert_eq!(selection(&app, "editor"), Some((0, 30)));
}

#[test]
fn shift_multiclick_inside_anchor_micro_jitter_and_dblclick_handler_mutation_are_preserved() {
    // 1. Shift+双击落在原 anchor 所在的同一词内：微移仍在同词内不得收缩选区。
    let (mut app, _, editor) = phrase();
    app.focus("editor").expect("focus");
    app.set_caret_node(editor, 8).expect("caret inside world");
    let world = TextPressHint::new(Some(8), Some((6, 11)), Some((0, 11)));
    let shift = Modifiers::new(true, false, false, false);
    click_sequence(&mut app, editor, world, trailing());
    app.dispatch_pointer(
        pointer(
            Some(editor),
            PointerEventKind::Down,
            world.caret(),
            PointerButtons::new(true, false, false),
        )
        .with_modifiers(shift),
    )
    .expect("shift 2nd down");
    press(&mut app, editor, world, shift);
    assert_eq!(selection(&app, "editor"), Some((6, 11)));
    // 仍在 "world" 词内微移：选区保持完整 (6, 11) 且未收缩为 (6, 8)。
    app.dispatch_pointer(
        pointer(
            Some(editor),
            PointerEventKind::Move,
            Some(7),
            PointerButtons::new(true, false, false),
        )
        .with_modifiers(shift)
        .with_drag_word(Some((6, 11))),
    )
    .expect("micro move inside same word");
    assert_eq!(selection(&app, "editor"), Some((6, 11)));
    app.dispatch_pointer(pointer(
        Some(editor),
        PointerEventKind::Up,
        Some(7),
        PointerButtons::NONE,
    ))
    .expect("up after micro jitter");
    // 词内微移不算拖选，因此紧接着的第 3 击仍可顺利升级为三击选整段！
    click_sequence(&mut app, editor, world, trailing());
    assert_eq!(selection(&app, "editor"), Some((0, 11)));

    // 2. `on:dblclick` 拦截默认并同时把文本替换为更短的新值：回滚与外部重置安全协作，
    //    新值生效且光标被正确夹取到新文本末尾（不越界保留旧偏移 8）。
    #[component]
    fn MutatingDblClick() -> MountResult<MountPlan> {
        let text = signal(String::from("Hello world"));
        let blocked = signal(0usize);
        view! {
            <view>
                <text-input
                    aria:label="editor"
                    value={text}
                    on:input={move |next: String| text.set(next)}
                    on:dblclick={move |event: &mut ClickEvent| {
                        event.prevent_default();
                        blocked.update(|n| *n += 1);
                        text.set(String::from("OK"));
                    }}
                />
                <text aria:label="blocked">{move || blocked.get().to_string()}</text>
            </view>
        }
    }
    let mut app2 = Runtime::with_clock(FakeClock::new());
    app2.mount(|| view! { <MutatingDblClick /> })
        .expect("mount mutating dblclick");
    let ed2 = node(&app2, "editor");
    let hint2 = TextPressHint::new(Some(8), Some((6, 11)), Some((0, 11)));
    click_sequence(&mut app2, ed2, hint2, trailing());
    click_sequence(&mut app2, ed2, hint2, trailing());
    let snap = app2.presentation().expect("snap after mutating dblclick");
    assert_eq!(snap.find_label("editor").unwrap().text_value(), Some("OK"));
    assert_eq!(snap.find_label("blocked").unwrap().text(), "1");
    assert_eq!(caret(&app2, "editor"), 2);
    assert_eq!(
        selection(&app2, "editor"),
        None,
        "prevent_default + shorter replacement must collapse and clamp caret to new length"
    );

    // 3. `Shift`+双击落在原 anchor 外部的词上且发生同词微移：既不错误标记 `dragged` 打断
    //    `Shift`+三击连击链，也不阻断 `on:dblclick` 的 `prevent_default()` 回滚。
    #[component]
    fn ShiftOutsideFixture() -> MountResult<MountPlan> {
        let text = signal(String::from("alpha beta gamma"));
        view! {
            <text-input
                aria:label="editor"
                value={text}
                on:input={move |next: String| text.set(next)}
            />
        }
    }
    let mut app3 = Runtime::with_clock(FakeClock::new());
    app3.mount(|| view! { <ShiftOutsideFixture /> })
        .expect("mount shift outside");
    let ed3 = node(&app3, "editor");
    app3.focus("editor").expect("focus ed3");
    app3.set_caret_node(ed3, 0).expect("anchor at 0");
    let beta_hint = TextPressHint::new(Some(8), Some((6, 10)), Some((0, 16)));
    let shift = Modifiers::new(true, false, false, false);
    // Click 1 at beta with Shift -> extends 0..8 (anchor stays 0).
    click_sequence(&mut app3, ed3, beta_hint, shift);
    assert_eq!(selection(&app3, "editor"), Some((0, 8)));
    // Click 2 (Down+Press) at beta with Shift -> extends 0..10 (anchor_range = (0, 0)).
    app3.dispatch_pointer(
        pointer(
            Some(ed3),
            PointerEventKind::Down,
            beta_hint.caret(),
            PointerButtons::new(true, false, false),
        )
        .with_modifiers(shift),
    )
    .expect("shift 2nd down");
    press(&mut app3, ed3, beta_hint, shift);
    assert_eq!(selection(&app3, "editor"), Some((0, 10)));
    // 同词微移：选区端点仍是 (0, 10)，绝不置 `dragged = true`。
    app3.dispatch_pointer(
        pointer(
            Some(ed3),
            PointerEventKind::Move,
            Some(7),
            PointerButtons::new(true, false, false),
        )
        .with_modifiers(shift)
        .with_drag_word(Some((6, 10))),
    )
    .expect("same-word micro jitter");
    assert_eq!(selection(&app3, "editor"), Some((0, 10)));
    app3.dispatch_pointer(
        pointer(
            Some(ed3),
            PointerEventKind::Up,
            Some(7),
            PointerButtons::NONE,
        )
        .with_modifiers(shift),
    )
    .expect("shift 2nd up");
    // 紧接着第 3 击仍成功触发三击整段扩选 (0, 16)！
    click_sequence(&mut app3, ed3, beta_hint, shift);
    assert_eq!(selection(&app3, "editor"), Some((0, 16)));

    // 4. 跨 `u8::MAX`（第 256 击）仍严格按 3 档循环回到单点，抬起阶段不得被截断到 255 的 `Up` 默认覆写为整段。
    let (mut app4, _, ed4) = phrase();
    app4.focus("editor").expect("focus ed4");
    let h4 = TextPressHint::new(Some(8), Some((6, 11)), Some((0, 11)));
    for _ in 0..256 {
        click_sequence(&mut app4, ed4, h4, trailing());
    }
    assert_eq!(
        selection(&app4, "editor"),
        Some((8, 8)),
        "256th rapid click (cycle 1) must stay collapsed at caret after Up"
    );

    // 5. 被 `on:pointerup` 消费抑制的点击必须重置 `last_click`，下一次点击保持单点（count=1）不误升格为双击。
    #[component]
    fn SuppressedUpFixture() -> MountResult<MountPlan> {
        let text = signal(String::from("Hello world"));
        let suppress = signal(true);
        view! {
            <text-input
                aria:label="editor"
                value={text}
                on:input={move |next: String| text.set(next)}
                on:pointerup={move |event: &mut PointerEvent| {
                    if suppress.get() {
                        suppress.set(false);
                        event.consume();
                    }
                }}
            />
        }
    }
    let mut app5 = Runtime::with_clock(FakeClock::new());
    app5.mount(|| view! { <SuppressedUpFixture /> })
        .expect("mount suppressed up");
    let ed5 = node(&app5, "editor");
    let h5 = TextPressHint::new(Some(8), Some((6, 11)), Some((0, 11)));
    click_sequence(&mut app5, ed5, h5, trailing());
    click_sequence(&mut app5, ed5, h5, trailing());
    assert_eq!(
        selection(&app5, "editor"),
        Some((8, 8)),
        "a click whose pointerup was consumed must reset last_click so the next click starts at count 1"
    );

    // 6. 并发第二触点（pointer_id = 2）的 Down/Press/Up 绝不破坏第一指针（pointer_id = 1）的拖选与点击序列。
    let (mut app6, _, ed6) = phrase();
    let other_btn = node(&app6, "elsewhere");
    app6.focus("editor").expect("focus ed6");
    let h6 = TextPressHint::new(Some(2), Some((0, 5)), Some((0, 11)));
    app6.dispatch_pointer(pointer(
        Some(ed6),
        PointerEventKind::Down,
        Some(2),
        PointerButtons::new(true, false, false),
    ))
    .expect("p1 down");
    app6.dispatch_intent(Intent::press_with_pointer_id(
        ed6,
        h6,
        trailing(),
        Some(PointerType::Mouse),
        Some(1),
    ))
    .expect("p1 press");
    // 第二指按下（连同宿主发送的带 pointer_id=2 的 Press intent，分别命中同一输入与另一元素）并抬起，
    // 绝不清掉第一指的 text_press 或 sequence。
    let p2_down = PointerInput::new(
        PointerEventKind::Down,
        2,
        PointerType::Touch,
        Point::new(20.0, 10.0),
    )
    .with_primary(false)
    .with_pressure(0.8)
    .with_hit_path(Some(path(ed6)));
    app6.dispatch_pointer(p2_down).expect("p2 down");
    app6.dispatch_intent(Intent::press_with_pointer_id(
        ed6,
        TextPressHint::new(Some(4), Some((0, 5)), Some((0, 11))),
        trailing(),
        Some(PointerType::Touch),
        Some(2),
    ))
    .expect("p2 press on same input");
    app6.dispatch_intent(Intent::press_with_pointer_id(
        other_btn,
        TextPressHint::default(),
        trailing(),
        Some(PointerType::Touch),
        Some(2),
    ))
    .expect("p2 press on other element");
    let p2_up = PointerInput::new(
        PointerEventKind::Up,
        2,
        PointerType::Touch,
        Point::new(20.0, 10.0),
    )
    .with_primary(false)
    .with_pressure(0.0)
    .with_hit_path(Some(path(ed6)));
    app6.dispatch_pointer(p2_up).expect("p2 up");
    // 第一指继续拖选到 8：仍必须保持锚点 2 扩展到 (2, 8)！
    app6.dispatch_pointer(pointer(
        Some(ed6),
        PointerEventKind::Move,
        Some(8),
        PointerButtons::new(true, false, false),
    ))
    .expect("p1 move after p2 down/press/up");
    assert_eq!(
        selection(&app6, "editor"),
        Some((2, 8)),
        "concurrent second pointer down/press/up must not clobber pointer 1's active text drag"
    );

    // 7. 无按键悬停 Move（即使宿主误带旧 caret 提示）必须清除 `text_press` 且绝不扩展选区。
    app6.dispatch_pointer(pointer(
        Some(ed6),
        PointerEventKind::Move,
        Some(11),
        PointerButtons::NONE,
    ))
    .expect("buttonless hover with stale caret");
    assert_eq!(
        selection(&app6, "editor"),
        Some((2, 8)),
        "buttonless hover move must never extend selection even when caret hint is present"
    );

    // 8. 可点击容器包裹多个 `<text-input>`：快速点容器 → 点 first → 点 second 各自保持单点；
    //    在 first 上连续双击正常选词。
    #[component]
    fn ClickableContainerFixture() -> MountResult<MountPlan> {
        let a = signal(String::from("alpha beta"));
        let b = signal(String::from("gamma delta"));
        view! {
            <view aria:label="wrap" on:click={move |_| {}}>
                <text-input aria:label="first" value={a} on:input={move |v: String| a.set(v)} />
                <text-input aria:label="second" value={b} on:input={move |v: String| b.set(v)} />
            </view>
        }
    }
    let mut app8 = Runtime::with_clock(FakeClock::new());
    app8.mount(|| view! { <ClickableContainerFixture /> })
        .expect("mount clickable container");
    let wrap = node(&app8, "wrap");
    let first = node(&app8, "first");
    let second = node(&app8, "second");
    click_sequence(&mut app8, wrap, TextPressHint::default(), trailing());
    let h_first = TextPressHint::new(Some(2), Some((0, 5)), Some((0, 10)));
    let h_second = TextPressHint::new(Some(2), Some((0, 5)), Some((0, 11)));
    click_sequence(&mut app8, first, h_first, trailing());
    assert_eq!(
        selection(&app8, "first"),
        Some((2, 2)),
        "first click into text-input right after clicking ancestor view must stay collapsed"
    );
    click_sequence(&mut app8, second, h_second, trailing());
    assert_eq!(
        selection(&app8, "second"),
        Some((2, 2)),
        "first click into sibling text-input inside clickable ancestor must stay collapsed"
    );
    click_sequence(&mut app8, second, h_second, trailing());
    assert_eq!(
        selection(&app8, "second"),
        Some((0, 5)),
        "second click on the same text-input selects its word"
    );

    // 9. `Shift`+双击自锚点 2（位于 `"alpha"` `(0, 5)` 内部）扩选到 `"beta"` `(6, 10)` 后，
    //    再按住拖回 `"alpha"` 内部：caret=4 应扩展为 `(2, 5)`，caret=1 应反向扩展为 `(2, 0)`。
    let mut app9 = Runtime::with_clock(FakeClock::new());
    app9.mount(|| view! { <ShiftOutsideFixture /> })
        .expect("mount shift anchor-inside");
    let ed9 = node(&app9, "editor");
    app9.focus("editor").expect("focus ed9");
    app9.set_caret_node(ed9, 2).expect("anchor 2 inside alpha");
    click_sequence(&mut app9, ed9, beta_hint, shift);
    app9.dispatch_pointer(
        pointer(
            Some(ed9),
            PointerEventKind::Down,
            beta_hint.caret(),
            PointerButtons::new(true, false, false),
        )
        .with_modifiers(shift),
    )
    .expect("shift dbl down");
    press(&mut app9, ed9, beta_hint, shift);
    assert_eq!(selection(&app9, "editor"), Some((2, 10)));
    app9.dispatch_pointer(
        pointer(
            Some(ed9),
            PointerEventKind::Move,
            Some(4),
            PointerButtons::new(true, false, false),
        )
        .with_modifiers(shift)
        .with_drag_word(Some((0, 5))),
    )
    .expect("drag back into alpha right of anchor");
    assert_eq!(
        selection(&app9, "editor"),
        Some((2, 5)),
        "dragging back into anchor's word on right side of anchor 2 must select 2..5"
    );
    app9.dispatch_pointer(
        pointer(
            Some(ed9),
            PointerEventKind::Move,
            Some(1),
            PointerButtons::new(true, false, false),
        )
        .with_modifiers(shift)
        .with_drag_word(Some((0, 5))),
    )
    .expect("drag back into alpha left of anchor");
    assert_eq!(
        selection(&app9, "editor"),
        Some((0, 2)),
        "dragging back into anchor's word on left side of anchor 2 must select 0..2"
    );
}
