//! 项列表变化：重排、过滤、删除、禁用与重复键。

use zenui_behavior::selection::{
    SelectionItem, SelectionMode, SelectionModel, SelectionMove, SelectionOutcome,
};

use crate::support::{items, model, plain};

#[test]
fn reorder_keeps_selection_active_and_anchor_by_key() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("b");
    model.toggle("d");
    model.set_active("b");

    model.set_items(items(&["d", "c", "b", "a"]));

    assert_eq!(model.selected(), ["b", "d"]);
    assert!(model.is_selected(&"b"));
    assert!(model.is_selected(&"d"));
    assert_eq!(model.active(), Some(&"b"));
    assert_eq!(model.anchor(), Some(&"d"));
    assert_eq!(model.position(&"b"), Some(2));
}

#[test]
fn filtering_keeps_hidden_selections_and_reports_them_stale() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("b");
    model.toggle("d");

    model.set_items(items(&["a", "b", "c"]));

    assert_eq!(model.selected(), ["b", "d"]);
    assert_eq!(model.stale_selected(), ["d"]);
    assert!(model.has_stale_selected());
    assert!(!model.is_selectable(&"d"));

    let update = model.select_all();
    assert_eq!(update.outcome(), SelectionOutcome::Applied);
    assert_eq!(model.selected(), ["b", "d", "a", "c"]);
    // 全选合并可见启用项，但不制造也不清理 stale 键。
    assert_eq!(model.stale_selected(), ["d"]);
}

#[test]
fn removing_the_active_item_moves_to_the_nearest_surviving_item() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("c");

    model.set_items(items(&["a", "b", "d"]));

    assert_eq!(model.active(), Some(&"d"));
    assert_eq!(model.selected(), ["c"]);
}

#[test]
fn removing_the_active_last_item_clamps_to_the_new_end() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("c");

    model.set_items(items(&["a", "b"]));

    assert_eq!(model.active(), Some(&"b"));
}

#[test]
fn emptying_items_clears_active_and_anchor_but_keeps_selection() {
    let mut model = model(SelectionMode::Multiple, &["a", "b"]);
    model.replace("b");
    model.toggle("a");

    model.set_items(Vec::<SelectionItem<&'static str>>::new());

    assert!(model.is_empty());
    assert_eq!(model.active(), None);
    assert_eq!(model.anchor(), None);
    assert_eq!(model.selected(), ["b", "a"]);
    assert_eq!(model.stale_selected(), ["b", "a"]);
}

#[test]
fn anchor_falls_back_to_active_when_its_key_is_removed() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("b");
    model.move_active(SelectionMove::Next, plain());
    assert_eq!(model.active(), Some(&"c"));
    assert_eq!(model.anchor(), Some(&"b"));

    model.set_items(items(&["a", "c", "d"]));

    assert_eq!(model.anchor(), Some(&"c"));
    model.extend("d", false);
    assert_eq!(model.selected(), ["c", "d"]);
}

#[test]
fn disabling_the_active_item_moves_to_the_nearest_enabled_item() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("b");

    model.set_items([
        SelectionItem::new("a"),
        SelectionItem::disabled("b"),
        SelectionItem::new("c"),
        SelectionItem::new("d"),
    ]);

    assert_eq!(model.active(), Some(&"c"));
    // anchor 键仍存活，即使禁用也保留；范围从它的位置开始并跳过它。
    assert_eq!(model.anchor(), Some(&"b"));
    model.extend("d", false);
    assert_eq!(model.selected(), ["c", "d"]);
}

#[test]
fn disabling_the_last_active_item_scans_backwards() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c"]);
    model.replace("c");

    model.set_items([
        SelectionItem::new("a"),
        SelectionItem::new("b"),
        SelectionItem::disabled("c"),
    ]);

    assert_eq!(model.active(), Some(&"b"));
}

#[test]
fn disabling_a_selected_item_does_not_deselect_it() {
    let mut model = model(SelectionMode::Multiple, &["a", "b", "c", "d"]);
    model.replace("b");
    model.toggle("d");

    model.set_items([
        SelectionItem::new("a"),
        SelectionItem::disabled("b"),
        SelectionItem::new("c"),
        SelectionItem::new("d"),
    ]);

    assert_eq!(model.selected(), ["b", "d"]);
    assert!(model.is_selected(&"b"));
    assert!(model.stale_selected().is_empty());
}

#[test]
fn duplicate_item_keys_keep_the_first_occurrence() {
    let mut model = SelectionModel::with_items(
        SelectionMode::Multiple,
        [
            SelectionItem::new("a"),
            SelectionItem::disabled("a"),
            SelectionItem::new("b"),
        ],
    );

    assert_eq!(model.items().len(), 2);
    assert!(model.is_selectable(&"a"));
    assert_eq!(model.items()[0].key(), &"a");

    model.select_all();
    assert_eq!(model.selected(), ["a", "b"]);
}

#[test]
fn all_disabled_items_leave_no_active_after_reconcile() {
    let mut model = model(SelectionMode::Multiple, &["a", "b"]);
    model.replace("a");

    model.set_items([SelectionItem::disabled("a"), SelectionItem::disabled("b")]);

    assert_eq!(model.active(), None);
    // anchor 键仍存活，即使禁用也保留；它不会再产生可选的 active。
    assert_eq!(model.anchor(), Some(&"a"));
    assert_eq!(model.selected(), ["a"]);
}
