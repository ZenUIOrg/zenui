//! 实例宿主：多实例独立、stale key 与成员更新后的层级状态。

use zenui_behavior::kernel::{BehaviorHost, ChangeReason, Command, FakeClock};
use zenui_behavior::menu::{MenuBehavior, MenuConfig, MenuEvent};
use zenui_view::Key;

use super::support::{nested, start};

#[test]
fn instances_do_not_share_open_or_checkable_state() {
    let mut host = BehaviorHost::<Command<&'static str>, _>::new(FakeClock::new());
    let first = host
        .start(MenuBehavior::new("menu", nested()))
        .expect("start");
    let second = host
        .start(MenuBehavior::new("menu", nested()))
        .expect("start");

    host.dispatch(&first, MenuEvent::Open);
    host.dispatch(&first, MenuEvent::Key(Key::ArrowRight));

    assert!(host.state(&first).expect("first").is_open());
    assert_eq!(host.state(&first).expect("first").path(), &[0]);
    assert!(!host.state(&second).expect("second").is_open());
    assert!(host.state(&second).expect("second").path().is_empty());
}

#[test]
fn stopped_keys_are_stale() {
    let mut host = BehaviorHost::<Command<&'static str>, _>::new(FakeClock::new());
    let key = host
        .start(MenuBehavior::new("menu", nested()))
        .expect("start");

    assert!(host.stop(&key));
    assert!(host.dispatch(&key, MenuEvent::Open).is_stale());
    assert!(host.state(&key).is_none());
}

#[test]
fn host_dispatch_reports_the_same_commands_as_the_transition() {
    let mut host = BehaviorHost::<Command<&'static str>, _>::new(FakeClock::new());
    let key = host
        .start(
            MenuBehavior::new("menu", nested())
                .trigger("trigger")
                .with_config(MenuConfig::new()),
        )
        .expect("start");

    let report = host.dispatch(&key, MenuEvent::Open);
    assert_eq!(
        report.commands(),
        &[
            Command::Open {
                target: "menu",
                reason: ChangeReason::TriggerPress
            },
            Command::Focus("file")
        ]
    );

    let report = host.dispatch(
        &key,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
    assert_eq!(
        report.commands(),
        &[
            Command::Close {
                target: "menu",
                reason: ChangeReason::EscapeKey
            },
            Command::Focus("trigger")
        ]
    );
    assert!(!host.state(&key).expect("state").is_open());
}

#[test]
fn direct_transitions_match_host_state_for_the_same_sequence() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let direct = super::support::apply(&behavior, &state, MenuEvent::Open);

    let mut host = BehaviorHost::<Command<&'static str>, _>::new(FakeClock::new());
    let key = host
        .start(MenuBehavior::new("menu", nested()).trigger("trigger"))
        .expect("start");
    host.dispatch(&key, MenuEvent::Open);

    let hosted = host.state(&key).expect("hosted");
    assert_eq!(hosted.is_open(), direct.state.is_open());
    assert_eq!(hosted.active(), direct.state.active());
    assert_eq!(hosted.path(), direct.state.path());
}
