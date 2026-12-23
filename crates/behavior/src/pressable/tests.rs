//! 可按下行为的状态 × 事件矩阵；行为层集成用例在
//! `tests/kernel/pressable/`（随 kernel harness 编译）。

use crate::kernel::ChangeReason;
use zenui_view::Key;

use super::{ActivationKey, ActivationMode, PressPhase, Pressable, PressableEvent, PressableState};
use crate::kernel::{Behavior, Command, CommandKind};

const TARGET: &str = "surface";

fn behavior() -> Pressable<&'static str> {
    Pressable::new(TARGET)
}

fn down(pointer_id: u32) -> PressableEvent {
    PressableEvent::PointerDown {
        pointer_id,
        primary: true,
    }
}

fn up(pointer_id: u32) -> PressableEvent {
    PressableEvent::PointerUp { pointer_id }
}

fn cancel(pointer_id: u32) -> PressableEvent {
    PressableEvent::PointerCancel { pointer_id }
}

fn key(key: ActivationKey, repeat: bool) -> PressableEvent {
    PressableEvent::KeyDown { key, repeat }
}

fn keyup(key: ActivationKey) -> PressableEvent {
    PressableEvent::KeyUp { key }
}

fn pressed(pointer_id: u32) -> PressableState {
    let behavior = behavior();
    let state = behavior.transition(&behavior.initial(), down(pointer_id));
    *state.next_state().expect("press starts")
}

#[test]
fn activation_keys_cover_only_enter_and_space() {
    assert_eq!(
        ActivationKey::from_key(Key::Enter),
        Some(ActivationKey::Enter)
    );
    assert_eq!(
        ActivationKey::from_key(Key::Space),
        Some(ActivationKey::Space)
    );
    assert_eq!(ActivationKey::from_key(Key::Tab), None);
    assert_eq!(ActivationKey::from_key(Key::Character('a')), None);
    assert_eq!(ActivationKey::Enter.key(), Key::Enter);
    assert_eq!(ActivationKey::Space.key(), Key::Space);
}

#[test]
fn initial_state_is_idle_enabled_and_untoggled() {
    let state = behavior().initial();
    assert_eq!(state.phase(), PressPhase::Idle);
    assert!(!state.is_pressed());
    assert_eq!(state.pointer_id(), None);
    assert!(state.is_enabled());
    assert!(!state.aria_pressed());

    let toggled = behavior().toggle(true).initial();
    assert!(toggled.aria_pressed());
}

#[test]
fn a_primary_pointer_down_starts_the_press_and_focuses() {
    let behavior = behavior();
    let transition = behavior.transition(&behavior.initial(), down(7));
    let next = *transition.next_state().expect("pressed");
    assert_eq!(next.phase(), PressPhase::Pressed);
    assert_eq!(next.pointer_id(), Some(7));
    assert_eq!(
        transition.commands(),
        &[Command::Focus(TARGET), Command::CapturePointer(TARGET),]
    );
}

#[test]
fn non_primary_pointer_and_second_pointer_do_not_restart_the_press() {
    let behavior = behavior();

    let secondary = behavior.transition(
        &behavior.initial(),
        PressableEvent::PointerDown {
            pointer_id: 3,
            primary: false,
        },
    );
    assert!(secondary.next_state().is_none());
    assert!(secondary.commands().is_empty());

    let state = pressed(1);
    let second = behavior.transition(&state, down(2));
    assert!(second.next_state().is_none());
    assert!(second.commands().is_empty());
    assert_eq!(state.pointer_id(), Some(1));
}

#[test]
fn pointer_up_and_cancel_release_the_matching_pointer_without_activating() {
    let behavior = behavior();
    let state = pressed(5);

    for event in [up(5), cancel(5)] {
        let transition = behavior.transition(&state, event);
        let next = *transition.next_state().expect("idle");
        assert_eq!(next.phase(), PressPhase::Idle);
        assert_eq!(next.pointer_id(), None);
        assert_eq!(
            transition.commands(),
            &[Command::ReleasePointer(TARGET)],
            "{event:?} never activates"
        );
    }
}

