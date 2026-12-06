//! 单选组行为的状态矩阵：导航、禁用跳过、RTL、受控提案与选择不变量。

use crate::kernel::ChangeReason;
use crate::kernel::{Behavior, Command};
use crate::roving::{RovingAxis, RovingDirection};
use crate::selection::SelectionOwnership;
use zenui_view::Key;

use super::{RadioBehavior, RadioConfig, RadioEvent, RadioState};

fn items() -> [crate::roving::RovingItem<&'static str>; 4] {
    [
        crate::roving::RovingItem::new("zero", "Zero"),
        crate::roving::RovingItem::new("one", "One"),
        crate::roving::RovingItem::disabled("two", "Two"),
        crate::roving::RovingItem::new("three", "Three"),
    ]
}

fn radio(config: RadioConfig) -> RadioBehavior<&'static str> {
    RadioBehavior::new(config, items())
}

fn step(
    behavior: &RadioBehavior<&'static str>,
    state: &RadioState<&'static str>,
    event: RadioEvent<&'static str>,
) -> (RadioState<&'static str>, Vec<Command<&'static str>>) {
    let (next, commands, _) = behavior.transition(state, event).into_parts();
    (next.unwrap_or_else(|| state.clone()), commands)
}

fn focused(index: usize) -> (RadioBehavior<&'static str>, RadioState<&'static str>) {
    let behavior = radio(RadioConfig::horizontal());
    let initial = behavior.initial();
    let (state, _) = step(&behavior, &initial, RadioEvent::Focus(index));
    (behavior, state)
}

#[test]
fn arrow_navigation_moves_focus_and_selects_in_one_step() {
    let (behavior, state) = focused(0);
    let (next, commands) = step(&behavior, &state, RadioEvent::Key(Key::ArrowRight));
    assert_eq!(next.active(), Some(1));
    assert_eq!(next.selected(), Some(1));
    assert_eq!(
        commands,
        [
            Command::Focus("one"),
            Command::Select {
                target: "one",
                index: 1,
                reason: ChangeReason::ListNavigation,
            }
        ]
    );

    let (next, commands) = step(&behavior, &next, RadioEvent::Key(Key::ArrowLeft));
    assert_eq!(next.selected(), Some(0));
    assert_eq!(commands.len(), 2);
}

#[test]
fn disabled_items_are_skipped_and_wrap_is_configurable() {
    let (behavior, state) = focused(1);
    let (next, _) = step(&behavior, &state, RadioEvent::Key(Key::ArrowRight));
    assert_eq!(next.active(), Some(3), "the disabled item is skipped");
    assert_eq!(next.selected(), Some(3));

    let (next, _) = step(&behavior, &next, RadioEvent::Key(Key::ArrowRight));
    assert_eq!(
        next.active(),
        Some(0),
        "wrap returns to the first enabled item"
    );

    let no_wrap = radio(RadioConfig::horizontal().wrap(false));
    let (state, _) = step(&no_wrap, &no_wrap.initial(), RadioEvent::Focus(3));
    let (next, commands) = step(&no_wrap, &state, RadioEvent::Key(Key::ArrowRight));
    assert_eq!(next.active(), Some(3));
    assert_eq!(next.selected(), None);
    assert!(commands.is_empty());
}

#[test]
fn rtl_swaps_horizontal_arrows_only() {
    let behavior = radio(RadioConfig::horizontal().direction(RovingDirection::Rtl));
    let (state, _) = step(&behavior, &behavior.initial(), RadioEvent::Focus(0));
    let (next, _) = step(&behavior, &state, RadioEvent::Key(Key::ArrowLeft));
    assert_eq!(next.active(), Some(1), "Left is forward in RTL");
    let (next, _) = step(&behavior, &next, RadioEvent::Key(Key::ArrowRight));
    assert_eq!(next.active(), Some(0));
    let (next, _) = step(&behavior, &next, RadioEvent::Key(Key::Home));
    assert_eq!(next.active(), Some(0), "Home is always the logical first");
    let (next, _) = step(&behavior, &next, RadioEvent::Key(Key::End));
    assert_eq!(next.active(), Some(3), "End skips the disabled item");
}

