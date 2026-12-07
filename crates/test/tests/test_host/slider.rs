//! 公共测试宿主上的滑块场景：真实布局、指针点击与 UIA 范围投影。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::{NodeId, SnapshotNode, SnapshotOrientation};
use zenui::style::Direction;
use zenui::ui::{RangeSlider, Slider, SliderOptions};
use zenui_test::{ControlType, TestApp};

fn slider_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2">
            <Slider
                label="Volume"
                value={30.0}
                min={0.0}
                max={100.0}
                step={1.0}
                on_change={|_value: f64, _| {}}
                on_change_end={|_value: f64, _| {}}
                options={SliderOptions::default()}
            />
        </view>
    }
}

fn labeled_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2">
            <RangeSlider
                label="Price"
                value={(20.0, 80.0)}
                min={0.0}
                max={100.0}
                step={5.0}
                on_change={|_lower: f64, _upper: f64, _| {}}
                on_change_end={|_lower: f64, _upper: f64, _| {}}
                options={SliderOptions::default()}
            />
            <Slider
                label="Readonly"
                value={30.0}
                min={0.0}
                max={100.0}
                step={1.0}
                on_change={|_value: f64, _| {}}
                on_change_end={|_value: f64, _| {}}
                options={SliderOptions::default().read_only(true)}
            />
            <Slider
                label="Locked"
                value={40.0}
                min={0.0}
                max={100.0}
                step={1.0}
                on_change={|_value: f64, _| {}}
                on_change_end={|_value: f64, _| {}}
                options={SliderOptions::default().disabled(true)}
            />
        </view>
    }
}

fn rtl_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2">
            <Slider
                label="Volume"
                value={0.0}
                min={0.0}
                max={100.0}
                step={1.0}
                on_change={|_value: f64, _| {}}
                on_change_end={|_value: f64, _| {}}
                options={SliderOptions::default().direction(Direction::Rtl)}
            />
        </view>
    }
}

fn find_parent(node: &SnapshotNode, target: NodeId, parent: Option<NodeId>) -> Option<NodeId> {
    let SnapshotNode::Element(element) = node else {
        return None;
    };
    if element.id() == target {
        return parent;
    }
    element
        .children()
        .find_map(|child| find_parent(child, target, Some(element.id())))
}

fn track_for(win: &mut zenui_test::TestWindow<'_>, label: &str) -> NodeId {
    let snapshot = win.snapshot().expect("snapshot");
    let thumb = snapshot.find_label(label).expect("slider thumb").id();
    snapshot
        .roots()
        .iter()
        .find_map(|root| find_parent(root, thumb, None))
        .expect("slider track")
}

#[test]
fn the_public_slider_clicks_keys_and_publishes_uia_range_values() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), slider_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let track = track_for(&mut win, "Volume");
    let rect = win
        .scene()
        .expect("scene")
        .node(track)
        .expect("track")
        .rect();
    let x = rect.x + rect.width * 0.25;
    let y = rect.y + rect.height / 2.0;
    win.click_at(x, y).expect("click the track");
    assert_eq!(win.value("Volume").expect("value").as_deref(), Some("25"));

    {
        let tree = win.a11y().expect("accessibility tree");
        let slider = tree.find_name("Volume").expect("slider node");
        assert_eq!(slider.control_type(), ControlType::Slider);
        assert!(slider.focusable());
        assert!(slider.focused());
        assert_eq!(slider.orientation(), Some(SnapshotOrientation::Horizontal));
        assert_eq!(slider.help_text(), Some("25"));
        let range = slider.range_value().expect("range value");
        assert_eq!(
            (range.value(), range.min(), range.max()),
            (25.0, 0.0, 100.0)
        );
        assert_eq!(range.step(), Some(1.0));
        assert!(!range.read_only());
    }

    win.key(Key::ArrowRight, Modifiers::default())
        .expect("arrow");
    assert_eq!(win.value("Volume").expect("value").as_deref(), Some("26"));
    win.key(Key::Home, Modifiers::default()).expect("home");
    assert_eq!(win.value("Volume").expect("value").as_deref(), Some("0"));
}

#[test]
fn the_public_range_slider_names_both_thumbs_and_separates_read_only_from_disabled() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), labeled_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let tree = win.a11y().expect("accessibility tree");
    assert_eq!(
        tree.find_name("Price").expect("group").control_type(),
        ControlType::Group
    );
    let lower = tree.find_name("Price minimum").expect("lower");
    let upper = tree.find_name("Price maximum").expect("upper");
    assert_eq!(lower.control_type(), ControlType::Slider);
    assert_eq!(upper.control_type(), ControlType::Slider);
    assert_eq!(lower.range_value().expect("lower range").value(), 20.0);
    assert_eq!(upper.range_value().expect("upper range").value(), 80.0);
    assert_eq!(upper.range_value().expect("upper range").step(), Some(5.0));

    let read_only = tree.find_name("Readonly").expect("read-only slider");
    assert!(read_only.enabled());
    assert!(read_only.focusable());
    assert!(read_only.range_value().expect("range").read_only());

    let locked = tree.find_name("Locked").expect("disabled slider");
    assert!(!locked.enabled());
    assert!(!locked.focusable());
    assert!(!locked.range_value().expect("range").read_only());
}

#[test]
fn the_public_slider_follows_the_rtl_environment_for_layout_and_values() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), rtl_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    app.host_mut().set_direction(Direction::Rtl);
    let mut win = app.window(window).expect("view");

    let track = track_for(&mut win, "Volume");
    let scene = win.scene().expect("scene");
    assert_eq!(scene.direction(), Direction::Rtl);
    let rect = scene.node(track).expect("track").rect();
    let x = rect.x + rect.width * 0.75;
    let y = rect.y + rect.height / 2.0;
    win.click_at(x, y).expect("click the right side");
    assert_eq!(
        win.value("Volume").expect("value").as_deref(),
        Some("25"),
        "the right side is the minimum in RTL"
    );

    // 可见 thumb 的位置也由布局镜像：值 25 落在轨道右半侧。
    let thumb = win
        .snapshot()
        .expect("snapshot")
        .find_label("Volume")
        .expect("thumb")
        .id();
    let thumb_x = win
        .scene()
        .expect("scene")
        .node(thumb)
        .expect("thumb")
        .rect()
        .x;
    assert!(
        thumb_x > rect.x + rect.width / 2.0,
        "the RTL slider paints the low value on the right"
    );

    win.key(Key::ArrowLeft, Modifiers::default())
        .expect("arrow");
    assert_eq!(
        win.value("Volume").expect("value").as_deref(),
        Some("26"),
        "ArrowLeft increases in RTL"
    );
}
