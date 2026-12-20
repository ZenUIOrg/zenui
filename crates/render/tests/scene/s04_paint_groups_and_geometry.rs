//! S04 场景级集成测试：CSS 2.2 Appendix E 层叠上下文与绘制组、变换/裁剪感知命中与命中链、
//! `clip-path` 与 `sr-only` UIA 契约、`pointer-events`/`visibility`/`opacity: 0` 语义、
//! 变换后 `position: fixed` 包含块、正侧滚动扩展、目标帧焦点显露与锚点、变换后 caret 与增量 damage。

use zenui::prelude::*;
use zenui::presentation::NodeId;
use zenui_render::{
    AnchorVisibility, FontAsset, InteractionPaths, PaintCache, Point, PointerEventsVal, Rect,
    Scene, SceneCache, SceneEnv, ScrollAxis, ScrollOffset, TextAssets, UserSelectVal, Viewport,
    accessibility,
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
    let build = |rt: &mut Runtime, cache: &mut SceneCache| {
        let update = rt.presentation_update().expect("presentation_update");
        Scene::build_cached_with_delta(
            update.snapshot(),
            update.delta(),
            vp(320.0, 180.0),
            &SceneEnv::default(),
            &InteractionPaths::default(),
            cache,
        )
        .expect("scene")
    };

    let s0 = build(&mut rt, &mut cache);
    paint_cache.prepare(&s0);
    paint_cache.commit();

    // 无变更重建必须零 damage。
    let s0_again = build(&mut rt, &mut cache);
    assert_eq!(s0_again.layout_stats().full_rebuilds(), 0);
    let stats_noop = paint_cache.prepare(&s0_again);
    assert!(
        stats_noop.damage().is_empty(),
        "unchanged scene must produce empty damage"
    );
    paint_cache.commit();

    let group_bounds = s0
        .node(rt.presentation().unwrap().find_label("Group").unwrap().id())
        .expect("Group")
        .visual_bounds();
    let box_a_bounds = s0
        .node(rt.presentation().unwrap().find_label("BoxA").unwrap().id())
        .expect("BoxA")
        .visual_bounds();
    let box_b_bounds = s0
        .node(rt.presentation().unwrap().find_label("BoxB").unwrap().id())
        .expect("BoxB")
        .visual_bounds();
    let overlap_ab = Rect::new(
        box_a_bounds.x.max(box_b_bounds.x),
        box_a_bounds.y.max(box_b_bounds.y),
        box_a_bounds.right().min(box_b_bounds.right()) - box_a_bounds.x.max(box_b_bounds.x),
        box_a_bounds.bottom().min(box_b_bounds.bottom()) - box_a_bounds.y.max(box_b_bounds.y),
    );
    assert!(overlap_ab.width > 0.0 && overlap_ab.height > 0.0);

    // 1. 组 `opacity: 1 -> 0.5` 必须产生局部增量 damage 并覆盖组区域。
    rt.activate_node(step_id).expect("step 1");
    let s1 = build(&mut rt, &mut cache);
    assert_eq!(s1.layout_stats().full_rebuilds(), 0);
    let d1 = paint_cache.prepare(&s1);
    assert!(!d1.damage().is_full(), "must be incremental partial damage");
    assert!(
        d1.damage().intersects(group_bounds),
        "group opacity 1.0 -> 0.5 must damage group bounds: {:?} vs {:?}",
        d1.damage(),
        group_bounds
    );
    paint_cache.commit();

    // 2. 组 `opacity: 0.5 -> 0` 必须产生局部增量 damage 并覆盖旧可见区域。
    rt.activate_node(step_id).expect("step 2");
    let s2 = build(&mut rt, &mut cache);
    assert_eq!(s2.layout_stats().full_rebuilds(), 0);
    let d2 = paint_cache.prepare(&s2);
    assert!(!d2.damage().is_full(), "must be incremental partial damage");
    assert!(
        d2.damage().intersects(group_bounds),
        "group opacity 0.5 -> 0.0 must damage old visible group bounds"
    );
    paint_cache.commit();

    // 3. 恢复可见并加 `clip-path` 必须产生局部增量 damage 并覆盖组区域。
    rt.activate_node(step_id).expect("step 3");
    let s3 = build(&mut rt, &mut cache);
    assert_eq!(s3.layout_stats().full_rebuilds(), 0);
    let d3 = paint_cache.prepare(&s3);
    assert!(!d3.damage().is_full(), "must be incremental partial damage");
    assert!(
        d3.damage().intersects(group_bounds),
        "adding clip-path and restoring opacity must damage group bounds"
    );
    paint_cache.commit();

    // 4. `z-index` 重排（BoxA 从 z=1 升至 z=5 越过 BoxB z=3）必须产生局部增量 damage 并覆盖重叠区。
    rt.activate_node(step_id).expect("step 4");
    let s4 = build(&mut rt, &mut cache);
    assert_eq!(s4.layout_stats().full_rebuilds(), 0);
    let d4 = paint_cache.prepare(&s4);
    assert!(!d4.damage().is_full(), "must be incremental partial damage");
    assert!(
        d4.damage().intersects(overlap_ab),
        "z-index reorder across overlapping sibling must damage overlap rect"
    );
    paint_cache.commit();
}

