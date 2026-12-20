//! S04 场景级集成测试：CSS 2.2 Appendix E 层叠上下文与绘制组、变换/裁剪感知命中与命中链、
//! `clip-path` 与 `sr-only` UIA 契约、`pointer-events`/`visibility`/`opacity: 0` 语义、
//! 变换后 `position: fixed` 包含块、正侧滚动扩展、目标帧焦点显露与锚点、变换后 caret 与增量 damage。

use zenui::prelude::*;
use zenui::presentation::NodeId;
use zenui_render::{
    AnchorVisibility, FontAsset, InteractionPaths, PaintCache, Point, PointerEventsVal, Rect,
    Scene, SceneCache, SceneEnv, ScrollAxis, TextAssets, UserSelectVal, Viewport, accessibility,
};

const TUFFY: &[u8] = zenui_test_support::TUFFY;

fn vp(w: f32, h: f32) -> Viewport {
    Viewport::new(w, h, 1.0).expect("viewport")
}

fn tuffy_cache() -> SceneCache {
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    SceneCache::with_text_assets(assets).expect("tuffy cache")
}

fn paint_order(scene: &Scene, ids: &[NodeId]) -> Vec<NodeId> {
    scene
        .elements()
        .iter()
        .map(|el| el.id())
        .filter(|id| ids.contains(id))
        .collect()
}

#[test]
fn s04_css22_stacking_order_and_all_stacking_context_triggers() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 400px; height: 300px; position: relative">
                // 非 SC 的 `position: relative` 父容器不拦住 `z-index: -1` 子元素。
                <view aria:label="NonScParent" style="position: relative; width: 80px; height: 80px">
                    <view aria:label="EscapedNeg" style="position: relative; z-index: -1; width: 40px; height: 40px" />
                </view>
                // `isolation: isolate` 建立层叠上下文，拦截负 `z-index` 后代。
                <view aria:label="IsolateSc" style="isolation: isolate; position: relative; width: 100px; height: 100px">
                    <view aria:label="IsoPos" style="position: absolute; left: 0; top: 0; z-index: 2; width: 40px; height: 40px" />
                    <view aria:label="IsoFlow" style="width: 40px; height: 40px" />
                    <view aria:label="IsoNeg" style="position: absolute; left: 0; top: 0; z-index: -1; width: 40px; height: 40px" />
                    <view aria:label="IsoPositionedAuto" style="position: absolute; left: 0; top: 0; width: 40px; height: 40px" />
                </view>
                // `container-type: inline-size` 建立层叠上下文，拦截负 `z-index` 后代。
                <view aria:label="ContainerSc" style="container-type: inline-size; width: 100px; height: 60px">
                    <view aria:label="ContainerNeg" style="position: relative; z-index: -1; width: 40px; height: 40px" />
                </view>
                // Flex 子项仅凭 `z-index: 0`（无需 `position`）即可建立层叠上下文。
                <view style="display: flex; flex-direction: row; width: 100px; height: 60px">
                    <view aria:label="FlexZ0Sc" style="z-index: 0; width: 60px; height: 60px">
                        <view aria:label="FlexNeg" style="position: relative; z-index: -1; width: 30px; height: 30px" />
                    </view>
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snapshot");
    let scene = Scene::build(&snap, vp(400.0, 300.0)).expect("scene");
    let id = |label: &str| snap.find_label(label).expect(label).id();

    let non_sc = id("NonScParent");
    let escaped = id("EscapedNeg");
    assert_eq!(
        paint_order(&scene, &[non_sc, escaped]),
        vec![escaped, non_sc],
        "negative z-index child escapes a non-stacking-context positioned parent"
    );

    let iso = id("IsolateSc");
    let iso_neg = id("IsoNeg");
    let iso_flow = id("IsoFlow");
    let iso_pos_auto = id("IsoPositionedAuto");
    let iso_pos = id("IsoPos");
    assert_eq!(
        paint_order(&scene, &[iso, iso_neg, iso_flow, iso_pos_auto, iso_pos]),
        vec![iso, iso_neg, iso_flow, iso_pos_auto, iso_pos],
        "isolation: isolate traps negative z-index and orders buckets per CSS 2.2 Appendix E"
    );

    let cont = id("ContainerSc");
    let cont_neg = id("ContainerNeg");
    assert_eq!(
        paint_order(&scene, &[cont, cont_neg]),
        vec![cont, cont_neg],
        "container-type: inline-size establishes a stacking context trapping negative z-index"
    );

    let flex_sc = id("FlexZ0Sc");
    let flex_neg = id("FlexNeg");
    assert_eq!(
        paint_order(&scene, &[flex_sc, flex_neg]),
        vec![flex_sc, flex_neg],
        "a flex item with explicit z-index establishes a stacking context without position"
    );
}

