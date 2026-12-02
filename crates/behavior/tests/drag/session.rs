//! 拖拽会话：阈值、捕获、预览、提交与指针身份。

use zenui_behavior::drag::{DragEvent, DragPhase, DragSettings};
use zenui_behavior::kernel::Command;
use zenui_view::Point;

use crate::support::{cancel, down, moved, new_host, start_drag, up};

fn drag_state(
    host: &crate::support::TestHost,
    key: &crate::support::DragKey,
) -> zenui_behavior::drag::DragState {
    *host.state(key).expect("live drag state")
}

#[test]
fn a_primary_press_captures_and_enters_pending() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    let report = host.dispatch(&key, down(1, 10.0, 20.0));

    assert_eq!(
        report.commands(),
        &[Command::CapturePointer("target")],
        "the press captures before any movement"
    );
    let state = drag_state(&host, &key);
    assert_eq!(state.phase(), DragPhase::Pending);
    assert!(state.is_pending() && state.is_active());
    assert_eq!(state.pointer_id(), Some(1));
    assert_eq!(state.origin(), Point::new(10.0, 20.0));
    assert_eq!(state.translation(), Point::new(0.0, 0.0));
    assert_eq!(state.preview(), None);
    assert!(!state.suppresses_click(), "an undecided press is a click");
}

#[test]
fn non_primary_and_non_finite_presses_are_ignored() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    let secondary = DragEvent::PointerDown {
        pointer_id: 1,
        primary: false,
        position: Point::new(1.0, 1.0),
    };
    assert!(host.dispatch(&key, secondary).commands().is_empty());
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Idle);

    let nan = DragEvent::PointerDown {
        pointer_id: 1,
        primary: true,
        position: Point::new(f32::NAN, 1.0),
    };
    assert!(host.dispatch(&key, nan).commands().is_empty());
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Idle);
}

#[test]
fn movement_below_the_threshold_stays_pending() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 0.0, 0.0));
    let report = host.dispatch(&key, moved(1, 3.0, 0.0));

    assert!(report.commands().is_empty());
    let state = drag_state(&host, &key);
    assert_eq!(state.phase(), DragPhase::Pending);
    assert_eq!(state.preview(), None);
    assert_eq!(state.translation(), Point::new(3.0, 0.0));
}

#[test]
fn the_threshold_boundary_is_inclusive() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 0.0, 0.0));
    host.dispatch(&key, moved(1, 4.0, 0.0));

    let state = drag_state(&host, &key);
    assert_eq!(state.phase(), DragPhase::Dragging);
    assert_eq!(
        state.preview().expect("preview").translation(),
        Point::new(4.0, 0.0)
    );
    assert!(state.suppresses_click());
}

#[test]
fn the_threshold_uses_euclidean_distance() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 0.0, 0.0));
    host.dispatch(&key, moved(1, 3.0, 3.0));

    assert_eq!(
        drag_state(&host, &key).phase(),
        DragPhase::Dragging,
        "3-3 exceeds a 4 px radial threshold"
    );
}

#[test]
fn a_negative_threshold_starts_on_the_first_move() {
    let mut host = new_host();
    let key = host
        .start(zenui_behavior::drag::DragBehavior::new("target").threshold(-4.0))
        .expect("start");
    host.dispatch(&key, down(1, 0.0, 0.0));
    host.dispatch(&key, moved(1, 0.0, 0.0));

    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Dragging);
}

#[test]
fn a_pending_release_is_a_click_candidate_without_drag_semantics() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 5.0, 5.0));
    let report = host.dispatch(&key, up(1));

    assert_eq!(report.commands(), &[Command::ReleasePointer("target")]);
    let state = drag_state(&host, &key);
    assert_eq!(state.phase(), DragPhase::Idle);
    assert_eq!(state.pointer_id(), None);
    assert_eq!(state.preview(), None);
    assert!(!state.suppresses_click());
    assert_eq!(state.cancel_reason(), None);
}

#[test]
fn a_dragging_release_commits_once() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 0.0, 0.0));
    host.dispatch(&key, moved(1, 20.0, 2.0));
    let report = host.dispatch(&key, up(1));

    assert_eq!(report.commands(), &[Command::ReleasePointer("target")]);
    let state = drag_state(&host, &key);
    assert_eq!(state.phase(), DragPhase::Committed);
    assert!(state.is_committed());
    assert_eq!(state.pointer_id(), None);
    assert_eq!(state.preview(), None);
    assert_eq!(state.translation(), Point::new(20.0, 2.0));
    assert!(state.suppresses_click());

    let repeated = host.dispatch(&key, up(1));
    assert!(!repeated.state_changed());
    assert!(repeated.commands().is_empty());
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Committed);
}

#[test]
fn a_new_press_after_commit_starts_a_fresh_session() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 0.0, 0.0));
    host.dispatch(&key, moved(1, 10.0, 0.0));
    host.dispatch(&key, up(1));

    let report = host.dispatch(&key, down(2, 50.0, 60.0));

    assert_eq!(report.commands(), &[Command::CapturePointer("target")]);
    let state = drag_state(&host, &key);
    assert_eq!(state.phase(), DragPhase::Pending);
    assert_eq!(state.pointer_id(), Some(2));
    assert_eq!(state.origin(), Point::new(50.0, 60.0));
    assert_eq!(state.cancel_reason(), None);
}

#[test]
fn second_pointers_and_duplicate_presses_are_ignored() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 0.0, 0.0));

    assert!(!host.dispatch(&key, down(1, 1.0, 1.0)).state_changed());
    assert!(!host.dispatch(&key, down(2, 5.0, 5.0)).state_changed());
    assert!(!host.dispatch(&key, moved(2, 80.0, 80.0)).state_changed());
    assert!(!host.dispatch(&key, up(2)).state_changed());
    assert_eq!(drag_state(&host, &key).pointer_id(), Some(1));
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Pending);
}

#[test]
fn non_finite_moves_do_not_change_the_sample() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 0.0, 0.0));
    host.dispatch(&key, moved(1, 30.0, 0.0));

    let report = host.dispatch(&key, moved(1, f32::INFINITY, 0.0));

    assert!(!report.state_changed());
    assert_eq!(drag_state(&host, &key).position(), Point::new(30.0, 0.0));
}

#[test]
fn settings_are_carried_into_the_session_state() {
    let mut host = new_host();
    let key = start_drag(&mut host, 9.0);
    assert_eq!(drag_state(&host, &key).settings().threshold(), 9.0);
    assert_eq!(drag_state(&host, &key).settings().edge_zone(), 0.0);
    assert_eq!(DragSettings::default().threshold(), 4.0);
}

#[test]
fn a_pointer_cancel_for_another_pointer_is_ignored() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 0.0, 0.0));

    assert!(!host.dispatch(&key, cancel(2)).state_changed());
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Pending);
}
