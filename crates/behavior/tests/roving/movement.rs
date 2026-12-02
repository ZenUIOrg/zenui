//! 方向、边界、轴向、RTL 与禁用成员矩阵。

use zenui_behavior::kernel::Command;
use zenui_behavior::roving::{RovingAxis, RovingConfig, RovingEvent};
use zenui_runtime::RovingMove;
use zenui_view::Key;

use super::support::{apply, blocked, items, start};

#[test]
fn horizontal_arrows_move_in_logical_order_and_wrap() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&["a", "b", "c"]));
    let state = apply(&behavior, &state, RovingEvent::Focus(0)).state;

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.commands, vec![Command::Focus("b")]);

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(2));

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(
        out.state.active(),
        Some(0),
        "the last member wraps to the first"
    );

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowLeft));
    assert_eq!(
        out.state.active(),
        Some(2),
        "the first member wraps backwards"
    );
    assert_eq!(out.commands, vec![Command::Focus("c")]);
}

#[test]
fn clamping_stops_at_the_edges_without_wrap() {
    let config = RovingConfig {
        wrap: false,
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, items(&["a", "b", "c"]));
    let state = apply(&behavior, &state, RovingEvent::Focus(0)).state;

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowLeft));
    assert!(!out.changed, "a clamped move keeps the state");
    assert_eq!(out.state.active(), Some(0));
    assert!(out.commands.is_empty());

    let state = apply(&behavior, &state, RovingEvent::Focus(2)).state;
    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight));
    assert!(!out.changed);
    assert_eq!(out.state.active(), Some(2));
    assert!(out.commands.is_empty());
}

#[test]
fn without_a_recorded_stop_next_starts_at_the_matching_end() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&["a", "b", "c"]));

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.commands, vec![Command::Focus("a")]);

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowLeft));
    assert_eq!(
        out.state.active(),
        Some(2),
        "previous starts at the last member"
    );
    assert_eq!(out.commands, vec![Command::Focus("c")]);
}

#[test]
fn vertical_ignores_horizontal_arrows_and_maps_up_down() {
    let (behavior, state) = start(RovingConfig::vertical(), items(&["a", "b", "c"]));
    let state = apply(&behavior, &state, RovingEvent::Focus(0)).state;

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowLeft));
    assert!(!out.changed, "the cross axis is not consumed");
    assert!(out.commands.is_empty());

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowDown));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.commands, vec![Command::Focus("b")]);

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowUp));
    assert_eq!(out.state.active(), Some(0));
}

#[test]
fn both_maps_all_four_arrows_along_one_logical_order() {
    let config = RovingConfig::both();
    assert_eq!(config.motion(Key::ArrowLeft), Some(RovingMove::Previous));
    assert_eq!(config.motion(Key::ArrowRight), Some(RovingMove::Next));
    assert_eq!(config.motion(Key::ArrowUp), Some(RovingMove::Previous));
    assert_eq!(config.motion(Key::ArrowDown), Some(RovingMove::Next));

    let (behavior, state) = start(config, items(&["a", "b", "c"]));
    let state = apply(&behavior, &state, RovingEvent::Focus(1)).state;

    assert_eq!(
        apply(&behavior, &state, RovingEvent::Key(Key::ArrowDown))
            .state
            .active(),
        Some(2)
    );
    assert_eq!(
        apply(&behavior, &state, RovingEvent::Key(Key::ArrowUp))
            .state
            .active(),
        Some(0)
    );
    assert_eq!(
        apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight))
            .state
            .active(),
        Some(2)
    );
    assert_eq!(
        apply(&behavior, &state, RovingEvent::Key(Key::ArrowLeft))
            .state
            .active(),
        Some(0)
    );
}

#[test]
fn rtl_swaps_the_horizontal_arrows_but_not_home_and_end() {
    let config = RovingConfig {
        direction: zenui_behavior::roving::RovingDirection::Rtl,
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, items(&["a", "b", "c"]));
    let state = apply(&behavior, &state, RovingEvent::Focus(0)).state;

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowLeft));
    assert_eq!(out.state.active(), Some(1), "left is logical next in RTL");
    assert_eq!(out.commands, vec![Command::Focus("b")]);

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(
        out.state.active(),
        Some(2),
        "right is logical previous in RTL"
    );

    let out = apply(&behavior, &state, RovingEvent::Key(Key::Home));
    assert_eq!(
        out.state.active(),
        Some(0),
        "Home stays at the logical first"
    );
    let out = apply(&behavior, &state, RovingEvent::Key(Key::End));
    assert_eq!(out.state.active(), Some(2), "End stays at the logical last");

    let both = RovingConfig {
        direction: zenui_behavior::roving::RovingDirection::Rtl,
        ..RovingConfig::both()
    };
    let (behavior, state) = start(both, items(&["a", "b", "c"]));
    let state = apply(&behavior, &state, RovingEvent::Focus(1)).state;
    assert_eq!(
        apply(&behavior, &state, RovingEvent::Key(Key::ArrowLeft))
            .state
            .active(),
        Some(2)
    );
    assert_eq!(
        apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight))
            .state
            .active(),
        Some(0)
    );
    assert_eq!(
        apply(&behavior, &state, RovingEvent::Key(Key::ArrowDown))
            .state
            .active(),
        Some(2),
        "vertical direction is unaffected by RTL"
    );
    assert_eq!(
        apply(&behavior, &state, RovingEvent::Key(Key::ArrowUp))
            .state
            .active(),
        Some(0)
    );
}

