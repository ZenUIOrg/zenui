//! typeahead：累积、注入时钟、超时边界、重复字符循环与 CJK 文本。

use std::time::Duration;

use zenui_behavior::kernel::{BehaviorHost, Command, FakeClock};
use zenui_behavior::roving::{RovingBehavior, RovingConfig, RovingEvent};
use zenui_view::Key;

use super::support::{TestCommand, apply, blocked, items, start, text};

#[test]
fn text_accumulates_until_the_timeout() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        items(&["Alpha", "Beta", "Bravo", "Charlie"]),
    );

    let out = apply(&behavior, &state, text("b", 0));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.typeahead_buffer(), "b");
    assert_eq!(out.commands, vec![Command::Focus("Beta")]);

    let out = apply(&behavior, &out.state, text("r", 200));
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(out.state.typeahead_buffer(), "br");
    assert_eq!(out.commands, vec![Command::Focus("Bravo")]);

    let out = apply(&behavior, &out.state, text("x", 900));
    assert_eq!(
        out.state.typeahead_buffer(),
        "x",
        "the expired query restarts"
    );
    assert_eq!(out.state.active(), Some(2));
    assert!(out.commands.is_empty());
    assert!(out.changed, "the buffer change is observable");
}

#[test]
fn the_timeout_boundary_is_reached_at_the_configured_interval() {
    let config = RovingConfig {
        typeahead_timeout: Duration::from_millis(500),
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, items(&["Alpha", "Amber", "Beta"]));

    let out = apply(&behavior, &state, text("a", 0));
    assert_eq!(out.state.active(), Some(0));
    let out = apply(&behavior, &out.state, text("m", 499));
    assert_eq!(
        out.state.typeahead_buffer(),
        "am",
        "one millisecond early still accumulates"
    );
    assert_eq!(out.state.active(), Some(1));

    let out = apply(&behavior, &out.state, text("x", 999));
    assert_eq!(
        out.state.typeahead_buffer(),
        "x",
        "exactly one interval resets the accumulation"
    );

    let (behavior, state) = start(config, items(&["Alpha", "Amber", "Beta"]));
    let out = apply(&behavior, &state, text("a", 0));
    let out = apply(&behavior, &out.state, text("m", 499));
    let out = apply(&behavior, &out.state, text("b", 998));
    assert_eq!(
        out.state.typeahead_buffer(),
        "amb",
        "within the window the query narrows"
    );
    assert_eq!(out.state.active(), Some(1), "no member starts with `amb`");
}

#[test]
fn a_custom_timeout_is_used_for_reset() {
    let config = RovingConfig {
        typeahead_timeout: Duration::from_millis(100),
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, items(&["Alpha", "Beta", "Bravo"]));

    let out = apply(&behavior, &state, text("b", 0));
    let out = apply(&behavior, &out.state, text("r", 99));
    assert_eq!(out.state.typeahead_buffer(), "br");
    assert_eq!(out.state.active(), Some(2));

    let out = apply(&behavior, &out.state, text("x", 199));
    assert_eq!(
        out.state.typeahead_buffer(),
        "x",
        "the custom interval elapsed"
    );
}

#[test]
fn a_zero_timeout_restarts_on_every_input() {
    let config = RovingConfig {
        typeahead_timeout: Duration::ZERO,
        ..RovingConfig::horizontal()
    };
    let (behavior, state) = start(config, items(&["Alpha", "Beta"]));

    let out = apply(&behavior, &state, text("a", 0));
    assert_eq!(out.state.typeahead_buffer(), "a");
    assert_eq!(out.state.active(), Some(0));

    let out = apply(&behavior, &out.state, text("l", 0));
    assert_eq!(
        out.state.typeahead_buffer(),
        "l",
        "each input starts a new query"
    );
    assert!(out.commands.is_empty());
}

#[test]
fn repeated_characters_cycle_from_the_current_match_and_wrap() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        items(&["Alpha", "Amber", "Beta"]),
    );

    let out = apply(&behavior, &state, text("a", 0));
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.commands, vec![Command::Focus("Alpha")]);

    let out = apply(&behavior, &out.state, text("a", 100));
    assert_eq!(
        out.state.active(),
        Some(1),
        "the second `a` cycles to the next match"
    );
    assert_eq!(out.commands, vec![Command::Focus("Amber")]);

    let out = apply(&behavior, &out.state, text("a", 200));
    assert_eq!(out.state.active(), Some(0), "cycling wraps");
    assert_eq!(out.commands, vec![Command::Focus("Alpha")]);
    assert_eq!(out.state.typeahead_buffer(), "aaa");
}

#[test]
fn repeated_character_cycling_skips_disabled_members() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        blocked(&["Alpha", "Amber", "Ava"], &[true, false, false]),
    );

    let out = apply(&behavior, &state, text("a", 0));
    assert_eq!(
        out.state.active(),
        Some(1),
        "the disabled first match is skipped"
    );
    let out = apply(&behavior, &out.state, text("a", 100));
    assert_eq!(out.state.active(), Some(2));
    let out = apply(&behavior, &out.state, text("a", 200));
    assert_eq!(
        out.state.active(),
        Some(1),
        "cycling skips the disabled member again"
    );
}

