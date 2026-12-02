//! 拖拽与滑块纯值逻辑的单元测试。

use zenui_view::Point;

use super::*;

#[test]
fn value_range_rejects_invalid_inputs() {
    assert_eq!(
        ValueRange::new(f64::NAN, 1.0, 1.0),
        Err(ValueRangeError::NotFinite)
    );
    assert_eq!(
        ValueRange::new(0.0, f64::INFINITY, 1.0),
        Err(ValueRangeError::NotFinite)
    );
    assert_eq!(
        ValueRange::new(-f64::MAX, f64::MAX, 1.0),
        Err(ValueRangeError::NotFinite)
    );
    assert_eq!(
        ValueRange::new(2.0, 1.0, 1.0),
        Err(ValueRangeError::Inverted)
    );
    assert_eq!(
        ValueRange::new(0.0, 1.0, 0.0),
        Err(ValueRangeError::StepNotPositive)
    );
    assert!(ValueRange::new(5.0, 5.0, 1.0).is_ok());
}

#[test]
fn value_range_snaps_to_step_and_keeps_both_ends() {
    let range = ValueRange::new(0.0, 10.0, 3.0).expect("range");
    assert_eq!(range.snap(-1.0), 0.0);
    assert_eq!(range.snap(4.4), 3.0);
    assert_eq!(range.snap(4.6), 6.0);
    assert_eq!(range.snap(10.0), 10.0);
    assert_eq!(range.at_fraction(0.0), 0.0);
    assert_eq!(range.at_fraction(1.0), 10.0);
    assert_eq!(range.at_fraction(0.5), 6.0);
    assert_eq!(range.at_fraction(f64::NAN), 0.0);
}

#[test]
fn value_range_shift_saturates_at_the_bounds() {
    let range = ValueRange::new(0.0, 10.0, 2.0).expect("range");
    assert_eq!(range.shift(8.0, 1), 10.0);
    assert_eq!(range.shift(2.0, -1), 0.0);
    assert_eq!(range.shift(4.0, 0), 4.0);
    assert_eq!(range.shift(4.0, i64::MAX), 10.0);
    assert_eq!(range.shift(4.0, i64::MIN), 0.0);
}

#[test]
fn value_range_degenerate_span_never_produces_nan() {
    let range = ValueRange::new(7.0, 7.0, 1.0).expect("range");
    assert_eq!(range.snap(3.0), 7.0);
    assert_eq!(range.at_fraction(0.5), 7.0);
    assert_eq!(range.fraction(9.0), 0.0);
    assert_eq!(range.shift(7.0, 5), 7.0);
}

#[test]
fn track_fraction_clamps_and_accepts_reversed_ends() {
    let ltr = TrackGeometry::new(DragAxis::Horizontal, 10.0, 110.0);
    assert_eq!(ltr.fraction_at(Point::new(10.0, 0.0)), Some(0.0));
    assert_eq!(ltr.fraction_at(Point::new(60.0, 0.0)), Some(0.5));
    assert_eq!(ltr.fraction_at(Point::new(200.0, 0.0)), Some(1.0));

    // RTL 轨道把最小值的物理位置放在右侧。
    let rtl = TrackGeometry::new(DragAxis::Horizontal, 110.0, 10.0);
    assert_eq!(rtl.fraction_at(Point::new(110.0, 0.0)), Some(0.0));
    assert_eq!(rtl.fraction_at(Point::new(10.0, 0.0)), Some(1.0));

    let vertical = TrackGeometry::new(DragAxis::Vertical, 0.0, 100.0);
    assert_eq!(vertical.fraction_at(Point::new(999.0, 25.0)), Some(0.25));
    assert_eq!(vertical.fraction_at(Point::new(0.0, f32::NAN)), None);
    assert_eq!(
        TrackGeometry::new(DragAxis::Horizontal, 5.0, 5.0).fraction_at(Point::new(5.0, 0.0)),
        None
    );
}

#[test]
fn slider_values_report_each_thumb() {
    let single = SliderValues::Single(3.0);
    assert_eq!(single.thumb_value(SliderThumb::Lower), 3.0);
    assert_eq!(single.thumb_value(SliderThumb::Upper), 3.0);
    let range = SliderValues::Range {
        lower: 2.0,
        upper: 8.0,
    };
    assert_eq!(range.lower(), 2.0);
    assert_eq!(range.upper(), 8.0);
    assert_eq!(range.thumb_value(SliderThumb::Upper), 8.0);
    assert!(range.is_range());
}

#[test]
fn auto_scroll_saturates_at_the_edges() {
    let viewport = ScrollViewport::new(DragAxis::Vertical, 0.0, 100.0)
        .with_offset(20.0)
        .with_max_offset(500.0);
    let near =
        super::auto_scroll::resolve(viewport, Point::new(0.0, 10.0), 20.0, 8.0).expect("near edge");
    assert_eq!(near.delta(), -4.0);
    let past = super::auto_scroll::resolve(viewport, Point::new(0.0, -10.0), 20.0, 8.0)
        .expect("past the near edge");
    assert_eq!(past.delta(), -8.0);
    let boundary = super::auto_scroll::resolve(viewport, Point::new(0.0, 20.0), 20.0, 8.0);
    assert_eq!(boundary, None);
}

#[test]
fn auto_scroll_respects_remaining_offsets() {
    let viewport = ScrollViewport::new(DragAxis::Horizontal, 0.0, 100.0)
        .with_offset(495.0)
        .with_max_offset(500.0);
    let far =
        super::auto_scroll::resolve(viewport, Point::new(99.0, 0.0), 20.0, 8.0).expect("far edge");
    assert_eq!(far.delta(), 5.0);

    let start = ScrollViewport::new(DragAxis::Horizontal, 0.0, 100.0)
        .with_offset(0.0)
        .with_max_offset(500.0);
    assert_eq!(
        super::auto_scroll::resolve(start, Point::new(0.0, 0.0), 20.0, 8.0),
        None
    );
    let end = start.with_offset(500.0);
    assert_eq!(
        super::auto_scroll::resolve(end, Point::new(100.0, 0.0), 20.0, 8.0),
        None
    );
}

#[test]
fn auto_scroll_rejects_degenerate_geometry() {
    let flat = ScrollViewport::new(DragAxis::Horizontal, 10.0, 10.0).with_max_offset(5.0);
    assert_eq!(
        super::auto_scroll::resolve(flat, Point::new(10.0, 0.0), 8.0, 8.0),
        None
    );
    let viewport = ScrollViewport::new(DragAxis::Horizontal, 0.0, 100.0).with_max_offset(5.0);
    assert_eq!(
        super::auto_scroll::resolve(viewport, Point::new(1.0, 0.0), 0.0, 8.0),
        None
    );
    assert_eq!(
        super::auto_scroll::resolve(viewport, Point::new(1.0, 0.0), 8.0, 0.0),
        None
    );
    assert_eq!(
        super::auto_scroll::resolve(viewport, Point::new(f32::NAN, 0.0), 8.0, 8.0),
        None
    );
}

#[test]
fn settings_normalize_negative_thresholds() {
    assert_eq!(DragSettings::new(-4.0).threshold(), -4.0);
    let behavior = DragBehavior::new("target").threshold(-4.0);
    assert_eq!(behavior.settings().threshold(), -4.0);
    assert_eq!(DragSettings::default().threshold(), 4.0);
    assert_eq!(DragSettings::default().edge_zone(), 0.0);
}
