//! 公共测试宿主上的滑块场景：真实百分比布局、指针点击与 UIA 范围投影。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::{NodeId, SnapshotNode, SnapshotOrientation};
use zenui::shadcn::Slider;
use zenui::style::Direction;
use zenui_test::{ControlType, TestApp};

fn slider_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex flex-col gap-2 w-64 p-4">
            <Slider
                value={30.0}
                min={0.0}
                max={100.0}
                step={1.0}
                thumb_labels={vec![String::from("Volume")]}
            />
        </view>
    }
}

fn labeled_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex flex-col gap-2 w-64 p-4">
            <Slider
                value={(20.0, 80.0)}
                min={0.0}
                max={100.0}
                step={5.0}
                aria:label="Price"
                thumb_labels={vec![
                    String::from("Price minimum"),
                    String::from("Price maximum"),
                ]}
            />
            <Slider
                value={30.0}
                min={0.0}
                max={100.0}
                step={1.0}
                read_only={true}
                thumb_labels={vec![String::from("Readonly")]}
            />
            <Slider
                value={40.0}
                min={0.0}
                max={100.0}
                step={1.0}
                disabled={true}
                thumb_labels={vec![String::from("Locked")]}
            />
        </view>
    }
}

fn rtl_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex flex-col gap-2 w-64 p-4">
            <Slider
                value={0.0}
                min={0.0}
                max={100.0}
                step={1.0}
                direction={Direction::Rtl}
                thumb_labels={vec![String::from("Volume")]}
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
        .expect("slider control")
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
        assert_eq!(slider.value_text(), Some("25"));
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
    let lower_range = lower.range_value().expect("lower range");
    let upper_range = upper.range_value().expect("upper range");
    assert_eq!(
        (lower_range.value(), lower_range.min(), lower_range.max()),
        (20.0, 0.0, 80.0),
        "lower thumb UIA max is neighbor-bounded to upper value"
    );
    assert_eq!(
        (upper_range.value(), upper_range.min(), upper_range.max()),
        (80.0, 20.0, 100.0),
        "upper thumb UIA min is neighbor-bounded to lower value"
    );
    assert_eq!(upper_range.step(), Some(5.0));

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

    // 可见 thumb 的位置也由百分比逻辑属性镜像：值 25 落在轨道右半侧。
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

