//! 入队、显示顺序、可见上限、晋升与显式关闭。

use std::time::Duration;
use zenui_behavior::kernel::ChangeReason;

use zenui_behavior::popup::DismissReason;
use zenui_behavior::toast::{ToastConfig, ToastPhase, ToastQueueConfig};

use crate::support::{Harness, close_command, open};

#[test]
fn enqueue_shows_toasts_in_order_with_one_open_each() {
    let mut toast = Harness::new();
    let first = toast.enqueue("first");
    let second = toast.enqueue("second");
    let third = toast.enqueue("third");

    assert_eq!(first.commands(), &[open("first", ChangeReason::Imperative)]);
    assert_eq!(
        second.commands(),
        &[open("second", ChangeReason::Imperative)]
    );
    assert_eq!(third.commands(), &[open("third", ChangeReason::Imperative)]);

    let ids = toast.visible();
    assert_eq!(ids.len(), 3);
    assert_eq!(toast.state().target(ids[0]), Some(&"first"));
    assert_eq!(toast.state().target(ids[1]), Some(&"second"));
    assert_eq!(toast.state().target(ids[2]), Some(&"third"));
    assert_eq!(toast.timer_count(), 3);
}

#[test]
fn entries_expose_identity_config_and_enqueue_order() {
    let mut toast = Harness::new();
    toast.enqueue("a");
    let first = toast.last_id();
    toast.enqueue("b");
    let second = toast.last_id();

    let entries: Vec<_> = toast
        .state()
        .entries()
        .map(|(id, config)| (id, *config.target()))
        .collect();
    assert_eq!(entries, vec![(first, "a"), (second, "b")]);
}

#[test]
fn max_visible_queues_the_excess_without_commands() {
    let mut toast = Harness::with_max_visible(2);
    toast.enqueue("a");
    toast.enqueue("b");
    let overflow = toast.enqueue("c");

    assert!(overflow.commands().is_empty());
    assert!(overflow.state_changed());
    assert_eq!(toast.state().visible_len(), 2);
    assert_eq!(toast.state().pending_len(), 1);
    let pending = toast.pending()[0];
    assert_eq!(toast.state().phase(pending), Some(ToastPhase::Pending));
    assert_eq!(toast.state().target(pending), Some(&"c"));
    assert_eq!(toast.timer_count(), 2, "a queued toast has no timer");
}

#[test]
fn closing_a_visible_toast_promotes_the_oldest_pending() {
    let mut toast = Harness::with_max_visible(2);
    toast.enqueue("a");
    toast.enqueue("b");
    toast.enqueue("c");
    toast.enqueue("d");
    let a = toast.visible()[0];

    let closed = toast.close(a);
    assert_eq!(
        closed.commands(),
        &[
            close_command("a", ChangeReason::Imperative),
            open("c", ChangeReason::Imperative)
        ],
        "the close precedes the promotion"
    );
    assert_eq!(toast.closed().len(), 1);
    assert_eq!(toast.closed()[0].id(), a);
    assert_eq!(toast.closed()[0].reason(), DismissReason::Explicit);

    let visible = toast.visible();
    assert_eq!(visible.len(), 2, "the promoted toast refills the slot");
    assert_eq!(toast.state().target(visible[0]), Some(&"b"));
    assert_eq!(toast.state().target(visible[1]), Some(&"c"));
    assert_eq!(toast.pending().len(), 1);
    assert_eq!(toast.state().target(toast.pending()[0]), Some(&"d"));
    assert_eq!(toast.timer_count(), 2);
}

