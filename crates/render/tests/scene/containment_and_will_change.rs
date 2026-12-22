//! `will-change`、`contain`（`size`/`inline-size`/`layout`/`paint`/`content`/`strict`）与 `all` 简写的场景集成测试。

use zenui::prelude::*;
use zenui_presentation::{PresentationSnapshot, SnapshotNode};
use zenui_render::{
    InteractionPaths, PaintCache, Point, Scene, SceneCache, SceneEnv, Viewport, planned_encode_ops,
};

fn build_scene(snapshot: &PresentationSnapshot, width: f32, height: f32) -> Scene {
    Scene::build_with(
        snapshot,
        Viewport::new(width, height, 1.0).expect("viewport"),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("scene")
}

fn id_of(snapshot: &PresentationSnapshot, label: &str) -> NodeId {
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .id()
}

fn path_to_root(snapshot: &PresentationSnapshot, target: NodeId) -> Vec<NodeId> {
    fn find(node: &SnapshotNode, target: NodeId, out: &mut Vec<NodeId>) -> bool {
        let SnapshotNode::Element(el) = node else {
            return false;
        };
        out.push(el.id());
        if el.id() == target || el.children().any(|child| find(child, target, out)) {
            return true;
        }
        out.pop();
        false
    }
    let mut out = Vec::new();
    if snapshot
        .roots()
        .iter()
        .any(|root| find(root, target, &mut out))
    {
        out.reverse();
        out
    } else {
        Vec::new()
    }
}

#[test]
fn will_change_selectively_establishes_fixed_cb_and_stacking_context() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 400px; height: 400px; padding-left: 50px; padding-top: 40px">
                <view aria:label="wc-transform" style="width: 100px; height: 40px; will-change: transform">
                    <view aria:label="fixed-in-transform" style="position: fixed; left: 5px; top: 6px; width: 20px; height: 20px" />
                </view>
                <view aria:label="wc-filter" style="width: 100px; height: 40px; will-change: filter">
                    <view aria:label="fixed-in-filter" style="position: fixed; left: 5px; top: 6px; width: 20px; height: 20px" />
                </view>
                <view aria:label="wc-contain" style="width: 100px; height: 40px; will-change: contain">
                    <view aria:label="fixed-in-contain" style="position: fixed; left: 5px; top: 6px; width: 20px; height: 20px" />
                </view>
                <view aria:label="wc-opacity" style="width: 100px; height: 40px; will-change: opacity; background: #202020">
                    <view aria:label="fixed-in-opacity" style="position: fixed; left: 5px; top: 6px; width: 20px; height: 20px" />
                    <view aria:label="neg-z-in-opacity" style="position: relative; z-index: -1; width: 30px; height: 30px; background: #ff0000" />
                </view>
                <view aria:label="wc-scroll" style="width: 100px; height: 40px; will-change: scroll-position">
                    <view aria:label="fixed-in-scroll" style="position: fixed; left: 5px; top: 6px; width: 20px; height: 20px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let scene = build_scene(&snap, 400.0, 400.0);

    // `will-change: transform | filter | contain` 为 `position: fixed` 建立包含块。
    for (host, child) in [
        ("wc-transform", "fixed-in-transform"),
        ("wc-filter", "fixed-in-filter"),
        ("wc-contain", "fixed-in-contain"),
    ] {
        let h = scene.node(id_of(&snap, host)).expect(host).rect();
        let c = scene.node(id_of(&snap, child)).expect(child).rect();
        assert!(
            (c.x - (h.x + 5.0)).abs() < 0.5 && (c.y - (h.y + 6.0)).abs() < 0.5,
            "`{host}` must trap fixed `{child}`: host={h:?}, child={c:?}"
        );
    }

    // `will-change: opacity` 与 `scroll-position` 不建立 `position: fixed` 包含块（固定子项留在视口 `(5, 6)`）。
    for child in ["fixed-in-opacity", "fixed-in-scroll"] {
        let c = scene.node(id_of(&snap, child)).expect(child).rect();
        assert!(
            (c.x - 5.0).abs() < 0.5 && (c.y - 6.0).abs() < 0.5,
            "`{child}` must anchor to viewport ICB, got {c:?}"
        );
    }

    // `will-change: opacity` 创建层叠上下文：负 `z-index` 子项位于宿主背景之上，命中点仍命中该子项。
    let neg_id = id_of(&snap, "neg-z-in-opacity");
    let neg_r = scene.node(neg_id).expect("neg").rect();
    assert_eq!(
        scene.hit_test(Point::new(neg_r.x + 10.0, neg_r.y + 10.0)),
        Some(neg_id),
        "will-change: opacity must trap negative z-index child above its own background"
    );
}

