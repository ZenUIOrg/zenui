//! 自动/手动激活、指针激活与 typeahead 的选择矩阵。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::kernel::Command;
use zenui_behavior::tabs::{TabsConfig, TabsEvent};

use super::support::{apply, blocked, items, labeled, select, start, text};

#[test]
fn pointer_activation_moves_the_tab_stop_and_selects() {
    let (behavior, state) = start(TabsConfig::manual(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, TabsEvent::Select(2));
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(out.state.selected(), Some(2));
    assert_eq!(out.state.tab_stop(), Some(2));
    assert_eq!(out.commands, vec![select("c", 2, ChangeReason::ItemPress)]);
}

#[test]
fn disabled_tabs_cannot_be_selected() {
    let (behavior, state) = start(
        TabsConfig::automatic(),
        blocked(&["a", "b"], &[false, true]),
    );
    let out = apply(&behavior, &state, TabsEvent::Select(1));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
    assert_eq!(out.state.selected(), None);
}

#[test]
fn typeahead_moves_and_selects_in_automatic_mode() {
    let (behavior, state) = start(
        TabsConfig::automatic(),
        labeled(&[("a", "Alpha"), ("b", "Beta"), ("c", "Gamma")]),
    );
    let out = apply(&behavior, &state, TabsEvent::Focus(0));

    let out = apply(&behavior, &out.state, text("b", 0));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.selected(), Some(1));
    assert_eq!(
        out.commands,
        vec![
            Command::Focus("b"),
            select("b", 1, ChangeReason::ListNavigation)
        ]
    );
    assert_eq!(out.state.typeahead_buffer(), "b");
}

#[test]
fn typeahead_only_moves_focus_in_manual_mode() {
    let (behavior, state) = start(
        TabsConfig::manual(),
        labeled(&[("a", "Alpha"), ("b", "Beta")]),
    );
    let out = apply(&behavior, &state, text("b", 0));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.selected(), None);
    assert_eq!(out.commands, vec![Command::Focus("b")]);
}

#[test]
fn typeahead_accumulates_and_resets_after_the_timeout() {
    let (behavior, state) = start(
        TabsConfig::automatic(),
        labeled(&[("a", "Alpha"), ("b", "Beta"), ("c", "Bravo")]),
    );
    let out = apply(&behavior, &state, text("b", 0));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.typeahead_buffer(), "b");

    // 在默认 500ms 超时内继续输入：查询变成 "br"，匹配 Bravo。
    let out = apply(&behavior, &out.state, text("r", 100));
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(out.state.typeahead_buffer(), "br");
    assert_eq!(out.state.selected(), Some(2));

    // 超过超时后从新输入重新累积。
    let out = apply(&behavior, &out.state, text("b", 700));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.typeahead_buffer(), "b");
    assert_eq!(out.state.selected(), Some(1));
}

#[test]
fn repeated_characters_cycle_through_matching_tabs() {
    let (behavior, state) = start(
        TabsConfig::automatic(),
        labeled(&[
            ("a", "Alpha"),
            ("b", "Beta"),
            ("c", "Bravo"),
            ("d", "Gamma"),
        ]),
    );
    let out = apply(&behavior, &state, text("b", 0));
    assert_eq!(out.state.active(), Some(1));

    let out = apply(&behavior, &out.state, text("b", 100));
    assert_eq!(
        out.state.active(),
        Some(2),
        "the second b cycles to the next matching tab"
    );
    let out = apply(&behavior, &out.state, text("b", 200));
    assert_eq!(
        out.state.active(),
        Some(1),
        "cycling wraps back to the first match"
    );
}

#[test]
fn typeahead_skips_disabled_tabs() {
    let (behavior, state) = start(
        TabsConfig::automatic(),
        vec![
            zenui_behavior::roving::RovingItem::disabled("a", "Alpha"),
            zenui_behavior::roving::RovingItem::new("b", "Beta"),
        ],
    );
    let out = apply(&behavior, &state, text("a", 0));
    assert!(out.commands.is_empty());
    assert_eq!(out.state.active(), None);
    assert_eq!(out.state.selected(), None);
}

#[test]
fn empty_and_control_text_is_ignored() {
    let (behavior, state) = start(TabsConfig::automatic(), items(&["a", "b"]));
    for payload in ["", "\u{7}"] {
        let out = apply(&behavior, &state, text(payload, 0));
        assert!(!out.changed);
        assert!(out.commands.is_empty());
        assert_eq!(out.state.active(), None);
    }
}