#[test]
fn repeated_characters_after_the_timeout_restart_at_the_first_match() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&["Alpha", "Amber"]));

    let out = apply(&behavior, &state, text("a", 0));
    assert_eq!(out.state.active(), Some(0));
    let out = apply(&behavior, &out.state, text("a", 499));
    assert_eq!(
        out.state.active(),
        Some(1),
        "inside the window the match cycles"
    );

    let (behavior, state) = start(RovingConfig::horizontal(), items(&["Alpha", "Amber"]));
    let out = apply(&behavior, &state, text("a", 0));
    let out = apply(&behavior, &out.state, text("a", 500));
    assert_eq!(
        out.state.active(),
        Some(0),
        "the expired query restarts at the first match"
    );
    assert!(out.commands.is_empty(), "the stop did not move");
    assert_eq!(out.state.typeahead_buffer(), "a");
}

#[test]
fn typeahead_is_case_insensitive_and_matches_prefixes() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        items(&["alpha", "Bravo", "brown"]),
    );
    let out = apply(&behavior, &state, text("A", 0));
    assert_eq!(out.state.active(), Some(0));

    let (behavior, state) = start(
        RovingConfig::horizontal(),
        items(&["alpha", "Bravo", "brown"]),
    );
    let out = apply(&behavior, &state, text("br", 0));
    assert_eq!(
        out.state.active(),
        Some(1),
        "a multi-character prefix matches the first `br` member"
    );
}

#[test]
fn cjk_text_matches_prefixes_and_cycles() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        items(&["中文", "日本語", "中村"]),
    );

    let out = apply(&behavior, &state, text("中", 0));
    assert_eq!(out.state.active(), Some(0));
    let out = apply(&behavior, &out.state, text("文", 100));
    assert_eq!(out.state.typeahead_buffer(), "中文");
    assert_eq!(
        out.state.active(),
        Some(0),
        "the committed two-character prefix matches"
    );
    assert!(out.commands.is_empty(), "the stop did not move");

    let (behavior, state) = start(RovingConfig::horizontal(), items(&["中村", "中文"]));
    let out = apply(&behavior, &state, text("中", 0));
    assert_eq!(out.state.active(), Some(0));
    let out = apply(&behavior, &out.state, text("中", 100));
    assert_eq!(
        out.state.active(),
        Some(1),
        "repeated CJK input cycles matches"
    );
}

#[test]
fn committed_ime_text_is_accepted_as_one_query() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&["中文", "日本語"]));
    let out = apply(&behavior, &state, text("日本", 0));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.commands, vec![Command::Focus("日本語")]);
    assert_eq!(out.state.typeahead_buffer(), "日本");
}

#[test]
fn a_missing_match_keeps_the_accumulation() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&["Alpha", "Beta"]));
    let out = apply(&behavior, &state, text("z", 0));
    assert!(out.state.active().is_none());
    assert!(out.commands.is_empty());
    assert_eq!(out.state.typeahead_buffer(), "z");

    let out = apply(&behavior, &out.state, text("a", 100));
    assert_eq!(
        out.state.typeahead_buffer(),
        "za",
        "no match does not discard the query"
    );
    assert!(out.commands.is_empty());

    let out = apply(&behavior, &out.state, text("a", 700));
    assert_eq!(
        out.state.typeahead_buffer(),
        "a",
        "the expired query restarts"
    );
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.commands, vec![Command::Focus("Alpha")]);
}

#[test]
fn movement_and_focus_changes_reset_the_accumulation() {
    let (behavior, state) = start(
        RovingConfig::horizontal(),
        items(&["Alpha", "Beta", "Gamma"]),
    );
    let out = apply(&behavior, &state, text("b", 0));
    assert_eq!(out.state.active(), Some(1));

    let out = apply(&behavior, &out.state, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(
        out.state.typeahead_buffer(),
        "",
        "navigation clears the query"
    );

    let out = apply(&behavior, &out.state, text("a", 100));
    assert_eq!(
        out.state.active(),
        Some(0),
        "`a` starts a new query instead of appending to the stale one"
    );

    let out = apply(&behavior, &out.state, RovingEvent::Focus(2));
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(
        out.state.typeahead_buffer(),
        "",
        "an external focus clears the query"
    );

    let out = apply(&behavior, &out.state, text("b", 200));
    assert_eq!(
        out.state.active(),
        Some(1),
        "`b` starts fresh instead of `ab`"
    );
}

#[test]
fn typeahead_timeout_reads_the_injected_clock_through_the_host() {
    let clock = FakeClock::new();
    let mut host = BehaviorHost::<TestCommand, FakeClock>::new(clock.clone());
    let behavior = RovingBehavior::new(
        RovingConfig::horizontal(),
        items(&["Alpha", "Beta", "Bravo"]),
    );
    let key = host.start(behavior).expect("start");

    let now = host.now();
    let report = host.dispatch(
        &key,
        RovingEvent::Text {
            text: "b".to_owned(),
            now,
        },
    );
    assert_eq!(report.commands(), &[Command::Focus("Beta")]);
    assert_eq!(host.state(&key).and_then(|state| state.active()), Some(1));

    clock.advance(Duration::from_millis(500));
    let now = host.now();
    let report = host.dispatch(
        &key,
        RovingEvent::Text {
            text: "a".to_owned(),
            now,
        },
    );
    assert_eq!(
        report.commands(),
        &[Command::Focus("Alpha")],
        "the expired buffer restarts from `a`"
    );
    let state = host.state(&key).expect("running");
    assert_eq!(state.active(), Some(0));
    assert_eq!(state.typeahead_buffer(), "a");
}
