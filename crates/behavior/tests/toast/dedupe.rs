//! 同键去重：Ignore、Replace 的身份保留、计时重置与排队项匹配。

use std::time::Duration;
use zenui_behavior::kernel::ChangeReason;

use zenui_behavior::toast::{
    ToastConfig, ToastDedupe, ToastPoliteness, ToastPriority, ToastQueueConfig,
};

use crate::support::{Harness, close_command, open};

fn keyed(target: &'static str, key: &str) -> ToastConfig<&'static str> {
    ToastConfig::new(target).with_dedupe(key)
}

#[test]
fn replacement_refreshes_the_existing_entry_in_place() {
    let mut toast = Harness::new();
    toast.enqueue_config(keyed("first", "saved").with_timeout(Duration::from_millis(100)));
    let id = toast.last_id();
    toast.advance(60);

    let replaced =
        toast.enqueue_config(keyed("second", "saved").with_timeout(Duration::from_millis(100)));
    assert!(replaced.commands().is_empty(), "no second Open or Close");
    assert_eq!(toast.state().len(), 1);
    assert!(toast.state().is_visible(id));
    assert_eq!(
        toast.state().target(id),
        Some(&"first"),
        "the mounted identity keeps its target"
    );
    assert_eq!(toast.timer_count(), 1);

    toast.advance(99);
    assert_eq!(
        toast.poll().fired(),
        0,
        "the timer restarted at replacement"
    );
    toast.advance(1);
    let expired = toast.poll();
    assert_eq!(
        expired.commands(),
        &[close_command("first", ChangeReason::Timeout)]
    );
}

#[test]
fn ignore_drops_the_duplicate_without_touching_the_queue() {
    let mut toast =
        Harness::with_queue(ToastQueueConfig::default().with_dedupe(ToastDedupe::Ignore));
    toast.enqueue_config(keyed("first", "saved").with_timeout(Duration::from_millis(100)));
    let id = toast.last_id();
    toast.advance(50);

    let dropped =
        toast.enqueue_config(keyed("second", "saved").with_timeout(Duration::from_millis(10)));
    assert!(dropped.commands().is_empty());
    assert!(!dropped.state_changed());
    assert_eq!(toast.state().len(), 1);
    assert_eq!(toast.state().target(id), Some(&"first"));

    toast.advance(50);
    assert_eq!(toast.poll().fired(), 1, "the original deadline stands");
    assert_eq!(
        toast.closed()[0].reason(),
        zenui_behavior::popup::DismissReason::Timeout
    );
}

#[test]
fn replacement_of_a_paused_toast_keeps_it_paused_and_resets_remaining() {
    let mut toast = Harness::new();
    toast.enqueue_config(keyed("paused", "saved").with_timeout(Duration::from_millis(100)));
    let id = toast.last_id();
    toast.advance(30);
    toast.pointer_enter(id);
    assert_eq!(toast.timer_count(), 0);

    toast.enqueue_config(keyed("paused", "saved").with_timeout(Duration::from_millis(100)));
    assert_eq!(toast.state().paused(id), Some(true));
    assert_eq!(toast.timer_count(), 0, "a paused toast arms no timer");

    toast.advance(1_000);
    assert_eq!(toast.poll().fired(), 0);
    toast.pointer_leave(id);
    toast.advance(99);
    assert_eq!(toast.poll().fired(), 0);
    toast.advance(1);
    assert_eq!(
        toast.poll().fired(),
        1,
        "the refreshed timeout runs in full"
    );
}

#[test]
fn replacement_updates_priority_and_politeness_but_keeps_the_target() {
    let mut toast = Harness::new();
    toast.enqueue_config(keyed("first", "saved"));
    let id = toast.last_id();

    toast.enqueue_config(
        keyed("second", "saved")
            .with_priority(ToastPriority::High)
            .with_politeness(ToastPoliteness::Assertive),
    );

    let config = toast.state().config(id).expect("config");
    assert_eq!(config.target(), &"first");
    assert_eq!(config.priority(), ToastPriority::High);
    assert_eq!(config.politeness(), ToastPoliteness::Assertive);
    assert_eq!(config.dedupe(), Some("saved"));
}

#[test]
fn replacement_matches_pending_entries_too() {
    let mut toast = Harness::with_max_visible(1);
    toast.enqueue_config(ToastConfig::new("visible").persistent());
    toast.enqueue_config(keyed("queued", "saved").with_timeout(Duration::from_millis(100)));
    let queued = toast.pending()[0];
    toast.advance(50);

    let replaced = toast
        .enqueue_config(keyed("queued-again", "saved").with_timeout(Duration::from_millis(100)));
    assert!(replaced.commands().is_empty());
    assert_eq!(toast.pending(), vec![queued], "replacement keeps its place");
    assert_eq!(toast.state().target(queued), Some(&"queued"));

    let visible = toast.visible()[0];
    let promoted = toast.close(visible);
    assert_eq!(
        promoted.commands(),
        &[
            close_command("visible", ChangeReason::Imperative),
            open("queued", ChangeReason::Imperative)
        ]
    );
    toast.advance(99);
    assert_eq!(
        toast.poll().fired(),
        0,
        "the promotion arms the full timeout"
    );
    toast.advance(1);
    assert_eq!(toast.poll().fired(), 1);
    assert_eq!(
        toast.closed()[0].reason(),
        zenui_behavior::popup::DismissReason::Timeout
    );
}

#[test]
fn different_keys_do_not_collide() {
    let mut toast = Harness::new();
    toast.enqueue_config(keyed("first", "one"));
    toast.enqueue_config(keyed("second", "two"));
    assert_eq!(toast.state().len(), 2);
    assert_eq!(toast.state().visible_len(), 2);
}
