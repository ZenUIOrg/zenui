//! 组合、key 生命周期与 stale 事件。

use zenui_behavior::kernel::{BehaviorHost, ChangeReason, Command, CommandKind, FakeClock};

use crate::support::{
    Panel, PanelEvent, PanelState, Pulse, PulseEvent, PulseState, TestCommand, TickEvent, Ticker,
};

fn host() -> BehaviorHost<TestCommand, FakeClock> {
    BehaviorHost::new(FakeClock::new())
}

#[test]
fn start_exposes_initial_state_and_dispatch_updates_it() {
    let mut host = host();
    let key = host.start(Panel { target: "panel" }).expect("start");
    assert!(host.is_running(&key));
    assert_eq!(host.state(&key), Some(&PanelState::Closed));
    assert_eq!(host.behavior_count(), 1);

    let report = host.dispatch(&key, PanelEvent::Toggle);
    assert!(!report.is_stale());
    assert!(report.state_changed());
    assert_eq!(
        report.commands(),
        &[Command::Open {
            target: "panel",
            reason: ChangeReason::Press
        }]
    );
    assert_eq!(host.state(&key), Some(&PanelState::Open));

    let idle = host.dispatch(&key, PanelEvent::Open);
    assert!(!idle.state_changed());
    assert!(idle.commands().is_empty());
    assert_eq!(
        idle.into_commands().capacity(),
        0,
        "无条件命令的派发不分配命令容量"
    );
}

#[test]
fn multiple_instances_are_independent_and_compose_through_public_state() {
    let mut host = host();
    let pulse = host.start(Pulse).expect("pulse");
    let panel = host.start(Panel { target: "panel" }).expect("panel");
    let other = host.start(Panel { target: "other" }).expect("other panel");

    let report = host.dispatch(&pulse, PulseEvent::Press);
    assert_eq!(
        report.commands(),
        &[Command::Select {
            target: "pulse",
            index: 0,
            reason: ChangeReason::Press,
        }]
    );

    // 适配器只读激活按钮的公开状态，再把命令翻译成另一个行为的事件；
    // 不读取任何行为内部字段。
    let mut forwarded = Vec::new();
    if host.state(&pulse) == Some(&PulseState::Activated) {
        forwarded.extend(host.dispatch(&panel, PanelEvent::Toggle).into_commands());
    }
    assert_eq!(host.state(&panel), Some(&PanelState::Open));
    assert_eq!(host.state(&other), Some(&PanelState::Closed));
    assert_eq!(
        forwarded,
        vec![Command::Open {
            target: "panel",
            reason: ChangeReason::Press
        }]
    );

    // 再次激活按钮（先 Reset 再 Press）可以驱动第二个面板；两个实例互不共享状态。
    host.dispatch(&pulse, PulseEvent::Reset);
    host.dispatch(&pulse, PulseEvent::Press);
    host.dispatch(&other, PanelEvent::Toggle);
    assert_eq!(host.state(&other), Some(&PanelState::Open));
    assert_eq!(host.state(&panel), Some(&PanelState::Open));
}

#[test]
fn command_driven_composition_toggles_through_kind() {
    let mut host = host();
    let pulse = host.start(Pulse).expect("pulse");
    let panel = host.start(Panel { target: "panel" }).expect("panel");

    let mut applied = Vec::new();
    for activation in 0..2 {
        if activation > 0 {
            host.dispatch(&pulse, PulseEvent::Reset);
        }
        let report = host.dispatch(&pulse, PulseEvent::Press);
        for command in report.into_commands() {
            assert_eq!(command.kind(), CommandKind::Select);
            applied.extend(host.dispatch(&panel, PanelEvent::Toggle).into_commands());
        }
    }
    assert_eq!(
        applied,
        vec![
            Command::Open {
                target: "panel",
                reason: ChangeReason::Press
            },
            Command::Close {
                target: "panel",
                reason: ChangeReason::Press
            }
        ],
        "每次激活切换面板一次，命令按产生顺序落地"
    );
    assert_eq!(host.state(&panel), Some(&PanelState::Closed));
}

