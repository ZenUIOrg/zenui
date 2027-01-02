use super::super::sdf_backdrop::rounded_rect_contains;
use super::super::sdf_pipeline::{QuadKind, SdfDrawRun, ShadowKind};
use super::*;

#[test]
fn exact_rect_mask_avoids_coarse_tile_false_positives_and_catches_real_overlap() {
    let mut mask = ExactRectMask::default();
    let inv_w = 64.0 / 640.0;
    let inv_h = 64.0 / 640.0;
    mask.mark([100.0, 100.0, 140.0, 140.0], inv_w, inv_h);

    assert!(mask.intersects([139.0, 139.0, 180.0, 180.0], inv_w, inv_h));
    // 4px 间隙同属粗瓦片行但实际不相交，精确求交不得误报。
    assert!(!mask.intersects([100.0, 144.0, 140.0, 180.0], inv_w, inv_h));
    assert!(!mask.intersects([200.0, 200.0, 260.0, 260.0], inv_w, inv_h));
    assert!(!mask.intersects([10.0, 10.0, 40.0, 40.0], inv_w, inv_h));
}

#[test]
fn sdf_batch_buffers_coalesce_adjacent_runs_and_preserve_interleaved_z_order() {
    let mut buf = SdfBatchBuffers::default();
    let q = QuadInstance {
        bounds: [0.0, 0.0, 10.0, 10.0],
        clip_rect: [0.0, 0.0, 100.0, 100.0],
        radii: [0.0; 4],
        border_widths: [0.0; 4],
        bg_color: [1.0; 4],
        border_or_bg2: [0.0; 4],
        extra: [0.0; 4],
        radii_y: [0.0; 4],
        shape_clip: [0; 4],
    };
    let s_blur = ShadowInstance {
        kind: ShadowKind::Blur,
        is_inset: false,
        shadow_bounds: [0.0, 0.0, 10.0, 10.0],
        clip_rect: [0.0, 0.0, 100.0, 100.0],
        cutout_bounds: [0.0, 0.0, 10.0, 10.0],
        cutout_radii: [0.0; 4],
        color: [0.0, 0.0, 0.0, 0.5],
        params: [4.0, 16.0, 0.0, 0.0],
        shadow_radii: [0.0; 4],
        clip_chain: [0; 4],
    };
    let s_ring = ShadowInstance {
        kind: ShadowKind::Ring,
        ..s_blur
    };
    let q_dashed = QuadInstance {
        extra: [3.0, 0.0, 0.0, 0.0],
        ..q
    };
    buf.push_quad_to(SdfPassTarget::Pre, q);
    buf.push_quad_to(SdfPassTarget::Pre, q);
    buf.push_quad_to(SdfPassTarget::Pre, q_dashed);
    buf.push_shadow_to(SdfPassTarget::Pre, s_blur);
    buf.push_shadow_to(SdfPassTarget::Pre, s_blur);
    buf.push_shadow_to(SdfPassTarget::Pre, s_ring);
    buf.push_quad_to(SdfPassTarget::Pre, q);
    buf.push_quad_to(SdfPassTarget::Post, q);

    assert_eq!(buf.total_quads(), 5);
    assert_eq!(buf.total_shadows(), 3);
    assert_eq!(
        buf.pre_runs,
        vec![
            SdfDrawRun::Quads {
                kind: QuadKind::Basic,
                range: 0..2,
            },
            SdfDrawRun::Quads {
                kind: QuadKind::Dashed,
                range: 2..3,
            },
            SdfDrawRun::Shadows {
                kind: ShadowKind::Blur,
                range: 0..2,
            },
            SdfDrawRun::Shadows {
                kind: ShadowKind::Ring,
                range: 2..3,
            },
            SdfDrawRun::Quads {
                kind: QuadKind::Basic,
                range: 3..4,
            },
        ]
    );
    assert_eq!(
        buf.post_runs,
        vec![SdfDrawRun::Quads {
            kind: QuadKind::Basic,
            range: 4..5,
        }]
    );
}