#[test]
fn slider_pointer_projects_against_padded_track_box_and_capture_outside_track() {
    use zenui::ui::{
        Slider as UiSlider, SliderContext, SliderControl, SliderIndicator, SliderThumb, SliderTrack,
    };

    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            let ctx = SliderContext::builder(0.0)
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .build();
            // 控制区宽 264px，左右各 32px 内边距；内部轨道真实宽 200px（x ∈ [32, 232]）。
            view! {
                <view style="position: relative; width: 320px; height: 120px">
                    <UiSlider context={ctx} style="width: 264px; height: 40px">
                        <SliderControl
                            context={ctx}
                            aria:label="PaddedCtrl"
                            style="width: 264px; height: 40px; padding-left: 32px; padding-right: 32px; display: flex; align-items: center"
                        >
                            <SliderTrack
                                context={ctx}
                                aria:label="PaddedTrack"
                                style="width: 200px; height: 8px"
                            >
                                <SliderIndicator context={ctx} />
                                <SliderThumb context={ctx} index={0usize} aria:label="PaddedThumb" style="width: 16px; height: 16px" />
                            </SliderTrack>
                        </SliderControl>
                    </UiSlider>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");
    let main = app.show("main").expect("show");
    let mut win = app.window(main).expect("window");

    let track_rect = {
        let snap = win.snapshot().expect("snap");
        let track_id = snap.find_label("PaddedTrack").expect("track").id();
        win.scene()
            .expect("scene")
            .node(track_id)
            .expect("node")
            .rect()
    };
    let mid_y = track_rect.y + track_rect.height * 0.5;

    // 1. 点击轨道 25% 位置（若错误使用控制区 264px 盒则会算成 ~31%）。
    win.pointer_down(track_rect.x + track_rect.width * 0.25, mid_y)
        .expect("down 25%");
    assert_eq!(
        win.value("PaddedThumb").expect("v25").as_deref(),
        Some("25"),
        "clicking 25% of padded SliderTrack must map to 25, not control-box fraction"
    );
    // 2. 捕获后拖出轨道与控制区右侧外，仍按缓存轨道坐标系夹取到 100。
    win.pointer_move(track_rect.x + track_rect.width + 40.0, mid_y + 30.0)
        .expect("move outside");
    win.pointer_up(track_rect.x + track_rect.width + 40.0, mid_y + 30.0)
        .expect("up outside");
    assert_eq!(
        win.value("PaddedThumb").expect("v100").as_deref(),
        Some("100")
    );

    // 3. 点击控制区左侧 padding（轨道起点以左，未直接命中 SliderTrack）：仍按轨道矩形夹取到 0。
    win.pointer_down(track_rect.x - 16.0, mid_y)
        .expect("down left padding");
    win.pointer_up(track_rect.x - 16.0, mid_y)
        .expect("up left padding");
    assert_eq!(
        win.value("PaddedThumb").expect("v0").as_deref(),
        Some("0"),
        "clicking left padding of SliderControl must clamp to 0 via track rect"
    );
}

#[test]
fn slider_thumb_press_and_drag_under_scale_reflection_and_rotated_padded_control() {
    use zenui::shadcn::Slider as ShadcnSlider;
    use zenui::ui::{
        Slider as UiSlider, SliderContext, SliderControl, SliderIndicator, SliderThumb, SliderTrack,
    };

    // 1. `transform: scale(2); transform-origin: top left` 下点击兄弟 thumb（HitPath 不含 SliderTrack）：
    // 值必须保持 25（而非把场景坐标 100 当作未缩放布局坐标 200 的 50%），且拖到 75% 正确落到 75。
    let mut app_scale = TestApp::new();
    app_scale
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! {
                    <view style="position: relative; width: 600px; height: 200px">
                        <view style="width: 200px; height: 40px; transform: scale(2); transform-origin: top left">
                            <ShadcnSlider
                                value={25.0}
                                min={0.0}
                                max={100.0}
                                step={1.0}
                                thumb_labels={vec![String::from("ScaledThumb")]}
                            />
                        </view>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("catalog scale");
    let ws = app_scale.show("main").expect("show scale");
    let mut win_s = app_scale.window(ws).expect("win scale");
    let thumb_vb = {
        let snap = win_s.snapshot().expect("snap");
        let id = snap.find_label("ScaledThumb").expect("thumb").id();
        win_s
            .scene()
            .expect("scene")
            .node(id)
            .expect("node")
            .visual_bounds()
    };
    let thumb_cx = thumb_vb.x + thumb_vb.width * 0.5;
    let thumb_cy = thumb_vb.y + thumb_vb.height * 0.5;
    win_s
        .pointer_down(thumb_cx, thumb_cy)
        .expect("down scaled thumb");
    let v_after_press: f64 = win_s
        .value("ScaledThumb")
        .expect("val")
        .expect("some")
        .parse()
        .expect("f64");
    assert!(
        (v_after_press - 25.0).abs() <= 2.0,
        "pressing thumb center under scale(2) must stay near 25, got {v_after_press}"
    );
    // 200px 轨道经 scale(2) 后视觉跨度为 400px，75% 对应 scene x ≈ 300。
    win_s
        .pointer_move(300.0, thumb_cy + 50.0)
        .expect("drag scaled 75%");
    win_s.pointer_up(300.0, thumb_cy + 50.0).expect("up scaled");
    let v_scaled_drag: f64 = win_s
        .value("ScaledThumb")
        .expect("val")
        .expect("some")
        .parse()
        .expect("f64");
    assert!(
        (v_scaled_drag - 75.0).abs() <= 2.0,
        "dragging under scale(2) outside control must map to ~75, got {v_scaled_drag}"
    );

    // 2. 旋转 30deg + 32px 左右 padding 的 SliderControl 下点击兄弟 thumb：
    // 轨道局部偏移与尺寸仍被正确扣减，25% 位置按下不得偏到 ~31%。
    let mut app_rot = TestApp::new();
    app_rot
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                let ctx = SliderContext::builder(25.0)
                    .min(0.0)
                    .max(100.0)
                    .step(1.0)
                    .build();
                view! {
                    <view style="position: relative; width: 500px; height: 300px; padding: 80px">
                        <UiSlider context={ctx} style="width: 264px; height: 40px; transform: rotate(30deg)">
                            <SliderControl
                                context={ctx}
                                aria:label="RotPadCtrl"
                                style="position: relative; width: 264px; height: 40px; padding-left: 32px; padding-right: 32px; display: flex; align-items: center"
                            >
                                <view style="position: relative; width: 200px; height: 24px; display: flex; align-items: center">
                                    <SliderTrack
                                        context={ctx}
                                        aria:label="RotPadTrack"
                                        style="position: relative; width: 200px; height: 6px"
                                    >
                                        <SliderIndicator context={ctx} />
                                    </SliderTrack>
                                    <SliderThumb
                                        context={ctx}
                                        index={0usize}
                                        aria:label="RotPadThumb"
                                        style="width: 16px; height: 16px"
                                    />
                                </view>
                            </SliderControl>
                        </UiSlider>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("catalog rot");
    let wr = app_rot.show("main").expect("show rot");
    let mut win_r = app_rot.window(wr).expect("win rot");
    let rot_thumb_vb = {
        let snap = win_r.snapshot().expect("snap");
        let id = snap.find_label("RotPadThumb").expect("thumb").id();
        win_r
            .scene()
            .expect("scene")
            .node(id)
            .expect("node")
            .visual_bounds()
    };
    win_r
        .pointer_down(
            rot_thumb_vb.x + rot_thumb_vb.width * 0.5,
            rot_thumb_vb.y + rot_thumb_vb.height * 0.5,
        )
        .expect("down rot thumb");
    win_r
        .pointer_up(
            rot_thumb_vb.x + rot_thumb_vb.width * 0.5,
            rot_thumb_vb.y + rot_thumb_vb.height * 0.5,
        )
        .expect("up rot thumb");
    let v_rot: f64 = win_r
        .value("RotPadThumb")
        .expect("val")
        .expect("some")
        .parse()
        .expect("f64");
    assert!(
        (v_rot - 25.0).abs() <= 2.0,
        "pressing sibling thumb on rotated padded SliderControl must map to ~25 (not ~31), got {v_rot}"
    );

    // 3. `transform: scaleX(-1)` 镜像翻转下点击兄弟 thumb：不反转方向，保持 25。
    let mut app_ref = TestApp::new();
    app_ref
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! {
                    <view style="position: relative; width: 400px; height: 120px">
                        <view style="width: 200px; height: 40px; transform: scaleX(-1)">
                            <ShadcnSlider
                                value={25.0}
                                min={0.0}
                                max={100.0}
                                step={1.0}
                                thumb_labels={vec![String::from("ReflectedThumb")]}
                            />
                        </view>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("catalog reflect");
    let wref = app_ref.show("main").expect("show reflect");
    let mut win_ref = app_ref.window(wref).expect("win reflect");
    let ref_vb = {
        let snap = win_ref.snapshot().expect("snap");
        let id = snap.find_label("ReflectedThumb").expect("thumb").id();
        win_ref
            .scene()
            .expect("scene")
            .node(id)
            .expect("node")
            .visual_bounds()
    };
    win_ref
        .pointer_down(
            ref_vb.x + ref_vb.width * 0.5,
            ref_vb.y + ref_vb.height * 0.5,
        )
        .expect("down reflected thumb");
    win_ref
        .pointer_up(
            ref_vb.x + ref_vb.width * 0.5,
            ref_vb.y + ref_vb.height * 0.5,
        )
        .expect("up reflected thumb");
    let v_ref: f64 = win_ref
        .value("ReflectedThumb")
        .expect("val")
        .expect("some")
        .parse()
        .expect("f64");
    assert!(
        (v_ref - 25.0).abs() <= 2.0,
        "pressing thumb under scaleX(-1) must stay near 25 (not mirror to 75), got {v_ref}"
    );
}
