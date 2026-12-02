//! 受控/非受控值：提案、父级同步与 stale 键保留。

use zenui_behavior::selection::{
    SelectionEvent, SelectionMode, SelectionModel, SelectionMove, SelectionOutcome,
};

use crate::support::{model, plain, shift};

#[test]
fn controlled_pointer_proposes_without_committing() {
    let mut model = SelectionModel::controlled(SelectionMode::Multiple);
    model.set_items(crate::support::items(&["a", "b", "c"]));

    let update = model.pointer("b", plain());

    assert_eq!(update.outcome(), SelectionOutcome::Applied);
    assert_eq!(update.selection(), ["b"]);
    assert!(model.selected().is_empty());
    // active/anchor 是模型本地状态，受控模式下仍然移动。
    assert_eq!(model.active(), Some(&"b"));
    assert_eq!(model.anchor(), Some(&"b"));

    let commit = model.set_selected(update.into_selection());
    assert_eq!(commit.outcome(), SelectionOutcome::Applied);
    assert_eq!(model.selected(), ["b"]);
}

#[test]
fn controlled_active_moves_do_not_signal_a_selection_change() {
    let mut model = SelectionModel::controlled(SelectionMode::Multiple);
    model.set_items(crate::support::items(&["a", "b", "c"]));
    model.set_selected(["a"]);

    let move_update = model.apply(SelectionEvent::MoveActive {
        motion: SelectionMove::Next,
        modifiers: plain(),
    });

    assert!(move_update.changed());
    assert!(!move_update.selection_changed());
    assert_eq!(move_update.selection(), ["a"]);

    let click_update = model.apply(SelectionEvent::Pointer {
        key: "b",
        modifiers: plain(),
    });
    assert!(click_update.selection_changed());
    assert_eq!(click_update.selection(), ["b"]);
}

#[test]
fn controlled_range_proposal_uses_the_committed_selection_as_origin() {
    let mut model = SelectionModel::controlled(SelectionMode::Multiple);
    model.set_items(crate::support::items(&["a", "b", "c", "d"]));
    model.set_selected(["b"]);
    model.pointer("b", plain());

    let update = model.pointer("d", shift());

    assert_eq!(update.selection(), ["b", "c", "d"]);
    assert_eq!(model.selected(), ["b"]);
}

#[test]
fn controlled_set_selected_keeps_unknown_keys_and_exposes_them_stale() {
    let mut model = SelectionModel::controlled(SelectionMode::Multiple);
    model.set_items(crate::support::items(&["a", "b"]));

    let update = model.set_selected(["a", "ghost"]);

    assert_eq!(update.outcome(), SelectionOutcome::Applied);
    assert_eq!(model.selected(), ["a", "ghost"]);
    assert_eq!(model.stale_selected(), ["ghost"]);
    assert!(model.has_stale_selected());
}

#[test]
fn controlled_item_updates_never_drop_committed_keys() {
    let mut model = SelectionModel::controlled(SelectionMode::Multiple);
    model.set_items(crate::support::items(&["a", "b", "c"]));
    model.set_selected(["a", "ghost"]);
    model.set_active("b");

    model.set_items(crate::support::items(&["a", "c"]));

    assert_eq!(model.selected(), ["a", "ghost"]);
    assert_eq!(model.stale_selected(), ["ghost"]);
    // b 被移除后，active 按旧下标移到剩余项中的最近位置。
    assert_eq!(model.active(), Some(&"c"));
}

#[test]
fn controlled_select_all_proposal_keeps_hidden_selected_keys() {
    let mut model = SelectionModel::controlled(SelectionMode::Multiple);
    model.set_items(crate::support::items(&["a", "b", "c"]));
    model.set_selected(["a", "ghost"]);
    model.set_items(crate::support::items(&["a", "c"]));

    let update = model.select_all();

    assert_eq!(update.selection(), ["a", "ghost", "c"]);
    assert_eq!(model.selected(), ["a", "ghost"]);
}

#[test]
fn controlled_single_mode_rejects_multi_value_sync_without_dropping_keys() {
    let mut model = SelectionModel::controlled(SelectionMode::Single);
    model.set_items(crate::support::items(&["a", "b"]));
    model.set_selected(["a"]);

    let update = model.set_selected(["a", "b"]);

    assert_eq!(update.outcome(), SelectionOutcome::Unsupported);
    assert_eq!(update.selection(), ["a"]);
    assert_eq!(model.selected(), ["a"]);
}

#[test]
fn controlled_clear_proposes_empty_and_waits_for_sync() {
    let mut model = SelectionModel::controlled(SelectionMode::Multiple);
    model.set_items(crate::support::items(&["a", "b"]));
    model.set_selected(["a", "b"]);

    let update = model.clear();

    assert_eq!(update.outcome(), SelectionOutcome::Applied);
    assert!(update.selection().is_empty());
    assert_eq!(model.selected(), ["a", "b"]);

    model.set_selected(update.into_selection());
    assert!(model.selected().is_empty());
}

#[test]
fn controlled_toggle_proposal_keeps_other_committed_keys() {
    let mut model = SelectionModel::controlled(SelectionMode::Multiple);
    model.set_items(crate::support::items(&["a", "b", "c"]));
    model.set_selected(["a", "c"]);

    let update = model.keyboard("c", plain());

    assert_eq!(update.selection(), ["a"]);
    assert_eq!(model.selected(), ["a", "c"]);
}

#[test]
fn uncontrolled_set_selected_is_a_programmatic_replace_with_stale_keys() {
    let mut model = model(SelectionMode::Multiple, &["a", "b"]);

    model.set_selected(["b", "ghost", "b"]);

    assert_eq!(model.selected(), ["b", "ghost"]);
    assert!(model.is_selected(&"ghost"));
    assert_eq!(model.stale_selected(), ["ghost"]);
    assert_eq!(model.active(), None);
}

#[test]
fn set_selected_with_the_same_set_keeps_selection_order() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.set_selected(["b", "a"]);

    let update = model.set_selected(["a", "b"]);

    assert_eq!(update.outcome(), SelectionOutcome::Unchanged);
    assert_eq!(model.selected(), ["b", "a"]);
}

#[test]
fn set_selected_deduplicates_repeated_keys() {
    let mut model = model(SelectionMode::Multiple, &["a", "b"]);

    model.set_selected(["b", "a", "b", "a"]);

    assert_eq!(model.selected(), ["b", "a"]);
}

#[test]
fn single_mode_committed_selection_never_exceeds_one_key() {
    let mut model = model(SelectionMode::Single, &["a", "b", "c"]);
    model.replace("a");
    model.toggle("b");
    model.keyboard("c", plain());
    model.extend("a", true);
    model.pointer("c", plain());

    assert_eq!(model.selected().len(), 1);

    let update = model.set_selected(["a", "b"]);
    assert_eq!(update.outcome(), SelectionOutcome::Unsupported);
    assert_eq!(model.selected().len(), 1);
}