#[test]
fn rounded_rect_contains_handles_concentric_contained_and_crossing_cases() {
    // 同心 1px 扩散环：cutout 严格包含于 shadow。
    assert!(rounded_rect_contains(
        [19.0, 19.0, 261.0, 221.0],
        [101.0; 4],
        [20.0, 20.0, 260.0, 220.0],
        [100.0; 4],
    ));
    // 负扩散 1px + 右偏 1px：shadow 严格包含于 cutout。
    assert!(rounded_rect_contains(
        [20.0, 20.0, 120.0, 80.0],
        [20.0; 4],
        [22.0, 21.0, 120.0, 79.0],
        [19.0; 4],
    ));
    // 水平偏移 16px：两者互不包含。
    assert!(!rounded_rect_contains(
        [26.0, 10.0, 226.0, 210.0],
        [100.0; 4],
        [10.0, 10.0, 210.0, 210.0],
        [100.0; 4],
    ));
    assert!(!rounded_rect_contains(
        [10.0, 10.0, 210.0, 210.0],
        [100.0; 4],
        [26.0, 10.0, 226.0, 210.0],
        [100.0; 4],
    ));
    // 内盒尖角突出到外盒圆角弓形之外：不包含。
    assert!(!rounded_rect_contains(
        [0.0, 0.0, 100.0, 100.0],
        [20.0; 4],
        [2.0, 2.0, 98.0, 98.0],
        [0.0; 4],
    ));
    // 内盒尖角退回至圆角圆内（(20-10)^2 + (20-10)^2 = 200 <= 400）：包含。
    assert!(rounded_rect_contains(
        [0.0, 0.0, 100.0, 100.0],
        [20.0; 4],
        [10.0, 10.0, 90.0, 90.0],
        [0.0; 4],
    ));
    // 任意 NaN/非有限坐标或圆角必须保守返回 false，绝不误判为同心单调环。
    assert!(!rounded_rect_contains(
        [f32::NAN, 0.0, 100.0, 100.0],
        [10.0; 4],
        [10.0, 10.0, 90.0, 90.0],
        [10.0; 4],
    ));
    assert!(!rounded_rect_contains(
        [0.0, 0.0, 100.0, 100.0],
        [f32::NAN, 10.0, 10.0, 10.0],
        [10.0, 10.0, 90.0, 90.0],
        [0.0; 4],
    ));
    assert!(!rounded_rect_contains(
        [0.0, 0.0, 100.0, 100.0],
        [10.0; 4],
        [10.0, 10.0, 90.0, 90.0],
        [f32::INFINITY, 0.0, 0.0, 0.0],
    ));
}