#[test]
fn will_change_opacity_enables_tier1b_across_one_while_plain_element_falls_back() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex flex-col p-[8px] gap-[4px]">
                <view
                    aria:label="hinted"
                    class="w-[80px] h-[24px] bg-[#1040c0] opacity-100 hover:opacity-50"
                    style="will-change: opacity"
                >
                    <text>"Hinted"</text>
                </view>
                <view
                    aria:label="plain"
                    class="w-[80px] h-[24px] bg-[#108040] opacity-100 hover:opacity-50"
                >
                    <text>"Plain"</text>
                </view>
                <view class="w-[60px] h-[12px] bg-[#303030]" />
                <view class="w-[60px] h-[12px] bg-[#303030]" />
                <view class="w-[60px] h-[12px] bg-[#303030]" />
                <view class="w-[60px] h-[12px] bg-[#303030]" />
                <view class="w-[60px] h-[12px] bg-[#303030]" />
                <view class="w-[60px] h-[12px] bg-[#303030]" />
                <view class="w-[60px] h-[12px] bg-[#303030]" />
                <view class="w-[60px] h-[12px] bg-[#303030]" />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let hinted = id_of(&snap, "hinted");
    let plain = id_of(&snap, "plain");
    let viewport = Viewport::new(300.0, 300.0, 1.0).expect("viewport");
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();

    let s0 = Scene::build_cached(
        &snap,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s0");
    let base_a11y = s0.a11y_generation();
    let total_nodes = s0.elements().len() as u64;
    let _ = paint.prepare(&s0);
    paint.commit();

    // `will-change: opacity` 节点从 `1.0 -> 0.5` 走 Tier 1B 增量发射（零全量重建）。
    let hover_hinted_env = SceneEnv::default().with_hovered(Some(hinted));
    let hover_hinted_paths = InteractionPaths::new(path_to_root(&snap, hinted), vec![], vec![], 1);
    let s1 = Scene::build_cached(
        &snap,
        viewport,
        &hover_hinted_env,
        &hover_hinted_paths,
        &mut cache,
    )
    .expect("s1");
    let p1 = paint.prepare(&s1);
    let (_ops1, partial1) = planned_encode_ops(&s1, &paint, 1.0);
    paint.commit();
    assert!((s1.node(hinted).unwrap().resolved_style().opacity() - 0.5).abs() < 1e-3);
    assert_eq!(s1.layout_stats().full_rebuilds(), 0);
    assert!(
        s1.layout_stats().nodes_emitted() <= 4,
        "will-change: opacity 1.0->0.5 must stay Tier 1B, emitted={}",
        s1.layout_stats().nodes_emitted()
    );
    assert!(
        p1.records_compared() <= 4 && partial1,
        "expected O(K) incremental diff + partial encode, compared={}, partial={partial1}",
        p1.records_compared()
    );
    assert_eq!(s1.a11y_generation(), base_a11y);

    // 再从 `0.5 -> 1.0` 仍保持 Tier 1B 增量发射。
    let s2 = Scene::build_cached(
        &snap,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s2");
    let p2 = paint.prepare(&s2);
    let (_ops2, partial2) = planned_encode_ops(&s2, &paint, 1.0);
    paint.commit();
    assert!((s2.node(hinted).unwrap().resolved_style().opacity() - 1.0).abs() < 1e-3);
    assert_eq!(s2.layout_stats().full_rebuilds(), 0);
    assert!(
        s2.layout_stats().nodes_emitted() <= 4 && p2.records_compared() <= 4 && partial2,
        "will-change: opacity 0.5->1.0 must stay Tier 1B: emitted={}, compared={}, partial={partial2}",
        s2.layout_stats().nodes_emitted(),
        p2.records_compared()
    );

    // 对照组：未声明 `will-change: opacity` 的普通节点在 `1.0 -> 0.5` 时必须安全回退全量发射。
    let hover_plain_env = SceneEnv::default().with_hovered(Some(plain));
    let hover_plain_paths = InteractionPaths::new(path_to_root(&snap, plain), vec![], vec![], 2);
    let s3 = Scene::build_cached(
        &snap,
        viewport,
        &hover_plain_env,
        &hover_plain_paths,
        &mut cache,
    )
    .expect("s3");
    assert!((s3.node(plain).unwrap().resolved_style().opacity() - 0.5).abs() < 1e-3);
    assert_eq!(
        s3.layout_stats().nodes_emitted(),
        total_nodes,
        "plain element 1.0->0.5 without will-change: opacity must fall back to full emit"
    );
}

#[test]
fn contain_layout_establishes_fixed_cb_bfc_stacking_and_baseline_suppression_without_clipping() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 400px; height: 400px; padding-left: 30px; padding-top: 20px">
                // 1. 独立 BFC：阻止子元素顶边距与父盒外边距塌陷（对比无 contain 的块容器）。
                <view style="display: block; background: #222">
                    <view aria:label="bfc-layout" style="display: block; contain: layout; background: #333">
                        <view aria:label="bfc-layout-child" style="margin-top: 24px; width: 40px; height: 20px" />
                    </view>
                </view>
                <view style="display: block; background: #222">
                    <view aria:label="bfc-plain" style="display: block; background: #333">
                        <view aria:label="bfc-plain-child" style="margin-top: 24px; width: 40px; height: 20px" />
                    </view>
                </view>

                // 2. 固定定位包含块、层叠上下文且不裁剪溢出子项。
                <view aria:label="layout-host" style="width: 80px; height: 40px; contain: layout; background: #102030">
                    <view aria:label="layout-fixed" style="position: fixed; left: 7px; top: 9px; width: 16px; height: 16px" />
                    <view aria:label="layout-neg" style="position: relative; z-index: -1; width: 24px; height: 24px" />
                    <view aria:label="layout-overflow" style="position: absolute; left: 110px; top: 5px; width: 30px; height: 20px" />
                </view>

                // 3. 基线抑制：`align-items: baseline` 下 `contain: layout` 盒按底边距对齐（无内部基线），
                //    对照组普通盒按内部文字基线对齐，两者 y 坐标存在明显偏移。
                <view style="display: flex; align-items: baseline; gap: 10px; margin-top: 10px">
                    <view aria:label="base-ref" style="height: 60px; padding-top: 30px">
                        <text style="font-size: 16px">"Ref"</text>
                    </view>
                    <view aria:label="base-normal" style="height: 60px">
                        <text style="font-size: 16px">"Norm"</text>
                    </view>
                    <view aria:label="base-contained" style="height: 60px; contain: layout">
                        <text style="font-size: 16px">"Cont"</text>
                    </view>
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let scene = build_scene(&snap, 400.0, 400.0);

    // BFC：contain: layout 内部子元素的 margin-top 留在自身盒内（高度 44px），对照组发生塌陷（高度 20px）。
    let bfc_l = scene.node(id_of(&snap, "bfc-layout")).unwrap().rect();
    let bfc_lc = scene.node(id_of(&snap, "bfc-layout-child")).unwrap().rect();
    let bfc_p = scene.node(id_of(&snap, "bfc-plain")).unwrap().rect();
    assert!(
        (bfc_lc.y - (bfc_l.y + 24.0)).abs() < 0.5,
        "contain: layout must not collapse child margin-top: host={bfc_l:?}, child={bfc_lc:?}"
    );
    assert!(
        (bfc_l.height - 44.0).abs() < 0.5,
        "contain: layout height must include child margin: {bfc_l:?}"
    );
    assert!(
        (bfc_p.height - 20.0).abs() < 0.5,
        "plain block control must collapse child margin: {bfc_p:?}"
    );

    // 固定定位包含块。
    let lh = scene.node(id_of(&snap, "layout-host")).unwrap().rect();
    let lf = scene.node(id_of(&snap, "layout-fixed")).unwrap().rect();
    assert!((lf.x - (lh.x + 7.0)).abs() < 0.5 && (lf.y - (lh.y + 9.0)).abs() < 0.5);

    // 层叠上下文（捕获负 z-index 位于宿主背景之上、普通/fixed 子项之下）且不裁剪溢出子项。
    let ln = id_of(&snap, "layout-neg");
    let lf_id = id_of(&snap, "layout-fixed");
    let ln_r = scene.node(ln).unwrap().rect();
    assert_eq!(
        scene.hit_test(Point::new(ln_r.x + 2.0, ln_r.y + 2.0)),
        Some(ln),
        "negative z-index child must paint above contain: layout host background"
    );
    assert_eq!(
        scene.hit_test(Point::new(ln_r.x + 12.0, ln_r.y + 12.0)),
        Some(lf_id),
        "z=0 fixed child trapped in contain: layout must paint above negative z-index sibling"
    );
    let lo = id_of(&snap, "layout-overflow");
    let lo_r = scene.node(lo).unwrap().rect();
    assert_eq!(
        scene.hit_test(Point::new(lo_r.x + 10.0, lo_r.y + 10.0)),
        Some(lo),
        "contain: layout must not clip overflowing descendants"
    );

    // 基线抑制：普通盒按文字基线下沉对齐 `base-ref`（y > base_ref.y），`contain: layout` 盒无基线按底边对齐（y < base_normal.y）。
    let y_norm = scene.node(id_of(&snap, "base-normal")).unwrap().rect().y;
    let y_cont = scene.node(id_of(&snap, "base-contained")).unwrap().rect().y;
    assert!(
        (y_norm - y_cont).abs() > 5.0,
        "contain: layout must suppress baseline alignment vs normal control: norm={y_norm}, cont={y_cont}"
    );
}