#[test]
fn vertical_groups_ignore_cross_axis_keys() {
    let behavior = radio(RadioConfig::vertical());
    let (state, _) = step(&behavior, &behavior.initial(), RadioEvent::Focus(0));
    let (next, commands) = step(&behavior, &state, RadioEvent::Key(Key::ArrowRight));
    assert_eq!(next, state, "a vertical group ignores horizontal arrows");
    assert!(commands.is_empty());

    let (next, _) = step(&behavior, &state, RadioEvent::Key(Key::ArrowDown));
    assert_eq!(next.active(), Some(1));
    assert_eq!(next.selected(), Some(1));

    let both = radio(RadioConfig::both());
    let (state, _) = step(&both, &both.initial(), RadioEvent::Focus(0));
    let (next, _) = step(&both, &state, RadioEvent::Key(Key::ArrowDown));
    assert_eq!(next.active(), Some(1));
    assert_eq!(both.config().axis, RovingAxis::Both);
}

#[test]
fn space_or_enter_selects_the_active_item_without_moving_focus() {
    let (behavior, state) = focused(1);
    let (next, commands) = step(&behavior, &state, RadioEvent::Key(Key::Space));
    assert_eq!(next.active(), Some(1));
    assert_eq!(next.selected(), Some(1));
    assert_eq!(
        commands,
        [Command::Select {
            target: "one",
            index: 1,
            reason: ChangeReason::ItemPress,
        }]
    );

    let (next, commands) = step(&behavior, &next, RadioEvent::Key(Key::Enter));
    assert_eq!(
        next.selected(),
        Some(1),
        "selection stays single and never empty"
    );
    assert!(
        commands.is_empty(),
        "re-selecting the current item is a no-op"
    );
}

#[test]
fn selecting_a_disabled_item_or_the_group_is_ignored() {
    let (behavior, state) = focused(1);
    let (next, commands) = step(&behavior, &state, RadioEvent::Select(2));
    assert_eq!(next, state);
    assert!(commands.is_empty());

    let (disabled, _) = step(&behavior, &state, RadioEvent::SetEnabled(false));
    let (next, commands) = step(&behavior, &disabled, RadioEvent::Select(0));
    assert_eq!(next, disabled);
    assert!(commands.is_empty());
    let (next, commands) = step(&behavior, &disabled, RadioEvent::Key(Key::ArrowRight));
    assert_eq!(next, disabled);
    assert!(commands.is_empty());
}

#[test]
fn a_read_only_group_moves_focus_but_never_changes_selection() {
    let (behavior, state) = focused(0);
    let (next, _) = step(&behavior, &state, RadioEvent::Select(1));
    assert_eq!(next.selected(), Some(1));

    let (read_only, _) = step(&behavior, &next, RadioEvent::SetReadOnly(true));
    let (moved, commands) = step(&behavior, &read_only, RadioEvent::Key(Key::ArrowRight));
    assert_eq!(moved.active(), Some(3), "focus still navigates");
    assert_eq!(
        moved.selected(),
        Some(1),
        "read-only never changes the committed selection"
    );
    assert_eq!(
        commands,
        [Command::Focus("three")],
        "navigation still emits the focus command without a selection"
    );

    let (unchanged, commands) = step(&behavior, &read_only, RadioEvent::Select(0));
    assert_eq!(unchanged, read_only);
    assert!(commands.is_empty());

    let (changed, _) = step(&behavior, &read_only, RadioEvent::SetReadOnly(false));
    let (selected, commands) = step(&behavior, &changed, RadioEvent::Select(0));
    assert_eq!(selected.selected(), Some(0));
    assert_eq!(commands.len(), 1);
}

