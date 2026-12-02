//! 焦点事件、tab stop 记忆与 typeahead 生命周期。

use zenui_behavior::selection::SelectionOwnership;
use zenui_behavior::tabs::{TabsConfig, TabsEvent};

use super::support::{apply, blocked, items, start, text};

#[test]
fn external_focus_selects_only_in_automatic_mode() {
    let (automatic, state) = start(TabsConfig::automatic(), items(&["a", "b"]));
    let out = apply(&automatic, &state, TabsEvent::Focus(1));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.selected(), Some(1));

    let (manual, state) = start(TabsConfig::manual(), items(&["a", "b"]));
    let out = apply(&manual, &state, TabsEvent::Focus(1));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.selected(), None);
    assert!(out.commands.is_empty());
}

#[test]
fn focus_on_a_disabled_tab_is_recorded_but_not_selected() {
    let (behavior, state) = start(
        TabsConfig::automatic(),
        blocked(&["a", "b"], &[false, true]),
    );
    let out = apply(&behavior, &state, TabsEvent::Focus(1));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.selected(), None);
    assert!(out.commands.is_empty());
    assert_eq!(out.state.tab_stop(), Some(0));
}

#[test]
fn focus_lost_clears_typeahead_but_keeps_navigation() {
    let (behavior, state) = start(TabsConfig::automatic(), items(&["a", "b"]));
    let out = apply(&behavior, &state, text("b", 0));
    assert_eq!(out.state.typeahead_buffer(), "b");
    assert_eq!(out.state.active(), Some(1));

    let out = apply(&behavior, &out.state, TabsEvent::FocusLost);
    assert_eq!(out.state.typeahead_buffer(), "");
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.selected(), Some(1));
}

#[test]
fn controlled_selection_sets_the_tab_stop_without_moving_focus() {
    let config = TabsConfig::automatic().selection(SelectionOwnership::Controlled);
    let (behavior, state) = start(config, items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, TabsEvent::SetSelected(Some(2)));
    assert_eq!(out.state.selected(), Some(2));
    assert_eq!(out.state.tab_stop(), Some(2));
    assert_eq!(out.state.active(), Some(2));
    assert!(
        out.commands.is_empty(),
        "syncing a value does not issue a focus command"
    );
}

#[test]
fn preferred_tab_drives_the_tab_stop_when_nothing_is_remembered() {
    let (behavior, state) = start(TabsConfig::automatic(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, TabsEvent::SetPreferred(Some(1)));
    assert_eq!(out.state.preferred(), Some(1));
    assert_eq!(out.state.tab_stop(), Some(1));
    assert_eq!(out.state.active(), None);
}