#[test]
fn disabled_members_are_skipped_in_both_directions() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        blocked(
            &["a", "b", "c", "d", "e"],
            &[false, true, false, true, false],
        ),
    );
    let state = apply(&behavior, &state, RovingEvent::Focus(0)).state;

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(2), "b is skipped");
    assert_eq!(out.commands, vec![Command::Focus("c")]);

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(4), "d is skipped");

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(0), "wrapping skips disabled edges");

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowLeft));
    assert_eq!(
        out.state.active(),
        Some(4),
        "backwards wrap skips disabled edges"
    );

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowLeft));
    assert_eq!(out.state.active(), Some(2));
}

#[test]
fn home_and_end_pick_the_first_and_last_enabled_members() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        blocked(&["a", "b", "c", "d"], &[true, false, false, true]),
    );
    let state = apply(&behavior, &state, RovingEvent::Focus(1)).state;

    let out = apply(&behavior, &state, RovingEvent::Key(Key::Home));
    assert_eq!(out.state.active(), Some(1), "Home skips the disabled head");
    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::End));
    assert_eq!(out.state.active(), Some(2), "End skips the disabled tail");
    assert_eq!(out.commands, vec![Command::Focus("c")]);
}

#[test]
fn disabled_at_the_edges_wraps_to_the_other_end() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        blocked(&["a", "b", "c", "d"], &[true, false, false, true]),
    );
    let state = apply(&behavior, &state, RovingEvent::Focus(2)).state;

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(
        out.state.active(),
        Some(1),
        "wrap lands on the first enabled"
    );
    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowLeft));
    assert_eq!(
        out.state.active(),
        Some(2),
        "backwards wrap lands on the last enabled"
    );
}

#[test]
fn all_disabled_groups_have_no_stop_and_never_move() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        blocked(&["a", "b"], &[true, true]),
    );
    assert_eq!(state.tab_stop(), None);
    assert!(state.active().is_none());

    for key in [Key::ArrowLeft, Key::ArrowRight, Key::Home, Key::End] {
        let out = apply(&behavior, &state, RovingEvent::Key(key));
        assert!(!out.changed, "{key:?} has no target");
        assert!(
            out.commands.is_empty(),
            "{key:?} must not emit a focus command"
        );
        assert!(out.state.active().is_none());
    }
}

#[test]
fn empty_groups_have_no_stop_and_never_move() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&[]));
    assert!(state.is_empty());
    assert_eq!(state.tab_stop(), None);
    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}

#[test]
fn a_single_enabled_member_is_a_no_op_move() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        blocked(&["a", "b"], &[false, true]),
    );
    let state = apply(&behavior, &state, RovingEvent::Focus(0)).state;

    let out = apply(&behavior, &state, RovingEvent::Key(Key::ArrowRight));
    assert!(!out.changed, "the only enabled member is already active");
    assert_eq!(out.state.active(), Some(0));
    assert!(out.commands.is_empty());
}

#[test]
fn non_navigation_keys_are_not_consumed() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&["a", "b"]));
    let state = apply(&behavior, &state, RovingEvent::Focus(0)).state;

    for key in [
        Key::Escape,
        Key::Enter,
        Key::Tab,
        Key::Space,
        Key::Backspace,
        Key::Delete,
        Key::PageUp,
        Key::PageDown,
        Key::ArrowUp,
        Key::ArrowDown,
        Key::Function(5),
        Key::Other,
        Key::Character('a'),
    ] {
        let out = apply(&behavior, &state, RovingEvent::Key(key));
        assert!(!out.changed, "{key:?} is handled by another behavior");
        assert!(out.commands.is_empty(), "{key:?} must not move focus");
        assert_eq!(out.state.active(), Some(0));
    }
}

#[test]
fn every_axis_declares_its_own_cross_axis_silence() {
    let horizontal = RovingConfig::horizontal();
    assert_eq!(horizontal.axis, RovingAxis::Horizontal);
    assert_eq!(horizontal.motion(Key::ArrowUp), None);
    assert_eq!(horizontal.motion(Key::ArrowDown), None);

    let vertical = RovingConfig::vertical();
    assert_eq!(vertical.axis, RovingAxis::Vertical);
    assert_eq!(vertical.motion(Key::ArrowLeft), None);
    assert_eq!(vertical.motion(Key::ArrowRight), None);
}