#[test]
fn expiry_promotes_the_next_pending_toast() {
    let mut toast = Harness::with_max_visible(1);
    toast.enqueue_config(ToastConfig::new("a").with_timeout(Duration::from_millis(10)));
    toast.enqueue_config(ToastConfig::new("b").with_timeout(Duration::from_millis(10)));

    toast.advance(10);
    let expired = toast.poll();
    assert_eq!(expired.fired(), 1);
    assert_eq!(
        expired.commands(),
        &[
            close_command("a", ChangeReason::Timeout),
            open("b", ChangeReason::Imperative)
        ],
        "expiry closes and promotes in one escalation"
    );
    assert_eq!(toast.closed()[0].reason(), DismissReason::Timeout);
    assert_eq!(toast.state().visible_len(), 1);
    assert_eq!(
        toast.state().target(toast.visible()[0]),
        Some(&"b"),
        "the promoted toast takes the freed slot"
    );
    assert_eq!(toast.timer_count(), 1);

    toast.advance(10);
    assert_eq!(toast.poll().fired(), 1);
    assert!(toast.state().is_empty());
}

#[test]
fn max_visible_zero_is_treated_as_one() {
    let mut toast = Harness::with_queue(ToastQueueConfig::new(0));
    assert_eq!(toast.state().max_visible(), 1);
    toast.enqueue("a");
    toast.enqueue("b");
    assert_eq!(toast.state().visible_len(), 1);
    assert_eq!(toast.state().pending_len(), 1);
}

#[test]
fn explicit_close_of_a_pending_toast_removes_it_without_commands() {
    let mut toast = Harness::with_max_visible(1);
    toast.enqueue("visible");
    toast.enqueue("pending");
    let pending = toast.pending()[0];

    let removed = toast.close(pending);
    assert!(removed.commands().is_empty(), "a queued toast never opened");
    assert!(!toast.state().is_pending(pending));
    assert!(!toast.state().is_empty());
    assert_eq!(toast.pending().len(), 0);
    assert_eq!(toast.visible().len(), 1);
    assert_eq!(toast.timer_count(), 1, "the visible timer is untouched");
}

#[test]
fn explicit_close_cancels_the_timer_and_records_the_reason() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("close").with_timeout(Duration::from_millis(500)));
    let id = toast.last_id();
    assert_eq!(toast.timer_count(), 1);

    let closed = toast.close(id);
    assert_eq!(
        closed.commands(),
        &[close_command("close", ChangeReason::Imperative)]
    );
    assert_eq!(toast.closed()[0].reason(), DismissReason::Explicit);
    assert_eq!(toast.timer_count(), 0);
    assert!(toast.state().is_empty());

    toast.advance(500);
    assert_eq!(toast.poll().fired(), 0);
}

#[test]
fn closing_an_unknown_or_already_closed_toast_is_stale() {
    let mut toast = Harness::new();
    toast.enqueue("once");
    let id = toast.last_id();
    toast.close(id);

    let again = toast.close(id);
    assert!(again.commands().is_empty());
    assert!(!again.state_changed());
    assert!(toast.state().is_empty());
}

#[test]
fn a_new_toast_after_a_close_starts_a_fresh_timer() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("first").with_timeout(Duration::from_millis(100)));
    let first = toast.last_id();
    toast.advance(70);
    toast.close(first);

    toast.enqueue_config(ToastConfig::new("second").with_timeout(Duration::from_millis(100)));
    toast.advance(99);
    assert_eq!(toast.poll().fired(), 0);
    toast.advance(1);
    assert_eq!(toast.poll().fired(), 1);
    assert_eq!(toast.closed()[0].reason(), DismissReason::Timeout);
}

#[test]
fn enqueueing_during_a_promotion_sees_the_new_visible_set() {
    let mut toast = Harness::with_max_visible(1);
    toast.enqueue("a");
    toast.enqueue("b");
    let a = toast.visible()[0];

    toast.close(a);
    assert_eq!(toast.state().target(toast.visible()[0]), Some(&"b"));

    let third = toast.enqueue_config(
        ToastConfig::new("c")
            .with_priority(zenui_behavior::toast::ToastPriority::High)
            .with_timeout(Duration::from_millis(10)),
    );
    assert_eq!(
        third.commands(),
        &[
            close_command("b", ChangeReason::Overflow),
            open("c", ChangeReason::Imperative)
        ]
    );
    assert_eq!(toast.state().target(toast.visible()[0]), Some(&"c"));
}
