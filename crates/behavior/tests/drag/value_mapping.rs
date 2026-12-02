//! 值映射：单/范围端点、步长、方向、轨道退化与禁用。

use zenui_behavior::drag::{
    DragAxis, DragPhase, SliderBehavior, SliderEvent, SliderState, SliderThumb, SliderValues,
    TrackGeometry,
};
use zenui_behavior::kernel::Command;

use crate::support::{
    SliderKey, TestHost, down, horizontal_track, moved, new_host, range, start_drag,
    start_range_slider, start_slider, up,
};

fn slider_state(host: &TestHost, key: &SliderKey) -> SliderState {
    *host.state(key).expect("live slider state")
}

fn press(host: &mut TestHost, key: &SliderKey, x: f32, y: f32) {
    host.dispatch(key, SliderEvent::Drag(down(1, x, y)));
}

fn drag_to(host: &mut TestHost, key: &SliderKey, x: f32, y: f32) {
    host.dispatch(key, SliderEvent::Drag(moved(1, x, y)));
}

fn release(host: &mut TestHost, key: &SliderKey) {
    host.dispatch(key, SliderEvent::Drag(up(1)));
}

#[test]
fn a_single_slider_maps_the_track_continuously() {
    let mut host = new_host();
    let key = start_slider(&mut host, 0.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));

    press(&mut host, &key, 25.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 25.0);
    assert_eq!(slider_state(&host, &key).drag().phase(), DragPhase::Pending);

    drag_to(&mut host, &key, 75.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 75.0);
    assert_eq!(
        slider_state(&host, &key).drag().phase(),
        DragPhase::Dragging
    );

    let report = host.dispatch(&key, SliderEvent::Drag(up(1)));
    assert_eq!(report.commands(), &[Command::ReleasePointer("target")]);
    let state = slider_state(&host, &key);
    assert_eq!(state.lower(), 75.0);
    assert_eq!(state.drag().phase(), DragPhase::Committed);
}

#[test]
fn step_quantization_uses_the_nearest_multiple_and_reaches_max() {
    for (x, expected) in [
        (44.0, 3.0),
        (46.0, 6.0),
        (50.0, 6.0),
        (0.0, 0.0),
        (100.0, 10.0),
    ] {
        let mut fresh = new_host();
        let key = fresh
            .start(SliderBehavior::single("target", range(0.0, 10.0, 3.0), 0.0))
            .expect("slider");
        fresh.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));
        press(&mut fresh, &key, x, 0.0);
        assert_eq!(
            slider_state(&fresh, &key).lower(),
            expected,
            "x={x} maps to {expected}"
        );
    }
}

#[test]
fn positions_outside_the_track_clamp_to_the_ends() {
    let mut host = new_host();
    let key = start_slider(&mut host, 50.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(20.0, 120.0)));

    press(&mut host, &key, -200.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 0.0);
    drag_to(&mut host, &key, 900.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 100.0);
}

#[test]
fn the_vertical_axis_reads_the_y_coordinate() {
    let mut host = new_host();
    let key = start_slider(&mut host, 0.0);
    host.dispatch(
        &key,
        SliderEvent::SetTrack(TrackGeometry::new(DragAxis::Vertical, 0.0, 200.0)),
    );

    press(&mut host, &key, 999.0, 50.0);

    assert_eq!(slider_state(&host, &key).lower(), 25.0);
}

#[test]
fn an_rtl_track_reverses_physical_mapping() {
    let mut host = new_host();
    let key = start_slider(&mut host, 50.0);
    // RTL 水平轨道把最小值放在右侧。
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(110.0, 10.0)));

    press(&mut host, &key, 10.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 100.0);
    drag_to(&mut host, &key, 110.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 0.0);
}

#[test]
fn a_missing_track_keeps_the_value_but_still_drags() {
    let mut host = new_host();
    let key = start_slider(&mut host, 40.0);

    let report = host.dispatch(&key, SliderEvent::Drag(down(1, 10.0, 10.0)));
    assert_eq!(report.commands(), &[Command::CapturePointer("target")]);
    drag_to(&mut host, &key, 80.0, 10.0);

    let state = slider_state(&host, &key);
    assert_eq!(state.lower(), 40.0);
    assert_eq!(state.drag().phase(), DragPhase::Dragging);
    assert!(state.drag().preview().is_some());
}

