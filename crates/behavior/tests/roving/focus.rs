//! 焦点命令目标、外部焦点、焦点丢失与成员变化后的 stop 解析。

use zenui_behavior::kernel::Command;
use zenui_behavior::roving::{RovingConfig, RovingEvent};
use zenui_view::Key;

use super::support::{apply, blocked, labeled, start, text};

#[test]
fn focus_commands_target_the_member_not_the_label() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        labeled(&[("tab-a", "Alpha"), ("tab-b", "Beta")]),
    );
    let state = apply(&behavior, &state, RovingEvent::Focus(0)).state;

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(out.commands, vec![Command::Focus("tab-b")]);
    assert_eq!(
        out.state.active_item().map(|item| *item.target()),
        Some("tab-b")
    );

    let out = apply(&behavior, &out.state, text("a", 100));
    assert_eq!(
        out.commands,
        vec![Command::Focus("tab-a")],
        "typeahead emits the target as well"
    );
}

#[test]
fn focus_events_remember_the_member_without_emitting_a_command() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        super::support::items(&["a", "b", "c"]),
    );
    let out = apply(&behavior, &state, RovingEvent::Focus(1));
    assert!(out.changed);
    assert!(out.commands.is_empty());
    assert_eq!(out.state.tab_stop(), Some(1));

    let again = apply(&behavior, &out.state, RovingEvent::Focus(1));
    assert!(
        !again.changed,
        "repeating the same focus is not a transition"
    );
    assert!(again.commands.is_empty());
}

#[test]
fn focus_loss_clears_typeahead_but_keeps_the_remembered_stop() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        super::support::items(&["Alpha", "Beta", "Gamma"]),
    );
    let out = apply(&behavior, &state, text("b", 0));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.typeahead_buffer(), "b");

    let out = apply(&behavior, &out.state, RovingEvent::FocusLost);
    assert_eq!(
        out.state.typeahead_buffer(),
        "",
        "the query is dropped on blur"
    );
    assert_eq!(out.state.active(), Some(1), "the remembered stop survives");
    assert_eq!(out.state.tab_stop(), Some(1));
    assert!(out.commands.is_empty());

    let out = apply(&behavior, &out.state, text("a", 100));
    assert_eq!(out.state.active(), Some(0), "the next query starts fresh");
    assert_eq!(out.commands, vec![Command::Focus("Alpha")]);
}

#[test]
fn focus_loss_without_typeahead_is_not_a_transition() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        super::support::items(&["a", "b"]),
    );
    let out = apply(&behavior, &state, RovingEvent::FocusLost);
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}

#[test]
fn a_disabled_member_can_hold_external_focus_but_not_the_tab_stop() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        blocked(&["a", "b", "c"], &[false, true, false]),
    );
    let out = apply(&behavior, &state, RovingEvent::Focus(1));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(
        out.state.tab_stop(),
        Some(0),
        "the tab stop resolves around the disabled member"
    );

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(
        out.state.active(),
        Some(2),
        "movement continues from the recorded index"
    );
}

#[test]
fn items_change_after_focus_keeps_the_stop_or_falls_back() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        super::support::items(&["a", "b", "c"]),
    );
    let state = apply(&behavior, &state, RovingEvent::Focus(2)).state;
    let out = apply(
        &behavior,
        &state,
        RovingEvent::ItemsChanged(super::support::items(&["a", "b"])),
    );
    assert_eq!(out.state.active(), None);
    assert_eq!(out.state.tab_stop(), Some(0));

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(
        out.state.active(),
        Some(0),
        "the next move starts from the first member"
    );
    assert_eq!(out.commands, vec![Command::Focus("a")]);
}