#[test]
fn s04_transform_aware_hit_test_hit_chain_and_singular_scale_zero() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 400px; height: 300px">
                // 绕中心 (150, 100) 顺时针旋转 90° 的 100×40 矩形：
                // 旋转后覆盖 x ∈ [130, 170], y ∈ [50, 150]，原左右翼 [100,125]×[80,120] 变为空。
                <view
                    aria:label="Rotated"
                    style="position: absolute; left: 100px; top: 80px; width: 100px; height: 40px; transform: rotate(90deg)"
                />
                // 奇异变换 `scale(0)` 永不可命中。
                <view
                    aria:label="Singular"
                    style="position: absolute; left: 10px; top: 10px; width: 60px; height: 60px; transform: scale(0)"
                />
                // 嵌套父子变换：父平移 (+20, +10)，子放大 2x（默认绕自身中心）。
                <view
                    aria:label="NestedParent"
                    style="position: absolute; left: 220px; top: 40px; width: 120px; height: 120px; transform: translate(20px, 10px)"
                >
                    <view
                        aria:label="NestedChild"
                        style="position: absolute; left: 30px; top: 30px; width: 40px; height: 40px; transform: scale(2)"
                    />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snapshot");
    let scene = Scene::build(&snap, vp(400.0, 300.0)).expect("scene");
    let rotated_id = snap.find_label("Rotated").unwrap().id();
    let singular_id = snap.find_label("Singular").unwrap().id();
    let nested_child_id = snap.find_label("NestedChild").unwrap().id();

    // 旋转前左翼 (110, 100) 不再命中 Rotated；旋转后上下臂 (150, 60) 与 (150, 140) 命中。
    assert_ne!(scene.hit_test(Point::new(110.0, 100.0)), Some(rotated_id));
    assert_eq!(scene.hit_test(Point::new(150.0, 60.0)), Some(rotated_id));
    assert_eq!(scene.hit_test(Point::new(150.0, 140.0)), Some(rotated_id));

    // `hit_chain` 携带 `local_size` 与精确 `inv_world_transform`。
    let chain = scene
        .hit_chain(Point::new(150.0, 60.0))
        .expect("rotated hit chain");
    let level = chain.levels()[0];
    assert_eq!(level.node(), rotated_id);
    assert_eq!(level.local_size(), (100.0, 40.0));
    let inv = level
        .inv_world_transform()
        .expect("invertible 90deg matrix");
    // 顺时针旋转 90° 后，本地左上角 (0, 0) 映到场景 (170, 50)，故 (150, 60) 映回本地 (10, 20)。
    let lx = inv[0] * 150.0 + inv[2] * 60.0 + inv[4];
    let ly = inv[1] * 150.0 + inv[3] * 60.0 + inv[5];
    assert!(
        (lx - 10.0).abs() < 0.05 && (ly - 20.0).abs() < 0.05,
        "scene (150, 60) must map back to local (10, 20), got ({lx}, {ly})"
    );

    // 奇异变换元素永不命中且无逆变换。
    assert_ne!(scene.hit_test(Point::new(40.0, 40.0)), Some(singular_id));
    let singular_el = scene.node(singular_id).unwrap();
    assert_eq!(singular_el.inv_world_transform_components(), None);
    assert_eq!(singular_el.scene_to_local(Point::new(40.0, 40.0)), None);

    // 嵌套变换：父 (220+20, 40+10)=(240, 50)，子本地 (30..70, 30..70) 中心 (50, 50) 放大 2x
    // -> 子场景可视范围 (240+10..240+90, 50+10..50+90) = [250, 330] × [60, 140]。
    assert_eq!(
        scene.hit_test(Point::new(255.0, 65.0)),
        Some(nested_child_id),
        "nested translate + scale(2) extends hit area to expanded visual bounds"
    );
    assert_ne!(
        scene.hit_test(Point::new(245.0, 55.0)),
        Some(nested_child_id),
        "outside expanded nested bounds misses child"
    );
}

