//! tab stop 记忆策略：remembered 与 preferred 的优先级、禁用回退与成员变化。

use zenui_behavior::roving::{RovingConfig, RovingEvent};
use zenui_runtime::RovingMemory;

use super::support::{apply, blocked, start};

#[test]
fn remembered_memory_follows_the_last_active_member() {
    let config = RovingConfig {
        preferred: Some(0),
        memory: RovingMemory::Remembered,
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, super::support::items(&["a", "b", "c"]));
    assert_eq!(
        state.tab_stop(),
        Some(0),
        "the preferred member seeds the stop"
    );

    let out = apply(&behavior, &state, RovingEvent::Focus(2));
    assert_eq!(out.state.tab_stop(), Some(2), "the remembered member wins");
    assert_eq!(out.state.active(), Some(2));
    assert!(
        out.commands.is_empty(),
        "an external focus emits no command"
    );
}

#[test]
fn preferred_memory_ignores_the_remembered_member() {
    let config = RovingConfig {
        preferred: Some(0),
        memory: RovingMemory::Preferred,
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, super::support::items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, RovingEvent::Focus(2));
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(
        out.state.tab_stop(),
        Some(0),
        "preferred wins over the remembered stop"
    );
}

#[test]
fn a_disabled_remembered_member_falls_back_to_the_preferred_member() {
    let config = RovingConfig {
        preferred: Some(2),
        memory: RovingMemory::Remembered,
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, blocked(&["a", "b", "c"], &[false, true, false]));
    let out = apply(&behavior, &state, RovingEvent::Focus(1));
    assert_eq!(
        out.state.active(),
        Some(1),
        "external focus is recorded as a fact"
    );
    assert_eq!(
        out.state.tab_stop(),
        Some(2),
        "the disabled remembered stop falls back to the preferred member"
    );
}

#[test]
fn a_disabled_preferred_member_falls_back_to_the_first_enabled() {
    let config = RovingConfig {
        preferred: Some(0),
        memory: RovingMemory::Preferred,
        ..RovingConfig::horizontal()
    };
    let (_behavior, state) = start(config, blocked(&["a", "b", "c"], &[true, true, false]));
    assert_eq!(state.tab_stop(), Some(2));
}

#[test]
fn an_out_of_range_preferred_member_is_ignored() {
    let config = RovingConfig {
        preferred: Some(9),
        ..RovingConfig::horizontal()
    };
    let (_behavior, state) = start(config, super::support::items(&["a", "b"]));
    assert_eq!(state.preferred(), None);
    assert_eq!(state.tab_stop(), Some(0));
}

#[test]
fn tab_stop_resolution_does_not_move_the_active_member() {
    let config = RovingConfig {
        preferred: Some(1),
        memory: RovingMemory::Remembered,
        ..RovingConfig::horizontal()
    };
    let (_behavior, state) = start(config, super::support::items(&["a", "b", "c"]));
    assert_eq!(state.active(), None);
    assert_eq!(state.tab_stop(), Some(1));
    assert_eq!(state.tab_stop(), Some(1));
    assert_eq!(
        state.active(),
        None,
        "querying the stop leaves active untouched"
    );
}

#[test]
fn set_preferred_updates_the_stop_without_moving_active() {
    let config = RovingConfig {
        preferred: Some(0),
        memory: RovingMemory::Preferred,
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, super::support::items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, RovingEvent::Focus(1));
    assert_eq!(out.state.tab_stop(), Some(0));

    let out = apply(&behavior, &out.state, RovingEvent::SetPreferred(Some(2)));
    assert_eq!(out.state.preferred(), Some(2));
    assert_eq!(
        out.state.active(),
        Some(1),
        "changing the preferred stop does not move focus"
    );
    assert_eq!(out.state.tab_stop(), Some(2));
    assert!(out.commands.is_empty());
}

#[test]
fn set_preferred_out_of_range_clears_it() {
    let config = RovingConfig {
        preferred: Some(0),
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, super::support::items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, RovingEvent::SetPreferred(Some(3)));
    assert_eq!(out.state.preferred(), None);
    assert_eq!(
        out.state.tab_stop(),
        Some(0),
        "first enabled becomes the stop"
    );
}

