//! auto-scroll：边带、比例、偏移夹取、轴与已提交几何。

use zenui_behavior::drag::{DragAxis, DragEvent, DragPhase};

use crate::support::{DragKey, TestHost, down, moved, new_host, start_auto_drag, up, viewport};

fn drag_state(host: &TestHost, key: &DragKey) -> zenui_behavior::drag::DragState {
    *host.state(key).expect("live drag state")
}

fn start(host: &mut TestHost) -> DragKey {
    let key = start_auto_drag(host, 4.0, 20.0, 8.0);
    host.dispatch(&key, down(1, 50.0, 50.0));
    host.dispatch(&key, moved(1, 60.0, 50.0));
    assert_eq!(drag_state(host, &key).phase(), DragPhase::Dragging);
    key
}

fn horizontal(host: &mut TestHost, key: &DragKey, offset: f32, max: f32, x: f32) {
    host.dispatch(
        key,
        DragEvent::SetScrollViewport(Some(viewport(
            DragAxis::Horizontal,
            0.0,
            100.0,
            offset,
            max,
        ))),
    );
    host.dispatch(key, moved(1, x, 50.0));
}

#[test]
fn auto_scroll_is_off_without_committed_geometry() {
    let mut host = new_host();
    let key = start(&mut host);
    assert_eq!(drag_state(&host, &key).auto_scroll(), None);
}

#[test]
fn the_edge_band_scales_with_penetration_and_saturates() {
    let mut host = new_host();
    let key = start(&mut host);

    horizontal(&mut host, &key, 50.0, 100.0, 50.0);
    assert_eq!(drag_state(&host, &key).auto_scroll(), None);

    horizontal(&mut host, &key, 50.0, 100.0, 5.0);
    let near = drag_state(&host, &key).auto_scroll().expect("near scroll");
    assert_eq!(near.axis(), DragAxis::Horizontal);
    assert!((near.delta() + 6.0).abs() < 1e-4, "delta {}", near.delta());

    horizontal(&mut host, &key, 50.0, 100.0, -5.0);
    let past = drag_state(&host, &key).auto_scroll().expect("past scroll");
    assert!((past.delta() + 8.0).abs() < 1e-4, "delta {}", past.delta());
}

#[test]
fn the_far_edge_scrolls_forward_and_respects_the_max_offset() {
    let mut host = new_host();
    let key = start(&mut host);

    horizontal(&mut host, &key, 50.0, 100.0, 98.0);
    let far = drag_state(&host, &key).auto_scroll().expect("far scroll");
    assert!(far.delta() > 0.0);
    assert!(far.delta() <= 8.0);

    horizontal(&mut host, &key, 100.0, 100.0, 100.0);
    assert_eq!(drag_state(&host, &key).auto_scroll(), None);
}

#[test]
fn the_near_edge_respects_the_current_offset() {
    let mut host = new_host();
    let key = start(&mut host);

    horizontal(&mut host, &key, 0.0, 100.0, 0.0);
    assert_eq!(drag_state(&host, &key).auto_scroll(), None);

    horizontal(&mut host, &key, 3.0, 100.0, 0.0);
    let near = drag_state(&host, &key).auto_scroll().expect("clamped near");
    assert!((near.delta() + 3.0).abs() < 1e-4, "delta {}", near.delta());
}

#[test]
fn the_edge_zone_boundary_does_not_scroll() {
    let mut host = new_host();
    let key = start(&mut host);
    host.dispatch(
        &key,
        DragEvent::SetScrollViewport(Some(viewport(
            DragAxis::Horizontal,
            0.0,
            100.0,
            50.0,
            100.0,
        ))),
    );
    host.dispatch(&key, moved(1, 20.0, 50.0));
    assert_eq!(drag_state(&host, &key).auto_scroll(), None);
    host.dispatch(&key, moved(1, 19.9, 50.0));
    assert!(drag_state(&host, &key).auto_scroll().is_some());
}

#[test]
fn auto_scroll_uses_the_declared_axis() {
    let mut host = new_host();
    let key = start(&mut host);
    host.dispatch(
        &key,
        DragEvent::SetScrollViewport(Some(viewport(DragAxis::Vertical, 0.0, 100.0, 50.0, 100.0))),
    );
    host.dispatch(&key, moved(1, 50.0, 95.0));
    let scroll = drag_state(&host, &key).auto_scroll().expect("vertical");
    assert_eq!(scroll.axis(), DragAxis::Vertical);
    assert!(scroll.delta() > 0.0);
}

#[test]
fn removing_the_viewport_disables_auto_scroll() {
    let mut host = new_host();
    let key = start(&mut host);
    horizontal(&mut host, &key, 50.0, 100.0, 5.0);
    assert!(drag_state(&host, &key).auto_scroll().is_some());

    host.dispatch(&key, DragEvent::SetScrollViewport(None));
    assert_eq!(drag_state(&host, &key).auto_scroll(), None);
}

#[test]
fn auto_scroll_starts_only_after_the_drag_threshold() {
    let mut host = new_host();
    let key = start_auto_drag(&mut host, 4.0, 20.0, 8.0);
    host.dispatch(&key, down(1, 1.0, 50.0));
    host.dispatch(
        &key,
        DragEvent::SetScrollViewport(Some(viewport(
            DragAxis::Horizontal,
            0.0,
            100.0,
            50.0,
            100.0,
        ))),
    );
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Pending);
    assert_eq!(drag_state(&host, &key).auto_scroll(), None);

    host.dispatch(&key, moved(1, 6.0, 50.0));
    assert_eq!(drag_state(&host, &key).phase(), DragPhase::Dragging);
    assert!(drag_state(&host, &key).auto_scroll().is_some());
}

#[test]
fn a_committed_geometry_update_alone_can_start_a_scroll_request() {
    let mut host = new_host();
    let key = start(&mut host);
    host.dispatch(&key, moved(1, 5.0, 50.0));
    assert_eq!(drag_state(&host, &key).auto_scroll(), None);

    host.dispatch(
        &key,
        DragEvent::SetScrollViewport(Some(viewport(
            DragAxis::Horizontal,
            0.0,
            100.0,
            10.0,
            100.0,
        ))),
    );

    let scroll = drag_state(&host, &key).auto_scroll().expect("near scroll");
    assert!(
        (scroll.delta() + 6.0).abs() < 1e-4,
        "delta {}",
        scroll.delta()
    );
}

#[test]
fn committing_clears_the_auto_scroll_request() {
    let mut host = new_host();
    let key = start(&mut host);
    horizontal(&mut host, &key, 50.0, 100.0, 5.0);
    assert!(drag_state(&host, &key).auto_scroll().is_some());

    host.dispatch(&key, up(1));
    assert_eq!(drag_state(&host, &key).auto_scroll(), None);
}

#[test]
fn the_far_edge_with_no_remaining_content_does_not_scroll() {
    let mut host = new_host();
    let key = start(&mut host);
    let geometry = viewport(DragAxis::Horizontal, 0.0, 100.0, 0.0, 0.0);
    host.dispatch(&key, DragEvent::SetScrollViewport(Some(geometry)));
    host.dispatch(&key, moved(1, 99.0, 50.0));
    assert_eq!(drag_state(&host, &key).auto_scroll(), None);
}
