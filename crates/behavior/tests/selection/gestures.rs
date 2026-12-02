//! 指针与键盘修饰键组合到选择意图的映射。

use zenui_behavior::selection::{SelectionItem, SelectionMode, SelectionOutcome};
use zenui_view::Modifiers;

use crate::support::{control, control_shift, meta, model, plain, shift};

#[test]
fn pointer_without_modifiers_replaces_the_selection() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("a");
    model.toggle("b");
    assert_eq!(model.selected(), ["a", "b"]);

    model.pointer("c", plain());

    assert_eq!(model.selected(), ["c"]);
    assert_eq!(model.active(), Some(&"c"));
    assert_eq!(model.anchor(), Some(&"c"));
}

#[test]
fn pointer_with_control_or_meta_toggles_one_item() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("a");

    model.pointer("b", control());
    assert_eq!(model.selected(), ["a", "b"]);

    model.pointer("b", meta());
    assert_eq!(model.selected(), ["a"]);

    model.pointer("a", control());
    assert!(model.selected().is_empty());
}

#[test]
fn pointer_with_shift_extends_a_replacing_range() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("b");

    model.pointer("c", shift());
    assert_eq!(model.selected(), ["b", "c"]);

    // 连续 Shift 点击共享同一 anchor，范围替换而不是累积。
    model.pointer("d", shift());
    assert_eq!(model.selected(), ["b", "c", "d"]);
    assert_eq!(model.anchor(), Some(&"b"));
}

#[test]
fn pointer_with_control_shift_extends_an_additive_range() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d", "e"]);
    model.replace("a");
    model.pointer("c", shift());
    assert_eq!(model.selected(), ["a", "b", "c"]);

    model.pointer("e", control_shift());

    assert_eq!(model.selected(), ["a", "b", "c", "d", "e"]);
}

#[test]
fn pointer_ignoring_alt_still_replaces() {
    let mut model = model(SelectionMode::Multiple, &["a", "b"]);
    model.replace("a");

    model.pointer("b", Modifiers::new(false, false, true, false));

    assert_eq!(model.selected(), ["b"]);
}

#[test]
fn keyboard_without_modifiers_toggles_in_multiple_mode() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("a");

    model.keyboard("c", plain());

    assert_eq!(model.selected(), ["a", "c"]);

    model.keyboard("c", plain());
    assert_eq!(model.selected(), ["a"]);
}

#[test]
fn keyboard_without_modifiers_replaces_in_single_mode() {
    let mut model = model(SelectionMode::Single, &["a", "b"]);
    model.replace("a");

    model.keyboard("b", plain());

    assert_eq!(model.selected(), ["b"]);
}

#[test]
fn keyboard_with_shift_extends_a_range() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("b");

    model.keyboard("d", shift());

    assert_eq!(model.selected(), ["b", "c", "d"]);
}

#[test]
fn keyboard_with_control_shift_extends_additively() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d", "e"]);
    model.replace("a");
    model.keyboard("b", control_shift());
    model.keyboard("d", control_shift());

    assert_eq!(model.selected(), ["a", "b", "c", "d"]);
}

#[test]
fn pointer_and_keyboard_agree_on_disabled_targets() {
    let mut model = crate::support::model(SelectionMode::Multiple, &["a", "b"]);
    model.set_items([SelectionItem::new("a"), SelectionItem::disabled("b")]);
    model.replace("a");

    assert_eq!(
        model.pointer("b", plain()).outcome(),
        SelectionOutcome::Ignored
    );
    assert_eq!(
        model.keyboard("b", control()).outcome(),
        SelectionOutcome::Ignored
    );
    assert_eq!(model.selected(), ["a"]);
}
