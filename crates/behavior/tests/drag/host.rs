//! 实例与 owner 作用域：多实例独立、stale key 与跨 host 隔离。

use zenui_behavior::drag::{DragBehavior, DragEvent, DragPhase};

use crate::support::{TestHost, down, moved, new_host};

#[test]
fn instances_do_not_share_pointer_state() {
    let mut host = new_host();
    let first = host.start(DragBehavior::new("first")).expect("start");
    let second = host.start(DragBehavior::new("second")).expect("start");

    host.dispatch(&first, down(1, 0.0, 0.0));
    host.dispatch(&first, moved(1, 20.0, 0.0));

    let first_state = *host.state(&first).expect("first");
    let second_state = *host.state(&second).expect("second");
    assert_eq!(first_state.phase(), DragPhase::Dragging);
    assert_eq!(first_state.pointer_id(), Some(1));
    assert_eq!(second_state.phase(), DragPhase::Idle);
    assert_eq!(second_state.pointer_id(), None);
}

#[test]
fn stopping_an_instance_makes_its_key_stale_without_touching_siblings() {
    let mut host = new_host();
    let stopped = host.start(DragBehavior::new("stopped")).expect("start");
    let live = host.start(DragBehavior::new("live")).expect("start");

    assert!(host.stop(&stopped));
    assert!(host.dispatch(&stopped, down(1, 0.0, 0.0)).is_stale());
    assert!(host.state(&stopped).is_none());

    let report = host.dispatch(&live, down(1, 0.0, 0.0));
    assert!(!report.is_stale());
    assert!(!report.commands().is_empty());
}

#[test]
fn keys_from_another_host_are_stale() {
    let mut first = new_host();
    let mut second = new_host();
    let key = first.start(DragBehavior::new("target")).expect("start");

    let report = second.dispatch(&key, DragEvent::Blur);

    assert!(report.is_stale());
    assert!(second.state(&key).is_none());
}

#[test]
fn stopping_the_host_clears_every_instance() {
    let mut host = TestHost::new(zenui_behavior::kernel::FakeClock::new());
    let key = host.start(DragBehavior::new("target")).expect("start");
    host.dispatch(&key, down(1, 0.0, 0.0));

    host.stop_all();

    assert!(host.dispatch(&key, down(1, 0.0, 0.0)).is_stale());
    assert!(host.state(&key).is_none());
}