#[test]
fn setting_a_track_replaces_the_mapping() {
    let mut host = new_host();
    let key = start_slider(&mut host, 0.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));
    press(&mut host, &key, 50.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 50.0);
    release(&mut host, &key);

    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(100.0, 200.0)));
    press(&mut host, &key, 150.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 50.0);
}

#[test]
fn range_down_picks_the_nearest_thumb() {
    let mut host = new_host();
    let key = start_range_slider(&mut host, 20.0, 80.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));

    press(&mut host, &key, 30.0, 0.0);
    assert_eq!(slider_state(&host, &key).active_thumb(), SliderThumb::Lower);
    drag_to(&mut host, &key, 40.0, 0.0);
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (40.0, 80.0)
    );
    release(&mut host, &key);

    press(&mut host, &key, 70.0, 0.0);
    assert_eq!(slider_state(&host, &key).active_thumb(), SliderThumb::Upper);
    drag_to(&mut host, &key, 60.0, 0.0);
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (40.0, 60.0)
    );
}

#[test]
fn range_thumbs_cannot_cross_either_direction() {
    let mut host = new_host();
    let key = start_range_slider(&mut host, 20.0, 80.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));
    press(&mut host, &key, 20.0, 0.0);
    drag_to(&mut host, &key, 95.0, 0.0);
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (80.0, 80.0),
        "the lower thumb stops on the upper thumb"
    );
    release(&mut host, &key);

    let mut host = new_host();
    let key = start_range_slider(&mut host, 20.0, 80.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));
    press(&mut host, &key, 80.0, 0.0);
    drag_to(&mut host, &key, 5.0, 0.0);
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (20.0, 20.0),
        "the upper thumb stops on the lower thumb"
    );
}

#[test]
fn equal_range_thumbs_pick_the_side_of_the_press() {
    let mut host = new_host();
    let key = start_range_slider(&mut host, 50.0, 50.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));

    press(&mut host, &key, 60.0, 0.0);
    assert_eq!(slider_state(&host, &key).active_thumb(), SliderThumb::Upper);
    drag_to(&mut host, &key, 70.0, 0.0);
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (50.0, 70.0)
    );
    release(&mut host, &key);

    press(&mut host, &key, 40.0, 0.0);
    assert_eq!(slider_state(&host, &key).active_thumb(), SliderThumb::Lower);
    drag_to(&mut host, &key, 30.0, 0.0);
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (30.0, 70.0)
    );
    release(&mut host, &key);

    // 指针恰好落在两个重合的 thumb 上时选 lower。
    press(&mut host, &key, 30.0, 0.0);
    assert_eq!(slider_state(&host, &key).active_thumb(), SliderThumb::Lower);
}

#[test]
fn range_mapping_quantizes_and_keeps_order() {
    let mut host = new_host();
    let key = host
        .start(SliderBehavior::range(
            "target",
            range(0.0, 10.0, 3.0),
            0.0,
            9.0,
        ))
        .expect("range slider");
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));

    press(&mut host, &key, 100.0, 0.0);
    assert_eq!(slider_state(&host, &key).active_thumb(), SliderThumb::Upper);
    assert_eq!(slider_state(&host, &key).upper(), 10.0);
    drag_to(&mut host, &key, 0.0, 0.0);
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (0.0, 0.0)
    );
}

#[test]
fn min_equals_max_always_maps_to_the_same_value() {
    let mut host = new_host();
    let key = host
        .start(SliderBehavior::single("target", range(5.0, 5.0, 1.0), 5.0))
        .expect("degenerate slider");
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));

    press(&mut host, &key, 100.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 5.0);
    drag_to(&mut host, &key, 0.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 5.0);
    assert_eq!(
        slider_state(&host, &key).drag().phase(),
        DragPhase::Dragging
    );
}

#[test]
fn a_disabled_slider_does_not_map_or_capture() {
    let mut host = new_host();
    let key = host
        .start(SliderBehavior::single("target", range(0.0, 100.0, 1.0), 10.0).enabled(false))
        .expect("disabled slider");
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));

    let report = host.dispatch(&key, SliderEvent::Drag(down(1, 90.0, 0.0)));

    assert!(report.commands().is_empty());
    let state = slider_state(&host, &key);
    assert_eq!(state.lower(), 10.0);
    assert_eq!(state.drag().phase(), DragPhase::Idle);
}