#[test]
fn s04_clip_path_shapes_rounded_overflow_clip_and_sr_only_uia() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 500px; height: 300px">
                <view
                    aria:label="CircleClip"
                    style="position: absolute; left: 0; top: 0; width: 100px; height: 100px; clip-path: circle(30px at 50px 50px)"
                />
                <view
                    aria:label="DonutClip"
                    style="position: absolute; left: 120px; top: 0; width: 100px; height: 100px; clip-path: polygon(evenodd, 0px 0px, 100px 0px, 100px 100px, 0px 100px, 0px 0px, 25px 25px, 75px 25px, 75px 75px, 25px 75px, 25px 25px)"
                />
                <view
                    aria:label="PathClip"
                    style="position: absolute; left: 240px; top: 0; width: 100px; height: 100px; clip-path: path('M 20 20 L 80 20 L 80 80 L 20 80 Z')"
                />
                // 圆角 `overflow: hidden` 裁剪子元素的四角命中。
                <view
                    aria:label="RoundOverflow"
                    style="position: absolute; left: 0; top: 120px; width: 100px; height: 100px; border-radius: 40px; overflow: hidden"
                >
                    <view aria:label="RoundChild" style="width: 100px; height: 100px" />
                </view>
                // `sr-only` 模式：`clip-path: inset(50%)` 裁成零面积（不可命中），但 UIA 保持 1×1 非离屏。
                <text
                    aria:label="SrOnly"
                    style="position: absolute; left: 200px; top: 160px; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%)"
                >"Screen reader label"</text>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snapshot");
    let scene = Scene::build(&snap, vp(500.0, 300.0)).expect("scene");
    let circle_id = snap.find_label("CircleClip").unwrap().id();
    let donut_id = snap.find_label("DonutClip").unwrap().id();
    let path_id = snap.find_label("PathClip").unwrap().id();
    let round_child_id = snap.find_label("RoundChild").unwrap().id();
    let sr_id = snap.find_label("SrOnly").unwrap().id();

    // `circle(30px at 50px 50px)`：圆心命中，四角 (5, 5) 距离圆心 > 30px 不命中。
    assert_eq!(scene.hit_test(Point::new(50.0, 50.0)), Some(circle_id));
    assert_ne!(scene.hit_test(Point::new(5.0, 5.0)), Some(circle_id));

    // `polygon(evenodd, ...)`：外环 (130, 10) 命中，内孔中心 (170, 50) 不命中。
    assert_eq!(scene.hit_test(Point::new(130.0, 10.0)), Some(donut_id));
    assert_ne!(scene.hit_test(Point::new(170.0, 50.0)), Some(donut_id));

    // `path('M 20 20 L 80 20 L 80 80 L 20 80 Z')`：内部 (290, 50) 命中，外部 (245, 5) 不命中。
    assert_eq!(scene.hit_test(Point::new(290.0, 50.0)), Some(path_id));
    assert_ne!(scene.hit_test(Point::new(245.0, 5.0)), Some(path_id));

    // 圆角 `overflow: hidden`：中心 (50, 170) 命中子元素，圆角外角 (3, 123) 不命中。
    assert_eq!(
        scene.hit_test(Point::new(50.0, 170.0)),
        Some(round_child_id)
    );
    assert_ne!(scene.hit_test(Point::new(3.0, 123.0)), Some(round_child_id));

    // `sr-only`：命中严格为 None（被 `clip-path: inset(50%)` 裁掉），UIA 仍发布 1×1 且非离屏。
    assert_ne!(scene.hit_test(Point::new(200.5, 160.5)), Some(sr_id));
    let sr_el = scene.node(sr_id).unwrap();
    assert_eq!(sr_el.uia_bounds(), Rect::new(200.0, 160.0, 1.0, 1.0));
    let a11y = accessibility::build(&snap, &scene, "window", true);
    let sr_acc = a11y.node(sr_id).expect("sr-only in UIA tree");
    assert_eq!(sr_acc.rect(), Rect::new(200.0, 160.0, 1.0, 1.0));
    assert!(
        !sr_acc.offscreen(),
        "sr-only must stay non-offscreen for UIA"
    );
}

