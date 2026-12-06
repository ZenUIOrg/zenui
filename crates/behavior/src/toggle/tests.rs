//! 勾选行为的状态矩阵。

use crate::kernel::ChangeReason;
use crate::kernel::{Behavior, Command};

use super::{
    ToggleBehavior, ToggleConfig, ToggleEvent, ToggleKind, ToggleOwnership, ToggleState,
    ToggleValue,
};

fn toggle(config: ToggleConfig) -> ToggleBehavior<&'static str> {
    ToggleBehavior::with_value(config, "control", ToggleValue::Off)
}

fn step(
    behavior: &ToggleBehavior<&'static str>,
    state: &ToggleState<&'static str>,
    event: ToggleEvent,
) -> (ToggleState<&'static str>, Vec<Command<&'static str>>) {
    let (next, commands, _) = behavior.transition(state, event).into_parts();
    (next.unwrap_or_else(|| state.clone()), commands)
}

#[test]
fn activation_flips_the_value_with_exactly_one_command() {
    let behavior = toggle(ToggleConfig::checkbox());
    let initial = behavior.initial();
    assert_eq!(initial.value(), ToggleValue::Off);

    let (on, commands) = step(&behavior, &initial, ToggleEvent::Activate);
    assert_eq!(on.value(), ToggleValue::On);
    assert_eq!(
        commands,
        [Command::Activate {
            target: "control",
            reason: ChangeReason::Press,
        }]
    );

    let (off, commands) = step(&behavior, &on, ToggleEvent::Activate);
    assert_eq!(off.value(), ToggleValue::Off);
    assert_eq!(
        commands,
        [Command::Activate {
            target: "control",
            reason: ChangeReason::Press,
        }]
    );

    let (again, commands) = step(&behavior, &off, ToggleEvent::Activate);
    assert_eq!(again.value(), ToggleValue::On);
    assert_eq!(commands.len(), 1, "each accepted activation emits once");
}

#[test]
fn a_mixed_checkbox_activation_selects_on_and_never_returns_to_mixed() {
    let behavior =
        ToggleBehavior::with_value(ToggleConfig::checkbox(), "control", ToggleValue::Mixed);
    let initial = behavior.initial();
    assert!(initial.value().is_mixed());

    let (on, commands) = step(&behavior, &initial, ToggleEvent::Activate);
    assert_eq!(on.value(), ToggleValue::On);
    assert_eq!(commands.len(), 1);

    let (off, _) = step(&behavior, &on, ToggleEvent::Activate);
    assert_eq!(
        off.value(),
        ToggleValue::Off,
        "activation is binary afterwards"
    );
}

#[test]
fn a_switch_rejects_mixed_everywhere() {
    let config = ToggleConfig::switch();
    assert!(!ToggleKind::Switch.allows(ToggleValue::Mixed));
    assert!(!config.kind.allows(ToggleValue::Mixed));

    let behavior = ToggleBehavior::with_value(config, "control", ToggleValue::Mixed);
    let initial = behavior.initial();
    assert_eq!(
        initial.value(),
        ToggleValue::Off,
        "an invalid initial value normalizes instead of entering Mixed"
    );

    let (requested, commands) = step(
        &behavior,
        &initial,
        ToggleEvent::Request(ToggleValue::Mixed),
    );
    assert_eq!(requested.value(), ToggleValue::Off);
    assert!(commands.is_empty());

    let (synced, commands) = step(
        &behavior,
        &initial,
        ToggleEvent::SetValue(ToggleValue::Mixed),
    );
    assert_eq!(synced.value(), ToggleValue::Off);
    assert!(commands.is_empty());

    let (on, _) = step(&behavior, &initial, ToggleEvent::Activate);
    assert_eq!(on.value(), ToggleValue::On);
}

