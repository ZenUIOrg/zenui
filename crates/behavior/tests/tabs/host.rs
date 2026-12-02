//! 实例宿主：多实例独立与 stale key。

use zenui_behavior::kernel::{BehaviorHost, Command, FakeClock};
use zenui_behavior::tabs::{TabsBehavior, TabsConfig, TabsEvent};
use zenui_view::Key;

use super::support::items;

#[test]
fn instances_do_not_share_navigation_or_selection() {
    let mut host = BehaviorHost::<Command<&'static str>, _>::new(FakeClock::new());
    let first = host
        .start(TabsBehavior::new(
            TabsConfig::automatic(),
            items(&["a", "b"]),
        ))
        .expect("start");
    let second = host
        .start(TabsBehavior::new(
            TabsConfig::automatic(),
            items(&["a", "b"]),
        ))
        .expect("start");

    host.dispatch(&first, TabsEvent::Focus(0));
    host.dispatch(&first, TabsEvent::Key(Key::ArrowRight));

    assert_eq!(host.state(&first).expect("first").selected(), Some(1));
    assert_eq!(host.state(&second).expect("second").selected(), None);
    assert_eq!(host.state(&second).expect("second").active(), None);
}

#[test]
fn stopped_keys_are_stale() {
    let mut host = BehaviorHost::<Command<&'static str>, _>::new(FakeClock::new());
    let key = host
        .start(TabsBehavior::new(TabsConfig::automatic(), items(&["a"])))
        .expect("start");

    assert!(host.stop(&key));
    assert!(host.dispatch(&key, TabsEvent::Focus(0)).is_stale());
    assert!(host.state(&key).is_none());
}
