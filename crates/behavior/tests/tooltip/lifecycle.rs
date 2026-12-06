//! 计时器清理：窗口生命周期、stale 事件与 owner cleanup。

use std::cell::RefCell;
use std::rc::Rc;
use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, FakeClock, HostError};
use zenui_behavior::popup::DismissReason;
use zenui_behavior::tooltip::{TooltipBehavior, TooltipConfig, TooltipEvent};
use zenui_macro::view;
use zenui_runtime::{MountError, Runtime, mount_cx};

use crate::support::{ANCHOR, CONTENT, Harness, TestCommand, close_command};

#[test]
fn window_hidden_cancels_the_pending_open_and_its_timer() {
    let mut tooltip = Harness::tooltip();
    tooltip.enter_anchor();
    assert_eq!(tooltip.timer_count(), 1);

    let hidden = tooltip.window_hidden();
    assert!(hidden.commands().is_empty());
    assert!(!tooltip.state().is_pending_open());
    assert_eq!(tooltip.timer_count(), 0);
    assert_eq!(tooltip.host().next_timeout(), None);

    tooltip.advance(10_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(!tooltip.state().is_open());
}

#[test]
fn window_hidden_closes_an_open_tooltip_and_cancels_the_close_grace() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();
    tooltip.leave_anchor();
    assert_eq!(tooltip.timer_count(), 1);

    let hidden = tooltip.window_hidden();
    assert_eq!(
        hidden.commands(),
        &[close_command(CONTENT, ChangeReason::WindowHidden)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::WindowHidden));
    assert_eq!(tooltip.timer_count(), 0);
    assert_eq!(tooltip.state().pending_close_reason(), None);

    tooltip.advance(1_000);
    assert_eq!(tooltip.poll().fired(), 0);
}

#[test]
fn window_events_on_a_fresh_tooltip_are_idempotent() {
    let mut tooltip = Harness::tooltip();
    for report in [tooltip.window_hidden(), tooltip.window_closed()] {
        assert!(report.commands().is_empty());
        assert!(!report.state_changed());
    }
}

#[test]
fn a_pending_open_after_trigger_unmount_never_fires() {
    let mut tooltip = Harness::tooltip();
    tooltip.enter_anchor();
    tooltip.advance(100);
    let unmounted = tooltip.trigger_unmounted();
    assert!(unmounted.commands().is_empty());
    assert_eq!(tooltip.timer_count(), 0);
    assert!(!tooltip.state().is_pending_open());

    tooltip.advance(10_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(!tooltip.state().is_open());
}

#[test]
fn a_pending_open_after_anchor_loss_never_fires() {
    let mut tooltip = Harness::tooltip();
    tooltip.enter_anchor();
    let lost = tooltip.anchor_lost();
    assert!(lost.commands().is_empty());
    assert_eq!(tooltip.timer_count(), 0);
    tooltip.advance(10_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(!tooltip.state().is_open());
}

#[test]
fn a_stale_close_delay_event_after_reopen_is_ignored() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();
    tooltip.leave_anchor();
    tooltip.enter_anchor();
    // 宽限已被取消；手工送入已取消的到期事件保持陈旧无操作。
    let stale = tooltip.dispatch(TooltipEvent::CloseDelayElapsed);
    assert!(stale.commands().is_empty());
    assert!(tooltip.state().is_open());
}

type MountedHost = (
    BehaviorHost<TestCommand, FakeClock>,
    BehaviorKey<TooltipBehavior<&'static str>>,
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
                .start(TooltipBehavior::tooltip(CONTENT, ANCHOR))
                .map_err(|_| MountError::Setup("tooltip start"))?;
            let report = host.dispatch(
                &key,
                TooltipEvent::PointerEnterAnchor {
                    now: clock_in.now(),
                },
            );
            assert!(!report.is_stale());
            *slot_in.borrow_mut() = Some((host, key));
            view! {
                root = ::zenui_runtime;
                <view><text>"tooltip"</text></view>
            }
        })
        .expect("mount");

    {
        let slot = slot.borrow();
        let (host, _) = slot.as_ref().expect("host");
        assert_eq!(host.timer_count(), 1);
        assert_eq!(
            host.next_timeout(),
            Some(TooltipConfig::<&'static str>::DEFAULT_OPEN_DELAY)
        );
    }

    runtime.quit().expect("quit");

    let mut slot = slot.borrow_mut();
    let (host, key) = slot.as_mut().expect("host");
    assert!(host.is_stopped(), "owner cleanup stops the host");
    assert!(
        host.dispatch(key, TooltipEvent::PointerEnterAnchor { now: clock.now() },)
            .is_stale()
    );
    assert!(host.state(key).is_none());
    assert_eq!(host.next_timeout(), None);
    assert!(
        host.poll_timers()
            .is_err_and(|error| error == HostError::Stopped),
        "an unmounted host never fires tooltip delays"
    );
}

#[test]
fn a_window_close_then_a_new_hover_starts_a_clean_instance() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    tooltip.window_closed();
    assert!(!tooltip.state().is_open());
    assert_eq!(tooltip.last_close(), Some(DismissReason::WindowClosed));

    tooltip.open_after_delay();
    assert_eq!(
        tooltip.state().phase(),
        zenui_behavior::popup::PopupPhase::Open
    );
    assert_eq!(tooltip.last_close(), None);
    let escaped = tooltip.escape();
    assert_eq!(
        escaped.commands(),
        &[close_command(CONTENT, ChangeReason::EscapeKey)]
    );
}