#[test]
fn initial_values_are_quantized_and_sorted() {
    let mut host = new_host();
    let key = host
        .start(SliderBehavior::range(
            "target",
            range(0.0, 10.0, 3.0),
            9.5,
            2.0,
        ))
        .expect("range slider");
    let state = slider_state(&host, &key);
    assert_eq!((state.lower(), state.upper()), (3.0, 9.0));
}

#[test]
fn non_finite_pointer_positions_never_reach_the_value() {
    let mut host = new_host();
    let key = start_slider(&mut host, 30.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));
    press(&mut host, &key, 30.0, 0.0);
    drag_to(&mut host, &key, f32::NAN, 0.0);

    assert_eq!(slider_state(&host, &key).lower(), 30.0);
}

#[test]
fn a_drag_behavior_and_a_slider_keep_independent_states() {
    let mut host = new_host();
    let drag = start_drag(&mut host, 4.0);
    let slider = start_slider(&mut host, 0.0);
    host.dispatch(&slider, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));
    host.dispatch(&drag, down(1, 0.0, 0.0));
    host.dispatch(&slider, SliderEvent::Drag(down(2, 60.0, 0.0)));

    assert_eq!(slider_state(&host, &slider).lower(), 60.0);
    let drag_state = *host.state(&drag).expect("drag state");
    assert_eq!(drag_state.phase(), DragPhase::Pending);
    assert_eq!(drag_state.pointer_id(), Some(1));

    host.dispatch(&slider, SliderEvent::Drag(up(2)));
    assert_eq!(
        host.state(&drag).expect("drag state").phase(),
        DragPhase::Pending,
        "ending the slider gesture does not end the drag gesture"
    );
}

#[test]
fn external_values_snap_and_clamp_through_the_same_range() {
    let mut host = new_host();
    let key = host
        .start(SliderBehavior::single("target", range(0.0, 10.0, 3.0), 0.0))
        .expect("slider");

    // 外部写入与指针映射共用一份量化规则：越过端点夹取，中间取最近倍数。
    host.dispatch(&key, SliderEvent::SetValues(SliderValues::Single(14.0)));
    assert_eq!(slider_state(&host, &key).lower(), 10.0);
    host.dispatch(&key, SliderEvent::SetValues(SliderValues::Single(4.4)));
    assert_eq!(slider_state(&host, &key).lower(), 3.0);
    host.dispatch(&key, SliderEvent::SetValues(SliderValues::Single(-2.0)));
    assert_eq!(slider_state(&host, &key).lower(), 0.0);

    let unchanged = host.dispatch(&key, SliderEvent::SetValues(SliderValues::Single(0.0)));
    assert!(!unchanged.state_changed(), "equal writes stay");
}

#[test]
fn external_range_values_keep_endpoint_order_and_do_not_cancel_the_gesture() {
    let mut host = new_host();
    let key = start_range_slider(&mut host, 20.0, 80.0);
    host.dispatch(&key, SliderEvent::SetTrack(horizontal_track(0.0, 100.0)));
    press(&mut host, &key, 30.0, 0.0);
    drag_to(&mut host, &key, 40.0, 0.0);
    assert_eq!(
        slider_state(&host, &key).drag().phase(),
        DragPhase::Dragging
    );

    // 倒序输入被排序，活动会话与活动 thumb 保持。
    host.dispatch(
        &key,
        SliderEvent::SetValues(SliderValues::Range {
            lower: 90.0,
            upper: 10.0,
        }),
    );
    let state = slider_state(&host, &key);
    assert_eq!((state.lower(), state.upper()), (10.0, 90.0));
    assert_eq!(state.drag().phase(), DragPhase::Dragging);
    assert_eq!(state.active_thumb(), SliderThumb::Lower);

    // 后续指针移动仍从新值继续映射，并保持端点不交叉。
    drag_to(&mut host, &key, 95.0, 0.0);
    assert_eq!(slider_state(&host, &key).lower(), 90.0);
}

#[test]
fn external_writes_are_not_blocked_by_read_only() {
    let mut host = new_host();
    let key = start_slider(&mut host, 10.0);
    host.dispatch(&key, SliderEvent::SetReadOnly(true));
    host.dispatch(&key, SliderEvent::SetValues(SliderValues::Single(70.0)));
    assert_eq!(
        slider_state(&host, &key).lower(),
        70.0,
        "the external authority can still publish a value"
    );
}
