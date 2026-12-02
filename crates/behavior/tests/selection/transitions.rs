//! 显式转移表：替换、切换、全选、清空、active 移动与范围扩展。

use zenui_behavior::selection::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionMove, SelectionOutcome,
};

use crate::support::{model, plain, shift};

#[test]
fn replace_selects_one_key_and_anchors_it() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    let update = model.replace("b");

    assert_eq!(update.outcome(), SelectionOutcome::Applied);
    assert_eq!(update.selection(), ["b"]);
    assert_eq!(model.selected(), ["b"]);
    assert_eq!(model.active(), Some(&"b"));
    assert_eq!(model.anchor(), Some(&"b"));
}

#[test]
fn replace_drops_previous_selection_in_multiple_mode() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("a");
    model.toggle("b");
    assert_eq!(model.selected(), ["a", "b"]);

    model.replace("c");

    assert_eq!(model.selected(), ["c"]);
}

#[test]
fn repeated_replace_is_unchanged() {
    let mut model = model(SelectionMode::Multiple, &["a", "b"]);
    assert_eq!(model.replace("b").outcome(), SelectionOutcome::Applied);

    let update = model.replace("b");

    assert_eq!(update.outcome(), SelectionOutcome::Unchanged);
    assert_eq!(update.selection(), ["b"]);
}

#[test]
fn replace_ignores_disabled_and_stale_keys() {
    let mut model = crate::support::model(SelectionMode::Multiple, &["a", "b"]);
    model.replace("a");
    model.set_items([SelectionItem::new("a"), SelectionItem::disabled("b")]);

    let disabled = model.replace("b");
    assert_eq!(disabled.outcome(), SelectionOutcome::Ignored);
    let stale = model.replace("ghost");
    assert_eq!(stale.outcome(), SelectionOutcome::Ignored);

    assert_eq!(model.selected(), ["a"]);
    assert_eq!(model.active(), Some(&"a"));
    assert_eq!(model.anchor(), Some(&"a"));
}

#[test]
fn toggle_adds_then_removes_without_clearing_others() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("a");

    assert_eq!(model.toggle("c").selection(), ["a", "c"]);
    assert_eq!(model.selected(), ["a", "c"]);
    assert_eq!(model.active(), Some(&"c"));
    assert_eq!(model.anchor(), Some(&"c"));

    assert_eq!(model.toggle("c").selection(), ["a"]);
    assert_eq!(model.selected(), ["a"]);
}

#[test]
fn toggle_in_single_mode_replaces_and_never_empties() {
    let mut model = model(SelectionMode::Single, &["a", "b"]);
    model.replace("a");

    let update = model.toggle("b");

    assert_eq!(update.outcome(), SelectionOutcome::Applied);
    assert_eq!(model.selected(), ["b"]);

    let again = model.toggle("b");
    assert_eq!(again.outcome(), SelectionOutcome::Unchanged);
    assert_eq!(model.selected(), ["b"]);
}

#[test]
fn clear_empties_selection_and_keeps_active_and_anchor() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("b");
    model.toggle("c");

    let update = model.clear();

    assert_eq!(update.outcome(), SelectionOutcome::Applied);
    assert!(model.selected().is_empty());
    assert_eq!(model.active(), Some(&"c"));
    assert_eq!(model.anchor(), Some(&"c"));

    assert_eq!(model.clear().outcome(), SelectionOutcome::Unchanged);
}

#[test]
fn select_all_keeps_existing_order_and_adds_enabled_items() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("c");

    model.select_all();

    assert_eq!(model.selected(), ["c", "a", "b", "d"]);
}

#[test]
fn select_all_skips_disabled_items_and_is_idempotent() {
    let mut model = crate::support::model(SelectionMode::Multiple, &["a", "b"]);
    model.set_items([
        SelectionItem::new("a"),
        SelectionItem::disabled("b"),
        SelectionItem::new("c"),
    ]);

    assert_eq!(model.select_all().selection(), ["a", "c"]);
    assert_eq!(model.select_all().outcome(), SelectionOutcome::Unchanged);
    assert_eq!(model.selected(), ["a", "c"]);
}

#[test]
fn select_all_in_single_mode_is_unsupported() {
    let mut model = model(SelectionMode::Single, &["a", "b"]);
    model.replace("b");

    let update = model.select_all();

    assert_eq!(update.outcome(), SelectionOutcome::Unsupported);
    assert_eq!(model.selected(), ["b"]);
}

#[test]
fn select_all_on_empty_multiple_model_is_unchanged() {
    let mut model = crate::support::model(SelectionMode::Multiple, &[]);

    let update = model.select_all();

    assert_eq!(update.outcome(), SelectionOutcome::Unchanged);
    assert!(model.selected().is_empty());
}

#[test]
fn set_active_moves_highlight_without_touching_selection_or_anchor() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("a");

    let update = model.set_active("c");

    assert_eq!(update.outcome(), SelectionOutcome::Applied);
    assert_eq!(model.active(), Some(&"c"));
    assert_eq!(model.anchor(), Some(&"a"));
    assert_eq!(model.selected(), ["a"]);

    assert_eq!(model.set_active("c").outcome(), SelectionOutcome::Unchanged);
}

#[test]
fn set_active_ignores_disabled_and_stale_keys() {
    let mut model = crate::support::model(SelectionMode::Multiple, &["a", "b"]);
    model.set_items([SelectionItem::new("a"), SelectionItem::disabled("b")]);

    assert_eq!(model.set_active("b").outcome(), SelectionOutcome::Ignored);
    assert_eq!(
        model.set_active("ghost").outcome(),
        SelectionOutcome::Ignored
    );
    assert_eq!(model.active(), None);

    model.clear_active();
    assert_eq!(model.active(), None);
}