#[test]
fn stop_makes_the_key_stale_and_ignores_later_events() {
    let mut host = host();
    let key = host.start(Panel { target: "panel" }).expect("start");
    let clone = key.clone();
    assert!(host.stop(&key));
    assert!(!host.is_running(&clone));
    assert_eq!(host.state(&clone), None);
    assert_eq!(host.behavior_count(), 0);

    let report = host.dispatch(&clone, PanelEvent::Toggle);
    assert!(report.is_stale());
    assert!(!report.state_changed());
    assert!(report.commands().is_empty());
    assert!(!host.stop(&key), "repeat stop is a no-op");
}

#[test]
fn slot_reuse_advances_the_generation() {
    let mut host = host();
    let old = host.start(Panel { target: "old" }).expect("old");
    assert!(host.stop(&old));
    let new = host.start(Panel { target: "new" }).expect("new");

    assert!(host.dispatch(&old, PanelEvent::Toggle).is_stale());
    assert_eq!(host.state(&old), None);
    assert_eq!(host.state(&new), Some(&PanelState::Closed));
    assert!(host.dispatch(&new, PanelEvent::Toggle).state_changed());
}

#[test]
fn keys_do_not_cross_hosts() {
    let mut first = host();
    let mut second = host();
    let key = first.start(Panel { target: "panel" }).expect("start");
    // 同类型、同槽位代际，但 host 身份不同：第二个 host 按 stale 忽略。
    let _other = second.start(Panel { target: "other" }).expect("other");
    assert!(second.dispatch(&key, PanelEvent::Toggle).is_stale());
    assert_eq!(second.state(&key), None);
    assert!(!second.stop(&key));
    assert!(first.dispatch(&key, PanelEvent::Toggle).state_changed());
}

#[test]
fn stop_all_clears_state_timers_and_keys() {
    let mut host = host();
    let panel = host.start(Panel { target: "panel" }).expect("panel");
    let ticker = host.start(Ticker).expect("ticker");
    host.dispatch(
        &ticker,
        TickEvent::Arm {
            id: 1,
            after_ms: 10,
            label: "tick",
        },
    );
    assert_eq!(host.timer_count(), 1);

    host.stop_all();
    assert_eq!(host.behavior_count(), 0);
    assert_eq!(host.timer_count(), 0);
    assert!(host.dispatch(&panel, PanelEvent::Toggle).is_stale());
    assert!(host.dispatch(&ticker, TickEvent::Fire("late")).is_stale());

    // host 仍可继续启动新实例，旧 key 不会命中新槽位。
    let fresh = host.start(Panel { target: "fresh" }).expect("fresh");
    assert!(host.dispatch(&panel, PanelEvent::Toggle).is_stale());
    assert!(host.dispatch(&fresh, PanelEvent::Toggle).state_changed());
}

#[test]
fn stopping_one_instance_keeps_siblings_running() {
    let mut host = host();
    let left = host.start(Panel { target: "left" }).expect("left");
    let right = host.start(Panel { target: "right" }).expect("right");
    assert!(host.stop(&left));
    assert!(host.is_running(&right));
    let report = host.dispatch(&right, PanelEvent::Toggle);
    assert_eq!(
        report.commands(),
        &[Command::Open {
            target: "right",
            reason: ChangeReason::Press
        }]
    );
}

#[test]
fn timers_are_keyed_by_instance_and_id() {
    let clock = FakeClock::new();
    let mut host = BehaviorHost::<TestCommand, FakeClock>::new(clock.clone());
    let left = host.start(Ticker).expect("left");
    let right = host.start(Ticker).expect("right");
    host.dispatch(
        &left,
        TickEvent::Arm {
            id: 1,
            after_ms: 10,
            label: "left",
        },
    );
    host.dispatch(
        &right,
        TickEvent::Arm {
            id: 1,
            after_ms: 10,
            label: "right",
        },
    );
    assert_eq!(host.timer_count(), 2);
    clock.advance(std::time::Duration::from_millis(10));
    let report = host.poll_timers().expect("poll");
    assert_eq!(report.fired(), 2);
    assert_eq!(
        host.state(&left),
        Some(&vec!["left"]),
        "相同 TimerId 在不同实例间互不覆盖"
    );
    assert_eq!(host.state(&right), Some(&vec!["right"]));
}
