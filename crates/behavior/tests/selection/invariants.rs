//! 跨转移的不变量：空模型、禁用目标、键身份与 stale 值。

use zenui_behavior::selection::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionMove, SelectionOutcome,
};

use crate::support::{control, model, plain, shift};

#[test]
fn empty_model_ignores_every_interaction_without_state() {
    let mut model = model(SelectionMode::Multiple, &[]);
    let events = [
        SelectionEvent::Pointer {
            key: "a",
            modifiers: plain(),
        },
        SelectionEvent::Keyboard {
            key: "a",
            modifiers: control(),
        },
        SelectionEvent::Replace("a"),
        SelectionEvent::Toggle("a"),
        SelectionEvent::Extend {
            key: "a",
            additive: true,
        },
        SelectionEvent::SetActive("a"),
        SelectionEvent::MoveActive {
            motion: SelectionMove::Next,
            modifiers: shift(),
        },
        SelectionEvent::SelectAll,
        SelectionEvent::Clear,
    ];

    for event in events {
        let update = model.apply(event);
        assert!(
            matches!(
                update.outcome(),
                SelectionOutcome::Ignored | SelectionOutcome::Unchanged
            ),
            "unexpected outcome {:?}",
            update.outcome()
        );
        assert!(update.selection().is_empty());
        assert!(model.selected().is_empty());
        assert_eq!(model.active(), None);
        assert_eq!(model.anchor(), None);
    }
}

#[test]
fn disabled_items_are_never_selected_active_or_anchored_by_interaction() {
    let mut model = crate::support::model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.set_items([
        SelectionItem::new("a"),
        SelectionItem::disabled("b"),
        SelectionItem::new("c"),
    ]);
    model.replace("a");

    let attempts = [
        model.replace("b"),
        model.toggle("b"),
        model.extend("b", true),
        model.pointer("b", plain()),
        model.keyboard("b", control()),
        model.set_active("b"),
    ];

    for update in attempts {
        assert_eq!(update.outcome(), SelectionOutcome::Ignored);
    }
    assert_eq!(model.selected(), ["a"]);
    assert_eq!(model.active(), Some(&"a"));
    assert_eq!(model.anchor(), Some(&"a"));
    assert!(!model.is_selected(&"b"));
}

#[test]
fn selection_is_keyed_and_survives_repeated_reorders() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("b");
    model.toggle("d");

    model.set_items(crate::support::items(&["d", "a", "c", "b"]));
    model.set_items(crate::support::items(&["c", "b", "d", "a"]));
    model.set_items(crate::support::items(&["a", "b", "c", "d"]));

    assert_eq!(model.selected(), ["b", "d"]);
    assert!(model.is_selected(&"b"));
    assert!(model.is_selected(&"d"));
    assert!(!model.is_selected(&"a"));
}

#[test]
fn active_highlight_does_not_imply_selection_in_multiple_mode() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);

    model.move_active(SelectionMove::Next, plain());
    model.move_active(SelectionMove::Next, plain());

    assert_eq!(model.active(), Some(&"b"));
    assert!(model.selected().is_empty());
}

#[test]
fn stale_selected_keys_remain_visible_to_the_controller() {
    let mut model = model(SelectionMode::Multiple, &["a", "b"]);
    model.set_selected(["a", "ghost"]);

    assert!(model.is_selected(&"ghost"));
    assert!(!model.is_selectable(&"ghost"));
    assert_eq!(model.toggle("ghost").outcome(), SelectionOutcome::Ignored);
    assert!(model.is_selected(&"ghost"));
    assert_eq!(model.selected(), ["a", "ghost"]);
}

#[test]
fn select_all_after_refiltering_keeps_the_restored_selection() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("b");
    model.set_items(crate::support::items(&["a", "c"]));

    model.select_all();
    assert_eq!(model.selected(), ["b", "a", "c"]);

    model.set_items(crate::support::items(&["a", "b", "c"]));
    assert_eq!(model.selected(), ["b", "a", "c"]);
    assert!(model.is_selected(&"b"));
    assert!(model.stale_selected().is_empty());
}

#[test]
fn add_then_remove_round_trips_to_the_original_selection() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("b");

    model.toggle("a");
    model.toggle("c");
    assert_eq!(model.selected(), ["b", "a", "c"]);

    model.toggle("a");
    model.toggle("c");

    assert_eq!(model.selected(), ["b"]);
}

#[test]
fn range_extension_respects_item_order_not_key_order() {
    let mut model = model(SelectionMode::Multiple, &["c", "a", "d", "b"]);
    model.replace("d");

    model.extend("a", false);

    assert_eq!(model.selected(), ["a", "d"]);
    assert_eq!(model.anchor(), Some(&"d"));
}