#[test]
fn s04_focus_reveal_maps_transformed_and_rotated_scroll_containers_locally() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 400px; height: 400px; position: relative">
                <view
                    aria:label="TranslatedScroller"
                    style="position: absolute; left: 0; top: 0; width: 200px; height: 100px; overflow-y: auto; transform: translateY(150px)"
                >
                    <view aria:label="AlreadyVisibleTop" style="width: 100px; height: 30px" />
                    <view style="width: 100px; height: 300px" />
                </view>
                <view
                    aria:label="RotatedScroller"
                    style="position: absolute; left: 100px; top: 100px; width: 100px; height: 100px; overflow-y: auto; transform: rotate(90deg)"
                >
                    <view style="width: 20px; height: 120px" />
                    <view aria:label="DeepRotatedChild" style="width: 20px; height: 20px" />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let top_id = snap.find_label("AlreadyVisibleTop").unwrap().id();
    let rot_s_id = snap.find_label("RotatedScroller").unwrap().id();
    let deep_id = snap.find_label("DeepRotatedChild").unwrap().id();

    let mut cache = tuffy_cache();
    let scene = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(400.0, 400.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    assert!(
        scene.scroll_offsets_to_reveal(top_id).is_empty(),
        "already visible child inside translateY(150px) scroller must not spuriously scroll: {:?}",
        scene.scroll_offsets_to_reveal(top_id)
    );
    assert_eq!(
        scene.scroll_offsets_to_reveal(deep_id),
        vec![(Some(rot_s_id), ScrollOffset::new(0, 40))],
        "child at local y=120..140 inside 100x100 rotate(90deg) scroller requires local scroll y=40"
    );
}

