//! 悬停打开延迟、取消与重置。

use std::time::Duration;
use zenui_behavior::kernel::ChangeReason;

use zenui_behavior::popup::PopupPhase;
use zenui_behavior::tooltip::TooltipConfig;

use crate::support::{ANCHOR, CONTENT, Harness, open};

#[test]
fn hover_opens_exactly_at_the_open_delay() {
    let mut tooltip = Harness::tooltip();
    let entered = tooltip.enter_anchor();
    assert!(
        entered.commands().is_empty(),
        "entering only arms the delay"
    );
    assert!(entered.state_changed());
    assert!(tooltip.state().is_pending_open());
    assert_eq!(tooltip.state().phase(), PopupPhase::Closed);
    assert_eq!(tooltip.timer_count(), 1);

    tooltip.advance(499);
    let early = tooltip.poll();
    assert_eq!(early.fired(), 0, "one millisecond early is not due");
    assert_eq!(tooltip.state().phase(), PopupPhase::Closed);

    tooltip.advance(1);
    let opened = tooltip.poll();
    assert_eq!(opened.fired(), 1);
    assert_eq!(
        opened.commands(),
        &[open(CONTENT, ChangeReason::TriggerHover)]
    );
    assert!(tooltip.state().is_open());
    assert_eq!(tooltip.state().phase(), PopupPhase::Open);
    assert!(!tooltip.state().is_pending_open());
    assert_eq!(tooltip.timer_count(), 0);
    assert_eq!(tooltip.last_close(), None);
}

#[test]
fn leaving_before_the_delay_cancels_the_pending_open() {
    let mut tooltip = Harness::tooltip();
    tooltip.enter_anchor();
    tooltip.advance(200);
    let left = tooltip.leave_anchor();
    assert!(left.commands().is_empty());
    assert!(!tooltip.state().is_pending_open());
    assert_eq!(tooltip.timer_count(), 0, "leaving cancels the timer");

    tooltip.advance(10_000);
    let polled = tooltip.poll();
    assert_eq!(polled.fired(), 0);
    assert!(polled.commands().is_empty());
    assert_eq!(tooltip.state().phase(), PopupPhase::Closed);
}

#[test]
fn repeated_enters_while_pending_do_not_restart_the_delay() {
    let mut tooltip = Harness::tooltip();
    tooltip.enter_anchor();
    tooltip.advance(250);
    let repeated = tooltip.enter_anchor();
    assert!(
        !repeated.state_changed(),
        "the pointer is already on the anchor"
    );
    assert_eq!(tooltip.timer_count(), 1);

    tooltip.advance(250);
    let opened = tooltip.poll();
    assert_eq!(opened.fired(), 1);
    assert_eq!(
        opened.commands(),
        &[open(CONTENT, ChangeReason::TriggerHover)]
    );
}

#[test]
fn reentering_after_a_leave_starts_a_full_new_delay() {
    let mut tooltip = Harness::tooltip();
    tooltip.enter_anchor();
    tooltip.advance(300);
    tooltip.leave_anchor();
    tooltip.enter_anchor();

    tooltip.advance(499);
    assert_eq!(tooltip.poll().fired(), 0, "the new delay is complete 500ms");
    tooltip.advance(1);
    let opened = tooltip.poll();
    assert_eq!(opened.fired(), 1);
    assert_eq!(
        opened.commands(),
        &[open(CONTENT, ChangeReason::TriggerHover)]
    );
}

#[test]
fn a_zero_delay_opens_on_the_next_poll() {
    let mut tooltip =
        Harness::with_config(TooltipConfig::new(CONTENT, ANCHOR).with_open_delay(Duration::ZERO));
    let entered = tooltip.enter_anchor();
    assert!(entered.commands().is_empty());
    assert_eq!(tooltip.timer_count(), 1);

    let opened = tooltip.poll();
    assert_eq!(opened.fired(), 1);
    assert_eq!(
        opened.commands(),
        &[open(CONTENT, ChangeReason::TriggerHover)]
    );
}

#[test]
fn a_disabled_tooltip_never_arms_the_open_delay() {
    let mut tooltip = Harness::with_config(TooltipConfig::new(CONTENT, ANCHOR).with_disabled(true));
    let entered = tooltip.enter_anchor();
    assert!(entered.commands().is_empty());
    assert!(tooltip.state().is_disabled());
    assert!(!tooltip.state().is_pending_open());
    assert_eq!(tooltip.timer_count(), 0);

    tooltip.advance(10_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(!tooltip.state().is_open());
}

#[test]
fn hover_and_focus_share_one_pending_delay() {
    let mut tooltip = Harness::tooltip();
    tooltip.enter_anchor();
    tooltip.advance(400);
    let focused = tooltip.focus_anchor();
    assert!(focused.commands().is_empty());
    assert_eq!(
        tooltip.timer_count(),
        1,
        "focus does not arm a second timer"
    );

    tooltip.advance(100);
    let opened = tooltip.poll();
    assert_eq!(opened.fired(), 1);
    assert_eq!(
        opened.commands(),
        &[open(CONTENT, ChangeReason::TriggerHover)]
    );
}

#[test]
fn a_pointer_leave_while_focus_remains_keeps_the_pending_open() {
    let mut tooltip = Harness::tooltip();
    tooltip.focus_anchor();
    tooltip.enter_anchor();
    let left = tooltip.leave_anchor();
    assert!(left.commands().is_empty());
    assert!(
        tooltip.state().is_pending_open(),
        "focus still holds the open intent"
    );

    tooltip.advance(500);
    let opened = tooltip.poll();
    assert_eq!(opened.fired(), 1);
    assert_eq!(
        opened.commands(),
        &[open(CONTENT, ChangeReason::TriggerFocus)]
    );
}

#[test]
fn state_exposes_the_content_anchor_and_timing_configuration() {
    let tooltip = Harness::hover_card();
    let state = tooltip.state();
    assert_eq!(state.content(), &CONTENT);
    assert_eq!(state.anchor(), &ANCHOR);
    assert!(state.is_interactive());
    assert_eq!(
        state.open_delay(),
        TooltipConfig::<&'static str>::DEFAULT_OPEN_DELAY
    );
    assert_eq!(
        state.close_delay(),
        TooltipConfig::<&'static str>::DEFAULT_HOVER_CARD_CLOSE_DELAY
    );
    assert_eq!(state.phase(), PopupPhase::Closed);
    assert!(!state.is_open());
    assert!(!state.is_disabled());
    assert_eq!(state.last_close(), None);
}
