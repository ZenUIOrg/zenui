//! 注入时钟、一次性计时器、取消、替换、排序与回拨。

use std::time::Duration;

use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, Command, FakeClock, HostClock, TimerId};

use crate::support::{TestCommand, TickEvent, Ticker};

fn armed_host() -> (
    BehaviorHost<TestCommand, FakeClock>,
    BehaviorKey<Ticker>,
    FakeClock,
) {
    let clock = FakeClock::new();
    let mut host = BehaviorHost::<TestCommand, FakeClock>::new(clock.clone());
    let key = host.start(Ticker).expect("start");
    host.dispatch(
        &key,
        TickEvent::Arm {
            id: 1,
            after_ms: 10,
            label: "first",
        },
    );
    (host, key, clock)
}

#[test]
fn timers_fire_once_when_the_clock_reaches_the_deadline() {
    let (mut host, key, clock) = armed_host();
    assert_eq!(host.next_timeout(), Some(Duration::from_millis(10)));

    clock.advance(Duration::from_millis(9));
    let early = host.poll_timers().expect("early poll");
    assert_eq!(early.fired(), 0);
    assert!(early.commands().is_empty());
    assert_eq!(host.timer_count(), 1);

    clock.advance(Duration::from_millis(1));
    let due = host.poll_timers().expect("due poll");
    assert_eq!(due.fired(), 1);
    assert_eq!(
        due.commands(),
        &[Command::Select {
            target: "first",
            index: 0,
        }]
    );
    assert_eq!(host.state(&key), Some(&vec!["first"]));
    assert_eq!(host.timer_count(), 0);
    assert_eq!(host.next_timeout(), None);

    // 一次性：再次轮询不重复派发。
    let again = host.poll_timers().expect("repeat poll");
    assert_eq!(again.fired(), 0);
    assert_eq!(host.state(&key), Some(&vec!["first"]));
}

#[test]
fn timers_fire_in_deadline_then_insertion_order() {
    let clock = FakeClock::new();
    let mut host = BehaviorHost::<TestCommand, FakeClock>::new(clock.clone());
    let key = host.start(Ticker).expect("start");
    // 逆序安排：先 20ms，再 5ms；同时刻由插入顺序决定。
    for (id, after_ms, label) in [
        (2, 20, "later"),
        (1, 5, "sooner"),
        (3, 5, "tie-first"),
        (4, 5, "tie-second"),
    ] {
        host.dispatch(
            &key,
            TickEvent::Arm {
                id,
                after_ms,
                label,
            },
        );
    }
    clock.advance(Duration::from_millis(20));
    let report = host.poll_timers().expect("poll");
    assert_eq!(report.fired(), 4);
    assert_eq!(
        host.state(&key),
        Some(&vec!["sooner", "tie-first", "tie-second", "later"])
    );
    assert_eq!(report.state_changes(), 4);
    assert_eq!(report.commands().len(), 4);
}

#[test]
fn cancelling_and_replacing_use_the_same_timer_id() {
    let clock = FakeClock::new();
    let mut host = BehaviorHost::<TestCommand, FakeClock>::new(clock.clone());
    let key = host.start(Ticker).expect("start");
    host.dispatch(
        &key,
        TickEvent::Arm {
            id: 7,
            after_ms: 10,
            label: "cancelled",
        },
    );
    host.dispatch(&key, TickEvent::Cancel { id: 7 });
    assert_eq!(host.timer_count(), 0);
    clock.advance(Duration::from_millis(10));
    assert_eq!(host.poll_timers().expect("poll").fired(), 0);

    host.dispatch(
        &key,
        TickEvent::Arm {
            id: 7,
            after_ms: 10,
            label: "replaced",
        },
    );
    host.dispatch(
        &key,
        TickEvent::Arm {
            id: 7,
            after_ms: 30,
            label: "keeper",
        },
    );
    assert_eq!(host.timer_count(), 1, "同一标识替换而不是排队");
    clock.advance(Duration::from_millis(25));
    assert_eq!(host.poll_timers().expect("poll").fired(), 0);
    clock.advance(Duration::from_millis(5));
    assert_eq!(host.poll_timers().expect("poll").fired(), 1);
    assert_eq!(host.state(&key), Some(&vec!["keeper"]));
}

#[test]
fn zero_delay_timers_fire_on_the_next_poll() {
    let clock = FakeClock::new();
    let mut host = BehaviorHost::<TestCommand, FakeClock>::new(clock.clone());
    let key = host.start(Ticker).expect("start");
    host.dispatch(
        &key,
        TickEvent::Arm {
            id: 0,
            after_ms: 0,
            label: "instant",
        },
    );
    assert_eq!(host.next_timeout(), Some(Duration::ZERO));
    let report = host.poll_timers().expect("poll");
    assert_eq!(report.fired(), 1);
    assert_eq!(host.state(&key), Some(&vec!["instant"]));
}