#[test]
fn disabled_and_read_only_block_user_intent_but_not_parent_sync() {
    let config = ToggleConfig::checkbox().controlled();
    let behavior = toggle(config);
    let enabled = behavior.initial();

    let (disabled, commands) = step(&behavior, &enabled, ToggleEvent::SetEnabled(false));
    assert!(!disabled.is_enabled());
    assert!(commands.is_empty());

    let (unchanged, commands) = step(&behavior, &disabled, ToggleEvent::Activate);
    assert_eq!(unchanged, disabled);
    assert!(commands.is_empty());
    let (unchanged, commands) = step(&behavior, &disabled, ToggleEvent::Request(ToggleValue::On));
    assert_eq!(unchanged, disabled);
    assert!(commands.is_empty());

    let (on, commands) = step(&behavior, &disabled, ToggleEvent::SetValue(ToggleValue::On));
    assert_eq!(
        on.value(),
        ToggleValue::On,
        "the parent stays authoritative"
    );
    assert!(commands.is_empty());

    let (read_only, _) = step(&behavior, &on, ToggleEvent::SetReadOnly(true));
    assert!(read_only.is_read_only());
    let (blocked, commands) = step(&behavior, &read_only, ToggleEvent::Activate);
    assert_eq!(blocked.value(), ToggleValue::On);
    assert!(commands.is_empty());
}

#[test]
fn a_controlled_activation_emits_one_pending_proposal_until_synced() {
    let behavior = toggle(ToggleConfig::checkbox().controlled());
    let initial = behavior.initial();

    let (pending, commands) = step(&behavior, &initial, ToggleEvent::Activate);
    assert_eq!(
        pending.value(),
        ToggleValue::Off,
        "the committed value does not move before the parent syncs"
    );
    assert_eq!(pending.pending(), Some(ToggleValue::On));
    assert_eq!(
        commands,
        [Command::Activate {
            target: "control",
            reason: ChangeReason::Press,
        }]
    );

    let (repeated, commands) = step(&behavior, &pending, ToggleEvent::Activate);
    assert_eq!(repeated, pending);
    assert!(
        commands.is_empty(),
        "the same unconfirmed proposal does not re-emit"
    );

    let (synced, commands) = step(&behavior, &pending, ToggleEvent::SetValue(ToggleValue::On));
    assert_eq!(synced.value(), ToggleValue::On);
    assert_eq!(synced.pending(), None);
    assert!(commands.is_empty());

    let (next, commands) = step(&behavior, &synced, ToggleEvent::Activate);
    assert_eq!(next.pending(), Some(ToggleValue::Off));
    assert_eq!(commands.len(), 1);
}

#[test]
fn a_controlled_request_equal_to_the_committed_value_is_a_no_op() {
    let behavior = toggle(ToggleConfig::checkbox().controlled());
    let (on, _) = step(
        &behavior,
        &behavior.initial(),
        ToggleEvent::SetValue(ToggleValue::On),
    );

    let (same, commands) = step(&behavior, &on, ToggleEvent::Request(ToggleValue::On));
    assert_eq!(same, on);
    assert!(commands.is_empty());
}

#[test]
fn an_uncontrolled_request_commits_and_repeats_are_idempotent() {
    let behavior = toggle(ToggleConfig::checkbox());
    let initial = behavior.initial();

    let (on, commands) = step(&behavior, &initial, ToggleEvent::Request(ToggleValue::On));
    assert_eq!(on.value(), ToggleValue::On);
    assert_eq!(commands.len(), 1);

    let (same, commands) = step(&behavior, &on, ToggleEvent::Request(ToggleValue::On));
    assert_eq!(same, on);
    assert!(commands.is_empty());

    let (mixed, commands) = step(&behavior, &same, ToggleEvent::Request(ToggleValue::Mixed));
    assert_eq!(mixed.value(), ToggleValue::Mixed);
    assert_eq!(commands.len(), 1);
}

#[test]
fn gate_events_are_idempotent() {
    let behavior = toggle(ToggleConfig::checkbox());
    let initial = behavior.initial();
    let (same, commands) = step(&behavior, &initial, ToggleEvent::SetEnabled(true));
    assert_eq!(same, initial);
    assert!(commands.is_empty());

    let (same, commands) = step(&behavior, &initial, ToggleEvent::SetReadOnly(false));
    assert_eq!(same, initial);
    assert!(commands.is_empty());
}

#[test]
fn toggle_values_project_to_booleans() {
    assert!(ToggleValue::On.is_on());
    assert!(ToggleValue::On.checked());
    assert!(!ToggleValue::Off.checked());
    assert!(!ToggleValue::Mixed.checked());
    assert_eq!(ToggleValue::from_checked(true), ToggleValue::On);
    assert_eq!(ToggleValue::from_checked(false), ToggleValue::Off);
    assert_eq!(ToggleValue::Mixed.next(), ToggleValue::On);
    assert_eq!(ToggleValue::On.next(), ToggleValue::Off);
    assert_eq!(
        ToggleConfig::default().ownership,
        ToggleOwnership::Uncontrolled
    );
}