#[test]
fn items_shrink_clears_the_unmounted_active_and_keeps_a_valid_preferred() {
    let config = RovingConfig {
        preferred: Some(1),
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, super::support::items(&["a", "b", "c", "d"]));
    let state = apply(&behavior, &state, RovingEvent::Focus(3)).state;
    assert_eq!(state.tab_stop(), Some(3));

    let out = apply(
        &behavior,
        &state,
        RovingEvent::ItemsChanged(super::support::items(&["a", "b", "c"])),
    );
    assert_eq!(out.state.active(), None, "the unmounted stop is cleared");
    assert_eq!(
        out.state.tab_stop(),
        Some(1),
        "the preferred member is still mounted"
    );
}

#[test]
fn items_shrink_clears_an_out_of_range_preferred_and_uses_the_first_enabled() {
    let config = RovingConfig {
        preferred: Some(3),
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, super::support::items(&["a", "b", "c", "d"]));
    assert_eq!(state.tab_stop(), Some(3));

    let out = apply(
        &behavior,
        &state,
        RovingEvent::ItemsChanged(super::support::items(&["a", "b"])),
    );
    assert_eq!(out.state.preferred(), None);
    assert_eq!(out.state.tab_stop(), Some(0));

    let out = apply(
        &behavior,
        &out.state,
        RovingEvent::ItemsChanged(super::support::items(&["a", "b", "c", "d"])),
    );
    assert_eq!(
        out.state.preferred(),
        None,
        "growing the list does not resurrect a cleared preferred member"
    );

    let out = apply(&behavior, &out.state, RovingEvent::SetPreferred(Some(3)));
    assert_eq!(out.state.preferred(), Some(3));
    assert_eq!(out.state.tab_stop(), Some(3));
}

#[test]
fn items_changed_keeps_an_in_range_active_member() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        super::support::items(&["a", "b", "c"]),
    );
    let state = apply(&behavior, &state, RovingEvent::Focus(1)).state;

    let out = apply(
        &behavior,
        &state,
        RovingEvent::ItemsChanged(super::support::items(&["x", "y", "z"])),
    );
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.tab_stop(), Some(1));
}

#[test]
fn items_reorder_requires_an_explicit_focus_for_the_same_business_item() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        super::support::items(&["a", "b", "c"]),
    );
    let state = apply(&behavior, &state, RovingEvent::Focus(2)).state;

    // 反序重排后下标 2 指向另一个业务项；模型不按目标身份跟随。
    let out = apply(
        &behavior,
        &state,
        RovingEvent::ItemsChanged(super::support::items(&["c", "b", "a"])),
    );
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(
        out.state.active_item().map(|item| *item.target()),
        Some("a")
    );

    // 适配器按业务身份重新定位后显式记忆新下标。
    let out = apply(&behavior, &out.state, RovingEvent::Focus(0));
    assert_eq!(out.state.tab_stop(), Some(0));
    assert_eq!(
        out.state.active_item().map(|item| *item.target()),
        Some("c")
    );

    let out = apply(
        &behavior,
        &out.state,
        RovingEvent::Key(zenui_view::Key::ArrowRight),
    );
    assert_eq!(
        out.commands,
        vec![zenui_behavior::kernel::Command::Focus("b")]
    );
}

#[test]
fn focus_events_out_of_range_are_ignored() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        super::support::items(&["a", "b"]),
    );
    let out = apply(&behavior, &state, RovingEvent::Focus(2));
    assert!(!out.changed);
    assert!(out.state.active().is_none());
    assert!(out.commands.is_empty());
}

#[test]
fn initial_tab_stop_prefers_the_configured_member_then_the_first_enabled() {
    let without_preferred = RovingConfig::horizontal();
    let (_behavior, state) = start(without_preferred, super::support::items(&["a", "b"]));
    assert_eq!(state.tab_stop(), Some(0));

    let with_preferred = RovingConfig {
        preferred: Some(1),
        ..RovingConfig::horizontal()
    };
    let (_behavior, state) = start(with_preferred, super::support::items(&["a", "b"]));
    assert_eq!(state.tab_stop(), Some(1));
}