#[test]
fn move_active_visits_enabled_items_only_and_clamps_at_edges() {
    let mut model = crate::support::model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.set_items([
        SelectionItem::new("a"),
        SelectionItem::disabled("b"),
        SelectionItem::new("c"),
        SelectionItem::new("d"),
    ]);

    assert_eq!(
        model.move_active(SelectionMove::Next, plain()).outcome(),
        SelectionOutcome::Applied
    );
    assert_eq!(model.active(), Some(&"a"));

    model.move_active(SelectionMove::Next, plain());
    assert_eq!(model.active(), Some(&"c"));
    model.move_active(SelectionMove::Next, plain());
    assert_eq!(model.active(), Some(&"d"));

    assert_eq!(
        model.move_active(SelectionMove::Next, plain()).outcome(),
        SelectionOutcome::Unchanged
    );
    assert_eq!(model.active(), Some(&"d"));

    model.move_active(SelectionMove::Previous, plain());
    assert_eq!(model.active(), Some(&"c"));
    model.move_active(SelectionMove::First, plain());
    assert_eq!(model.active(), Some(&"a"));
    model.move_active(SelectionMove::Last, plain());
    assert_eq!(model.active(), Some(&"d"));
    assert!(model.selected().is_empty());
}

#[test]
fn move_active_previous_from_nowhere_starts_at_the_last_enabled_item() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);

    model.move_active(SelectionMove::Previous, plain());

    assert_eq!(model.active(), Some(&"c"));
}

#[test]
fn move_active_in_single_mode_selects_the_target() {
    let mut model = model(SelectionMode::Single, &["a", "b", "c"]);

    model.move_active(SelectionMove::Next, plain());

    assert_eq!(model.active(), Some(&"a"));
    assert_eq!(model.selected(), ["a"]);
    assert_eq!(model.anchor(), Some(&"a"));
}

#[test]
fn move_active_with_shift_extends_from_the_anchor_and_skips_disabled() {
    let mut model = crate::support::model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.set_items([
        SelectionItem::new("a"),
        SelectionItem::disabled("b"),
        SelectionItem::new("c"),
        SelectionItem::new("d"),
    ]);
    model.replace("a");
    model.move_active(SelectionMove::Next, plain());
    assert_eq!(model.active(), Some(&"c"));

    model.move_active(SelectionMove::Next, shift());

    assert_eq!(model.active(), Some(&"d"));
    assert_eq!(model.selected(), ["a", "c", "d"]);
    assert_eq!(model.anchor(), Some(&"a"));
}

#[test]
fn shift_move_without_anchor_anchors_at_the_previous_active() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.move_active(SelectionMove::Next, plain());
    assert_eq!(model.active(), Some(&"a"));
    assert_eq!(model.anchor(), None);

    model.move_active(SelectionMove::Next, shift());

    assert_eq!(model.anchor(), Some(&"a"));
    assert_eq!(model.active(), Some(&"b"));
    assert_eq!(model.selected(), ["a", "b"]);
}

#[test]
fn extend_without_anchor_or_active_anchors_at_the_target() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);

    model.extend("c", false);

    assert_eq!(model.anchor(), Some(&"c"));
    assert_eq!(model.active(), Some(&"c"));
    assert_eq!(model.selected(), ["c"]);
}

#[test]
fn range_extension_reaches_backwards_and_keeps_the_anchor() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("d");

    model.extend("b", false);

    assert_eq!(model.selected(), ["b", "c", "d"]);
    assert_eq!(model.anchor(), Some(&"d"));
    assert_eq!(model.active(), Some(&"b"));
}

#[test]
fn additive_range_merges_with_existing_selection() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d", "e"]);
    model.replace("a");
    model.extend("b", false);
    model.extend("d", true);

    assert_eq!(model.selected(), ["a", "b", "c", "d"]);
    assert_eq!(model.anchor(), Some(&"a"));
}

#[test]
fn extend_to_disabled_or_stale_target_is_ignored() {
    let mut model = crate::support::model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.set_items([
        SelectionItem::new("a"),
        SelectionItem::disabled("b"),
        SelectionItem::new("c"),
    ]);
    model.replace("a");

    assert_eq!(
        model.extend("b", false).outcome(),
        SelectionOutcome::Ignored
    );
    assert_eq!(
        model.extend("ghost", false).outcome(),
        SelectionOutcome::Ignored
    );
    assert_eq!(model.selected(), ["a"]);
}

#[test]
fn extend_in_single_mode_behaves_like_replace() {
    let mut model = model(SelectionMode::Single, &["a", "b", "c"]);
    model.replace("a");

    model.extend("c", false);

    assert_eq!(model.selected(), ["c"]);
    assert_eq!(model.anchor(), Some(&"c"));
}

#[test]
fn apply_dispatches_each_intent_to_the_same_transition() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);

    model.apply(SelectionEvent::Replace("b"));
    assert_eq!(model.selected(), ["b"]);

    model.apply(SelectionEvent::Toggle("c"));
    assert_eq!(model.selected(), ["b", "c"]);

    // toggle c 把 anchor 移到 c；从 c 扩展到 a 覆盖整个可见范围。
    model.apply(SelectionEvent::Extend {
        key: "a",
        additive: false,
    });
    assert_eq!(model.selected(), ["a", "b", "c"]);

    model.apply(SelectionEvent::SetActive("c"));
    assert_eq!(model.active(), Some(&"c"));

    model.apply(SelectionEvent::SelectAll);
    assert_eq!(model.selected(), ["a", "b", "c"]);

    model.apply(SelectionEvent::Clear);
    assert!(model.selected().is_empty());

    model.apply(SelectionEvent::Keyboard {
        key: "b",
        modifiers: plain(),
    });
    assert_eq!(model.selected(), ["b"]);
}
