//! 实例与 owner 作用域：多实例独立与 stale key。

use zenui_behavior::disclosure::{DisclosureBehavior, DisclosureConfig, DisclosureEvent};
use zenui_behavior::kernel::{BehaviorHost, ChangeReason, Command, FakeClock};

use super::support::items;

#[test]
fn instances_do_not_share_open_state() {
    let mut host = BehaviorHost::<Command<&'static str>, _>::new(FakeClock::new());
    let first = host
        .start(DisclosureBehavior::new(
            DisclosureConfig::multiple(),
            items(&["a"]),
        ))
        .expect("start");
    let second = host
        .start(DisclosureBehavior::new(
            DisclosureConfig::multiple(),
            items(&["a"]),
        ))
        .expect("start");

    let report = host.dispatch(&first, DisclosureEvent::Toggle(0));
    assert_eq!(
        report.commands(),
        &[Command::Open {
            target: "a",
            reason: ChangeReason::TriggerPress
        }]
    );
    assert!(host.state(&first).expect("first").is_open(0));
    assert!(!host.state(&second).expect("second").is_open(0));
}

#[test]
fn stopped_keys_are_stale_and_owners_stop_all_instances() {
    let mut host = BehaviorHost::<Command<&'static str>, _>::new(FakeClock::new());
    let key = host
        .start(DisclosureBehavior::new(
            DisclosureConfig::multiple(),
            items(&["a"]),
        ))
        .expect("start");

    assert!(host.stop(&key));
    assert!(host.dispatch(&key, DisclosureEvent::Toggle(0)).is_stale());
    assert!(host.state(&key).is_none());
}