#[test]
fn up_or_cancel_for_another_pointer_is_ignored() {
    let behavior = behavior();
    let state = pressed(5);
    for event in [up(6), cancel(6)] {
        let transition = behavior.transition(&state, event);
        assert!(transition.next_state().is_none());
        assert!(transition.commands().is_empty());
    }
}

#[test]
fn blur_ends_a_press_without_activating() {
    let behavior = behavior();
    let transition = behavior.transition(&pressed(1), PressableEvent::Blur);
    assert!(
        transition
            .next_state()
            .is_some_and(|state| !state.is_pressed())
    );
    assert_eq!(transition.commands(), &[Command::ReleasePointer(TARGET)]);

    let idle = behavior.transition(&behavior.initial(), PressableEvent::Blur);
    assert!(idle.next_state().is_none());
    assert!(idle.commands().is_empty());
}

#[test]
fn click_and_tap_activate_exactly_once() {
    let behavior = behavior();
    for event in [PressableEvent::Click, PressableEvent::Tap] {
        let transition = behavior.transition(&behavior.initial(), event);
        assert_eq!(
            transition.commands(),
            &[Command::Activate {
                target: TARGET,
                reason: ChangeReason::Press,
            }]
        );
        // 激活不改变普通动作按钮的持久状态。
        assert!(transition.next_state().is_none());
    }
}

#[test]
fn a_configured_activation_reason_reaches_both_activation_paths() {
    // 适配器按控件角色声明激活原因（分页的方向控件、集合成员等）；行为不
    // 猜测，也不把它换回默认的 `Press`。
    for reason in [
        ChangeReason::PreviousPress,
        ChangeReason::NextPress,
        ChangeReason::FirstPress,
        ChangeReason::LastPress,
        ChangeReason::ItemPress,
    ] {
        let behavior = behavior().activation_reason(reason);
        let expected = [Command::Activate {
            target: TARGET,
            reason,
        }];
        for event in [
            PressableEvent::Click,
            PressableEvent::Tap,
            key(ActivationKey::Enter, false),
        ] {
            let transition = behavior.transition(&behavior.initial(), event);
            assert_eq!(transition.commands(), &expected, "{reason:?} via {event:?}");
        }
        let down_space = behavior.transition(&behavior.initial(), key(ActivationKey::Space, false));
        assert!(down_space.commands().is_empty());
        let pressed = *down_space.next_state().expect("space keydown presses");
        assert!(pressed.is_pressed());
        let up_space = behavior.transition(&pressed, keyup(ActivationKey::Space));
        assert_eq!(up_space.commands(), &expected, "{reason:?} via Space keyup");
    }
}

#[test]
fn the_default_activation_reason_is_press() {
    let behavior = behavior();
    for event in [PressableEvent::Click, key(ActivationKey::Enter, false)] {
        let transition = behavior.transition(&behavior.initial(), event);
        assert_eq!(
            transition.commands(),
            &[Command::Activate {
                target: TARGET,
                reason: ChangeReason::Press,
            }]
        );
    }
}

#[test]
fn pointer_down_and_up_never_activate_by_themselves() {
    let behavior = behavior();
    let started = behavior.transition(&behavior.initial(), down(1));
    let state = *started.next_state().expect("pressed");
    let ended = behavior.transition(&state, up(1));
    assert!(
        ended
            .commands()
            .iter()
            .all(|command| command.kind() != CommandKind::Activate),
        "activation belongs to click/tap routing, not pointer up"
    );
}

#[test]
fn a_click_after_a_lost_up_still_activates_once() {
    let behavior = behavior();
    let transition = behavior.transition(&pressed(9), PressableEvent::Click);
    assert_eq!(
        transition.commands(),
        &[
            Command::ReleasePointer(TARGET),
            Command::Activate {
                target: TARGET,
                reason: ChangeReason::Press,
            },
        ]
    );
    assert!(
        transition
            .next_state()
            .is_some_and(|state| !state.is_pressed())
    );
}