#[test]
fn s04_scrollbar_hit_policy_pseudo_foreground_opacity_pointer_events_and_exits() {
    #[component]
    fn ScrollbarPolicyApp() -> MountResult<MountPlan> {
        let open = signal(true);
        css! {
            .pseudo-scroller::after {
                content: "";
                position: absolute;
                left: 0;
                top: 0;
                width: 10px;
                height: 10px;
                z-index: 10;
            }
            .exit-ov {
                transition-property: opacity, transform;
                transition-duration: 100ms;
            }
        }
        view! {
            <view style="width: 400px; height: 320px; position: relative">
                <button
                    aria:label="CloseOverlay"
                    style="position: absolute; left: 260px; top: 240px; width: 80px; height: 28px"
                    on:click={move || open.set(false)}
                >"Close"</button>
                // 1. 非 SC 滚动容器带 `z-index: 10` 的 `::after` 伪元素：伪元素不得遮挡自身滚动条。
                <view
                    aria:label="PseudoScroller"
                    class="pseudo-scroller"
                    style="position: absolute; left: 0; top: 0; width: 100px; height: 100px; overflow-y: auto"
                >
                    <view style="height: 300px" />
                </view>
                // 2. 层叠上下文父级含 `z-index: -1` 滚动子容器：父级不得误遮挡负 z 子容器滚动条。
                <view style="position: absolute; left: 110px; top: 0; width: 120px; height: 100px; isolation: isolate">
                    "lbl"
                    <view
                        aria:label="NegScroller"
                        style="position: absolute; left: 0; top: 0; width: 100px; height: 100px; z-index: -1; overflow-y: auto"
                    >
                        <view style="height: 300px" />
                    </view>
                </view>
                // 3. `opacity: 0` 滚动容器的滚动条保持可命中（ADR-0077）。
                <view
                    aria:label="ZeroOpacityScroller"
                    style="position: absolute; left: 0; top: 110px; width: 100px; height: 100px; opacity: 0; overflow-y: auto"
                >
                    <view style="height: 300px" />
                </view>
                // 4. `pointer-events: none` 滚动容器的滚动条不可命中。
                <view
                    aria:label="NoPointerScroller"
                    style="position: absolute; left: 110px; top: 110px; width: 100px; height: 100px; pointer-events: none; overflow-y: auto"
                >
                    <view style="height: 300px" />
                </view>
                // 5. 关闭进入退出动画的 overlay 内滚动容器不得继续命中（放在右侧，不遮挡左侧容器）。
                <overlay
                    aria:label="ExitOverlay"
                    open={open}
                    frame="window"
                    class="exit-ov"
                    style="pointer-events: none"
                >
                    <view
                        aria:label="ExitScroller"
                        style="position: absolute; left: 260px; top: 0; width: 100px; height: 100px; pointer-events: auto; overflow-y: auto"
                    >
                        <view style="height: 300px" />
                    </view>
                </overlay>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <ScrollbarPolicyApp /> })
        .expect("mount");
    let snap0 = rt.presentation().expect("snap0");
    let pseudo_s = snap0.find_label("PseudoScroller").unwrap().id();
    let neg_s = snap0.find_label("NegScroller").unwrap().id();
    let zero_op_s = snap0.find_label("ZeroOpacityScroller").unwrap().id();
    let no_ptr_s = snap0.find_label("NoPointerScroller").unwrap().id();
    let exit_s = snap0.find_label("ExitScroller").unwrap().id();
    let close_btn = snap0.find_label("CloseOverlay").unwrap().id();

    let mut cache = tuffy_cache();
    let scene0 = Scene::build_cached_with_delta(
        &snap0,
        None,
        vp(400.0, 320.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene0");

    let hit_bar = |scene: &Scene, id: NodeId| {
        let el = scene.node(id).expect("el");
        let bar = scene
            .local_scrollbar(Some(id), ScrollAxis::Vertical)
            .expect("local scrollbar");
        let tr = bar.track();
        let pt = el.local_to_scene(Point::new(tr.x + tr.width * 0.5, tr.y + tr.height * 0.5));
        (pt, scene.scrollbar_at(pt))
    };

    assert_eq!(
        hit_bar(&scene0, pseudo_s).1.and_then(|b| b.container()),
        Some(pseudo_s),
        "::after pseudo-element must never occlude its scroll container scrollbar"
    );
    assert_eq!(
        hit_bar(&scene0, neg_s).1.and_then(|b| b.container()),
        Some(neg_s),
        "split SC root empty area must not occlude negative-z descendant scrollbar"
    );
    assert_eq!(
        hit_bar(&scene0, zero_op_s).1.and_then(|b| b.container()),
        Some(zero_op_s),
        "opacity: 0 scrollbar must stay hittable"
    );
    assert!(
        hit_bar(&scene0, no_ptr_s).1.is_none(),
        "pointer-events: none scrollbar must not be hittable"
    );
    let (exit_pt, exit_hit_open) = hit_bar(&scene0, exit_s);
    assert_eq!(
        exit_hit_open.and_then(|b| b.container()),
        Some(exit_s),
        "open overlay scrollbar must be hittable before closing"
    );

    // 关闭 overlay 并推进到退出动画中段：退出保留滚动条不得再命中或经 `local_scrollbar` 返回。
    rt.activate_node(close_btn).expect("close overlay");
    cache.advance(std::time::Duration::from_millis(30));
    let snap1 = rt.presentation().expect("snap1");
    let scene1 = Scene::build_cached_with_delta(
        &snap1,
        None,
        vp(400.0, 320.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene1");
    assert!(
        !scene1.exiting_overlay_roots().is_empty(),
        "overlay must be mid-exit"
    );
    assert!(
        scene1.scrollbar_at(exit_pt).is_none(),
        "exiting overlay scrollbar must not remain hittable"
    );
    assert!(
        scene1
            .local_scrollbar(Some(exit_s), ScrollAxis::Vertical)
            .is_none(),
        "local_scrollbar must not return exiting overlay scrollbars"
    );
}

#[test]
fn s04_stacking_root_foreground_hit_and_inflow_paint_order() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 300px; height: 220px; position: relative">
                <view
                    aria:label="ScWithNeg"
                    style="position: relative; z-index: 0; width: 200px; height: 100px"
                >
                    "ForegroundText"
                    <view
                        aria:label="NegOverlay"
                        style="position: absolute; left: 0; top: 0; width: 200px; height: 100px; z-index: -1"
                    />
                </view>
                <view
                    aria:label="ScWithInFlow"
                    style="position: relative; z-index: 0; width: 200px; height: 100px"
                >
                    "RootInlineText"
                    <view
                        aria:label="OverlapBlock"
                        style="margin-top: -24px; width: 200px; height: 40px; background-color: #ff0000"
                    />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let sc_neg = snap.find_label("ScWithNeg").unwrap().id();
    let neg_child = snap.find_label("NegOverlay").unwrap().id();
    let sc_flow = snap.find_label("ScWithInFlow").unwrap().id();
    let overlap_block = snap.find_label("OverlapBlock").unwrap().id();

    let mut cache = tuffy_cache();
    let scene = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(300.0, 220.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    // 点击落在 `ScWithNeg` 前景文本上命中 `ScWithNeg`，落在下方空白区则命中 `NegOverlay`。
    let sc_neg_rect = scene.node(sc_neg).unwrap().visual_bounds();
    assert_eq!(
        scene.hit_test(Point::new(sc_neg_rect.x + 12.0, sc_neg_rect.y + 8.0)),
        Some(sc_neg),
        "foreground text of stacking root must hit above z-index: -1 child"
    );
    assert_eq!(
        scene.hit_test(Point::new(sc_neg_rect.x + 170.0, sc_neg_rect.y + 80.0)),
        Some(neg_child),
        "empty backdrop area of stacking root must still let z-index: -1 child hit"
    );

    // 无负 z 子项但存在重叠流内块时，根前景文本依然在桶 4 位于流内块之上。
    let sc_flow_rect = scene.node(sc_flow).unwrap().visual_bounds();
    let block_rect = scene.node(overlap_block).unwrap().visual_bounds();
    assert_eq!(
        scene.hit_test(Point::new(sc_flow_rect.x + 12.0, sc_flow_rect.y + 8.0)),
        Some(sc_flow),
        "root inline text must paint and hit above overlapping in-flow block"
    );
    assert_eq!(
        scene.hit_test(Point::new(block_rect.x + 170.0, block_rect.bottom() - 4.0)),
        Some(overlap_block),
        "non-text portion of overlapping in-flow block must still hit the block"
    );
}

#[test]
fn s04_caret_visual_bounds_respects_self_overflow_clip() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 600px; height: 100px; padding-left: 200px; padding-top: 16px">
                <text-input
                    aria:label="ScrollInput"
                    value="ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
                    style="width: 80px; height: 28px; overflow-x: auto; padding: 4px"
                />
            </view>
        }
    })
    .expect("mount");

    let input_id = rt
        .presentation()
        .unwrap()
        .find_label("ScrollInput")
        .unwrap()
        .id();
    rt.focus_node(input_id).expect("focus input");
    rt.set_selection_node(input_id, 0, 0).expect("caret at 0");
    let snap = rt.presentation().expect("snap");

    let mut cache = tuffy_cache();
    let scene_unscrolled = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(600.0, 100.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("unscrolled");
    assert!(
        scene_unscrolled.caret_visual_bounds(input_id).is_some(),
        "caret at index 0 must be visible before scrolling"
    );
    assert!(
        scene_unscrolled
            .caret_visual_bounds_at(input_id, 0)
            .is_some(),
        "caret_visual_bounds_at(0) must be visible before scrolling"
    );

    let env_scrolled =
        SceneEnv::default().with_scroll_offsets([(input_id, ScrollOffset::new(120, 0))]);
    let scene_scrolled = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(600.0, 100.0),
        &env_scrolled,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scrolled");
    let raw_caret = scene_scrolled
        .caret(input_id)
        .expect("raw caret geometry still exists while focused");
    assert!(
        raw_caret.x > 0.0 && raw_caret.right() < 200.0,
        "scrolled caret must remain strictly inside viewport [0, 600] yet left of input box at x=200 so viewport clip alone cannot hide it: {raw_caret:?}"
    );
    assert!(
        scene_scrolled.caret_visual_bounds(input_id).is_none(),
        "caret scrolled left outside input's own overflow box must return None"
    );
    assert!(
        scene_scrolled.caret_visual_bounds_at(input_id, 0).is_none(),
        "caret_visual_bounds_at(0) scrolled outside own overflow box must return None"
    );
}

#[test]
fn s04_window_root_scroll_extent_includes_positive_transformed_overflow() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 400px">
                <view style="height: 220px" />
                <view aria:label="ShiftedBottom" style="height: 50px; transform: translateY(100px)" />
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let shifted_id = snap.find_label("ShiftedBottom").unwrap().id();
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(400.0, 200.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    assert!(
        scene.content_extent().height >= 370.0,
        "root content_extent must include positive translateY overflow, got {}",
        scene.content_extent().height
    );
    assert!(
        scene.max_scroll_offset() >= 170,
        "root max_scroll_offset must reach transformed bottom, got {}",
        scene.max_scroll_offset()
    );
    assert_eq!(
        scene.scroll_offsets_to_reveal(shifted_id),
        vec![(None, ScrollOffset::new(0, 170))],
        "focus reveal at window root must reach transformed bottom child"
    );
}

#[test]
fn s04_nested_non_sc_scrollbars_outer_wins_shared_edge() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view aria:label="OuterNonSc" style="width: 200px; height: 100px; overflow-y: auto">
                <view aria:label="InnerNonSc" style="width: 200px; height: 200px; overflow-y: auto">
                    <view style="height: 400px" />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let outer_id = snap.find_label("OuterNonSc").unwrap().id();
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(300.0, 200.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let outer_bar = scene
        .local_scrollbar(Some(outer_id), ScrollAxis::Vertical)
        .expect("outer scrollbar");
    let tr = outer_bar.track();
    let shared_edge_pt = Point::new(tr.x + tr.width * 0.5, tr.y + tr.height * 0.5);
    assert_eq!(
        scene
            .scrollbar_at(shared_edge_pt)
            .and_then(|b| b.container()),
        Some(outer_id),
        "outer nested non-SC container scrollbar must paint and hit above inner scrollbar"
    );
}

#[test]
fn s04_exiting_slide_overlay_does_not_double_slide_transformed_pseudo() {
    #[component]
    fn SlidePseudoApp() -> MountResult<MountPlan> {
        let open = signal(true);
        css! {
            .slide-ov {
                transition-property: opacity, transform;
                transition-duration: 100ms;
            }
            .slide-panel::before {
                content: "";
                position: absolute;
                left: 80px;
                top: 0;
                width: 20px;
                height: 20px;
                transform: translateX(0px);
                background-color: #ff0000;
            }
        }
        view! {
            <view style="width: 450px; height: 180px">
                <button aria:label="CloseSlide" on:click={move || open.set(false)}>"Close"</button>
                <overlay
                    open={open}
                    frame="window"
                    class="slide-ov"
                    style="visibility: hidden"
                >
                    <view
                        slide-from="right"
                        class="slide-panel"
                        style="visibility: visible; position: absolute; left: 100px; top: 20px; width: 100px; height: 80px; background-color: #0000ff"
                    />
                </overlay>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <SlidePseudoApp /> }).expect("mount");
    let close_id = rt
        .presentation()
        .unwrap()
        .find_label("CloseSlide")
        .unwrap()
        .id();
    let mut cache = tuffy_cache();
    let mut paint_cache = PaintCache::new();

    let s0 = Scene::build_cached_with_delta(
        &rt.presentation().unwrap(),
        None,
        vp(450.0, 180.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s0");
    paint_cache.prepare(&s0);
    paint_cache.commit();

    rt.activate_node(close_id).expect("close");
    let snap_closed = rt.presentation().expect("snap_closed");
    cache.advance(std::time::Duration::from_millis(20));
    let s1 = Scene::build_cached_with_delta(
        &snap_closed,
        None,
        vp(450.0, 180.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s1");
    assert!(!s1.exiting_overlay_roots().is_empty());
    paint_cache.prepare(&s1);
    paint_cache.commit();

    // 同快照推进时钟 50ms（100ms 过渡中点，EASE(0.5) ≈ 0.802；增量刷新 `full_rebuilds == 0`），
    // 单次向右滑出时面板与 `::before` 右边缘约达 x=281（进入 260..300，远低于 310）；
    // 若 `::before` 被二次叠加滑出则会到达 x≈361，必然撞入 x=310..390。
    cache.advance(std::time::Duration::from_millis(50));
    let s2 = Scene::build_cached_with_delta(
        &snap_closed,
        None,
        vp(450.0, 180.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s2");
    assert_eq!(
        s2.layout_stats().full_rebuilds(),
        0,
        "mid-exit tick on same snapshot must stay on incremental layout path"
    );
    assert!(!s2.exiting_overlay_roots().is_empty());
    let stats = paint_cache.prepare(&s2);
    assert!(
        !stats.damage().is_full(),
        "mid-exit incremental tick must not fall back to full damage"
    );
    assert!(
        stats
            .damage()
            .intersects(Rect::new(260.0, 20.0, 40.0, 20.0)),
        "exiting slide-from panel must slide rightward into x=260..300 at t=50ms: {:?}",
        stats.damage()
    );
    assert!(
        !stats
            .damage()
            .intersects(Rect::new(310.0, 20.0, 80.0, 40.0)),
        "transformed ::before must not receive double slide-from translation past x=310: {:?}",
        stats.damage()
    );
}

#[test]
fn s04_damage_detects_lookalike_effect_group_reassignment() {
    #[component]
    fn LookalikeGroupApp() -> MountResult<MountPlan> {
        let merged = signal(false);
        css! {
            .half { opacity: 0.5; }
            .full { opacity: 1; }
        }
        let p_cls = memo(move || {
            if merged.get() {
                "half".to_owned()
            } else {
                "full".to_owned()
            }
        });
        let g_cls = memo(move || {
            if merged.get() {
                "full".to_owned()
            } else {
                "half".to_owned()
            }
        });
        view! {
            <view style="width: 200px; height: 140px; position: relative">
                <button aria:label="ToggleMerge" on:click={move || merged.set(!merged.get())}>"Toggle"</button>
                <view class={p_cls} style="visibility: hidden; position: absolute; left: 0; top: 0; width: 120px; height: 120px">
                    <view class={g_cls} style="visibility: hidden; position: absolute; left: 0; top: 0; width: 120px; height: 120px">
                        <view aria:label="ItemA" style="visibility: visible; position: absolute; left: 10px; top: 10px; width: 80px; height: 80px; background-color: #ff0000" />
                    </view>
                    <view class={g_cls} style="visibility: hidden; position: absolute; left: 0; top: 0; width: 120px; height: 120px">
                        <view aria:label="ItemB" style="visibility: visible; position: absolute; left: 10px; top: 10px; width: 80px; height: 80px; background-color: #0000ff" />
                    </view>
                </view>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <LookalikeGroupApp /> }).expect("mount");
    let u0 = rt.presentation_update().expect("u0");
    let toggle_id = u0.snapshot().find_label("ToggleMerge").unwrap().id();
    let mut cache = tuffy_cache();
    let mut paint_cache = PaintCache::new();

    let s0 = Scene::build_cached_with_delta(
        u0.snapshot(),
        u0.delta(),
        vp(200.0, 140.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s0");
    paint_cache.prepare(&s0);
    paint_cache.commit();

    rt.activate_node(toggle_id).expect("toggle merge");
    let u1 = rt.presentation_update().expect("u1");
    let s1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        vp(200.0, 140.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s1");
    assert_eq!(
        s1.layout_stats().full_rebuilds(),
        0,
        "lookalike group toggle must stay on incremental layout path"
    );
    let stats = paint_cache.prepare(&s1);
    assert!(
        !stats.damage().is_full(),
        "lookalike group toggle must emit partial incremental damage, not full fallback"
    );
    assert!(
        stats.damage().intersects(Rect::new(10.0, 10.0, 80.0, 80.0)),
        "moving items between lookalike opacity=0.5 groups must damage their overlap: {:?}",
        stats.damage()
    );
    assert!(
        !stats
            .damage()
            .intersects(Rect::new(140.0, 100.0, 50.0, 30.0)),
        "untouched corner must stay clean outside damaged overlap"
    );
}

#[test]
fn s04_transform_transition_to_none_retains_stacking_and_fixed_cb_until_settled() {
    #[component]
    fn TransformToNoneApp() -> MountResult<MountPlan> {
        let rotated = signal(true);
        css! {
            .host {
                position: absolute;
                left: 80px;
                top: 60px;
                width: 120px;
                height: 100px;
                transition-property: transform;
                transition-duration: 200ms;
            }
            .rot { transform: rotate(10deg); }
            .flat { transform: none; }
        }
        let host_cls = memo(move || {
            if rotated.get() {
                "host rot".to_owned()
            } else {
                "host flat".to_owned()
            }
        });
        view! {
            <view style="width: 320px; height: 240px; position: relative">
                <button aria:label="Flatten" on:click={move || rotated.set(false)}>"Flatten"</button>
                <view aria:label="TransHost" class={host_cls}>
                    <view
                        aria:label="FixedInside"
                        style="position: fixed; left: 10px; top: 10px; width: 30px; height: 20px"
                    />
                    <view
                        aria:label="NegInside"
                        style="position: absolute; left: 0; top: 0; width: 20px; height: 20px; z-index: -1"
                    />
                </view>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <TransformToNoneApp /> })
        .expect("mount");
    let u0 = rt.presentation_update().expect("u0");
    let flatten_id = u0.snapshot().find_label("Flatten").unwrap().id();
    let host_id = u0.snapshot().find_label("TransHost").unwrap().id();
    let fixed_id = u0.snapshot().find_label("FixedInside").unwrap().id();
    let neg_id = u0.snapshot().find_label("NegInside").unwrap().id();
    let mut cache = tuffy_cache();

    let s0 = Scene::build_cached_with_delta(
        u0.snapshot(),
        u0.delta(),
        vp(320.0, 240.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s0");
    assert_eq!(s0.node(fixed_id).unwrap().rect().x, 90.0);
    assert_eq!(s0.node(fixed_id).unwrap().rect().y, 70.0);
    assert_eq!(paint_order(&s0, &[host_id, neg_id]), vec![host_id, neg_id]);

    // 切到 `transform: none`：增量路径上过渡进行中（0ms 与 100ms）必须保持包含块与层叠上下文。
    rt.activate_node(flatten_id).expect("flatten");
    let u1 = rt.presentation_update().expect("u1");
    let s_start = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        vp(320.0, 240.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s_start");
    assert_eq!(s_start.layout_stats().full_rebuilds(), 0);
    assert!(
        s_start.is_animating(),
        "transform transition must be running"
    );
    assert_eq!(
        s_start.node(fixed_id).unwrap().rect().x,
        90.0,
        "fixed child must remain anchored to transitioning host at t=0ms"
    );
    assert_eq!(
        paint_order(&s_start, &[host_id, neg_id]),
        vec![host_id, neg_id],
        "host must keep stacking context while transform transition is running"
    );

    cache.advance(std::time::Duration::from_millis(100));
    let s_mid = Scene::build_cached_with_delta(
        u1.snapshot(),
        None,
        vp(320.0, 240.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s_mid");
    assert_eq!(s_mid.layout_stats().full_rebuilds(), 0);
    assert!(s_mid.is_animating(), "still animating at 100ms");
    assert_eq!(
        s_mid.node(fixed_id).unwrap().rect().x,
        90.0,
        "fixed child must remain anchored to host mid-transition"
    );
    assert_eq!(
        paint_order(&s_mid, &[host_id, neg_id]),
        vec![host_id, neg_id]
    );

    // 推进至落稳（250ms）：增量刷新在过渡结束后释放 `position: fixed` 包含块与层叠上下文。
    cache.advance(std::time::Duration::from_millis(150));
    let s_done = Scene::build_cached_with_delta(
        u1.snapshot(),
        None,
        vp(320.0, 240.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s_done");
    assert_eq!(s_done.layout_stats().full_rebuilds(), 0);
    assert!(!s_done.is_animating(), "transition must settle by 250ms");
    assert_eq!(
        s_done.node(fixed_id).unwrap().rect().x,
        10.0,
        "fixed child must return to viewport ICB after transition settles"
    );
    assert_eq!(s_done.node(fixed_id).unwrap().rect().y, 10.0);
    assert_eq!(
        paint_order(&s_done, &[host_id, neg_id]),
        vec![neg_id, host_id],
        "negative-z child escapes host once transform settles to none"
    );
}

#[test]
fn s04_transformed_overlay_establishes_fixed_cb_and_scroll_extent() {
    #[component]
    fn TransformedOverlayFixedApp() -> MountResult<MountPlan> {
        let anchor_tx = element_ref();
        let anchor_plain = element_ref();
        view! {
            <view style="width: 600px; height: 400px; position: relative">
                <button
                    ref={anchor_tx}
                    aria:label="AnchorTx"
                    style="position: absolute; left: 40px; top: 20px; width: 80px; height: 24px"
                >"Tx"</button>
                <button
                    ref={anchor_plain}
                    aria:label="AnchorPlain"
                    style="position: absolute; left: 320px; top: 20px; width: 80px; height: 24px"
                >"Plain"</button>
                <overlay
                    open={true}
                    anchor={anchor_tx}
                    anchor-facts="none"
                    side="bottom"
                    align="start"
                    collision="none"
                    aria:label="TxOverlay"
                    style="width: 200px; height: 150px; transform: translateX(30px); overflow-y: auto"
                >
                    <view
                        aria:label="TxFixedCorner"
                        style="position: fixed; right: 10px; bottom: 10px; width: 40px; height: 20px; background-color: #ff0000"
                    />
                    <view
                        aria:label="TxFixedOverflow"
                        style="position: fixed; left: 0px; top: 200px; width: 40px; height: 50px; background-color: #00ff00"
                    />
                    <view style="position: absolute; left: 0px; top: 0px; width: 100px; height: 60px">
                        <view
                            aria:label="TxFixedInsideAbs"
                            style="position: fixed; right: 5px; bottom: 5px; width: 20px; height: 10px; background-color: #0000ff"
                        />
                    </view>
                </overlay>
                <overlay
                    open={true}
                    anchor={anchor_plain}
                    anchor-facts="none"
                    side="bottom"
                    align="start"
                    collision="none"
                    aria:label="PlainOverlay"
                    style="width: 200px; height: 150px; overflow-y: auto"
                >
                    <view
                        aria:label="PlainFixed"
                        style="position: fixed; left: 10px; top: 260px; width: 40px; height: 50px; background-color: #ffff00"
                    />
                </overlay>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <TransformedOverlayFixedApp /> })
        .expect("mount");
    let snap = rt.presentation().expect("snap");
    let tx_ov_id = snap.find_label("TxOverlay").unwrap().id();
    let tx_corner_id = snap.find_label("TxFixedCorner").unwrap().id();
    let tx_nested_id = snap.find_label("TxFixedInsideAbs").unwrap().id();
    let plain_ov_id = snap.find_label("PlainOverlay").unwrap().id();
    let plain_fixed_id = snap.find_label("PlainFixed").unwrap().id();

    let mut cache = tuffy_cache();
    let scene = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(600.0, 400.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let tx_ov = scene.node(tx_ov_id).unwrap();
    let ov_rect = tx_ov.rect();
    assert_eq!(ov_rect.width, 200.0);
    assert_eq!(ov_rect.height, 150.0);
    assert_eq!(
        tx_ov.uia_bounds(),
        Rect::new(ov_rect.x + 30.0, ov_rect.y, 200.0, 150.0),
        "transformed overlay itself must not be truncated by its pre-transform placement rect"
    );
    assert_eq!(
        scene.hit_test(Point::new(ov_rect.x + 210.0, ov_rect.y + 40.0)),
        Some(tx_ov_id),
        "transformed overlay right edge past pre-transform rect must remain hittable"
    );

    let corner = scene.node(tx_corner_id).unwrap();
    assert_eq!(
        corner.rect(),
        Rect::new(ov_rect.x + 150.0, ov_rect.y + 120.0, 40.0, 20.0),
        "position: fixed inside transformed overlay must anchor to overlay box, not viewport"
    );
    assert_eq!(
        corner.visual_bounds(),
        Rect::new(ov_rect.x + 180.0, ov_rect.y + 120.0, 40.0, 20.0),
        "position: fixed inside transformed overlay must inherit overlay transform"
    );
    assert_eq!(
        corner.uia_bounds(),
        Rect::new(ov_rect.x + 180.0, ov_rect.y + 120.0, 40.0, 20.0),
        "fixed-CB child inside transformed overlay must keep full UIA width"
    );
    assert_eq!(
        scene.hit_test(Point::new(ov_rect.x + 210.0, ov_rect.y + 125.0)),
        Some(tx_corner_id),
        "right half of fixed-CB child past pre-transform overlay rect must remain hittable"
    );

    let nested = scene.node(tx_nested_id).unwrap();
    assert_eq!(
        nested.rect(),
        Rect::new(ov_rect.x + 175.0, ov_rect.y + 135.0, 20.0, 10.0),
        "position: fixed inside position: absolute inside transformed overlay must not leak to viewport ICB"
    );
    assert_eq!(
        nested.uia_bounds(),
        Rect::new(ov_rect.x + 205.0, ov_rect.y + 135.0, 20.0, 10.0),
        "nested fixed-in-absolute child past pre-transform overlay rect must not be culled from UIA"
    );
    assert_eq!(
        scene.hit_test(Point::new(ov_rect.x + 210.0, ov_rect.y + 142.0)),
        Some(tx_nested_id),
        "nested fixed-in-absolute child past pre-transform overlay rect must remain hittable"
    );

    let tx_scroll = scene
        .scroll_container(Some(tx_ov_id))
        .expect("transformed overlay scroll container");
    assert!(
        tx_scroll.content_height() >= 250.0 && tx_scroll.max_offset().y() >= 100,
        "transformed overlay scroll extent must include its fixed-CB children: content_h={}, max_y={}",
        tx_scroll.content_height(),
        tx_scroll.max_offset().y()
    );
    let tx_bar = scene
        .local_scrollbar(Some(tx_ov_id), ScrollAxis::Vertical)
        .expect("transformed overlay inline scrollbar must not be culled by pre-transform clip");
    let tx_bar_pt = Point::new(
        ov_rect.x + 30.0 + tx_bar.track().x + tx_bar.track().width * 0.5,
        ov_rect.y + 40.0,
    );
    assert_eq!(
        scene.scrollbar_at(tx_bar_pt).and_then(|b| b.container()),
        Some(tx_ov_id),
        "transformed overlay inline scrollbar must be hittable at its transformed scene coordinates"
    );

    let plain_fixed = scene.node(plain_fixed_id).unwrap();
    assert_eq!(
        plain_fixed.rect(),
        Rect::new(10.0, 260.0, 40.0, 50.0),
        "untransformed overlay must still let position: fixed anchor to viewport ICB"
    );
    let plain_scroll = scene
        .scroll_container(Some(plain_ov_id))
        .expect("untransformed overlay scroll container");
    assert_eq!(
        plain_scroll.max_offset().y(),
        0,
        "viewport-fixed child must not expand untransformed overlay scroll extent"
    );
}

#[test]
fn s04_promoted_overlay_preserves_ancestor_clip_path_for_abs_descendant() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 240px; height: 160px">
                <view style="width: 240px; height: 160px; clip-path: inset(0px 140px 0px 0px)">
                    <view aria:label="PromotedRoot" style="width: 240px; height: 160px">
                        <view
                            aria:label="ClippedAbs"
                            style="position: absolute; left: 120px; top: 20px; width: 60px; height: 60px; background-color: #ff0000"
                        />
                        <view
                            aria:label="VisibleAbs"
                            style="position: absolute; left: 20px; top: 20px; width: 60px; height: 60px; background-color: #00ff00"
                        />
                    </view>
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let promoted_id = snap.find_label("PromotedRoot").unwrap().id();
    let clipped_id = snap.find_label("ClippedAbs").unwrap().id();
    let visible_id = snap.find_label("VisibleAbs").unwrap().id();

    let env = SceneEnv::default().with_overlay_roots([promoted_id]);
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(240.0, 160.0),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    assert_eq!(
        scene.hit_test(Point::new(40.0, 40.0)),
        Some(visible_id),
        "in-bounds absolute descendant inside promoted overlay must hit"
    );
    assert_ne!(
        scene.hit_test(Point::new(140.0, 40.0)),
        Some(clipped_id),
        "intermediate DOM ancestor clip-path must still clip absolute descendant inside promoted overlay"
    );
}

#[test]
fn s04_identity_transforms_legacy_and_css_establish_stacking_and_fixed_cb() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 360px; height: 240px; padding: 16px">
                <view aria:label="LegacyIdentityHost" class="scale-100 p-2">
                    <view
                        aria:label="LegacyIdentityFixed"
                        style="position: fixed; left: 10px; top: 10px; width: 20px; height: 20px"
                    />
                    <view
                        aria:label="LegacyIdentityNeg"
                        style="position: relative; z-index: -1; width: 20px; height: 20px"
                    />
                </view>
                <view
                    aria:label="MixedIdentityHost"
                    class="scale-100"
                    style="translate: none; margin-top: 12px; width: 100px; height: 40px"
                >
                    <view
                        aria:label="MixedIdentityFixed"
                        style="position: fixed; left: 10px; top: 10px; width: 20px; height: 20px"
                    />
                    <view
                        aria:label="MixedIdentityNeg"
                        style="position: relative; z-index: -1; width: 20px; height: 20px"
                    />
                </view>
                <view
                    aria:label="CssIdentityHost"
                    style="transform: scale(1); margin-top: 12px; width: 100px; height: 40px"
                >
                    <view
                        aria:label="CssIdentityFixed"
                        style="position: fixed; left: 10px; top: 10px; width: 20px; height: 20px"
                    />
                    <view
                        aria:label="CssIdentityNeg"
                        style="position: relative; z-index: -1; width: 20px; height: 20px"
                    />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(360.0, 240.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    for (host_label, fixed_label, neg_label) in [
        (
            "LegacyIdentityHost",
            "LegacyIdentityFixed",
            "LegacyIdentityNeg",
        ),
        (
            "MixedIdentityHost",
            "MixedIdentityFixed",
            "MixedIdentityNeg",
        ),
        ("CssIdentityHost", "CssIdentityFixed", "CssIdentityNeg"),
    ] {
        let host_id = snap.find_label(host_label).unwrap().id();
        let fixed_id = snap.find_label(fixed_label).unwrap().id();
        let neg_id = snap.find_label(neg_label).unwrap().id();

        let host_rect = scene.node(host_id).unwrap().rect();
        let fixed_rect = scene.node(fixed_id).unwrap().rect();
        assert_eq!(
            (fixed_rect.x, fixed_rect.y),
            (host_rect.x + 10.0, host_rect.y + 10.0),
            "{host_label} identity transform must still establish position: fixed containing block"
        );
        assert_eq!(
            paint_order(&scene, &[host_id, neg_id]),
            vec![host_id, neg_id],
            "{host_label} identity transform must trap negative z-index child in its stacking context"
        );
    }
}