#[test]
fn contain_paint_clips_hit_test_and_overflow_without_creating_scroll_container() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view aria:label="outer-scroller" style="width: 240px; height: 200px; overflow-y: auto">
                <view
                    aria:label="paint-box"
                    class="contain-layout contain-paint"
                    style="width: 100px; height: 80px; margin-left: 20px; margin-top: 20px; background: #203040"
                >
                    <view aria:label="inside-overflow" style="width: 180px; height: 400px" />
                    <view aria:label="paint-fixed" style="position: fixed; left: 10px; top: 10px; width: 150px; height: 30px" />
                </view>
                <view
                    aria:label="paint-scrollable"
                    style="width: 100px; height: 60px; contain: paint; overflow-y: auto"
                >
                    <view style="width: 80px; height: 240px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let scene = build_scene(&snap, 240.0, 200.0);

    let outer = id_of(&snap, "outer-scroller");
    let paint_box = id_of(&snap, "paint-box");
    let paint_scrollable = id_of(&snap, "paint-scrollable");
    let fixed = id_of(&snap, "paint-fixed");

    // `contain: paint`（默认 `overflow: visible`）绝不创建滚动容器；叠加 `overflow-y: auto` 时保留滚动容器。
    let scroll_ids: Vec<NodeId> = scene
        .scroll_containers()
        .iter()
        .filter_map(|c| c.node())
        .collect();
    assert!(
        !scroll_ids.contains(&paint_box),
        "contain: paint with overflow: visible must not create a ScrollContainer"
    );
    assert!(
        scroll_ids.contains(&paint_scrollable),
        "contain: paint + overflow-y: auto must remain scrollable"
    );

    // 外层滚动容器的内容高度不被 `paint-box` 内部 400px 溢出子项撑大。
    let outer_c = scene
        .scroll_containers()
        .iter()
        .find(|c| c.node() == Some(outer))
        .expect("outer scroller");
    assert!(
        outer_c.content_height() < 220.0,
        "contain: paint must clip descendant scrollable overflow from outer scroll container: {}",
        outer_c.content_height()
    );

    // `contain: paint` 捕获 `position: fixed` 子项，并在自身内边距盒边界裁剪命中。
    let pb_r = scene.node(paint_box).unwrap().rect();
    let fx_r = scene.node(fixed).unwrap().rect();
    assert!((fx_r.x - (pb_r.x + 10.0)).abs() < 0.5 && (fx_r.y - (pb_r.y + 10.0)).abs() < 0.5);
    assert_eq!(
        scene.hit_test(Point::new(pb_r.x + 20.0, pb_r.y + 20.0)),
        Some(fixed),
        "fixed child inside contain: paint padding box must hit"
    );
    assert_ne!(
        scene.hit_test(Point::new(pb_r.right() + 20.0, pb_r.y + 20.0)),
        Some(fixed),
        "overflowing portion of fixed child outside contain: paint must be clipped from hit-test"
    );
}