#[test]
fn keyboard_activation_ignores_repeats() {
    let behavior = behavior();
    let first = behavior.transition(&behavior.initial(), key(ActivationKey::Enter, false));
    assert_eq!(
        first.commands(),
        &[Command::Activate {
            target: TARGET,
            reason: ChangeReason::Press,
        }]
    );

    for activation in [ActivationKey::Enter, ActivationKey::Space] {
        let repeat = behavior.transition(&behavior.initial(), key(activation, true));
        assert!(repeat.next_state().is_none());
        assert!(repeat.commands().is_empty());
    }
}

#[test]
fn disabled_blocks_pointer_keyboard_and_click() {
    let behavior = behavior().enabled(false);
    let state = behavior.initial();
    assert!(!state.is_enabled());

    for event in [
        down(1),
        key(ActivationKey::Enter, false),
        PressableEvent::Click,
        PressableEvent::Tap,
        PressableEvent::Blur,
    ] {
        let transition = behavior.transition(&state, event);
        assert!(transition.next_state().is_none(), "{event:?}");
        assert!(transition.commands().is_empty(), "{event:?}");
    }
}

#[test]
fn disabling_mid_press_ends_the_press_and_releases_capture() {
    let behavior = behavior();
    let transition = behavior.transition(&pressed(4), PressableEvent::SetEnabled(false));
    let next = *transition.next_state().expect("disabled");
    assert!(!next.is_enabled());
    assert!(!next.is_pressed());
    assert_eq!(transition.commands(), &[Command::ReleasePointer(TARGET)]);

    // 禁用后的 click 不再激活；重新启用后恢复。
    let blocked = behavior.transition(&next, PressableEvent::Click);
    assert!(blocked.commands().is_empty());
    let enabled = behavior.transition(&next, PressableEvent::SetEnabled(true));
    let enabled = *enabled.next_state().expect("enabled");
    assert!(enabled.is_enabled());
    assert_eq!(
        behavior
            .transition(&enabled, PressableEvent::Click)
            .commands(),
        &[Command::Activate {
            target: TARGET,
            reason: ChangeReason::Press,
        }]
    );
}

#[test]
fn redundant_enable_state_changes_are_silent() {
    let behavior = behavior();
    let same = behavior.transition(&behavior.initial(), PressableEvent::SetEnabled(true));
    assert!(same.next_state().is_none());
    assert!(same.commands().is_empty());
}

#[test]
fn toggle_semantics_flip_the_pressed_value() {
    let behavior = behavior().toggle(false);
    let first = behavior.transition(&behavior.initial(), PressableEvent::Click);
    let first = *first.next_state().expect("toggled on");
    assert!(first.aria_pressed());

    let second = behavior.transition(&first, PressableEvent::Click);
    let second = *second.next_state().expect("toggled off");
    assert!(!second.aria_pressed());

    let space_down = behavior.transition(&first, key(ActivationKey::Space, false));
    let space_pressed = *space_down.next_state().expect("space presses");
    assert!(space_down.commands().is_empty());
    assert!(space_pressed.is_pressed());
    let toggled = behavior.transition(&space_pressed, keyup(ActivationKey::Space));
    assert!(
        toggled
            .next_state()
            .is_some_and(|state| !state.aria_pressed() && !state.is_pressed())
    );
    assert_eq!(
        toggled.commands(),
        &[Command::Activate {
            target: TARGET,
            reason: ChangeReason::Press,
        }]
    );
}