#[test]
fn tab_stop_is_unique_and_follows_the_selected_item() {
    let behavior = radio(RadioConfig::horizontal());
    let initial = behavior.initial();
    assert_eq!(
        initial.tab_stop(),
        Some(0),
        "the first enabled item is the initial stop"
    );

    let (state, _) = step(&behavior, &initial, RadioEvent::Focus(1));
    assert_eq!(state.tab_stop(), Some(1));

    let (state, _) = step(&behavior, &state, RadioEvent::SetSelected(Some(3)));
    assert_eq!(
        state.tab_stop(),
        Some(3),
        "authoritative selection moves the stop"
    );
    assert_eq!(state.selected(), Some(3));

    let (state, _) = step(&behavior, &state, RadioEvent::SetSelected(Some(2)));
    assert_eq!(
        state.tab_stop(),
        Some(0),
        "a disabled selected item falls back"
    );
    assert_eq!(
        state.selected(),
        Some(2),
        "the authoritative value is preserved"
    );
    assert!(!state.selectable(2));
}

#[test]
fn controlled_selection_emits_one_proposal_until_the_parent_syncs() {
    let behavior = radio(RadioConfig::horizontal().controlled());
    let initial = behavior.initial();
    let (state, _) = step(&behavior, &initial, RadioEvent::Focus(0));

    let (pending, commands) = step(&behavior, &state, RadioEvent::Select(1));
    assert_eq!(
        pending.selected(),
        None,
        "the committed value stays with the parent"
    );
    assert_eq!(pending.pending(), Some(1));
    assert_eq!(
        commands,
        [Command::Select {
            target: "one",
            index: 1,
            reason: ChangeReason::ItemPress,
        }]
    );

    let (repeated, commands) = step(&behavior, &pending, RadioEvent::Key(Key::Space));
    assert_eq!(
        repeated, pending,
        "space on the active item repeats the same proposal"
    );
    assert!(
        commands.is_empty(),
        "the unconfirmed proposal is not re-emitted"
    );

    let (synced, commands) = step(&behavior, &pending, RadioEvent::SetSelected(Some(1)));
    assert_eq!(synced.selected(), Some(1));
    assert_eq!(synced.pending(), None);
    assert!(commands.is_empty());
}

#[test]
fn a_proposal_that_returns_to_the_committed_value_is_cancelled_without_a_command() {
    let behavior = radio(RadioConfig::horizontal().controlled());
    let (state, _) = step(
        &behavior,
        &behavior.initial(),
        RadioEvent::SetSelected(Some(1)),
    );
    let (pending, commands) = step(&behavior, &state, RadioEvent::Focus(0));
    assert!(commands.is_empty());

    let (proposed, _) = step(&behavior, &pending, RadioEvent::Select(3));
    assert_eq!(proposed.pending(), Some(3));
    let (back, commands) = step(&behavior, &proposed, RadioEvent::Select(1));
    assert_eq!(
        back.pending(),
        None,
        "selecting the committed item cancels the proposal"
    );
    assert_eq!(back.selected(), Some(1));
    assert!(commands.is_empty());
}

#[test]
fn item_changes_keep_selection_and_expose_stale_values() {
    let (behavior, state) = focused(1);
    let (next, _) = step(&behavior, &state, RadioEvent::Select(3));
    assert_eq!(next.selected(), Some(3));

    let shorter = vec![crate::roving::RovingItem::new("zero", "Zero")];
    let (shrunk, commands) = step(&behavior, &next, RadioEvent::ItemsChanged(shorter));
    assert_eq!(shrunk.len(), 1);
    assert_eq!(shrunk.selected(), None);
    assert!(shrunk.has_stale_selection());
    assert!(
        commands.is_empty(),
        "item replacement never emits selection commands"
    );

    let (restored, _) = step(
        &behavior,
        &shrunk,
        RadioEvent::ItemsChanged(items().to_vec()),
    );
    assert_eq!(
        restored.selected(),
        Some(3),
        "the stale key comes back under the same index"
    );
}

#[test]
fn controlled_config_carries_ownership_into_the_state() {
    let behavior = radio(
        RadioConfig::vertical()
            .controlled()
            .enabled(false)
            .read_only(true),
    );
    assert_eq!(behavior.config().selection, SelectionOwnership::Controlled);
    let state = behavior.initial();
    assert!(!state.is_enabled());
    assert!(state.is_read_only());
    assert!(!state.can_change_selection());
}