#[cfg(feature = "motion")]
#[test]
fn incremental_partial_planner_matches_cold_full_plan_on_rotating_spinner() {
    use super::super::sdf_atlas::SdfMaskAtlas;
    use super::super::sdf_opacity::SdfOpacityScratch;
    use crate::layout::geometry::Viewport;
    use crate::paint::{PaintCache, plan_partial_encode};
    use crate::scene::{InteractionPaths, Scene, SceneCache, SceneEnv};
    use std::collections::HashMap;
    use std::time::Duration;
    use zenui_presentation::{
        Appearance, NodeId, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement,
        SnapshotNode, SnapshotSemantics, SnapshotValue,
    };
    use zenui_style::cascade::{
        CapabilityMatrix, CompiledSheet, Compose, ComposeInput, Sheet, SheetRef,
    };

    let mut css = String::from(
        "@keyframes spin { to { transform: rotate(360deg); } }\n\
         [data-k=\"root\"] { position: relative; width: 800px; height: 400px; background-color: #101010; }\n\
         [data-kind=\"card\"] { position: absolute; width: 72px; height: 42px; background-color: #203050; border-radius: 8px; border: 1px solid #406090; }\n\
         [data-k=\"spin\"] { margin-left: 32px; margin-top: 32px; width: 16px; height: 16px; color: #ffffff; animation: spin 1s linear infinite; }\n",
    );
    for i in 0..40_u32 {
        let x = (i % 8) * 90 + 16;
        let y = (i / 8) * 60 + 16;
        css.push_str(&format!(
            "[data-k=\"c{i}\"] {{ left: {x}px; top: {y}px; }}\n"
        ));
    }
    let sheet = CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT).expect("parse css");
    let sref = SheetRef::new(Sheet::try_intern_compiled(sheet).expect("intern css"));
    let mut compose = ComposeInput::new();
    compose.push_scope(sref);
    let styles = Compose::run(compose).expect("compose");

    let nid = |raw: u32| NodeId::mint(1, NodeRef::new(raw, 1).expect("node ref"));
    let attr = |k: &'static str, v: String| SnapshotAttr::new(k, SnapshotValue::text(v));

    let mut children = Vec::with_capacity(41);
    for i in 0..40_u32 {
        children.push(SnapshotNode::Element(
            SnapshotElement::new(
                nid(i + 2),
                "view",
                vec![
                    attr("data-kind", "card".to_owned()),
                    attr("data-k", format!("c{i}")),
                ],
                None,
                SnapshotSemantics::default(),
                Vec::new(),
            )
            .with_style_set(styles),
        ));
    }
    children.push(SnapshotNode::Element(
        SnapshotElement::new(
            nid(100),
            "icon",
            vec![
                SnapshotAttr::new("glyph", SnapshotValue::Icon(zenui_icons_lucide::LOADER_2)),
                attr("data-k", "spin".to_owned()),
            ],
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        )
        .with_style_set(styles),
    ));
    let root = SnapshotNode::Element(
        SnapshotElement::new(
            nid(1),
            "view",
            vec![attr("data-k", "root".to_owned())],
            None,
            SnapshotSemantics::default(),
            children,
        )
        .with_style_set(styles),
    );
    let snap = PresentationSnapshot::new(vec![root], None, Appearance::Light, Vec::new(), 1);
    let viewport = Viewport::new(800.0, 400.0, 1.0).expect("viewport");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let mut hot_scratch = SdfPlannerScratch::default();
    let mut hot_batches = SdfBatchBuffers::default();
    let mut hot_atlas = SdfMaskAtlas::new();
    let mut hot_slug = SlugGlyphCache::new();
    let mut hot_opacity = SdfOpacityScratch::new();
    let empty_filters = HashMap::new();
    let fmt = zenui_gpu::TextureFormat::Bgra8Unorm;

    let sc0 = Scene::build_cached(&snap, viewport, &env, &paths, &mut cache).expect("sc0");
    let _ = paint.prepare(&sc0);
    paint.commit();
    cache.advance(Duration::from_millis(16));
    let sc1 = Scene::build_cached(&snap, viewport, &env, &paths, &mut cache).expect("sc1");
    let _ = paint.prepare(&sc1);
    let frame1 = paint.frame().expect("frame1");
    hot_atlas.begin_frame();
    hot_slug.begin_frame();
    let p1 = plan_hybrid_frame(
        frame1,
        1.0,
        frame1.palette,
        (800, 400),
        4096,
        fmt,
        None,
        &empty_filters,
        None,
        false,
        &mut hot_atlas,
        &mut hot_slug,
        &mut hot_opacity,
        &mut hot_scratch,
        &mut hot_batches,
    )
    .expect("p1");
    // 旋转 `loader-2` 图标完全走 `R8Unorm` 仿射精灵，整帧零 Vello。
    assert!(
        !p1.any_vello_work,
        "rotating Lucide spinner + SDF cards must be 100% Zero-Vello"
    );
    paint.commit();
    assert!(hot_scratch.cached_meta.is_some());

    for step in 0..65_u32 {
        cache.advance(Duration::from_millis(16));
        let sc = Scene::build_cached(&snap, viewport, &env, &paths, &mut cache).expect("sc");
        assert!(
            sc.is_incremental_patch(),
            "frame {step} of animate-spin must remain on Tier-1C incremental patch"
        );
        let _ = paint.prepare(&sc);
        let frame = paint.frame().expect("frame");
        let damage = paint.stats().damage();
        let partial = plan_partial_encode(frame, damage, 1.0, 800, 400)
            .expect("spinner frame must produce partial encode plan");

        hot_atlas.begin_frame();
        hot_slug.begin_frame();
        let hot = plan_hybrid_frame(
            frame,
            1.0,
            frame.palette,
            (800, 400),
            4096,
            fmt,
            None,
            &empty_filters,
            Some(&partial),
            true,
            &mut hot_atlas,
            &mut hot_slug,
            &mut hot_opacity,
            &mut hot_scratch,
            &mut hot_batches,
        )
        .expect("hot plan");

        let mut cold_scratch = SdfPlannerScratch::default();
        let mut cold_batches = SdfBatchBuffers::default();
        let mut cold_atlas = SdfMaskAtlas::new();
        let mut cold_slug = SlugGlyphCache::new();
        let mut cold_opacity = SdfOpacityScratch::new();
        cold_atlas.begin_frame();
        cold_slug.begin_frame();
        let cold = plan_hybrid_frame(
            frame,
            1.0,
            frame.palette,
            (800, 400),
            4096,
            fmt,
            None,
            &empty_filters,
            Some(&partial),
            true,
            &mut cold_atlas,
            &mut cold_slug,
            &mut cold_opacity,
            &mut cold_scratch,
            &mut cold_batches,
        )
        .expect("cold plan");

        assert!(!hot.any_vello_work, "step {step} must stay Zero-Vello");
        assert_eq!(hot.any_vello_work, cold.any_vello_work, "step {step}");
        assert_eq!(
            hot.pure_sdf_ops_count, cold.pure_sdf_ops_count,
            "step {step}"
        );
        assert_eq!(
            hot_scratch.vello_actions, cold_scratch.vello_actions,
            "step {step}"
        );
        assert_eq!(hot_batches.pre_runs, cold_batches.pre_runs, "step {step}");
        assert_eq!(hot_batches.post_runs, cold_batches.post_runs, "step {step}");
        assert_eq!(
            hot_batches.total_quads(),
            cold_batches.total_quads(),
            "step {step}"
        );
        assert_eq!(
            hot_batches.total_shadows(),
            cold_batches.total_shadows(),
            "step {step}"
        );
        assert_eq!(
            hot_batches.total_sprites(),
            cold_batches.total_sprites(),
            "step {step}"
        );
        paint.commit();
    }
}

