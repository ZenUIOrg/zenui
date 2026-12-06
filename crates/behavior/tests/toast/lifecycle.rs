//! 显式关闭、窗口隐藏/关闭与 owner cleanup 的计时器清理。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use zenui_behavior::kernel::ChangeReason;

use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, FakeClock, HostError};
use zenui_behavior::popup::DismissReason;
use zenui_behavior::toast::{ToastBehavior, ToastConfig, ToastEvent, ToastQueueConfig};
use zenui_macro::view;
use zenui_runtime::{MountError, Runtime, mount_cx};

use crate::support::{Harness, TestCommand, close_command, open};

#[test]
fn window_hidden_closes_visible_newest_first_and_drops_pending() {
    let mut toast = Harness::with_max_visible(2);
    toast.enqueue("a");
    toast.enqueue("b");
    toast.enqueue("c");
    let visible = toast.visible();
    let pending = toast.pending()[0];
    assert_eq!(toast.timer_count(), 2);

    let hidden = toast.window_hidden();
    assert_eq!(
        hidden.commands(),
        &[
            close_command("b", ChangeReason::WindowHidden),
            close_command("a", ChangeReason::WindowHidden)
        ],
        "the newest visible toast closes first"
    );
    assert_eq!(toast.closed().len(), 2);
    assert_eq!(toast.closed()[0].id(), visible[1]);
    assert_eq!(toast.closed()[0].reason(), DismissReason::WindowHidden);
    assert_eq!(toast.closed()[1].id(), visible[0]);
    assert_eq!(toast.closed()[1].reason(), DismissReason::WindowHidden);

    assert!(toast.state().is_empty());
    assert!(toast.state().phase(pending).is_none());
    assert_eq!(toast.timer_count(), 0, "hiding cancels every timer");
    assert_eq!(toast.host().next_timeout(), None);

    toast.advance(60_000);
    assert_eq!(toast.poll().fired(), 0);
}

#[test]
fn window_closed_uses_its_own_reason() {
    let mut toast = Harness::new();
    toast.enqueue("closing");
    let id = toast.last_id();

    let closed = toast.window_closed();
    assert_eq!(
        closed.commands(),
        &[close_command("closing", ChangeReason::WindowClosed)]
    );
    assert_eq!(toast.closed().len(), 1);
    assert_eq!(toast.closed()[0].id(), id);
    assert_eq!(toast.closed()[0].reason(), DismissReason::WindowClosed);
    assert_eq!(toast.timer_count(), 0);
    assert!(toast.state().is_empty());
}

#[test]
fn window_events_on_an_empty_queue_are_stale() {
    let mut toast = Harness::new();
    for report in [toast.window_hidden(), toast.window_closed()] {
        assert!(report.commands().is_empty());
        assert!(!report.state_changed());
    }
}

#[test]
fn window_events_are_idempotent() {
    let mut toast = Harness::new();
    toast.enqueue("once");
    toast.window_hidden();
    let again = toast.window_hidden();
    assert!(again.commands().is_empty());
    assert!(!again.state_changed());
    assert!(toast.state().is_empty());
}

#[test]
fn a_stale_expire_after_window_close_is_ignored() {
    let mut toast = Harness::new();
    toast.enqueue_config(ToastConfig::new("gone").with_timeout(Duration::from_millis(10)));
    let id = toast.last_id();
    toast.window_closed();

    let stale = toast.expire(id);
    assert!(stale.commands().is_empty());
    assert!(!stale.state_changed());
    assert!(toast.state().is_empty());
}

#[test]
fn a_stale_close_after_eviction_is_ignored() {
    let mut toast = Harness::with_max_visible(1);
    toast.enqueue_config(
        ToastConfig::new("low").with_priority(zenui_behavior::toast::ToastPriority::Low),
    );
    let evicted = toast.last_id();
    toast.enqueue_config(
        ToastConfig::new("high").with_priority(zenui_behavior::toast::ToastPriority::High),
    );

    let stale = toast.close(evicted);
    assert!(stale.commands().is_empty());
    assert!(!stale.state_changed());
    assert_eq!(toast.state().target(toast.visible()[0]), Some(&"high"));
}

type MountedHost = (
    BehaviorHost<TestCommand, FakeClock>,
    BehaviorKey<ToastBehavior<&'static str>>,
);

#[test]
fn owner_cleanup_stops_the_host_and_cancels_its_timers() {
    let mut runtime = Runtime::new();
    let clock = FakeClock::new();
    let slot: Rc<RefCell<Option<MountedHost>>> = Rc::new(RefCell::new(None));

    let clock_in = clock.clone();
    let slot_in = Rc::clone(&slot);
    runtime
        .mount(move || {
            let mut cx = mount_cx().map_err(MountError::Creation)?;
            let mut host =
                BehaviorHost::mount(&mut cx, clock_in.clone()).map_err(MountError::Creation)?;
            let key = host
                .start(ToastBehavior::<&'static str>::new(
                    ToastQueueConfig::default(),
                ))
                .map_err(|_| MountError::Setup("toast start"))?;
            let report = host.dispatch(
                &key,
                ToastEvent::Enqueue {
                    toast: ToastConfig::new("mounted").with_timeout(Duration::from_millis(10)),
                    now: clock_in.now(),
                },
            );
            assert!(!report.is_stale());
            *slot_in.borrow_mut() = Some((host, key));
            view! {
                root = ::zenui_runtime;
                <view><text>"toast"</text></view>
            }
        })
        .expect("mount");

    {
        let slot = slot.borrow();
        let (host, _) = slot.as_ref().expect("host");
        assert_eq!(host.timer_count(), 1);
        assert_eq!(host.next_timeout(), Some(Duration::from_millis(10)));
    }

    runtime.quit().expect("quit");

    let mut slot = slot.borrow_mut();
    let (host, key) = slot.as_mut().expect("host");
    assert!(host.is_stopped(), "owner cleanup stops the host");
    assert!(
        host.dispatch(
            key,
            ToastEvent::Enqueue {
                toast: ToastConfig::new("late"),
                now: clock.now(),
            },
        )
        .is_stale()
    );
    assert!(host.state(key).is_none());
    assert_eq!(host.next_timeout(), None);
    assert!(
        host.poll_timers()
            .is_err_and(|error| error == HostError::Stopped),
        "an unmounted host never fires toast timers"
    );
}

#[test]
fn a_window_close_then_a_new_enqueue_starts_a_clean_queue() {
    let mut toast = Harness::new();
    toast.enqueue("old");
    toast.window_closed();
    assert!(toast.state().is_empty());

    let opened = toast.enqueue("new");
    assert_eq!(opened.commands(), &[open("new", ChangeReason::Imperative)]);
    assert_eq!(toast.state().visible_len(), 1);
    assert_eq!(toast.timer_count(), 1);

    toast.advance(5_000);
    assert_eq!(toast.poll().fired(), 1);
}
