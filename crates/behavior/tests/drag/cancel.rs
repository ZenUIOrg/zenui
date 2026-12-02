//! 取消矩阵：pointercancel、捕获丢失、失焦、隐藏、关闭、禁用与只读。

use zenui_behavior::drag::{
    DragCancelReason, DragEvent, DragPhase, DragState, SliderEvent, SliderState,
};
use zenui_behavior::kernel::Command;

use crate::support::{
    DragKey, SliderKey, TestHost, down, horizontal_track, moved, new_host, start_drag,
    start_range_slider, start_slider,
};

fn drag_state(host: &TestHost, key: &DragKey) -> DragState {
    *host.state(key).expect("live drag state")
}

fn slider_state(host: &TestHost, key: &SliderKey) -> SliderState {
    *host.state(key).expect("live slider state")
}

fn start_dragging() -> (TestHost, DragKey) {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 0.0, 0.0));
    host.dispatch(&key, moved(1, 20.0, 0.0));
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Dragging);
    (host, key)
}

#[test]
fn every_cancel_source_releases_and_records_a_reason() {
    let cases = [
        (
            DragEvent::PointerCancel { pointer_id: 1 },
            DragCancelReason::PointerCancel,
        ),
        (
            DragEvent::CaptureLost { pointer_id: 1 },
            DragCancelReason::CaptureLost,
        ),
        (DragEvent::Blur, DragCancelReason::Blur),
        (DragEvent::Hidden, DragCancelReason::Hidden),
        (DragEvent::Closed, DragCancelReason::Closed),
        (
            DragEvent::Cancel(DragCancelReason::ReadOnly),
            DragCancelReason::ReadOnly,
        ),
    ];
    for (event, reason) in cases {
        let (mut host, key) = start_dragging();
        let report = host.dispatch(&key, event);

        assert_eq!(
            report.commands(),
            &[Command::ReleasePointer("target")],
            "{reason:?} releases the captured pointer"
        );
        let state = drag_state(&host, &key);
        assert_eq!(state.phase(), DragPhase::Cancelled, "{reason:?}");
        assert!(state.is_cancelled());
        assert_eq!(state.cancel_reason(), Some(reason));
        assert_eq!(state.pointer_id(), None);
        assert_eq!(state.preview(), None);
        assert!(state.suppresses_click());
    }
}

#[test]
fn a_pending_session_can_be_cancelled_before_the_threshold() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, down(1, 0.0, 0.0));
    host.dispatch(&key, moved(1, 1.0, 0.0));

    let report = host.dispatch(&key, DragEvent::Blur);

    assert_eq!(report.commands(), &[Command::ReleasePointer("target")]);
    let state = drag_state(&host, &key);
    assert_eq!(state.phase(), DragPhase::Cancelled);
    assert_eq!(state.cancel_reason(), Some(DragCancelReason::Blur));
}

#[test]
fn cancelling_twice_is_stable() {
    let (mut host, key) = start_dragging();
    host.dispatch(&key, DragEvent::PointerCancel { pointer_id: 1 });

    let repeated = host.dispatch(&key, DragEvent::Closed);

    assert!(!repeated.state_changed());
    assert!(repeated.commands().is_empty());
    assert_eq!(
        drag_state(&host, &key).cancel_reason(),
        Some(DragCancelReason::PointerCancel)
    );
}

#[test]
fn a_new_press_after_cancellation_starts_a_fresh_session() {
    let (mut host, key) = start_dragging();
    host.dispatch(&key, DragEvent::Blur);

    let report = host.dispatch(&key, down(2, 4.0, 8.0));

    assert_eq!(report.commands(), &[Command::CapturePointer("target")]);
    let state = drag_state(&host, &key);
    assert_eq!(state.phase(), DragPhase::Pending);
    assert_eq!(state.pointer_id(), Some(2));
    assert_eq!(state.cancel_reason(), None);
}

#[test]
fn moves_and_releases_after_cancellation_are_ignored() {
    let (mut host, key) = start_dragging();
    host.dispatch(&key, DragEvent::Blur);

    assert!(!host.dispatch(&key, moved(1, 50.0, 50.0)).state_changed());
    assert!(
        !host
            .dispatch(&key, DragEvent::PointerUp { pointer_id: 1 })
            .state_changed()
    );
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Cancelled);
}

#[test]
fn disabling_an_idle_behavior_does_not_cancel_anything() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    let report = host.dispatch(&key, DragEvent::SetEnabled(false));

    assert!(report.state_changed());
    assert!(report.commands().is_empty());
    let state = drag_state(&host, &key);
    assert!(!state.is_enabled());
    assert_eq!(state.phase(), DragPhase::Idle);
}

#[test]
fn disabling_mid_drag_cancels_with_the_disabled_reason() {
    let (mut host, key) = start_dragging();
    let report = host.dispatch(&key, DragEvent::SetEnabled(false));

    assert_eq!(report.commands(), &[Command::ReleasePointer("target")]);
    let state = drag_state(&host, &key);
    assert_eq!(state.phase(), DragPhase::Cancelled);
    assert_eq!(state.cancel_reason(), Some(DragCancelReason::Disabled));
    assert!(!state.is_enabled());
}