#[cfg(all(feature = "motion", feature = "gradients", feature = "shadows"))]
#[test]
fn incremental_partial_planner_catches_shadowed_sdf_neighbor_across_spatial_grid_cell_boundary() {
    use super::super::sdf_atlas::SdfMaskAtlas;
    use super::super::sdf_opacity::SdfOpacityScratch;
    use crate::layout::geometry::Viewport;
    use crate::paint::{PaintCache, plan_partial_encode};
    use crate::scene::{InteractionPaths, Scene, SceneCache, SceneEnv};
    use std::collections::HashMap;
    use std::time::Duration;
    use zenui_presentation::{
        Appearance, NodeId, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement,
        SnapshotNode, SnapshotSemantics, SnapshotValue,
    };
    use zenui_style::cascade::{
        CapabilityMatrix, CompiledSheet, Compose, ComposeInput, Sheet, SheetRef,
    };

    // 使用带 3-stop 渐变的 18×18 旋转 `<view>` 确保其保持 `VelloOnly`（验证 VelloOnly 旋转体跨网格线唤醒阴影 SDF 邻居）。
    let mut css = String::from(
        "@keyframes spin { to { transform: rotate(360deg); } }\n\
         [data-k=\"root\"] { position: relative; padding-top: 40px; width: 800px; height: 400px; background-color: #101010; }\n\
         [data-kind=\"card\"] { position: absolute; width: 48px; height: 32px; background-color: #203050; border-radius: 6px; }\n\
         [data-k=\"spin\"] { margin-left: 101px; width: 18px; height: 18px; background-image: linear-gradient(90deg, #ffffff 0%, #888888 50%, #222222 100%); animation: spin 1s linear infinite; }\n\
         [data-k=\"shadowed\"] { position: absolute; z-index: 1; left: 133px; top: 32px; width: 64px; height: 40px; background-color: #304070; border-radius: 8px; box-shadow: 0 0 2px #000000; }\n",
    );
    for i in 0..38_u32 {
        let x = (i % 6) * 110 + 20;
        let y = (i / 6) * 52 + 120;
        css.push_str(&format!(
            "[data-k=\"c{i}\"] {{ left: {x}px; top: {y}px; }}\n"
        ));
    }
    let sheet = CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT).expect("parse css");
    let sref = SheetRef::new(Sheet::try_intern_compiled(sheet).expect("intern css"));
    let mut compose = ComposeInput::new();
    compose.push_scope(sref);
    let styles = Compose::run(compose).expect("compose");

    let nid = |raw: u32| NodeId::mint(1, NodeRef::new(raw, 1).expect("node ref"));
    let attr = |k: &'static str, v: String| SnapshotAttr::new(k, SnapshotValue::text(v));

    let mut children = Vec::with_capacity(40);
    children.push(SnapshotNode::Element(
        SnapshotElement::new(
            nid(100),
            "view",
            vec![attr("data-k", "spin".to_owned())],
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        )
        .with_style_set(styles),
    ));
    children.push(SnapshotNode::Element(
        SnapshotElement::new(
            nid(101),
            "view",
            vec![attr("data-k", "shadowed".to_owned())],
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        )
        .with_style_set(styles),
    ));
    for i in 0..38_u32 {
        children.push(SnapshotNode::Element(
            SnapshotElement::new(
                nid(i + 2),
                "view",
                vec![
                    attr("data-kind", "card".to_owned()),
                    attr("data-k", format!("c{i}")),
                ],
                None,
                SnapshotSemantics::default(),
                Vec::new(),
            )
            .with_style_set(styles),
        ));
    }
    let root = SnapshotNode::Element(
        SnapshotElement::new(
            nid(1),
            "view",
            vec![attr("data-k", "root".to_owned())],
            None,
            SnapshotSemantics::default(),
            children,
        )
        .with_style_set(styles),
    );
    let snap = PresentationSnapshot::new(vec![root], None, Appearance::Light, Vec::new(), 1);
    let viewport = Viewport::new(800.0, 400.0, 1.0).expect("viewport");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let mut hot_scratch = SdfPlannerScratch::default();
    let mut hot_batches = SdfBatchBuffers::default();
    let mut hot_atlas = SdfMaskAtlas::new();
    let mut hot_slug = SlugGlyphCache::new();
    let mut hot_opacity = SdfOpacityScratch::new();
    let empty_filters = HashMap::new();
    let fmt = zenui_gpu::TextureFormat::Bgra8Unorm;

    let sc0 = Scene::build_cached(&snap, viewport, &env, &paths, &mut cache).expect("sc0");
    let _ = paint.prepare(&sc0);
    paint.commit();
    cache.advance(Duration::from_millis(16));
    let sc1 = Scene::build_cached(&snap, viewport, &env, &paths, &mut cache).expect("sc1");
    let _ = paint.prepare(&sc1);
    let frame1 = paint.frame().expect("frame1");
    hot_atlas.begin_frame();
    hot_slug.begin_frame();
    let _ = plan_hybrid_frame(
        frame1,
        1.0,
        frame1.palette,
        (800, 400),
        4096,
        fmt,
        None,
        &empty_filters,
        None,
        false,
        &mut hot_atlas,
        &mut hot_slug,
        &mut hot_opacity,
        &mut hot_scratch,
        &mut hot_batches,
    );
    let shadowed_item_idx = frame1
        .display_list
        .items
        .iter()
        .position(|it| (it.world_paint_bounds.x - 128.0).abs() < 1e-3)
        .expect("shadowed card must have world_paint_bounds.x == 128.0 in SpatialGrid cell cx=1");
    let spin_item_idx = frame1
        .display_list
        .items
        .iter()
        .position(|it| {
            (it.world_paint_bounds.x - 103.0).abs() < 5.0 && it.world_paint_bounds.width < 30.0
        })
        .expect("spinner view item");
    paint.commit();
    assert!(
        hot_scratch.max_sdf_overhang_phys >= 1.0,
        "shadowed SDF card must record >= 1px overhang beyond world_paint_bounds, got {}",
        hot_scratch.max_sdf_overhang_phys
    );
    let shadowed_op_idx = hot_scratch.item_to_op[shadowed_item_idx] as usize;
    let mut saw_pre = false;
    let mut saw_post = false;
    let mut max_spin_right = f32::NEG_INFINITY;

    for step in 0..32_u32 {
        cache.advance(Duration::from_millis(16));
        let sc = Scene::build_cached(&snap, viewport, &env, &paths, &mut cache).expect("sc");
        assert!(sc.is_incremental_patch(), "step {step} must stay Tier-1C");
        let _ = paint.prepare(&sc);
        let frame = paint.frame().expect("frame");
        let damage = paint.stats().damage();
        let partial = plan_partial_encode(frame, damage, 1.0, 800, 400)
            .expect("spinner frame must produce partial encode plan");

        hot_atlas.begin_frame();
        hot_slug.begin_frame();
        let hot = plan_hybrid_frame(
            frame,
            1.0,
            frame.palette,
            (800, 400),
            4096,
            fmt,
            None,
            &empty_filters,
            Some(&partial),
            true,
            &mut hot_atlas,
            &mut hot_slug,
            &mut hot_opacity,
            &mut hot_scratch,
            &mut hot_batches,
        )
        .expect("hot plan");

        let mut cold_scratch = SdfPlannerScratch::default();
        let mut cold_batches = SdfBatchBuffers::default();
        let mut cold_atlas = SdfMaskAtlas::new();
        let mut cold_slug = SlugGlyphCache::new();
        let mut cold_opacity = SdfOpacityScratch::new();
        cold_atlas.begin_frame();
        cold_slug.begin_frame();
        let cold = plan_hybrid_frame(
            frame,
            1.0,
            frame.palette,
            (800, 400),
            4096,
            fmt,
            None,
            &empty_filters,
            Some(&partial),
            true,
            &mut cold_atlas,
            &mut cold_slug,
            &mut cold_opacity,
            &mut cold_scratch,
            &mut cold_batches,
        )
        .expect("cold plan");

        assert_eq!(hot.any_vello_work, cold.any_vello_work, "step {step}");
        assert_eq!(
            hot.pure_sdf_ops_count, cold.pure_sdf_ops_count,
            "step {step}"
        );
        assert_eq!(hot_scratch.phases, cold_scratch.phases, "step {step}");
        assert_eq!(
            hot_scratch.vello_actions, cold_scratch.vello_actions,
            "step {step}"
        );
        assert_eq!(hot_batches.pre_runs, cold_batches.pre_runs, "step {step}");
        assert_eq!(hot_batches.post_runs, cold_batches.post_runs, "step {step}");
        max_spin_right = max_spin_right.max(
            frame.display_list.items[spin_item_idx]
                .world_paint_bounds
                .right(),
        );
        saw_pre |= cold_scratch.phases[shadowed_op_idx] == OpPhase::PreSdf;
        saw_post |= cold_scratch.phases[shadowed_op_idx] == OpPhase::PostSdf;
        paint.commit();
    }
    assert!(
        max_spin_right + 2.0 < 128.0,
        "unpadded +2px query must stay strictly inside cell cx=0 (< 128.0), got max_spin_right={max_spin_right:.2}"
    );
    assert!(
        saw_pre && saw_post,
        "test must exercise PreSdf <-> PostSdf transition across x=128 grid boundary"
    );
}
