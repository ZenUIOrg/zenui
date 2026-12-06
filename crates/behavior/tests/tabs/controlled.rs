//! 受控选择：提案/提交边界、stale 值与父级权威。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::selection::SelectionOwnership;
use zenui_behavior::tabs::{TabsConfig, TabsEvent};
use zenui_view::Key;

use super::support::{apply, blocked, items, select, start};

fn controlled() -> TabsConfig {
    TabsConfig::automatic().selection(SelectionOwnership::Controlled)
}

#[test]
fn automatic_moves_propose_selection_without_committing() {
    let (behavior, state) = start(controlled(), items(&["a", "b", "c"]));

    let out = apply(&behavior, &state, TabsEvent::Focus(0));
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.state.selected(), None);
    assert!(!out.state.is_selected(0));
    assert_eq!(out.commands, vec![select("a", 0, ChangeReason::FocusIn)]);

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.selected(), None);
    assert_eq!(
        out.commands,
        vec![
            zenui_behavior::kernel::Command::Focus("b"),
            select("b", 1, ChangeReason::ListNavigation)
        ]
    );

    let out = apply(&behavior, &out.state, TabsEvent::SetSelected(Some(1)));
    assert_eq!(out.state.selected(), Some(1));
    assert!(out.commands.is_empty(), "sync is silent");
}

#[test]
fn sync_is_authoritative_for_stale_and_disabled_indices() {
    let (behavior, state) = start(
        controlled(),
        blocked(&["a", "b", "c"], &[false, true, false]),
    );

    let out = apply(&behavior, &state, TabsEvent::SetSelected(Some(9)));
    assert_eq!(out.state.selected(), None, "an out-of-range value is stale");
    assert!(out.state.has_stale_selection());
    assert!(out.commands.is_empty());

    let out = apply(&behavior, &out.state, TabsEvent::SetSelected(Some(1)));
    assert_eq!(
        out.state.selected(),
        Some(1),
        "the parent may select a disabled tab"
    );
    assert!(out.state.is_selected(1));
    assert_eq!(out.state.tab_stop(), Some(0), "the tab stop skips disabled");
}

#[test]
fn set_selected_none_clears_without_a_command() {
    let (behavior, state) = start(controlled(), items(&["a", "b"]));
    let out = apply(&behavior, &state, TabsEvent::SetSelected(Some(0)));
    let out = apply(&behavior, &out.state, TabsEvent::SetSelected(None));
    assert_eq!(out.state.selected(), None);
    assert!(!out.state.has_stale_selection());
    assert!(out.commands.is_empty());
}

#[test]
fn controlled_manual_moves_never_propose_selection() {
    let config = TabsConfig::manual().selection(SelectionOwnership::Controlled);
    let (behavior, state) = start(config, items(&["a", "b"]));

    let out = apply(&behavior, &state, TabsEvent::Focus(0));
    assert!(out.commands.is_empty());
    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(
        out.commands,
        vec![zenui_behavior::kernel::Command::Focus("b")]
    );
    assert_eq!(out.state.selected(), None);

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::Enter));
    assert_eq!(out.commands, vec![select("b", 1, ChangeReason::ItemPress)]);
    assert_eq!(out.state.selected(), None);
}

#[test]
fn rejected_proposals_leave_the_committed_selection_alone() {
    let (behavior, state) = start(controlled(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, TabsEvent::SetSelected(Some(0)));
    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(
        out.state.selected(),
        Some(0),
        "the parent did not sync the move"
    );
    assert_eq!(
        out.commands[1],
        select("b", 1, ChangeReason::ListNavigation)
    );

    // 父级拒绝后继续移动：新提案仍然针对新焦点。
    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.selected(), Some(0));
    assert_eq!(
        out.commands[1],
        select("c", 2, ChangeReason::ListNavigation)
    );
}

#[test]
fn items_changed_keeps_the_value_and_exposes_stale_indices() {
    let (behavior, state) = start(controlled(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, TabsEvent::SetSelected(Some(2)));
    assert_eq!(out.state.selected(), Some(2));

    let out = apply(
        &behavior,
        &out.state,
        TabsEvent::ItemsChanged(items(&["a", "b"])),
    );
    assert_eq!(out.state.selected(), None);
    assert!(out.state.has_stale_selection());

    let out = apply(
        &behavior,
        &out.state,
        TabsEvent::ItemsChanged(items(&["a", "b", "c"])),
    );
    assert_eq!(
        out.state.selected(),
        Some(2),
        "a stale key becomes visible again when the tab returns"
    );
}

#[test]
fn items_changed_does_not_cancel_a_disabled_selection() {
    let (behavior, state) = start(controlled(), items(&["a", "b"]));
    let out = apply(&behavior, &state, TabsEvent::SetSelected(Some(0)));
    let out = apply(
        &behavior,
        &out.state,
        TabsEvent::ItemsChanged(blocked(&["a", "b"], &[true, false])),
    );
    assert_eq!(out.state.selected(), Some(0));
    assert!(out.state.is_selected(0));
}