#[test]
fn contain_size_and_inline_size_govern_intrinsic_sizing_and_reactive_toggle() {
    let mut app = Runtime::new();
    app.mount(|| {
        let size_on = signal(true);
        view! {
            <view style="width: 300px; height: 600px; display: flex; flex-direction: column; align-items: flex-start; gap: 4px">
                <button aria:label="toggle" on:click={move || size_on.set(!size_on.get())}>"Toggle"</button>

                // 1. `contain: size` 双轴忽略子项固有尺寸，同时保留自身 padding 并正常布局子项。
                <view
                    aria:label="size-box"
                    class={move || if size_on.get() { "contain-size".to_owned() } else { "contain-none".to_owned() }}
                    style="padding: 10px"
                >
                    <view aria:label="size-child" style="width: 160px; height: 90px" />
                </view>

                // 2. `contain: size` 上的百分比内边距按父级尺寸解析（`300px * 10% = 30px` -> 盒 `60x60`）。
                <view aria:label="size-pct-pad" style="contain: size; padding: 10%">
                    <view style="width: 200px; height: 200px" />
                </view>

                // 3. `contain: size` 网格仅保留显式轨道，不被隐式第 3 列子项撑大。
                <view
                    aria:label="size-grid"
                    style="display: grid; contain: size; grid-template-columns: 60px 80px; grid-template-rows: 30px"
                >
                    <view style="grid-column: 3; width: 100px; height: 100px" />
                </view>

                // 4. `contain: size` + 明确 `width` + `aspect-ratio: 2 / 1` -> `100x50`。
                <view aria:label="size-ratio" style="contain: size; width: 100px; aspect-ratio: 2 / 1">
                    <view style="width: 100px; height: 200px" />
                </view>

                // 5. `contain: inline-size`：行内轴忽略子项宽度（16px padding），块轴仍随子项自适应（40 + 16 = 56px）。
                <view aria:label="inline-box" style="contain: inline-size; padding: 8px">
                    <view style="width: 200px; height: 40px" />
                </view>

                // 6. `contain: inline-size` + `aspect-ratio: 2 / 1`：
                //    - `height: auto` 不把子项尺寸反推至行内宽度（保持 0，对比无 contain 对照组 200x100）；
                //    - 显式 `height: 40px` 仍经 `aspect-ratio` 推导行内宽度 `80px`（忽略 300px 子项）。
                <view aria:label="inline-ratio-auto" style="contain: inline-size; aspect-ratio: 2 / 1">
                    <view style="width: 200px; height: 70px" />
                </view>
                <view aria:label="inline-ratio-explicit-h" style="contain: inline-size; height: 40px; aspect-ratio: 2 / 1">
                    <view style="width: 300px; height: 40px" />
                </view>

                // 7. Flex 行中 `flex: 1; contain: inline-size` 的自动最小宽度为 0，可收缩到 120px。
                <view style="display: flex; width: 120px">
                    <view aria:label="inline-flex-item" style="flex: 1; contain: inline-size">
                        <view style="width: 400px; height: 20px" />
                    </view>
                </view>

                // 8. `<text>` 在 `contain: size` 下双轴归零，在块流 `contain: inline-size` 下折行自适应高度。
                <text aria:label="text-size" style="contain: size; font-size: 16px">"Hello contained world"</text>
                <view style="display: block; width: 100px">
                    <text aria:label="text-inline" style="display: block; contain: inline-size; font-size: 16px">
                        "Long text that wraps across multiple lines inside one hundred pixels"
                    </text>
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap1 = app.presentation().expect("snap1");
    let viewport = Viewport::new(300.0, 600.0, 1.0).expect("vp");
    let mut cache = SceneCache::new();
    let s1 = Scene::build_cached(
        &snap1,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s1");

    let sb = s1.node(id_of(&snap1, "size-box")).unwrap().rect();
    let sc = s1.node(id_of(&snap1, "size-child")).unwrap().rect();
    assert!(
        (sb.width - 20.0).abs() < 0.5 && (sb.height - 20.0).abs() < 0.5,
        "size-box={sb:?}"
    );
    assert!(
        (sc.width - 160.0).abs() < 0.5 && (sc.height - 90.0).abs() < 0.5,
        "size-child must still lay out inside: {sc:?}"
    );

    let sp = s1.node(id_of(&snap1, "size-pct-pad")).unwrap().rect();
    assert!(
        (sp.width - 60.0).abs() < 0.5 && (sp.height - 60.0).abs() < 0.5,
        "percent padding must resolve against parent 300px: {sp:?}"
    );

    let sg = s1.node(id_of(&snap1, "size-grid")).unwrap().rect();
    assert!(
        (sg.width - 140.0).abs() < 0.5 && (sg.height - 30.0).abs() < 0.5,
        "size-grid={sg:?}"
    );

    let sr = s1.node(id_of(&snap1, "size-ratio")).unwrap().rect();
    assert!(
        (sr.width - 100.0).abs() < 0.5 && (sr.height - 50.0).abs() < 0.5,
        "size-ratio={sr:?}"
    );

    let ib = s1.node(id_of(&snap1, "inline-box")).unwrap().rect();
    assert!(
        (ib.width - 16.0).abs() < 0.5 && (ib.height - 56.0).abs() < 0.5,
        "inline-box={ib:?}"
    );

    let ir_auto = s1.node(id_of(&snap1, "inline-ratio-auto")).unwrap().rect();
    assert!(
        ir_auto.width.abs() < 0.5,
        "inline-ratio-auto must not transfer child size to inline width: {ir_auto:?}"
    );
    let ir_h = s1
        .node(id_of(&snap1, "inline-ratio-explicit-h"))
        .unwrap()
        .rect();
    assert!(
        (ir_h.width - 80.0).abs() < 0.5 && (ir_h.height - 40.0).abs() < 0.5,
        "inline-ratio with explicit height: 40px must transfer 2/1 -> 80x40 while ignoring 300px child: {ir_h:?}"
    );

    let ifi = s1.node(id_of(&snap1, "inline-flex-item")).unwrap().rect();
    assert!(
        (ifi.width - 120.0).abs() < 0.5,
        "inline-size flex item must shrink to 120px: {ifi:?}"
    );

    let ts = s1.node(id_of(&snap1, "text-size")).unwrap().rect();
    assert!(
        ts.width.abs() < 0.5 && ts.height.abs() < 0.5,
        "text-size={ts:?}"
    );

    let ti = s1.node(id_of(&snap1, "text-inline")).unwrap().rect();
    assert!(
        (ti.width - 100.0).abs() < 0.5 && ti.height > 40.0,
        "text-inline must wrap to 100px width and grow vertically: {ti:?}"
    );

    // 动态关闭 `contain: size -> none` 后，保留布局树正确标脏并恢复为 `180x110`。
    app.click_label("toggle").expect("toggle");
    let snap2 = app.presentation().expect("snap2");
    let s2 = Scene::build_cached(
        &snap2,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s2");
    let sb2 = s2.node(id_of(&snap2, "size-box")).unwrap().rect();
    assert!(
        (sb2.width - 180.0).abs() < 0.5 && (sb2.height - 110.0).abs() < 0.5,
        "toggling contain: size -> none must resize box to 180x110: {sb2:?}"
    );
}

#[test]
fn all_shorthand_resets_styles_while_preserving_direction_and_custom_vars_in_scene() {
    #[component]
    fn AllResetScene() -> MountResult<MountPlan> {
        css! {
            .parent {
                --accent-size: 64px;
                direction: rtl;
                cursor: pointer;
                color: rgb(200, 30, 40);
            }
            .reset-initial {
                padding: 25px;
                contain: strict;
                all: initial;
                display: block;
                cursor: default;
                width: var(--accent-size);
                height: 30px;
            }
            .reset-unset {
                padding: 25px;
                contain: size;
                all: unset;
                display: flex;
                width: var(--accent-size);
                height: 30px;
            }
        }
        view! {
            <view class="parent" style="width: 300px; height: 200px">
                <view aria:label="ri" class="reset-initial">
                    <view style="width: 20px; height: 20px" />
                </view>
                <view aria:label="ru" class="reset-unset">
                    <view style="width: 20px; height: 20px" />
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <AllResetScene /> }).expect("mount");
    let snap = app.presentation().expect("snapshot");
    let scene = build_scene(&snap, 300.0, 200.0);

    let ri = scene.node(id_of(&snap, "ri")).expect("ri");
    let ru = scene.node(id_of(&snap, "ru")).expect("ru");
    // `--accent-size` 与 `direction: rtl` 均未被 `all` 清除。
    assert!((ri.rect().width - 64.0).abs() < 0.5);
    assert!((ru.rect().width - 64.0).abs() < 0.5);
    assert_eq!(
        ri.resolved_style().direction(),
        zenui_render::Direction::Rtl
    );
    assert_eq!(
        ru.resolved_style().direction(),
        zenui_render::Direction::Rtl
    );
    assert_eq!(ri.cursor(), zenui_style::Cursor::Default);
    assert_eq!(ru.cursor(), zenui_style::Cursor::Pointer);
    assert!(ri.resolved_style().contain().is_none());
    assert!(ru.resolved_style().contain().is_none());
}

#[test]
fn will_change_position_traps_absolute_only_and_contain_size_suppresses_image_intrinsic_size() {
    let info = zenui_render::ImageInfo::new(100, 80)
        .expect("info")
        .with_alpha(zenui_render::ImageAlphaMode::Straight);
    let asset =
        zenui_render::ImageAsset::from_pixels(info, vec![255; 100 * 80 * 4]).expect("asset");
    let env =
        SceneEnv::default().with_images(zenui_render::ImageRegistry::new().with("sample", asset));

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 320px; height: 240px; padding-left: 40px; padding-top: 30px">
                <view aria:label="wc-pos-host" style="will-change: position; width: 140px; height: 100px">
                    <view aria:label="wc-pos-abs" style="position: absolute; left: 5px; top: 7px; width: 20px; height: 20px" />
                    <view aria:label="wc-pos-fixed" style="position: fixed; left: 11px; top: 13px; width: 20px; height: 20px" />
                </view>
                <view style="display: flex; flex-direction: column; align-items: flex-start">
                    <image aria:label="img-plain" name="sample" />
                    <image aria:label="img-size" name="sample" style="contain: size" />
                    <image aria:label="img-inline" name="sample" style="contain: inline-size" />
                    <image aria:label="img-ratio" name="sample" style="contain: size; width: 120px; aspect-ratio: auto 2 / 1" />
                </view>
                <view style="width: 300px">
                    <image aria:label="blk-img-plain" name="sample" />
                    <image aria:label="blk-img-size" name="sample" style="contain: size" />
                    <image aria:label="blk-img-inline" name="sample" style="contain: inline-size" />
                    <image aria:label="blk-img-stretch" name="sample" style="contain: size; justify-self: stretch" />
                </view>
                <view style="display: grid; grid-template-columns: 300px">
                    <image aria:label="grid-img-size" name="sample" style="contain: size" />
                    <image aria:label="grid-img-inline" name="sample" style="contain: inline-size" />
                </view>
                <view style="width: 60px">
                    <image aria:label="blk-img-ratio-contain" name="sample" style="contain: size; width: 120px; aspect-ratio: auto 2 / 1" />
                    <image aria:label="blk-img-ratio-plain" name="sample" style="width: 120px; height: auto; aspect-ratio: 2 / 1" />
                    <image aria:label="blk-img-minh-cap" name="sample" style="width: 120px; height: auto; aspect-ratio: 2 / 1; min-height: 100px" />
                </view>
                <view style="width: 300px; height: 200px">
                    <image aria:label="blk-img-maxh-none" name="sample" style="width: 160px; height: auto; aspect-ratio: 16 / 9; max-width: none; max-height: 32px" />
                    <image aria:label="blk-img-maxh-preflight" name="sample" style="width: 160px; height: auto; aspect-ratio: 16 / 9; max-height: 32px" />
                    <image aria:label="blk-img-minw-maxh" name="sample" style="width: 160px; height: auto; aspect-ratio: 2 / 1; min-width: 100px; max-height: 40px" />
                    <image aria:label="blk-img-w-stretch" name="sample" style="width: stretch" />
                    <image aria:label="blk-img-h-stretch" name="sample" style="height: stretch" />
                    <image aria:label="blk-img-stretch-ratio" name="sample" style="contain: size; width: stretch; aspect-ratio: 2 / 1" />
                    <image aria:label="blk-img-jstretch-maxh" name="sample" style="contain: size; justify-self: stretch; aspect-ratio: 2 / 1; max-height: 100px" />
                    <image aria:label="blk-jstretch-defw-maxh" name="sample" style="justify-self: stretch; width: 160px; height: auto; aspect-ratio: 2 / 1; max-height: 40px" />
                    <image aria:label="blk-jstretch-inlinesize-maxh" name="sample" style="contain: inline-size; justify-self: stretch; aspect-ratio: 2 / 1; max-height: 40px" />
                    <image aria:label="blk-jstretch-both-min" name="sample" style="justify-self: stretch; width: 120px; height: auto; aspect-ratio: 2 / 1; min-width: 10px; min-height: 100px" />
                    <image aria:label="blk-jstretch-both-def-minh" name="sample" style="justify-self: stretch; aspect-ratio: 2 / 1; min-height: 100px" />
                    <image aria:label="blk-jstretch-both-def-maxh" name="sample" style="justify-self: stretch; aspect-ratio: 2 / 1; max-width: none; max-height: 40px" />
                    <image aria:label="blk-jstretch-defw-hstretch" name="sample" style="justify-self: stretch; width: 160px; height: stretch; aspect-ratio: 2 / 1" />
                    <image aria:label="blk-jstretch-wstretch-defh" name="sample" style="justify-self: stretch; width: stretch; aspect-ratio: 2 / 1" />
                </view>
                <view style="width: 300px">
                    <image aria:label="blk-jstretch-indefh-stretch" name="sample" style="justify-self: stretch; width: 160px; height: stretch; aspect-ratio: 2 / 1; max-height: 40px" />
                </view>
                <view style="display: flex; width: 300px; align-items: flex-start">
                    <view aria:label="blk-jstretch-auto-parent" style="display: block; width: 300px">
                        <image aria:label="blk-jstretch-auto-img" name="sample" style="width: auto; height: auto; justify-self: stretch; aspect-ratio: 2 / 1; max-height: 100px" />
                    </view>
                </view>
                <view style="width: 60px; height: 200px">
                    <image aria:label="blk-float-hstretch-ratio" name="sample" style="float: left; width: auto; height: stretch; aspect-ratio: 2 / 1" />
                </view>
                <view style="width: 300px; height: 200px">
                    <view style="width: 300px; height: 200px">
                        <image aria:label="blk-hstretch-collapse-margin" name="sample" style="height: stretch; margin-top: 20px" />
                    </view>
                </view>
                <view style="width: 300px; height: 200px; padding-top: 1px">
                    <image aria:label="blk-hstretch-padded-margin" name="sample" style="height: stretch; margin-top: 20px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let scene = Scene::build_with(
        &snap,
        Viewport::new(320.0, 240.0, 1.0).expect("viewport"),
        &env,
        &InteractionPaths::default(),
    )
    .expect("scene");

    let host = scene.node(id_of(&snap, "wc-pos-host")).unwrap().rect();
    let abs_el = scene.node(id_of(&snap, "wc-pos-abs")).unwrap().rect();
    let fixed_el = scene.node(id_of(&snap, "wc-pos-fixed")).unwrap().rect();
    assert!(
        (abs_el.x - (host.x + 5.0)).abs() < 0.5 && (abs_el.y - (host.y + 7.0)).abs() < 0.5,
        "will-change: position must establish absolute CB: host={host:?}, abs={abs_el:?}"
    );
    assert!(
        (fixed_el.x - 11.0).abs() < 0.5 && (fixed_el.y - 13.0).abs() < 0.5,
        "will-change: position must NOT trap position: fixed: fixed={fixed_el:?}"
    );

    let plain = scene.node(id_of(&snap, "img-plain")).unwrap().rect();
    let sized = scene.node(id_of(&snap, "img-size")).unwrap().rect();
    let inlined = scene.node(id_of(&snap, "img-inline")).unwrap().rect();
    let ratio = scene.node(id_of(&snap, "img-ratio")).unwrap().rect();
    assert!((plain.width - 100.0).abs() < 0.5 && (plain.height - 80.0).abs() < 0.5);
    assert!(
        sized.width.abs() < 0.5 && sized.height.abs() < 0.5,
        "contain: size on <image> must suppress natural 100x80 size: {sized:?}"
    );
    assert!(
        inlined.width.abs() < 0.5 && (inlined.height - 80.0).abs() < 0.5,
        "contain: inline-size on <image> must suppress natural width only: {inlined:?}"
    );
    assert!(
        (ratio.width - 120.0).abs() < 0.5 && (ratio.height - 60.0).abs() < 0.5,
        "contain: size on <image> with aspect-ratio: auto 2/1 must ignore natural 100/80 ratio: {ratio:?}"
    );

    let blk_plain = scene.node(id_of(&snap, "blk-img-plain")).unwrap().rect();
    let blk_sized = scene.node(id_of(&snap, "blk-img-size")).unwrap().rect();
    let blk_inlined = scene.node(id_of(&snap, "blk-img-inline")).unwrap().rect();
    let blk_stretch = scene.node(id_of(&snap, "blk-img-stretch")).unwrap().rect();
    assert!(
        (blk_plain.width - 100.0).abs() < 0.5 && (blk_plain.height - 80.0).abs() < 0.5,
        "block-flow plain <image> must keep 100x80 natural size: {blk_plain:?}"
    );
    assert!(
        blk_sized.width.abs() < 0.5 && blk_sized.height.abs() < 0.5,
        "block-flow contain: size <image> must collapse to 0x0 instead of stretching to 300px: {blk_sized:?}"
    );
    assert!(
        blk_inlined.width.abs() < 0.5 && (blk_inlined.height - 80.0).abs() < 0.5,
        "block-flow contain: inline-size <image> must collapse to 0x80 instead of stretching to 300px: {blk_inlined:?}"
    );
    assert!(
        (blk_stretch.width - 300.0).abs() < 0.5 && blk_stretch.height.abs() < 0.5,
        "block-flow contain: size <image> with explicit justify-self: stretch must stretch width to 300x0: {blk_stretch:?}"
    );

    let grid_sized = scene.node(id_of(&snap, "grid-img-size")).unwrap().rect();
    let grid_inlined = scene.node(id_of(&snap, "grid-img-inline")).unwrap().rect();
    assert!(
        grid_sized.width.abs() < 0.5 && grid_sized.height.abs() < 0.5,
        "grid contain: size <image> under normal alignment must collapse to 0x0: {grid_sized:?}"
    );
    assert!(
        grid_inlined.width.abs() < 0.5 && (grid_inlined.height - 80.0).abs() < 0.5,
        "grid contain: inline-size <image> under normal alignment must collapse to 0x80: {grid_inlined:?}"
    );

    let blk_ratio_contain = scene
        .node(id_of(&snap, "blk-img-ratio-contain"))
        .unwrap()
        .rect();
    let blk_ratio_plain = scene
        .node(id_of(&snap, "blk-img-ratio-plain"))
        .unwrap()
        .rect();
    assert!(
        (blk_ratio_contain.width - 60.0).abs() < 0.5
            && (blk_ratio_contain.height - 30.0).abs() < 0.5,
        "block-flow contain: size <image> with preflight max-width:100% + aspect-ratio 2/1 must clamp to 60x30: {blk_ratio_contain:?}"
    );
    assert!(
        (blk_ratio_plain.width - 60.0).abs() < 0.5 && (blk_ratio_plain.height - 30.0).abs() < 0.5,
        "block-flow plain <image> with preflight max-width:100% + aspect-ratio 2/1 must clamp to 60x30: {blk_ratio_plain:?}"
    );

    let blk_maxh_none = scene
        .node(id_of(&snap, "blk-img-maxh-none"))
        .unwrap()
        .rect();
    let blk_maxh_preflight = scene
        .node(id_of(&snap, "blk-img-maxh-preflight"))
        .unwrap()
        .rect();
    assert!(
        (blk_maxh_none.width - 57.0).abs() <= 1.0 && (blk_maxh_none.height - 32.0).abs() < 0.5,
        "block-flow <image> with max-width:none + max-height:32px + aspect-ratio 16/9 must clamp to ~57x32: {blk_maxh_none:?}"
    );
    assert!(
        (blk_maxh_preflight.width - 57.0).abs() <= 1.0
            && (blk_maxh_preflight.height - 32.0).abs() < 0.5,
        "block-flow <image> with preflight max-width:100% + max-height:32px + aspect-ratio 16/9 must clamp to ~57x32: {blk_maxh_preflight:?}"
    );

    let blk_w_stretch = scene
        .node(id_of(&snap, "blk-img-w-stretch"))
        .unwrap()
        .rect();
    let blk_h_stretch = scene
        .node(id_of(&snap, "blk-img-h-stretch"))
        .unwrap()
        .rect();
    let blk_stretch_ratio = scene
        .node(id_of(&snap, "blk-img-stretch-ratio"))
        .unwrap()
        .rect();
    assert!(
        (blk_w_stretch.width - 300.0).abs() < 0.5 && (blk_w_stretch.height - 80.0).abs() < 0.5,
        "block-flow <image> with width: stretch must stretch width to 300x80: {blk_w_stretch:?}"
    );
    assert!(
        (blk_h_stretch.width - 100.0).abs() < 0.5 && (blk_h_stretch.height - 200.0).abs() < 0.5,
        "block-flow <image> with height: stretch must stretch height to 100x200: {blk_h_stretch:?}"
    );
    assert!(
        (blk_stretch_ratio.width - 300.0).abs() < 0.5
            && (blk_stretch_ratio.height - 150.0).abs() < 0.5,
        "block-flow contain: size <image> with width: stretch + aspect-ratio 2/1 must resolve to 300x150: {blk_stretch_ratio:?}"
    );

    let blk_minh_cap = scene.node(id_of(&snap, "blk-img-minh-cap")).unwrap().rect();
    assert!(
        (blk_minh_cap.width - 60.0).abs() < 0.5 && (blk_minh_cap.height - 100.0).abs() < 0.5,
        "definite preflight max-width:100% (60px) must cap transferred min-height (100px * 2) to 60x100: {blk_minh_cap:?}"
    );

    let blk_minw_maxh = scene
        .node(id_of(&snap, "blk-img-minw-maxh"))
        .unwrap()
        .rect();
    assert!(
        (blk_minw_maxh.width - 100.0).abs() < 0.5 && (blk_minw_maxh.height - 40.0).abs() < 0.5,
        "explicit min-width:100px + max-height:40px + aspect-ratio 2/1 must honor both definite bounds (100x40): {blk_minw_maxh:?}"
    );

    let blk_jstretch_maxh = scene
        .node(id_of(&snap, "blk-img-jstretch-maxh"))
        .unwrap()
        .rect();
    assert!(
        (blk_jstretch_maxh.width - 200.0).abs() < 0.5
            && (blk_jstretch_maxh.height - 100.0).abs() < 0.5,
        "contain: size + justify-self: stretch + aspect-ratio 2/1 + max-height:100px must clamp both axes to 200x100: {blk_jstretch_maxh:?}"
    );

    let jstretch_parent = scene
        .node(id_of(&snap, "blk-jstretch-auto-parent"))
        .unwrap()
        .rect();
    let jstretch_img = scene
        .node(id_of(&snap, "blk-jstretch-auto-img"))
        .unwrap()
        .rect();
    assert!(
        (jstretch_parent.height - 100.0).abs() < 0.5
            && (jstretch_img.width - 200.0).abs() < 0.5
            && (jstretch_img.height - 100.0).abs() < 0.5,
        "ComputeSize and PerformLayout must both resolve justify-self:stretch + aspect-ratio + max-height:100px to 200x100: parent={jstretch_parent:?}, img={jstretch_img:?}"
    );

    let float_hstretch = scene
        .node(id_of(&snap, "blk-float-hstretch-ratio"))
        .unwrap()
        .rect();
    assert!(
        (float_hstretch.width - 60.0).abs() < 0.5 && (float_hstretch.height - 30.0).abs() < 0.5,
        "float: left + width: auto + height: stretch + aspect-ratio 2/1 in 60x200 must clamp via preflight max-width:100% to 60x30: {float_hstretch:?}"
    );

    let hstretch_collapse = scene
        .node(id_of(&snap, "blk-hstretch-collapse-margin"))
        .unwrap()
        .rect();
    assert!(
        (hstretch_collapse.width - 100.0).abs() < 0.5
            && (hstretch_collapse.height - 200.0).abs() < 0.5,
        "height: stretch inside borderless collapsible block must treat adjoining margin-top as 0 (100x200): {hstretch_collapse:?}"
    );

    let hstretch_padded = scene
        .node(id_of(&snap, "blk-hstretch-padded-margin"))
        .unwrap()
        .rect();
    assert!(
        (hstretch_padded.width - 100.0).abs() < 0.5 && (hstretch_padded.height - 179.0).abs() < 0.5,
        "height: stretch inside padded block must subtract non-adjoining margin-top (100x179): {hstretch_padded:?}"
    );

    let js_defw_maxh = scene
        .node(id_of(&snap, "blk-jstretch-defw-maxh"))
        .unwrap()
        .rect();
    let js_inlinesize_maxh = scene
        .node(id_of(&snap, "blk-jstretch-inlinesize-maxh"))
        .unwrap()
        .rect();
    let js_both_min = scene
        .node(id_of(&snap, "blk-jstretch-both-min"))
        .unwrap()
        .rect();
    let js_both_def_minh = scene
        .node(id_of(&snap, "blk-jstretch-both-def-minh"))
        .unwrap()
        .rect();
    let js_both_def_maxh = scene
        .node(id_of(&snap, "blk-jstretch-both-def-maxh"))
        .unwrap()
        .rect();
    assert!(
        (js_defw_maxh.width - 80.0).abs() < 0.5 && (js_defw_maxh.height - 40.0).abs() < 0.5,
        "justify-self:stretch + width:160px + height:auto + aspect-ratio 2/1 + max-height:40px must transfer max-height to 80x40: {js_defw_maxh:?}"
    );
    assert!(
        (js_inlinesize_maxh.width - 80.0).abs() < 0.5
            && (js_inlinesize_maxh.height - 40.0).abs() < 0.5,
        "contain:inline-size + justify-self:stretch + aspect-ratio 2/1 + max-height:40px must transfer max-height to 80x40: {js_inlinesize_maxh:?}"
    );
    assert!(
        (js_both_min.width - 200.0).abs() < 0.5 && (js_both_min.height - 100.0).abs() < 0.5,
        "justify-self:stretch + width:120px + height:auto + min-width:10px + min-height:100px + aspect-ratio 2/1 must transfer min-height to 200x100: {js_both_min:?}"
    );
    assert!(
        (js_both_def_minh.width - 100.0).abs() < 0.5
            && (js_both_def_minh.height - 100.0).abs() < 0.5,
        "justify-self:stretch + definite 100x80 + aspect-ratio 2/1 + min-height:100px must NOT transfer min-height across definite axes (100x100): {js_both_def_minh:?}"
    );
    assert!(
        (js_both_def_maxh.width - 100.0).abs() < 0.5
            && (js_both_def_maxh.height - 40.0).abs() < 0.5,
        "justify-self:stretch + definite 100x80 + aspect-ratio 2/1 + max-width:none + max-height:40px must NOT transfer max-height across definite axes (100x40): {js_both_def_maxh:?}"
    );

    let js_defw_hstretch = scene
        .node(id_of(&snap, "blk-jstretch-defw-hstretch"))
        .unwrap()
        .rect();
    let js_wstretch_defh = scene
        .node(id_of(&snap, "blk-jstretch-wstretch-defh"))
        .unwrap()
        .rect();
    let js_indefh_stretch = scene
        .node(id_of(&snap, "blk-jstretch-indefh-stretch"))
        .unwrap()
        .rect();
    assert!(
        (js_defw_hstretch.width - 160.0).abs() < 0.5
            && (js_defw_hstretch.height - 200.0).abs() < 0.5,
        "justify-self:stretch + width:160px + height:stretch + aspect-ratio 2/1 in 300x200 must resolve stretch height (160x200): {js_defw_hstretch:?}"
    );
    assert!(
        (js_wstretch_defh.width - 300.0).abs() < 0.5
            && (js_wstretch_defh.height - 80.0).abs() < 0.5,
        "justify-self:stretch + width:stretch + natural height 80px + aspect-ratio 2/1 in 300x200 must resolve stretch width (300x80): {js_wstretch_defh:?}"
    );
    assert!(
        (js_indefh_stretch.width - 80.0).abs() < 0.5
            && (js_indefh_stretch.height - 40.0).abs() < 0.5,
        "justify-self:stretch + width:160px + height:stretch in auto-height parent + aspect-ratio 2/1 + max-height:40px must fall back to auto and transfer max-height (80x40): {js_indefh_stretch:?}"
    );
}

#[test]
fn grid_oof_static_position_animated_transform_release_baselines_and_multiline_contain_size() {
    #[component]
    fn RegressionScene() -> MountResult<MountPlan> {
        css! {
            @keyframes slide-in {
                0% { transform: none; }
                100% { transform: translateX(40px); }
            }
            .anim-outer {
                position: relative;
                width: 300px;
                height: 80px;
                padding-left: 60px;
            }
            .anim-mid {
                width: 120px;
                height: 60px;
                transform: translateX(40px);
                animation: slide-in 200ms linear;
            }
        }
        view! {
            <view style="width: 400px; height: 900px">
                // 1. 静态 Grid + `contain: layout` 成为 OOF 包含块，网格区域静态定位生效（auto inset 落于 (100, 100)）。
                <view aria:label="grid-layout" style="display: grid; width: 200px; height: 200px; grid-template-columns: 100px 100px; grid-template-rows: 100px 100px; contain: layout">
                    <view aria:label="grid-layout-abs" style="position: absolute; grid-column: 2; grid-row: 2; justify-self: start; align-self: start; width: 20px; height: 20px" />
                </view>
                // 2. 静态 Grid + `will-change: position` 仅捕获 `absolute` 并按网格区域定位，`fixed` 逃逸至视口。
                <view aria:label="grid-wc-pos" style="display: grid; width: 200px; height: 200px; grid-template-columns: 100px 100px; grid-template-rows: 100px 100px; will-change: position">
                    <view aria:label="grid-wc-abs" style="position: absolute; grid-column: 2; grid-row: 2; justify-self: start; align-self: start; width: 20px; height: 20px" />
                    <view aria:label="grid-wc-fixed" style="position: fixed; left: 5px; top: 7px; width: 20px; height: 20px" />
                </view>
                // 3. 目标态 `transform: translateX(40px)` 但在 `t = 0ms` 关键帧求值为 `transform: none` 时，
                //    `establishes_abs_cb` 必须同步清空，不得错误截留 `position: absolute` 后代。
                <view aria:label="anim-outer" class="anim-outer">
                    <view aria:label="anim-mid" class="anim-mid">
                        <view aria:label="anim-abs" style="position: absolute; left: 0px; top: 0px; width: 20px; height: 20px" />
                    </view>
                </view>
                // 4. CSS Containment 2：仅 `layout`（含 `strict`）抑制基线对齐；纯 `size` 与 `inline-size` 保留基线。
                <view style="display: flex; align-items: baseline; width: 320px; height: 90px">
                    <view style="width: 30px; height: 60px; padding-top: 30px"><text>"R"</text></view>
                    <view aria:label="base-size" style="width: 40px; height: 50px; contain: size"><text>"S"</text></view>
                    <view aria:label="base-inline" style="width: 40px; height: 50px; contain: inline-size"><text>"I"</text></view>
                    <view aria:label="base-strict" style="width: 40px; height: 50px; contain: strict"><text>"X"</text></view>
                    <view aria:label="base-plain" style="width: 40px; height: 50px"><text>"P"</text></view>
                </view>
                // 5. 多行 `<text-input>` 在 `contain: size` 下抑制默认 `rows` 内容高度。
                <view style="display: flex; align-items: flex-start">
                    <text-input aria:label="ta-plain" multiline={true} rows={4} style="width: 120px" />
                    <text-input aria:label="ta-size" multiline={true} rows={4} style="width: 120px; contain: size" />
                </view>
                // 6. `contain: layout` 后代溢出（含双向溢出与托管 `fixed`）按墨水溢出处理：命中仍不裁剪，但不撑开祖先滚动容器；
                //    `contain: layout; overflow-y: auto` 自身仍正常滚动，`overflow: hidden` 则裁剪但不建立滚动容器。
                <view style="display: flex; gap: 10px">
                    <view aria:label="layout-scroll-outer" style="width: 140px; height: 80px; overflow-x: auto; overflow-y: auto">
                        <view aria:label="layout-ink-host" style="width: 100px; height: 30px; contain: layout">
                            <view aria:label="layout-ink-child" style="width: 280px; height: 260px" />
                            <view aria:label="layout-ink-fixed" style="position: fixed; left: 0px; top: 200px; width: 40px; height: 40px" />
                        </view>
                    </view>
                    <view aria:label="layout-self-scroller" style="width: 120px; height: 80px; contain: layout; overflow-y: auto">
                        <view style="width: 100px; height: 240px" />
                    </view>
                    <view aria:label="layout-hidden-non-scroller" style="width: 100px; height: 80px; contain: layout; overflow: hidden">
                        <view aria:label="layout-hidden-child" style="width: 240px; height: 240px" />
                    </view>
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <RegressionScene /> }).expect("mount");
    let snap = app.presentation().expect("snapshot");
    let mut cache = SceneCache::new();
    let scene = Scene::build_cached(
        &snap,
        Viewport::new(400.0, 900.0, 1.0).expect("vp"),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let gl = scene.node(id_of(&snap, "grid-layout")).unwrap().rect();
    let gla = scene.node(id_of(&snap, "grid-layout-abs")).unwrap().rect();
    assert!(
        (gla.x - (gl.x + 100.0)).abs() < 0.5 && (gla.y - (gl.y + 100.0)).abs() < 0.5,
        "static grid + contain: layout must place auto-inset abs child in grid cell (2,2): grid={gl:?}, abs={gla:?}"
    );

    let gwp = scene.node(id_of(&snap, "grid-wc-pos")).unwrap().rect();
    let gwa = scene.node(id_of(&snap, "grid-wc-abs")).unwrap().rect();
    let gwf = scene.node(id_of(&snap, "grid-wc-fixed")).unwrap().rect();
    assert!(
        (gwa.x - (gwp.x + 100.0)).abs() < 0.5 && (gwa.y - (gwp.y + 100.0)).abs() < 0.5,
        "static grid + will-change: position must place abs child in grid cell (2,2): grid={gwp:?}, abs={gwa:?}"
    );
    assert!(
        (gwf.x - 5.0).abs() < 0.5 && (gwf.y - 7.0).abs() < 0.5,
        "static grid + will-change: position must let fixed child escape to viewport: fixed={gwf:?}"
    );

    let ao = scene.node(id_of(&snap, "anim-outer")).unwrap().rect();
    let aa = scene.node(id_of(&snap, "anim-abs")).unwrap().rect();
    assert!(
        (aa.x - ao.x).abs() < 0.5 && (aa.y - ao.y).abs() < 0.5,
        "animated transform: none must release absolute child to outer relative CB: outer={ao:?}, abs={aa:?}"
    );

    let y_size = scene.node(id_of(&snap, "base-size")).unwrap().rect().y;
    let y_inline = scene.node(id_of(&snap, "base-inline")).unwrap().rect().y;
    let y_strict = scene.node(id_of(&snap, "base-strict")).unwrap().rect().y;
    let y_plain = scene.node(id_of(&snap, "base-plain")).unwrap().rect().y;
    assert!(
        (y_size - y_plain).abs() < 0.5,
        "bare contain: size must preserve baseline alignment per CSS Containment 2: size={y_size}, plain={y_plain}"
    );
    assert!(
        (y_inline - y_plain).abs() < 0.5,
        "bare contain: inline-size must preserve baseline alignment: inline={y_inline}, plain={y_plain}"
    );
    assert!(
        (y_strict - y_plain).abs() > 5.0,
        "contain: strict (includes layout) must suppress baseline alignment: strict={y_strict}, plain={y_plain}"
    );

    let ta_plain = scene.node(id_of(&snap, "ta-plain")).unwrap().rect();
    let ta_size = scene.node(id_of(&snap, "ta-size")).unwrap().rect();
    assert!(
        ta_plain.height > ta_size.height + 20.0,
        "contain: size on multiline <text-input> must suppress rows default height: plain={ta_plain:?}, size={ta_size:?}"
    );

    let outer_id = id_of(&snap, "layout-scroll-outer");
    let outer_sc = scene
        .scroll_containers()
        .iter()
        .find(|c| c.node() == Some(outer_id))
        .expect("outer scroller");
    assert!(
        outer_sc.content_width() <= 140.5
            && outer_sc.max_offset().x() == 0
            && outer_sc.content_height() <= 80.5
            && outer_sc.max_offset().y() == 0,
        "contain: layout overflow must be ink overflow and not expand ancestor scroller on either axis: content=({}, {}), max=({}, {})",
        outer_sc.content_width(),
        outer_sc.content_height(),
        outer_sc.max_offset().x(),
        outer_sc.max_offset().y()
    );
    let self_id = id_of(&snap, "layout-self-scroller");
    let self_sc = scene
        .scroll_containers()
        .iter()
        .find(|c| c.node() == Some(self_id))
        .expect("self scroller");
    assert!(
        self_sc.content_height() >= 239.5 && self_sc.max_offset().y() > 100,
        "contain: layout + overflow-y: auto must still scroll its own content: content_h={}, max_y={}",
        self_sc.content_height(),
        self_sc.max_offset().y()
    );
    let hidden_id = id_of(&snap, "layout-hidden-non-scroller");
    assert!(
        scene.scroll_container(Some(hidden_id)).is_none(),
        "contain: layout + overflow: hidden must clip without establishing a scroll container"
    );
    let hidden_box = scene.node(hidden_id).unwrap().rect();
    let hidden_child_id = id_of(&snap, "layout-hidden-child");
    let hidden_child_clipped = scene.node(hidden_child_id).unwrap().clipped_rect();
    assert!(
        (hidden_child_clipped.width - 100.0).abs() < 0.5
            && (hidden_child_clipped.height - 80.0).abs() < 0.5,
        "contain: layout + overflow: hidden must clip descendant to its 100x80 padding box: {hidden_child_clipped:?}"
    );
    assert_ne!(
        scene.hit_test(Point::new(hidden_box.x + 10.0, hidden_box.bottom() + 20.0)),
        Some(hidden_child_id),
        "contain: layout + overflow: hidden must reject hit-testing outside its clipped box"
    );
    // `layout-ink-fixed` 被 `contain: layout` 捕获并定位到 host 下方 200px，同时其溢出不撑开 `layout-scroll-outer`。
    let host_r = scene.node(id_of(&snap, "layout-ink-host")).unwrap().rect();
    let ink_fixed_r = scene.node(id_of(&snap, "layout-ink-fixed")).unwrap().rect();
    assert!(
        (ink_fixed_r.x - host_r.x).abs() < 0.5
            && (ink_fixed_r.y - (host_r.y + 200.0)).abs() < 0.5
            && (ink_fixed_r.width - 40.0).abs() < 0.5
            && (ink_fixed_r.height - 40.0).abs() < 0.5,
        "hoisted fixed child must position relative to contain: layout host at y+200: host={host_r:?}, fixed={ink_fixed_r:?}"
    );
    // `layout-ink-child` 在 `layout-ink-host`（高 30px）下方但仍在 `layout-scroll-outer`（高 80px）内，必须可命中（未裁剪）。
    let ink_child = id_of(&snap, "layout-ink-child");
    assert_eq!(
        scene.hit_test(Point::new(host_r.x + 10.0, host_r.bottom() + 20.0)),
        Some(ink_child),
        "contain: layout overflowing child inside outer viewport must remain hit-testable"
    );
}
