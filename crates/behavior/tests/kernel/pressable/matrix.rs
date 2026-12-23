//! host 级矩阵：实例隔离、命令落地、禁用门与 owner 生命周期。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::{BehaviorHost, CommandKind, FakeClock};
use zenui_behavior::pressable::{ActivationKey, Pressable, PressableEvent};
use zenui_macro::view;
use zenui_runtime::{MountError, Runtime, mount_cx};

use super::support::{Host, Key, Probe, apply, dispatch, start};

fn down(pointer_id: u32) -> PressableEvent {
    PressableEvent::PointerDown {
        pointer_id,
        primary: true,
    }
}

fn keydown(key: ActivationKey, repeat: bool) -> PressableEvent {
    PressableEvent::KeyDown { key, repeat }
}

fn keyup(key: ActivationKey) -> PressableEvent {
    PressableEvent::KeyUp { key }
}

#[test]
fn instances_keep_independent_press_state_and_commands() {
    let mut host = BehaviorHost::new(FakeClock::new());
    let left = Probe::new();
    let right = Probe::new();
    let left_key = start(&mut host, left.clone());
    let right_key = start(&mut host, right.clone());

    apply(dispatch(&mut host, &left_key, down(1)));
    assert!(
        host.state(&left_key)
            .is_some_and(|state| state.is_pressed())
    );
    assert!(
        host.state(&right_key)
            .is_some_and(|state| !state.is_pressed()),
        "a second instance never observes the first instance's press"
    );

    // click 在按压残留上仍只激活一次；左侧释放捕获，右侧完全没有命令。
    apply(dispatch(&mut host, &left_key, PressableEvent::Click));
    assert_eq!(left.activations(), 1);
    assert_eq!(left.foci(), 1);
    assert_eq!(left.captures(), (1, 1));
    assert_eq!(right.activations(), 0);
    assert_eq!(right.foci(), 0);
    assert_eq!(right.captures(), (0, 0));
}

#[test]
fn every_activation_is_exactly_one_typed_command() {
    for event in [
        PressableEvent::Click,
        PressableEvent::Tap,
        keydown(ActivationKey::Enter, false),
    ] {
        let mut host = BehaviorHost::new(FakeClock::new());
        let probe = Probe::new();
        let handle = start(&mut host, probe.clone());

        let commands = dispatch(&mut host, &handle, event);
        assert_eq!(commands.len(), 1, "{event:?}");
        assert_eq!(commands[0].kind(), CommandKind::Activate, "{event:?}");
        assert_eq!(
            host.state(&handle).map(|state| state.is_pressed()),
            Some(false)
        );

        apply(commands);
        assert_eq!(probe.activations(), 1, "{event:?}");

        // 自动重复不是一次新的激活。
        if matches!(event, PressableEvent::KeyDown { .. }) {
            let commands = dispatch(
                &mut host,
                &handle,
                PressableEvent::KeyDown {
                    key: ActivationKey::Enter,
                    repeat: true,
                },
            );
            assert!(commands.is_empty());
            apply(commands);
            assert_eq!(probe.activations(), 1, "repeat is ignored");
        }
    }

    // Space 在 keydown 进入按压态，在 keyup 精确激活一次。
    let mut host = BehaviorHost::new(FakeClock::new());
    let probe = Probe::new();
    let handle = start(&mut host, probe.clone());
    assert!(dispatch(&mut host, &handle, keydown(ActivationKey::Space, false)).is_empty());
    assert_eq!(
        host.state(&handle).map(|state| state.is_pressed()),
        Some(true)
    );
    let commands = dispatch(&mut host, &handle, keyup(ActivationKey::Space));
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].kind(), CommandKind::Activate);
    apply(commands);
    assert_eq!(probe.activations(), 1);
}

#[test]
fn a_disabled_instance_rejects_activation_until_reenabled() {
    let mut host = BehaviorHost::new(FakeClock::new());
    let probe = Probe::new();
    let key = start(&mut host, probe.clone());

    apply(dispatch(&mut host, &key, PressableEvent::SetEnabled(false)));
    for event in [
        down(1),
        keydown(ActivationKey::Enter, false),
        PressableEvent::Click,
        PressableEvent::Tap,
        PressableEvent::Blur,
    ] {
        let commands = dispatch(&mut host, &key, event);
        assert!(commands.is_empty(), "{event:?} is rejected while disabled");
        apply(commands);
    }
    assert_eq!(probe.activations(), 0);
    assert_eq!(probe.foci(), 0);
    assert_eq!(
        host.state(&key).map(|state| state.is_enabled()),
        Some(false)
    );

    apply(dispatch(&mut host, &key, PressableEvent::SetEnabled(true)));
    apply(dispatch(&mut host, &key, PressableEvent::Click));
    assert_eq!(probe.activations(), 1);
}

#[test]
fn a_stopped_instance_is_stale_and_leaves_no_state() {
    let mut host = BehaviorHost::new(FakeClock::new());
    let probe = Probe::new();
    let key = start(&mut host, probe.clone());
    apply(dispatch(&mut host, &key, down(3)));

    assert!(host.stop(&key));
    assert!(host.state(&key).is_none());
    let report = host.dispatch(&key, PressableEvent::Click);
    assert!(report.is_stale());
    assert!(report.commands().is_empty());
    assert_eq!(probe.activations(), 0);
}

#[test]
fn owner_cleanup_stops_a_mounted_pressable() {
    type Mounted = (Host, Key);

    let mut runtime = Runtime::new();
    let slot: Rc<RefCell<Option<Mounted>>> = Rc::new(RefCell::new(None));
    let probe = Probe::new();
    let slot_in = Rc::clone(&slot);
    let probe_in = probe.clone();
    runtime
        .mount(move || {
            let mut cx = mount_cx().map_err(MountError::Creation)?;
            let mut host =
                BehaviorHost::mount(&mut cx, FakeClock::new()).map_err(MountError::Creation)?;
            let key = host
                .start(Pressable::new(probe_in))
                .map_err(|_| MountError::Setup("pressable start"))?;
            *slot_in.borrow_mut() = Some((host, key));
            view! {
                root = ::zenui_runtime;
                <view><text>"pressable"</text></view>
            }
        })
        .expect("mount");

    {
        let mut slot = slot.borrow_mut();
        let (host, key) = slot.as_mut().expect("host");
        dispatch(host, key, down(1));
        assert!(host.state(key).is_some_and(|state| state.is_pressed()));
    }

    runtime.quit().expect("quit");

    let mut slot = slot.borrow_mut();
    let (host, key) = slot.as_mut().expect("host");
    assert!(host.is_stopped());
    assert!(host.dispatch(key, PressableEvent::Click).is_stale());
    assert!(host.state(key).is_none());
    assert_eq!(probe.activations(), 0, "a stopped host never activates");
}
