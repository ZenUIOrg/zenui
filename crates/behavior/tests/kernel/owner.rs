//! owner 作用域：BehaviorCx 资源登记、cleanup 停止 host 与计时器失效。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::{
    Behavior, BehaviorCx, BehaviorHost, BehaviorKey, FakeClock, HostError, TimerId, Transition,
};
use zenui_macro::view;
use zenui_runtime::{MountError, Runtime, mount_cx};

/// 无应用命令的最小计时器行为，host 的命令类型就是 `()`。
struct Armed;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArmedEvent {
    Arm,
    Fire,
}

impl Behavior for Armed {
    type State = bool;
    type Event = ArmedEvent;
    type Command = ();

    fn initial(&self) -> Self::State {
        false
    }

    fn transition(
        &self,
        _state: &Self::State,
        event: Self::Event,
    ) -> Transition<Self::State, Self::Command, Self::Event> {
        match event {
            ArmedEvent::Arm => Transition::to(true).set_timer(
                TimerId::new(1),
                Duration::from_millis(10),
                ArmedEvent::Fire,
            ),
            ArmedEvent::Fire => Transition::to(false),
        }
    }
}

type MountedHost = (BehaviorHost<(), FakeClock>, BehaviorKey<Armed>);

#[test]
fn behavior_cx_is_owner_scoped_and_releases_resources_on_quit() {
    let mut runtime = Runtime::new();
    let baseline = runtime.live_signals();
    let cleaned = Rc::new(Cell::new(false));
    let observed = Rc::new(RefCell::new(None));

    let cleaned_in = Rc::clone(&cleaned);
    let observed_in = Rc::clone(&observed);
    runtime
        .mount(move || {
            let cx = mount_cx().map_err(MountError::Creation)?;
            let clock = FakeClock::at(Duration::from_millis(7));
            let behavior_cx = BehaviorCx::new(&cx, &clock);
            let signal = behavior_cx.signal(3_u32).map_err(MountError::Creation)?;
            let _reference = behavior_cx.element_ref().map_err(MountError::Creation)?;
            behavior_cx
                .on_cleanup({
                    let cleaned = Rc::clone(&cleaned_in);
                    move || cleaned.set(true)
                })
                .map_err(MountError::Creation)?;
            *observed_in.borrow_mut() =
                Some((behavior_cx.owner(), behavior_cx.now(), signal.get()));
            view! {
                root = ::zenui_runtime;
                <view><text>"owner"</text></view>
            }
        })
        .expect("mount");

    assert_eq!(runtime.live_signals(), baseline + 1);
    let (owner, now, value) = observed.borrow().expect("observed in setup");
    assert_eq!(owner, runtime.app_owner());
    assert_eq!(now, Duration::from_millis(7));
    assert_eq!(value, 3);
    assert!(!cleaned.get());

    runtime.quit().expect("quit");
    assert!(cleaned.get(), "owner cleanup runs on session quit");
    assert_eq!(
        runtime.live_signals(),
        baseline,
        "the BehaviorCx signal is released with its owner"
    );
}

#[test]
fn owner_cleanup_stops_the_host_and_its_timers() {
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
                .start(Armed)
                .map_err(|_| MountError::Setup("behavior start"))?;
            assert!(!host.dispatch(&key, ArmedEvent::Arm).is_stale());
            *slot_in.borrow_mut() = Some((host, key));
            view! {
                root = ::zenui_runtime;
                <view><text>"host"</text></view>
            }
        })
        .expect("mount");

    {
        let mut slot = slot.borrow_mut();
        let (host, _key) = slot.as_mut().expect("host");
        assert!(!host.is_stopped());
        assert_eq!(host.timer_count(), 1);
    }

    runtime.quit().expect("quit");

    let mut slot = slot.borrow_mut();
    let (host, key) = slot.as_mut().expect("host");
    assert!(host.is_stopped(), "owner cleanup stops the host");
    assert!(host.dispatch(key, ArmedEvent::Fire).is_stale());
    assert!(
        host.start(Armed)
            .is_err_and(|error| error == HostError::Stopped),
        "a stopped host rejects new instances"
    );
    clock.advance(Duration::from_millis(10));
    assert!(
        host.poll_timers()
            .is_err_and(|error| error == HostError::Stopped),
        "an unmounted host never fires its timers"
    );
}
