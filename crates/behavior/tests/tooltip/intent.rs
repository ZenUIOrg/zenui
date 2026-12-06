//! hover card 的悬停意图：跨间隙宽限、内容保持与无抖动取消。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::popup::DismissReason;
use zenui_behavior::tooltip::TooltipConfig;

use crate::support::{ANCHOR, CONTENT, Harness, close_command};

#[test]
fn crossing_the_gap_into_content_cancels_the_close() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();

    let left = tooltip.leave_anchor();
    assert!(left.commands().is_empty());
    assert_eq!(
        tooltip.state().pending_close_reason(),
        Some(DismissReason::PointerLeave)
    );
    assert_eq!(tooltip.timer_count(), 1);

    tooltip.advance(149);
    assert_eq!(tooltip.poll().fired(), 0, "the grace has not expired");

    let entered = tooltip.enter_content();
    assert!(entered.state_changed());
    assert!(tooltip.state().pointer_in_content());
    assert_eq!(tooltip.state().pending_close_reason(), None);
    assert_eq!(
        tooltip.timer_count(),
        0,
        "entering content cancels the timer"
    );

    tooltip.advance(10_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(tooltip.state().is_open());
}

#[test]
fn leaving_the_content_starts_a_fresh_close_grace() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();
    tooltip.leave_anchor();
    tooltip.enter_content();
    assert!(tooltip.state().is_open());

    let left = tooltip.leave_content();
    assert!(left.commands().is_empty());
    assert_eq!(
        tooltip.state().pending_close_reason(),
        Some(DismissReason::PointerLeave)
    );

    tooltip.advance(149);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(tooltip.state().is_open());
    tooltip.advance(1);
    let closed = tooltip.poll();
    assert_eq!(closed.fired(), 1);
    assert_eq!(
        closed.commands(),
        &[close_command(CONTENT, ChangeReason::TriggerHover)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::PointerLeave));
}

#[test]
fn returning_to_the_anchor_during_the_grace_cancels_the_close() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();
    tooltip.leave_anchor();
    tooltip.advance(100);

    let returned = tooltip.enter_anchor();
    assert!(returned.state_changed());
    assert_eq!(tooltip.state().pending_close_reason(), None);
    assert_eq!(tooltip.timer_count(), 0);

    tooltip.advance(1_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(tooltip.state().is_open());
}

#[test]
fn a_stale_close_timer_after_reentry_never_closes() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();
    tooltip.leave_anchor();
    tooltip.advance(50);
    tooltip.enter_anchor();
    tooltip.advance(10_000);

    let polled = tooltip.poll();
    assert_eq!(polled.fired(), 0, "the cancelled timer is gone");
    assert!(tooltip.state().is_open());
    assert_eq!(tooltip.last_close(), None);
}

#[test]
fn non_interactive_content_events_are_ignored() {
    let mut tooltip = Harness::with_config(
        TooltipConfig::new(CONTENT, ANCHOR).with_close_delay(std::time::Duration::from_millis(200)),
    );
    tooltip.open_after_delay();

    let entered = tooltip.enter_content();
    assert!(!entered.state_changed());
    assert!(!tooltip.state().pointer_in_content());

    tooltip.leave_anchor();
    assert_eq!(
        tooltip.state().pending_close_reason(),
        Some(DismissReason::PointerLeave)
    );
    let entered = tooltip.enter_content();
    assert!(
        !entered.state_changed(),
        "plain tooltip content never cancels the close"
    );

    tooltip.advance(200);
    let closed = tooltip.poll();
    assert_eq!(
        closed.commands(),
        &[close_command(CONTENT, ChangeReason::TriggerHover)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::PointerLeave));
}

#[test]
fn moving_between_anchor_and_content_never_flaps() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();

    for _ in 0..5 {
        tooltip.leave_anchor();
        tooltip.advance(100);
        tooltip.enter_content();
        tooltip.advance(100);
        tooltip.leave_content();
        tooltip.advance(100);
        tooltip.enter_anchor();
        tooltip.advance(100);
        assert!(tooltip.state().is_open());
        assert_eq!(tooltip.state().pending_close_reason(), None);
        assert_eq!(tooltip.timer_count(), 0);
    }

    let polled = tooltip.poll();
    assert_eq!(polled.fired(), 0);
    assert_eq!(tooltip.last_close(), None);
}

#[test]
fn the_close_grace_is_idempotent_for_repeated_leaves() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();
    tooltip.leave_anchor();
    let repeated = tooltip.leave_anchor();
    assert!(!repeated.state_changed());
    assert_eq!(
        tooltip.state().pending_close_reason(),
        Some(DismissReason::PointerLeave)
    );
    assert_eq!(tooltip.timer_count(), 1);

    let left_content = tooltip.leave_content();
    assert!(!left_content.state_changed());
    assert_eq!(tooltip.timer_count(), 1);
}
