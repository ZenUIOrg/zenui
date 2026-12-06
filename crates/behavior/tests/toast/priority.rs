//! 优先级准入、驱逐顺序与待显示晋升顺序。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::popup::DismissReason;
use zenui_behavior::toast::{ToastConfig, ToastPriority};

use crate::support::{Harness, close_command, open};

fn priority(target: &'static str, priority: ToastPriority) -> ToastConfig<&'static str> {
    ToastConfig::new(target).with_priority(priority)
}

#[test]
fn a_stronger_toast_evicts_the_weakest_visible_one() {
    let mut toast = Harness::with_max_visible(2);
    toast.enqueue_config(priority("low", ToastPriority::Low));
    toast.enqueue_config(priority("normal", ToastPriority::Normal));
    let low = toast.visible()[0];

    let admitted = toast.enqueue_config(priority("high", ToastPriority::High));
    assert_eq!(
        admitted.commands(),
        &[
            close_command("low", ChangeReason::Overflow),
            open("high", ChangeReason::Imperative)
        ],
        "the eviction close precedes the new open"
    );
    assert_eq!(toast.closed().len(), 1);
    assert_eq!(toast.closed()[0].id(), low);
    assert_eq!(toast.closed()[0].reason(), DismissReason::Overflow);

    let targets: Vec<_> = toast
        .visible()
        .into_iter()
        .map(|id| *toast.state().target(id).expect("target"))
        .collect();
    assert_eq!(targets, vec!["normal", "high"]);
    assert_eq!(toast.timer_count(), 2);
}

#[test]
fn an_equal_priority_toast_waits_instead_of_evicting() {
    let mut toast = Harness::with_max_visible(2);
    toast.enqueue_config(priority("a", ToastPriority::Normal));
    toast.enqueue_config(priority("b", ToastPriority::Normal));

    let waiting = toast.enqueue_config(priority("c", ToastPriority::Normal));
    assert!(waiting.commands().is_empty());
    assert_eq!(toast.state().visible_len(), 2);
    assert_eq!(toast.state().pending_len(), 1);
    assert_eq!(toast.state().target(toast.pending()[0]), Some(&"c"),);
}

#[test]
fn eviction_chooses_the_oldest_of_the_weakest() {
    let mut toast = Harness::with_max_visible(3);
    toast.enqueue_config(priority("low-first", ToastPriority::Low));
    toast.enqueue_config(priority("normal", ToastPriority::Normal));
    toast.enqueue_config(priority("low-second", ToastPriority::Low));
    let oldest_low = toast.visible()[0];

    let admitted = toast.enqueue_config(priority("high", ToastPriority::High));
    assert_eq!(
        admitted.commands(),
        &[
            close_command("low-first", ChangeReason::Overflow),
            open("high", ChangeReason::Imperative)
        ]
    );
    assert_eq!(toast.closed()[0].id(), oldest_low);
    assert_eq!(toast.closed()[0].reason(), DismissReason::Overflow);
}

#[test]
fn a_weaker_visible_toast_is_evicted_even_when_it_is_newer() {
    let mut toast = Harness::with_max_visible(2);
    toast.enqueue_config(priority("normal", ToastPriority::Normal));
    toast.enqueue_config(priority("low", ToastPriority::Low));

    let admitted = toast.enqueue_config(priority("high", ToastPriority::High));
    assert_eq!(
        admitted.commands(),
        &[
            close_command("low", ChangeReason::Overflow),
            open("high", ChangeReason::Imperative)
        ],
        "priority outranks insertion order"
    );
    let targets: Vec<_> = toast
        .visible()
        .into_iter()
        .map(|id| *toast.state().target(id).expect("target"))
        .collect();
    assert_eq!(targets, vec!["normal", "high"]);
}

#[test]
fn pending_promotion_prefers_priority_then_age() {
    let mut toast = Harness::with_max_visible(1);
    // 可见项保持最高优先级，后续同/更低优先级只能排队，不会被准入驱逐。
    toast.enqueue_config(priority("visible", ToastPriority::High));
    let visible = toast.visible()[0];
    toast.enqueue_config(priority("high-first", ToastPriority::High));
    let high_first = toast.last_id();
    toast.enqueue_config(priority("low", ToastPriority::Low));
    let low = toast.last_id();
    toast.enqueue_config(priority("high-second", ToastPriority::High));
    let high_second = toast.last_id();
    assert_eq!(toast.pending(), vec![high_first, low, high_second]);

    let first = toast.close(visible);
    assert_eq!(
        first.commands(),
        &[
            close_command("visible", ChangeReason::Imperative),
            open("high-first", ChangeReason::Imperative)
        ]
    );
    let second = toast.close(high_first);
    assert_eq!(
        second.commands(),
        &[
            close_command("high-first", ChangeReason::Imperative),
            open("high-second", ChangeReason::Imperative)
        ],
        "an older high-priority toast outranks a newer low-priority one"
    );
    let third = toast.close(high_second);
    assert_eq!(
        third.commands(),
        &[
            close_command("high-second", ChangeReason::Imperative),
            open("low", ChangeReason::Imperative)
        ]
    );
}

#[test]
fn replacement_does_not_re_run_capacity_admission() {
    let mut toast = Harness::with_max_visible(2);
    toast.enqueue_config(priority("a", ToastPriority::Normal));
    toast.enqueue_config(priority("b", ToastPriority::Normal));
    toast.enqueue_config(priority("queued", ToastPriority::Normal).with_dedupe("queued"));
    let queued = toast.pending()[0];

    // 刷新排队项为高优先级不驱逐可见项：名额没有释放，替换只更新条目。
    let replaced = toast.enqueue_config(
        priority("queued", ToastPriority::High)
            .with_dedupe("queued")
            .with_timeout(std::time::Duration::from_millis(50)),
    );
    assert!(replaced.commands().is_empty());
    assert_eq!(toast.state().visible_len(), 2);
    assert_eq!(toast.pending(), vec![queued]);
    assert_eq!(
        toast.state().config(queued).map(|config| config.priority()),
        Some(ToastPriority::High)
    );
}