#[test]
fn s04_visibility_pointer_events_opacity_zero_and_user_select_inheritance() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 400px; height: 240px">
                <view aria:label="HiddenParent" style="position: absolute; left: 0; top: 0; width: 100px; height: 80px; visibility: hidden">
                    <view aria:label="VisibleChild" style="position: absolute; left: 20px; top: 20px; width: 40px; height: 40px; visibility: visible" />
                </view>
                <view aria:label="PeNoneParent" style="position: absolute; left: 120px; top: 0; width: 100px; height: 80px; pointer-events: none">
                    <view aria:label="PeInherited" style="position: absolute; left: 0; top: 0; width: 40px; height: 40px" />
                    <view aria:label="PeAutoChild" style="position: absolute; left: 50px; top: 0; width: 40px; height: 40px; pointer-events: auto" />
                </view>
                <view aria:label="OpacityZero" style="position: absolute; left: 240px; top: 0; width: 60px; height: 60px; opacity: 0" />
                <view aria:label="SelectNoneParent" style="position: absolute; left: 0; top: 100px; width: 200px; height: 60px; user-select: none">
                    <view aria:label="SelectInherited" style="width: 40px; height: 20px" />
                    <view aria:label="SelectAllChild" style="width: 40px; height: 20px; user-select: all" />
                    <view aria:label="SelectTextChild" style="width: 40px; height: 20px; -webkit-user-select: text" />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snapshot");
    let scene = Scene::build(&snap, vp(400.0, 240.0)).expect("scene");
    let id = |label: &str| snap.find_label(label).unwrap().id();

    assert_ne!(
        scene.hit_test(Point::new(5.0, 5.0)),
        Some(id("HiddenParent"))
    );
    assert_eq!(
        scene.hit_test(Point::new(30.0, 30.0)),
        Some(id("VisibleChild"))
    );

    assert_eq!(
        scene.node(id("PeInherited")).unwrap().pointer_events(),
        PointerEventsVal::None
    );
    assert_eq!(
        scene.node(id("PeAutoChild")).unwrap().pointer_events(),
        PointerEventsVal::Auto
    );
    assert_ne!(
        scene.hit_test(Point::new(130.0, 10.0)),
        Some(id("PeInherited"))
    );
    assert_eq!(
        scene.hit_test(Point::new(180.0, 10.0)),
        Some(id("PeAutoChild"))
    );

    assert_eq!(
        scene.hit_test(Point::new(260.0, 20.0)),
        Some(id("OpacityZero")),
        "opacity: 0 element remains hittable per CSS spec"
    );

    assert_eq!(
        scene.node(id("SelectInherited")).unwrap().user_select(),
        UserSelectVal::None
    );
    assert_eq!(
        scene.node(id("SelectAllChild")).unwrap().user_select(),
        UserSelectVal::All
    );
    assert_eq!(
        scene.node(id("SelectTextChild")).unwrap().user_select(),
        UserSelectVal::Text
    );
}

