//! 假时钟到期、零/溢出超时、暂停/恢复与来源重叠。

use std::time::Duration;
use zenui_behavior::kernel::ChangeReason;

use zenui_behavior::popup::DismissReason;
use zenui_behavior::toast::{ToastConfig, ToastPhase};

use crate::support::{Harness, close_command, open};

#[test]
fn auto_dismiss_fires_once_at_the_configured_deadline() {
    let mut toast = Harness::new();
    let shown =
        toast.enqueue_config(ToastConfig::new("hello").with_timeout(Duration::from_millis(100)));
    assert_eq!(shown.commands(), &[open("hello", ChangeReason::Imperative)]);
    let id = toast.last_id();
    assert_eq!(toast.state().phase(id), Some(ToastPhase::Visible));
    assert_eq!(toast.timer_count(), 1);

    toast.advance(99);
    assert_eq!(toast.poll().fired(), 0, "one millisecond early is not due");

    toast.advance(1);
    let expired = toast.poll();
    assert_eq!(expired.fired(), 1);
    assert_eq!(
        expired.commands(),
        &[close_command("hello", ChangeReason::Timeout)]
    );
    assert_eq!(toast.closed().len(), 1);
    assert_eq!(toast.closed()[0].id(), id);
    assert_eq!(toast.closed()[0].reason(), DismissReason::Timeout);
    assert!(toast.state().is_empty());
    assert_eq!(toast.timer_count(), 0);

    let repeated = toast.poll();
    assert_eq!(repeated.fired(), 0, "the timer is one-shot");
    assert!(repeated.commands().is_empty());
}

#[test]
fn a_zero_timeout_expires_on_the_next_poll() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("now").with_timeout(Duration::ZERO));
    assert_eq!(toast.timer_count(), 1);

    let expired = toast.poll();
    assert_eq!(expired.fired(), 1);
    assert_eq!(
        expired.commands(),
        &[close_command("now", ChangeReason::Timeout)]
    );
    assert_eq!(toast.closed()[0].reason(), DismissReason::Timeout);
}

#[test]
fn a_persistent_toast_never_arms_a_timer() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("stay").persistent());
    assert_eq!(toast.timer_count(), 0);
    assert_eq!(toast.host().next_timeout(), None);

    toast.advance(60_000);
    assert_eq!(toast.poll().fired(), 0);
    assert!(toast.state().is_visible(toast.last_id()));
}

#[test]
fn a_saturated_timeout_fires_when_the_clock_reaches_the_cap() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("forever").with_timeout(Duration::MAX));
    assert_eq!(toast.timer_count(), 1);

    toast.advance(60_000);
    assert_eq!(toast.poll().fired(), 0);

    toast.set_now(Duration::MAX);
    let expired = toast.poll();
    assert_eq!(expired.fired(), 1);
    assert_eq!(
        expired.commands(),
        &[close_command("forever", ChangeReason::Timeout)]
    );
    assert_eq!(toast.closed()[0].reason(), DismissReason::Timeout);
}

#[test]
fn hover_pauses_and_resumes_with_the_remaining_time() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("hover").with_timeout(Duration::from_millis(100)));
    let id = toast.last_id();

    toast.advance(40);
    let paused = toast.pointer_enter(id);
    assert!(paused.commands().is_empty());
    assert_eq!(toast.state().paused(id), Some(true));
    assert_eq!(toast.timer_count(), 0, "pausing cancels the timer");

    let repeated = toast.pointer_enter(id);
    assert!(!repeated.state_changed(), "the same source is idempotent");
    assert_eq!(toast.timer_count(), 0);

    toast.advance(1_000);
    assert_eq!(toast.poll().fired(), 0);
    assert!(
        toast.state().is_visible(id),
        "a paused toast outlives its timeout"
    );

    let resumed = toast.pointer_leave(id);
    assert!(resumed.commands().is_empty());
    assert_eq!(toast.state().paused(id), Some(false));
    assert_eq!(toast.timer_count(), 1);

    toast.advance(59);
    assert_eq!(toast.poll().fired(), 0, "only the remaining 60ms run");
    toast.advance(1);
    assert_eq!(toast.poll().fired(), 1);
    assert!(!toast.state().is_visible(id));
}