#[test]
fn a_disabled_behavior_ignores_new_presses_until_re_enabled() {
    let mut host = new_host();
    let key = start_drag(&mut host, 4.0);
    host.dispatch(&key, DragEvent::SetEnabled(false));
    assert!(host.dispatch(&key, down(1, 0.0, 0.0)).commands().is_empty());
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Idle);

    host.dispatch(&key, DragEvent::SetEnabled(true));
    let report = host.dispatch(&key, down(1, 0.0, 0.0));
    assert_eq!(report.commands(), &[Command::CapturePointer("target")]);
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Pending);
}

#[test]
fn slider_read_only_rejects_a_new_press_without_capturing() {
    let mut host = new_host();
    let key = host
        .start(
            zenui_behavior::drag::SliderBehavior::single(
                "target",
                crate::support::range(0.0, 10.0, 1.0),
                5.0,
            )
            .read_only(true),
        )
        .expect("start slider");
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));

    let report = host.dispatch(
        &key,
        SliderEvent::Drag(DragEvent::PointerDown {
            pointer_id: 1,
            primary: true,
            position: zenui_view::Point::new(80.0, 0.0),
        }),
    );

    assert!(report.commands().is_empty());
    let state = slider_state(&host, &key);
    assert_eq!(state.values().single_value(), Some(5.0));
    assert_eq!(state.drag().phase(), DragPhase::Idle);
}

#[test]
fn slider_read_only_mid_drag_cancels_and_keeps_the_last_value() {
    let mut host = new_host();
    let key = start_slider(&mut host, 0.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));
    host.dispatch(&key, SliderEvent::Drag(down(1, 0.0, 0.0)));
    host.dispatch(&key, SliderEvent::Drag(moved(1, 50.0, 0.0)));
    assert_eq!(slider_state(&host, &key).lower(), 50.0);

    let report = host.dispatch(&key, SliderEvent::SetReadOnly(true));

    assert_eq!(report.commands(), &[Command::ReleasePointer("target")]);
    let state = slider_state(&host, &key);
    assert!(state.is_read_only());
    assert_eq!(state.drag().phase(), DragPhase::Cancelled);
    assert_eq!(
        state.drag().cancel_reason(),
        Some(DragCancelReason::ReadOnly)
    );
    assert_eq!(
        state.lower(),
        50.0,
        "cancellation never rolls back the value"
    );
}

#[test]
fn slider_disabled_mid_drag_cancels_with_the_disabled_reason() {
    let mut host = new_host();
    let key = start_slider(&mut host, 10.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));
    host.dispatch(&key, SliderEvent::Drag(down(1, 10.0, 0.0)));
    host.dispatch(&key, SliderEvent::Drag(moved(1, 30.0, 0.0)));

    let report = host.dispatch(&key, SliderEvent::Drag(DragEvent::SetEnabled(false)));

    assert_eq!(report.commands(), &[Command::ReleasePointer("target")]);
    let state = slider_state(&host, &key);
    assert_eq!(state.drag().phase(), DragPhase::Cancelled);
    assert_eq!(
        state.drag().cancel_reason(),
        Some(DragCancelReason::Disabled)
    );
    assert!(!state.is_enabled());
    assert_eq!(state.lower(), 30.0);
}

#[test]
fn slider_ignores_off_axis_keys_on_a_vertical_axis() {
    let mut host = new_host();
    let key = host
        .start(
            zenui_behavior::drag::SliderBehavior::single(
                "target",
                crate::support::range(0.0, 10.0, 1.0),
                5.0,
            )
            .with_config(zenui_behavior::drag::SliderConfig::new(
                zenui_behavior::drag::DragAxis::Vertical,
                zenui_style::Direction::Ltr,
            )),
        )
        .expect("start vertical slider");

    assert!(
        !host
            .dispatch(&key, SliderEvent::Key(zenui_view::Key::ArrowRight))
            .state_changed()
    );
    assert!(
        !host
            .dispatch(&key, SliderEvent::Key(zenui_view::Key::ArrowLeft))
            .state_changed()
    );
    assert!(
        host.dispatch(&key, SliderEvent::Key(zenui_view::Key::ArrowUp))
            .state_changed()
    );
}

#[test]
fn range_slider_read_only_is_shared_by_both_thumbs() {
    let mut host = new_host();
    let key = start_range_slider(&mut host, 20.0, 80.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));
    host.dispatch(&key, SliderEvent::SetReadOnly(true));

    assert!(
        !host
            .dispatch(&key, SliderEvent::Key(zenui_view::Key::ArrowRight))
            .state_changed()
    );
    let state = slider_state(&host, &key);
    assert_eq!((state.lower(), state.upper()), (20.0, 80.0));
}