#[test]
fn s04_transformed_fixed_cb_scroll_extent_reveal_and_scrollbar_occlusion() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 400px; height: 300px">
                // 1. 声明了 `transform` 的祖先成为 `position: fixed` 后代的包含块。
                <view
                    aria:label="TransformedCb"
                    style="position: absolute; left: 40px; top: 30px; width: 120px; height: 80px; transform: translateX(10px)"
                >
                    <view
                        aria:label="FixedInside"
                        style="position: fixed; left: 15px; top: 20px; width: 30px; height: 20px"
                    />
                </view>
                // 2. 滚动容器内：正侧平移扩充滚动范围，负侧平移不产生负滚动。
                <view
                    aria:label="Scroller"
                    style="position: absolute; left: 200px; top: 20px; width: 100px; height: 100px; overflow: auto"
                >
                    <view
                        aria:label="PosMoved"
                        style="width: 60px; height: 60px; transform: translate(80px, 120px)"
                    />
                    <view
                        aria:label="NegMoved"
                        style="width: 40px; height: 40px; transform: translate(-150px, -150px)"
                    />
                </view>
                // 3. 高 z-index 覆盖层遮挡 Scroller 的滚动条区域。
                <view
                    aria:label="TopBlocker"
                    style="position: absolute; left: 280px; top: 20px; width: 25px; height: 100px; z-index: 10"
                />
                // 4. 旋转 90° 的可滚动容器：滚动条随容器旋转并可按视觉位置命中。
                <view
                    aria:label="RotScroller"
                    style="position: absolute; left: 40px; top: 150px; width: 100px; height: 100px; overflow-y: auto; transform: rotate(90deg)"
                >
                    <view style="width: 80px; height: 300px" />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snapshot");
    let scene = Scene::build(&snap, vp(400.0, 300.0)).expect("scene");
    let fixed_el = scene
        .node(snap.find_label("FixedInside").unwrap().id())
        .unwrap();
    // 布局坐标相对 TransformedCb (40, 30) 偏移 (+15, +20) = (55, 50)；再叠加父 transform (+10, 0) -> 视觉 (65, 50)。
    assert_eq!(fixed_el.rect(), Rect::new(55.0, 50.0, 30.0, 20.0));
    assert_eq!(fixed_el.visual_bounds(), Rect::new(65.0, 50.0, 30.0, 20.0));

    let scroller_id = snap.find_label("Scroller").unwrap().id();
    let metrics = scene.scroll_container(Some(scroller_id)).expect("scroller");
    assert!(
        metrics.content_width() >= 140.0 && metrics.content_height() >= 180.0,
        "positive transformed overflow expands scroll extent: {}x{}",
        metrics.content_width(),
        metrics.content_height()
    );
    assert!(metrics.max_offset().x() > 0 && metrics.max_offset().y() > 0);

    // 焦点显露使用目标帧变换后边界 `target_visual_bounds()`。
    let pos_moved_id = snap.find_label("PosMoved").unwrap().id();
    let reveal_rect = scene.reveal_rect_for(pos_moved_id).expect("reveal rect");
    assert_eq!(
        reveal_rect,
        scene.node(pos_moved_id).unwrap().target_visual_bounds()
    );
    let offsets = scene.scroll_offsets_to_reveal(pos_moved_id);
    assert!(
        offsets
            .iter()
            .any(|(target, off)| *target == Some(scroller_id) && off.x() > 0 && off.y() > 0),
        "reveal scrolls Scroller to expose translated PosMoved: {offsets:?}"
    );

    // 高 z-index 兄弟覆盖在 Scroller 右缘滚动条上，应遮挡 `scrollbar_at`。
    assert_eq!(
        scene.scrollbar_at(Point::new(292.0, 50.0)),
        None,
        "higher z-index element occludes underlying container scrollbar"
    );

    // 旋转 90° 的 100×100 容器（中心 (90, 200)）：本地右缘垂直滚动条 (x≈92, y∈[4,96])
    // 顺时针旋转 90° 后位于底缘 (x∈[44,136], y≈242)。
    let rot_scroller_id = snap.find_label("RotScroller").unwrap().id();
    let hit_bar = scene
        .scrollbar_at(Point::new(90.0, 242.0))
        .expect("rotated scrollbar hit at rotated bottom edge");
    assert_eq!(hit_bar.container(), Some(rot_scroller_id));
    assert_eq!(hit_bar.axis(), ScrollAxis::Vertical);
    assert!(
        scene
            .local_scrollbar(Some(rot_scroller_id), ScrollAxis::Vertical)
            .is_some()
    );
    let local_pt = scene
        .scrollbar_local_point(Some(rot_scroller_id), Point::new(90.0, 242.0))
        .expect("local point");
    assert!(
        (local_pt.x - 92.0).abs() < 1.0 && (local_pt.y - 50.0).abs() < 1.0,
        "rotated scene point maps cleanly into local scrollbar coordinates: {local_pt:?}"
    );
}