#[test]
fn resuming_without_a_pause_is_stale() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("idle").with_timeout(Duration::from_millis(100)));
    let id = toast.last_id();

    let stray = toast.pointer_leave(id);
    assert!(!stray.state_changed());
    assert_eq!(toast.timer_count(), 1);
    let stray = toast.focus_out(id);
    assert!(!stray.state_changed());
    assert_eq!(toast.timer_count(), 1);
}

#[test]
fn hover_and_focus_are_independent_pause_sources() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("both").with_timeout(Duration::from_millis(100)));
    let id = toast.last_id();

    toast.advance(10);
    toast.pointer_enter(id);
    toast.focus_in(id);
    assert_eq!(toast.state().paused(id), Some(true));

    toast.pointer_leave(id);
    assert_eq!(
        toast.state().paused(id),
        Some(true),
        "focus still holds the pause"
    );
    assert_eq!(toast.timer_count(), 0);

    toast.focus_out(id);
    assert_eq!(toast.state().paused(id), Some(false));
    assert_eq!(toast.timer_count(), 1);

    toast.advance(89);
    assert_eq!(toast.poll().fired(), 0);
    toast.advance(1);
    assert_eq!(toast.poll().fired(), 1);
}

#[test]
fn repeated_pause_cycles_accumulate_the_remaining_time() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("cycle").with_timeout(Duration::from_millis(100)));
    let id = toast.last_id();

    toast.advance(30);
    toast.pointer_enter(id);
    toast.advance(50);
    toast.pointer_leave(id);
    toast.advance(40);
    toast.pointer_enter(id);
    toast.advance(10);
    toast.pointer_leave(id);

    toast.advance(29);
    assert_eq!(toast.poll().fired(), 0, "30ms remain after two pauses");
    toast.advance(1);
    assert_eq!(toast.poll().fired(), 1);
}

#[test]
fn pausing_at_the_deadline_does_not_extend_life() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("edge").with_timeout(Duration::from_millis(50)));
    let id = toast.last_id();

    toast.advance(50);
    let late = toast.pointer_enter(id);
    assert!(late.commands().is_empty());
    assert_eq!(
        toast.state().paused(id),
        Some(false),
        "expiry wins over a pause at the deadline"
    );
    assert_eq!(toast.timer_count(), 1);

    let expired = toast.poll();
    assert_eq!(expired.fired(), 1);
    assert_eq!(toast.closed()[0].reason(), DismissReason::Timeout);
}

#[test]
fn pause_events_on_pending_toasts_are_ignored() {
    let mut toast = Harness::with_max_visible(1);
    toast.enqueue_config(ToastConfig::new("visible").persistent());
    toast.enqueue_config(ToastConfig::new("pending").persistent());
    let pending = toast.pending()[0];

    let report = toast.pointer_enter(pending);
    assert!(report.commands().is_empty());
    assert_eq!(toast.state().paused(pending), Some(false));
    assert_eq!(toast.state().phase(pending), Some(ToastPhase::Pending));
    assert_eq!(toast.timer_count(), 0);
}

#[test]
fn an_expire_event_for_a_paused_toast_is_stale() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("paused").with_timeout(Duration::from_millis(100)));
    let id = toast.last_id();
    toast.advance(10);
    toast.pointer_enter(id);

    let stale = toast.expire(id);
    assert!(stale.commands().is_empty());
    assert!(toast.state().is_visible(id), "the paused toast stays open");

    toast.pointer_leave(id);
    toast.advance(89);
    assert_eq!(toast.poll().fired(), 0);
    toast.advance(1);
    assert_eq!(toast.poll().fired(), 1);
}

#[test]
fn an_expire_event_for_a_pending_toast_is_stale() {
    let mut toast = Harness::with_max_visible(1);
    toast.enqueue_config(ToastConfig::new("visible").persistent());
    toast.enqueue_config(ToastConfig::new("pending").persistent());
    let pending = toast.pending()[0];

    let stale = toast.expire(pending);
    assert!(stale.commands().is_empty());
    assert!(toast.state().is_pending(pending));
}

#[test]
fn a_persistent_toast_cannot_be_paused() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("stay").persistent());
    let id = toast.last_id();

    toast.pointer_enter(id);
    assert_eq!(toast.state().paused(id), Some(false));
    toast.focus_in(id);
    assert_eq!(toast.state().paused(id), Some(false));
    assert_eq!(toast.timer_count(), 0);
}