#[test]
fn space_keydown_activates_on_keyup_and_cancels_on_blur_or_disable() {
    let behavior = behavior();
    let down = behavior.transition(&behavior.initial(), key(ActivationKey::Space, false));
    let space_pressed = *down.next_state().expect("space presses");
    assert!(space_pressed.is_pressed());
    assert_eq!(space_pressed.pointer_id(), None);
    assert!(down.commands().is_empty());

    // Blur cancels keyboard Space press without emitting ReleasePointer or Activate.
    let blurred = behavior.transition(&space_pressed, PressableEvent::Blur);
    let after_blur = *blurred.next_state().expect("blur clears space press");
    assert!(!after_blur.is_pressed());
    assert!(blurred.commands().is_empty());
    let late_up = behavior.transition(&after_blur, keyup(ActivationKey::Space));
    assert!(late_up.next_state().is_none());
    assert!(late_up.commands().is_empty());

    // Disable cancels keyboard Space press without emitting ReleasePointer or Activate.
    let down2 = behavior.transition(&behavior.initial(), key(ActivationKey::Space, false));
    let space_pressed2 = *down2.next_state().expect("space presses");
    let disabled = behavior.transition(&space_pressed2, PressableEvent::SetEnabled(false));
    let after_disable = *disabled.next_state().expect("disabled clears press");
    assert!(!after_disable.is_pressed());
    assert!(disabled.commands().is_empty());

    // Escape (CancelKeyboard) cancels keyboard Space press without ReleasePointer or Activate.
    let down3 = behavior.transition(&behavior.initial(), key(ActivationKey::Space, false));
    let space_pressed3 = *down3.next_state().expect("space presses");
    let cancelled = behavior.transition(&space_pressed3, PressableEvent::CancelKeyboard);
    let after_cancel = *cancelled
        .next_state()
        .expect("CancelKeyboard clears space press");
    assert!(!after_cancel.is_pressed());
    assert!(cancelled.commands().is_empty());
    let late_up3 = behavior.transition(&after_cancel, keyup(ActivationKey::Space));
    assert!(late_up3.next_state().is_none());
    assert!(late_up3.commands().is_empty());
    // CancelKeyboard while idle or during pointer press is a no-op.
    assert!(
        behavior
            .transition(&behavior.initial(), PressableEvent::CancelKeyboard)
            .next_state()
            .is_none()
    );
}

#[test]
fn plain_actions_never_toggle() {
    let behavior = behavior();
    let transition = behavior.transition(&behavior.initial(), PressableEvent::Click);
    assert!(transition.next_state().is_none());
}

#[test]
fn routed_activation_never_emits_activate_but_still_tracks_presses() {
    let behavior = behavior().activation(ActivationMode::Routed);
    for event in [
        PressableEvent::Click,
        PressableEvent::Tap,
        key(ActivationKey::Enter, false),
    ] {
        let transition = behavior.transition(&behavior.initial(), event);
        assert!(transition.next_state().is_none(), "{event:?}");
        assert!(transition.commands().is_empty(), "{event:?}");
    }

    let started = behavior.transition(&behavior.initial(), down(2));
    assert_eq!(
        started.commands(),
        &[Command::Focus(TARGET), Command::CapturePointer(TARGET),]
    );
    let state = *started.next_state().expect("pressed");
    let ended = behavior.transition(&state, up(2));
    assert_eq!(ended.commands(), &[Command::ReleasePointer(TARGET)]);
}

#[test]
fn routed_mode_never_toggles_or_activates() {
    let behavior = behavior().activation(ActivationMode::Routed).toggle(true);
    let transition = behavior.transition(&behavior.initial(), PressableEvent::Click);
    assert!(transition.next_state().is_none());
    assert!(transition.commands().is_empty());
    assert!(behavior.initial().aria_pressed(), "initial value is kept");
}

#[test]
fn disabling_keeps_the_persistent_toggle_value() {
    let behavior = behavior().toggle(false);
    let active = behavior.transition(&behavior.initial(), PressableEvent::Click);
    let active = *active.next_state().expect("toggled on");
    assert!(active.aria_pressed());

    let disabled = behavior.transition(&active, PressableEvent::SetEnabled(false));
    let disabled = *disabled.next_state().expect("disabled");
    assert!(disabled.aria_pressed(), "disabling is not a toggle");
    assert!(!disabled.is_enabled());
}

#[test]
fn focus_and_capture_are_configurable() {
    let behavior = behavior().focus_on_press(false).capture_pointer(false);
    let started = behavior.transition(&behavior.initial(), down(1));
    assert!(
        started.commands().is_empty(),
        "no focus or capture commands"
    );
    let state = *started.next_state().expect("pressed");
    let ended = behavior.transition(&state, up(1));
    assert!(ended.commands().is_empty(), "no release without capture");
}
