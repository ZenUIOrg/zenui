//! 方向键、Home/End、循环、禁用跳过与激活键矩阵。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::kernel::Command;
use zenui_behavior::tabs::{TabsConfig, TabsEvent};
use zenui_view::Key;

use super::support::{apply, blocked, items, select, start};

#[test]
fn automatic_arrows_move_focus_and_selection() {
    let (behavior, state) = start(TabsConfig::automatic(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, TabsEvent::Focus(0));
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.state.selected(), Some(0));
    assert_eq!(out.commands, vec![select("a", 0, ChangeReason::FocusIn)]);

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.selected(), Some(1));
    assert_eq!(
        out.commands,
        vec![
            Command::Focus("b"),
            select("b", 1, ChangeReason::ListNavigation)
        ],
        "focus moves before the automatic selection"
    );

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowLeft));
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.state.selected(), Some(0));
    assert_eq!(
        out.commands,
        vec![
            Command::Focus("a"),
            select("a", 0, ChangeReason::ListNavigation)
        ]
    );
}

#[test]
fn home_and_end_select_the_logical_edges() {
    let (behavior, state) = start(TabsConfig::automatic(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, TabsEvent::Focus(1));

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::End));
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(out.state.selected(), Some(2));
    assert_eq!(
        out.commands,
        vec![
            Command::Focus("c"),
            select("c", 2, ChangeReason::ListNavigation)
        ]
    );

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::Home));
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.state.selected(), Some(0));
    assert_eq!(
        out.commands,
        vec![
            Command::Focus("a"),
            select("a", 0, ChangeReason::ListNavigation)
        ]
    );
}

#[test]
fn arrows_wrap_and_skip_disabled_tabs() {
    let (behavior, state) = start(
        TabsConfig::automatic(),
        blocked(&["a", "b", "c"], &[false, true, false]),
    );
    let out = apply(&behavior, &state, TabsEvent::Focus(0));

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(2), "the disabled tab is skipped");
    assert_eq!(out.state.selected(), Some(2));
    assert_eq!(
        out.commands,
        vec![
            Command::Focus("c"),
            select("c", 2, ChangeReason::ListNavigation)
        ]
    );

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(
        out.state.active(),
        Some(0),
        "the last tab wraps to the first"
    );
    assert_eq!(out.state.selected(), Some(0));

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowLeft));
    assert_eq!(out.state.active(), Some(2), "the first tab wraps backwards");
}

#[test]
fn clamped_arrows_keep_the_state_at_the_edges() {
    let config = TabsConfig::automatic().wrap(false);
    let (behavior, state) = start(config, items(&["a", "b"]));
    let out = apply(&behavior, &state, TabsEvent::Focus(0));

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowLeft));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.state.selected(), Some(0));

    let out = apply(&behavior, &out.state, TabsEvent::Focus(1));
    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
    assert_eq!(out.state.active(), Some(1));
}

#[test]
fn vertical_and_unmapped_keys_are_not_consumed() {
    let (behavior, state) = start(TabsConfig::automatic(), items(&["a", "b"]));
    let out = apply(&behavior, &state, TabsEvent::Focus(0));

    for key in [
        Key::ArrowDown,
        Key::ArrowUp,
        Key::Tab,
        Key::Character('x'),
        Key::Other,
    ] {
        let out = apply(&behavior, &out.state, TabsEvent::Key(key));
        assert!(!out.changed, "{key:?} is not a tablist navigation key");
        assert!(out.commands.is_empty());
        assert_eq!(out.state.active(), Some(0));
    }
}

#[test]
fn manual_activation_arrows_move_focus_only() {
    let (behavior, state) = start(TabsConfig::manual(), items(&["a", "b"]));
    let out = apply(&behavior, &state, TabsEvent::Focus(0));
    assert!(out.commands.is_empty());
    assert_eq!(out.state.selected(), None);

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.selected(), None);
    assert_eq!(out.commands, vec![Command::Focus("b")]);

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::Enter));
    assert_eq!(out.state.selected(), Some(1));
    assert_eq!(out.commands, vec![select("b", 1, ChangeReason::ItemPress)]);
}

#[test]
fn enter_without_a_focused_tab_uses_the_tab_stop() {
    let (behavior, state) = start(TabsConfig::manual(), items(&["a", "b"]));
    assert_eq!(state.tab_stop(), Some(0));

    let out = apply(&behavior, &state, TabsEvent::Key(Key::Enter));
    assert_eq!(out.state.selected(), Some(0));
    assert_eq!(out.commands, vec![select("a", 0, ChangeReason::ItemPress)]);
}

#[test]
fn activating_an_already_selected_tab_is_idempotent() {
    let (behavior, state) = start(TabsConfig::manual(), items(&["a", "b"]));
    let out = apply(&behavior, &state, TabsEvent::Focus(0));
    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::Space));
    assert_eq!(out.state.selected(), Some(0));
    assert_eq!(out.commands, vec![select("a", 0, ChangeReason::ItemPress)]);

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::Space));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
    assert_eq!(out.state.selected(), Some(0));
}