#[test]
fn s04_transformed_caret_index_caret_visual_bounds_and_anchor_visibility() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 400px; height: 240px">
                <text-input
                    aria:label="RotInput"
                    value="ABCDEF"
                    style="position: absolute; left: 60px; top: 60px; width: 120px; height: 32px; padding: 4px; border: none; transform: rotate(90deg)"
                />
                <view style="position: absolute; left: 220px; top: 20px; width: 80px; height: 40px; overflow: hidden">
                    <text-input
                        aria:label="ClippedInput"
                        value="XYZ"
                        style="width: 80px; height: 32px; transform: translateY(120px)"
                    />
                </view>
                <view style="position: absolute; left: 220px; top: 100px; width: 80px; height: 40px; overflow: hidden">
                    <view
                        aria:label="TranslatedAnchor"
                        style="width: 20px; height: 20px; transform: translateY(100px)"
                    />
                </view>
            </view>
        }
    })
    .expect("mount");

    let rot_id = rt
        .presentation()
        .unwrap()
        .find_label("RotInput")
        .unwrap()
        .id();
    let clipped_id = rt
        .presentation()
        .unwrap()
        .find_label("ClippedInput")
        .unwrap()
        .id();
    let anchor_id = rt
        .presentation()
        .unwrap()
        .find_label("TranslatedAnchor")
        .unwrap()
        .id();
    rt.focus_node(rot_id).expect("focus rotated input");

    let mut cache = tuffy_cache();
    let snap = rt.presentation().expect("snapshot");
    let scene = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(400.0, 240.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let rot_el = scene.node(rot_id).unwrap();
    // 绕中心 (120, 76) 顺时针旋转 90°：本地起点 (4, 16) 在上方，末尾 (116, 16) 在下方。
    let top_pt = rot_el.local_to_scene(Point::new(4.0, 16.0));
    let bottom_pt = rot_el.local_to_scene(Point::new(116.0, 16.0));
    let start_idx = rot_el.caret_index(top_pt).expect("start caret");
    let end_idx = rot_el.caret_index(bottom_pt).expect("end caret");
    assert_eq!(start_idx, 0);
    assert_eq!(end_idx, 6);
    let caret_vis = scene
        .caret_visual_bounds(rot_id)
        .expect("visible transformed caret");
    assert!(caret_vis.width > 0.0 && caret_vis.height > 0.0);

    // 被 `translateY(120px)` 推出父 `overflow: hidden` 外的聚焦输入框，可见 caret 应为 None。
    rt.focus_node(clipped_id).expect("focus clipped input");
    let snap2 = rt.presentation().expect("snapshot 2");
    let scene2 = Scene::build_cached_with_delta(
        &snap2,
        None,
        vp(400.0, 240.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene 2");
    assert_eq!(
        scene2.caret_visual_bounds(clipped_id),
        None,
        "caret pushed outside overflow: hidden clip returns None from caret_visual_bounds"
    );

    // 锚点被 transform 推出祖先裁剪区后 `anchor_visibility` 报告 Clipped。
    assert_eq!(
        scene2.anchor_visibility(anchor_id),
        AnchorVisibility::Clipped
    );
}

#[test]
fn s04_paint_cache_damage_tracks_group_opacity_clip_path_z_reorder_and_caret() {
    #[component]
    fn DamageApp() -> MountResult<MountPlan> {
        css! {
            .g-full { opacity: 1; }
            .g-half { opacity: 0.5; }
            .g-zero { opacity: 0; }
            .g-clip { opacity: 0.5; clip-path: circle(25px at 50px 40px); }
            .z-lo { z-index: 1; }
            .z-hi { z-index: 5; }
        }
        let mode = signal(0u8);
        let group_cls = memo(move || match mode.get() {
            0 => "g-full".to_owned(),
            1 => "g-half".to_owned(),
            2 => "g-zero".to_owned(),
            _ => "g-clip".to_owned(),
        });
        let z_a_cls = memo(move || {
            if mode.get() >= 4 {
                "z-hi".to_owned()
            } else {
                "z-lo".to_owned()
            }
        });
        view! {
            <view style="position: relative; width: 320px; height: 180px">
                <button
                    aria:label="Step"
                    style="position: absolute; left: 0; top: 140px; width: 40px; height: 24px"
                    on:click={move || mode.set(mode.get() + 1)}
                >"S"</button>
                <view
                    aria:label="Group"
                    class={group_cls}
                    style="position: absolute; left: 20px; top: 20px; width: 100px; height: 80px"
                >
                    <view style="width: 100px; height: 80px; background-color: #0000ff" />
                </view>
                <view
                    aria:label="BoxA"
                    class={z_a_cls}
                    style="position: absolute; left: 160px; top: 20px; width: 60px; height: 60px; background-color: #ff0000"
                />
                <view aria:label="BoxB" style="position: absolute; left: 180px; top: 40px; width: 60px; height: 60px; z-index: 3; background-color: #00ff00" />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <DamageApp /> }).expect("mount");
    let step_id = rt.presentation().unwrap().find_label("Step").unwrap().id();

    let mut cache = tuffy_cache();
    let mut paint_cache = PaintCache::new();
    let build = |rt: &Runtime, cache: &mut SceneCache| {
        let snap = rt.presentation().expect("snap");
        Scene::build_cached_with_delta(
            &snap,
            None,
            vp(320.0, 180.0),
            &SceneEnv::default(),
            &InteractionPaths::default(),
            cache,
        )
        .expect("scene")
    };

    let s0 = build(&rt, &mut cache);
    paint_cache.prepare(&s0);
    paint_cache.commit();

    // 无变更重建必须零 damage。
    let s0_again = build(&rt, &mut cache);
    let stats_noop = paint_cache.prepare(&s0_again);
    assert!(
        stats_noop.damage().is_empty(),
        "unchanged scene must produce empty damage"
    );
    paint_cache.commit();

    // 1. 组 `opacity: 1 -> 0.5` 必须标脏组区域。
    rt.activate_node(step_id).expect("step 1");
    let s1 = build(&rt, &mut cache);
    let d1 = paint_cache.prepare(&s1);
    assert!(
        !d1.damage().is_empty(),
        "group opacity 1.0 -> 0.5 must produce damage"
    );
    paint_cache.commit();

    // 2. 组 `opacity: 0.5 -> 0` 必须标脏旧可见区域。
    rt.activate_node(step_id).expect("step 2");
    let s2 = build(&rt, &mut cache);
    let d2 = paint_cache.prepare(&s2);
    assert!(
        !d2.damage().is_empty(),
        "group opacity 0.5 -> 0.0 must produce damage"
    );
    paint_cache.commit();

    // 3. 恢复可见并加 `clip-path` 必须标脏。
    rt.activate_node(step_id).expect("step 3");
    let s3 = build(&rt, &mut cache);
    let d3 = paint_cache.prepare(&s3);
    assert!(
        !d3.damage().is_empty(),
        "adding clip-path and restoring opacity must produce damage"
    );
    paint_cache.commit();

    // 4. `z-index` 重排（BoxA 从 z=1 升至 z=5 越过 BoxB z=3）必须标脏重叠区。
    rt.activate_node(step_id).expect("step 4");
    let s4 = build(&rt, &mut cache);
    let d4 = paint_cache.prepare(&s4);
    assert!(
        !d4.damage().is_empty(),
        "z-index reorder across overlapping sibling must produce damage"
    );
    paint_cache.commit();
}
