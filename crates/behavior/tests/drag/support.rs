//! 拖拽行为测试的构造器与事件简写。

use zenui_behavior::drag::{
    DragAxis, DragBehavior, DragEvent, ScrollViewport, SliderBehavior, TrackGeometry, ValueRange,
};
use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, Command, FakeClock};
use zenui_view::Point;

pub type TestHost = BehaviorHost<Command<&'static str>, FakeClock>;
pub type DragKey = BehaviorKey<DragBehavior<&'static str>>;
pub type SliderKey = BehaviorKey<SliderBehavior<&'static str>>;

pub fn new_host() -> TestHost {
    BehaviorHost::new(FakeClock::new())
}

pub fn start_drag(host: &mut TestHost, threshold: f32) -> DragKey {
    host.start(DragBehavior::new("target").threshold(threshold))
        .expect("start drag")
}

pub fn start_auto_drag(
    host: &mut TestHost,
    threshold: f32,
    edge_zone: f32,
    max_step: f32,
) -> DragKey {
    host.start(
        DragBehavior::new("target")
            .threshold(threshold)
            .auto_scroll(edge_zone, max_step),
    )
    .expect("start drag")
}

pub fn start_slider(host: &mut TestHost, value: f64) -> SliderKey {
    host.start(SliderBehavior::single(
        "target",
        range(0.0, 100.0, 1.0),
        value,
    ))
    .expect("start slider")
}

pub fn start_range_slider(host: &mut TestHost, lower: f64, upper: f64) -> SliderKey {
    host.start(SliderBehavior::range(
        "target",
        range(0.0, 100.0, 1.0),
        lower,
        upper,
    ))
    .expect("start range slider")
}

pub fn range(min: f64, max: f64, step: f64) -> ValueRange {
    ValueRange::new(min, max, step).expect("valid range")
}

pub fn horizontal_track(start: f32, end: f32) -> TrackGeometry {
    TrackGeometry::new(DragAxis::Horizontal, start, end)
}

pub fn point(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

pub fn down(pointer_id: u32, x: f32, y: f32) -> DragEvent {
    DragEvent::PointerDown {
        pointer_id,
        primary: true,
        position: point(x, y),
    }
}

pub fn moved(pointer_id: u32, x: f32, y: f32) -> DragEvent {
    DragEvent::PointerMove {
        pointer_id,
        position: point(x, y),
    }
}

pub fn up(pointer_id: u32) -> DragEvent {
    DragEvent::PointerUp { pointer_id }
}

pub fn cancel(pointer_id: u32) -> DragEvent {
    DragEvent::PointerCancel { pointer_id }
}

pub fn viewport(
    axis: DragAxis,
    start: f32,
    end: f32,
    offset: f32,
    max_offset: f32,
) -> ScrollViewport {
    ScrollViewport::new(axis, start, end)
        .with_offset(offset)
        .with_max_offset(max_offset)
}