#[test]
fn zero_delay_timer_scheduled_while_polling_waits_for_the_next_poll() {
    let clock = FakeClock::new();
    let mut host = BehaviorHost::<TestCommand, FakeClock>::new(clock.clone());
    let key = host.start(ChainTicker).expect("start");
    host.dispatch(&key, ChainEvent::Start);
    assert_eq!(host.state(&key), Some(&1_u32));
    let first = host.poll_timers().expect("first poll");
    assert_eq!(first.fired(), 1);
    assert_eq!(host.state(&key), Some(&2_u32));
    assert_eq!(host.timer_count(), 1, "轮询期间新安排的计时器留到下一轮");
    let second = host.poll_timers().expect("second poll");
    assert_eq!(second.fired(), 1);
    assert_eq!(host.state(&key), Some(&3_u32));
    assert_eq!(host.timer_count(), 0);
}

#[test]
fn a_backward_clock_reading_does_not_fire_the_timer_early() {
    let (mut host, key, clock) = armed_host();
    clock.advance(Duration::from_millis(100));
    clock.set(Duration::from_millis(5));
    assert_eq!(host.poll_timers().expect("backward poll").fired(), 0);
    assert_eq!(host.state(&key), Some(&Vec::<&'static str>::new()));
    clock.set(Duration::from_millis(10));
    assert_eq!(host.poll_timers().expect("due poll").fired(), 1);
}

#[test]
fn advancing_past_the_deadline_fires_only_once() {
    let (mut host, key, clock) = armed_host();
    clock.advance(Duration::from_secs(60 * 60));
    assert_eq!(host.next_timeout(), Some(Duration::ZERO));
    assert_eq!(host.poll_timers().expect("poll").fired(), 1);
    assert_eq!(host.state(&key), Some(&vec!["first"]));
    assert_eq!(host.poll_timers().expect("repeat").fired(), 0);
}

#[test]
fn saturating_deadlines_do_not_panic_at_the_duration_ceiling() {
    let clock = FakeClock::at(Duration::MAX - Duration::from_millis(5));
    let mut host = BehaviorHost::<TestCommand, FakeClock>::new(clock.clone());
    let key = host.start(Ticker).expect("start");
    host.dispatch(
        &key,
        TickEvent::Arm {
            id: 1,
            after_ms: 10,
            label: "ceiling",
        },
    );
    clock.advance(Duration::from_millis(10));
    assert_eq!(host.poll_timers().expect("poll").fired(), 1);
    assert_eq!(host.state(&key), Some(&vec!["ceiling"]));
}

#[test]
fn stopping_an_instance_cancels_its_timers() {
    let (mut host, key, clock) = armed_host();
    assert!(host.stop(&key));
    assert_eq!(host.timer_count(), 0);
    clock.advance(Duration::from_millis(10));
    let report = host.poll_timers().expect("poll");
    assert_eq!(report.fired(), 0);
    assert!(report.commands().is_empty());
}

#[test]
fn timers_never_cross_instances_with_the_same_id() {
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
            after_ms: 20,
            label: "right",
        },
    );
    clock.advance(Duration::from_millis(10));
    assert_eq!(host.poll_timers().expect("poll").fired(), 1);
    assert_eq!(host.state(&left), Some(&vec!["left"]));
    assert_eq!(host.state(&right), Some(&Vec::<&'static str>::new()));
    clock.advance(Duration::from_millis(10));
    assert_eq!(host.poll_timers().expect("poll").fired(), 1);
    assert_eq!(host.state(&right), Some(&vec!["right"]));
}

#[test]
fn the_default_host_clock_drives_zero_delay_timers() {
    let mut host = BehaviorHost::<TestCommand, HostClock>::new(HostClock::new());
    let key = host.start(Ticker).expect("start");
    host.dispatch(
        &key,
        TickEvent::Arm {
            id: 1,
            after_ms: 0,
            label: "now",
        },
    );
    assert_eq!(host.poll_timers().expect("poll").fired(), 1);
    assert_eq!(host.state(&key), Some(&vec!["now"]));
}

/// 轮询期间再安排一个零延迟计时器，验证级联被留到下一次轮询。
struct ChainTicker;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChainEvent {
    Start,
}

impl zenui_behavior::kernel::Behavior for ChainTicker {
    type State = u32;
    type Event = ChainEvent;
    type Command = TestCommand;

    fn initial(&self) -> Self::State {
        0
    }

    fn transition(
        &self,
        state: &Self::State,
        _event: Self::Event,
    ) -> zenui_behavior::kernel::Transition<Self::State, Self::Command, Self::Event> {
        let next = state + 1;
        if next < 3 {
            zenui_behavior::kernel::Transition::to(next).set_timer(
                TimerId::new(0),
                Duration::ZERO,
                ChainEvent::Start,
            )
        } else {
            zenui_behavior::kernel::Transition::to(next)
        }
    }
}
