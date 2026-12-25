//! 验收：平台无关硬件合成器动效离载规划、单一隔离不透明度组 0-LSB 精确底衬校验、
//! 遮挡退回、圆角裁剪提取、减少动态关闭与 `PaintCache::prepare_with_omissions` 省略脏区契约。

#![allow(unused_braces)]

use std::time::Duration;

use zenui::prelude::*;
use zenui_presentation::{
    NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotNode, SnapshotSemantics, SnapshotValue,
};
use zenui_render::{
    CompositorAnimation, CompositorAnimationId, InteractionPaths, PaintCache, Scene, SceneCache,
    SceneEnv, Viewport, rasterize_compositor_icon_bgra,
};

use crate::tw_fixture;

fn viewport() -> Viewport {
    Viewport::new(600.0, 400.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("nonzero generation"))
}

fn icon_node(slot: u32, name: &str, classes: &str) -> SnapshotNode {
    SnapshotNode::Element(tw_fixture::element(
        node(slot),
        "icon",
        classes,
        "",
        vec![SnapshotAttr::new(
            "name",
            SnapshotValue::Text(name.to_owned()),
        )],
        None,
        SnapshotSemantics::default(),
        Vec::new(),
    ))
}

fn view_node(slot: u32, classes: &str, css: &str, children: Vec<SnapshotNode>) -> SnapshotNode {
    SnapshotNode::Element(tw_fixture::element(
        node(slot),
        "view",
        classes,
        css,
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        children,
    ))
}

fn build(cache: &mut SceneCache, snapshot: &PresentationSnapshot, env: &SceneEnv) -> Scene {
    Scene::build_cached_with_delta(
        snapshot,
        None,
        viewport(),
        env,
        &InteractionPaths::default(),
        cache,
    )
    .expect("scene")
}

#[test]
fn spin_icon_produces_compositor_layer_zero_cpu_delay_and_guarded_bgra_sprite() {
    let snapshot = PresentationSnapshot::new(
        vec![view_node(
            1,
            "w-full h-full flex items-center justify-center bg-background",
            "width: 600px; height: 400px",
            vec![icon_node(
                2,
                "loader-2",
                "size-4 animate-spin text-foreground",
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let mut cache = SceneCache::new();
    let scene = build(&mut cache, &snapshot, &SceneEnv::default());
    assert!(scene.is_animating());

    let plan = scene.compositor_plan();
    assert!(!plan.has_unoffloadable_cpu_animation());
    assert_eq!(plan.layers().len(), 1);
    let layer = &plan.layers()[0];
    assert_eq!(layer.id, CompositorAnimationId(node(2)));
    assert!(matches!(
        layer.animation,
        CompositorAnimation::LinearInfiniteRotate { deg_per_sec, period_sec, .. }
            if (deg_per_sec - 360.0).abs() < 1e-2 && (period_sec - 1.0).abs() < 1e-6
    ));
    assert_eq!(scene.cpu_frame_delay(&[layer.id]), None);
    assert!(scene.cpu_frame_delay(&[]).is_some());
    assert_eq!(
        scene.omitted_display_items(&[layer.id]),
        vec![layer.item_index]
    );

    let sprite = rasterize_compositor_icon_bgra(&layer.sprite).expect("rasterized sprite");
    assert!(sprite.width > 0 && sprite.height > 0);
    let pw = usize::from(sprite.width) + 2;
    let ph = usize::from(sprite.height) + 2;
    assert_eq!(sprite.premul_bgra.len(), pw * ph * 4);
    // 校验四周 1px 透明保护环全为零，防止硬件双线性采样串色。
    for x in 0..pw {
        assert_eq!(&sprite.premul_bgra[x * 4..x * 4 + 4], &[0, 0, 0, 0]);
        let bot = ((ph - 1) * pw + x) * 4;
        assert_eq!(&sprite.premul_bgra[bot..bot + 4], &[0, 0, 0, 0]);
    }
    for y in 0..ph {
        let left = (y * pw) * 4;
        let right = (y * pw + (pw - 1)) * 4;
        assert_eq!(&sprite.premul_bgra[left..left + 4], &[0, 0, 0, 0]);
        assert_eq!(&sprite.premul_bgra[right..right + 4], &[0, 0, 0, 0]);
    }
    assert!(
        sprite
            .premul_bgra
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[3] > 0),
        "spinner sprite must contain visible pixels"
    );
}

#[test]
fn opacity_group_button_spinners_over_uniform_card_with_ring_qualify() {
    let snapshot = PresentationSnapshot::new(
        vec![view_node(
            1,
            "flex flex-col p-6 bg-background",
            "width: 600px; height: 400px",
            vec![view_node(
                2,
                "flex flex-row gap-4 p-6 rounded-xl ring-1 ring-foreground/10 bg-card",
                "",
                vec![
                    view_node(
                        3,
                        "flex flex-row items-center gap-2 px-3 py-2 rounded-lg bg-primary text-primary-foreground opacity-50",
                        "",
                        vec![icon_node(4, "loader-2", "size-4 animate-spin")],
                    ),
                    view_node(
                        5,
                        "flex flex-row items-center gap-2 px-3 py-2 rounded-lg bg-destructive/10 text-destructive opacity-50",
                        "",
                        vec![icon_node(6, "loader-2", "size-4 animate-spin")],
                    ),
                ],
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let mut cache = SceneCache::new();
    let scene = build(&mut cache, &snapshot, &SceneEnv::default());
    let plan = scene.compositor_plan();
    assert!(
        !plan.has_unoffloadable_cpu_animation(),
        "both opacity-50 buttons over uniform bg-card with outer ring-1 must qualify"
    );
    assert_eq!(plan.layers().len(), 2);
    let realized: Vec<_> = plan.layers().iter().map(|l| l.id).collect();
    assert_eq!(scene.cpu_frame_delay(&realized), None);
}

#[test]
fn opacity_group_spinner_over_gradient_backdrop_is_rejected() {
    let snapshot = PresentationSnapshot::new(
        vec![view_node(
            1,
            "flex items-center justify-center bg-gradient-to-r from-primary to-destructive",
            "width: 400px; height: 200px",
            vec![view_node(
                2,
                "flex items-center justify-center p-3 rounded-lg bg-card opacity-50",
                "",
                vec![icon_node(
                    3,
                    "loader-2",
                    "size-4 animate-spin text-foreground",
                )],
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let mut cache = SceneCache::new();
    let scene = build(&mut cache, &snapshot, &SceneEnv::default());
    let plan = scene.compositor_plan();
    assert!(
        plan.layers().is_empty(),
        "non-uniform gradient behind opacity group must reject compositor offload"
    );
    assert!(plan.has_unoffloadable_cpu_animation());
    assert!(scene.cpu_frame_delay(&[]).is_some());
}

#[test]
fn occluded_spinner_falls_back_while_unoccluded_sibling_still_offloads() {
    let snapshot = PresentationSnapshot::new(
        vec![view_node(
            1,
            "relative flex flex-row gap-12 p-8 bg-background",
            "width: 500px; height: 200px",
            vec![
                icon_node(2, "loader-2", "size-6 animate-spin text-foreground"),
                icon_node(3, "loader-2", "size-6 animate-spin text-foreground"),
                // 绝对定位遮罩仅覆盖第一个旋转图标（位于其后绘制）。
                view_node(
                    4,
                    "absolute bg-primary",
                    "left: 24px; top: 24px; width: 40px; height: 40px",
                    Vec::new(),
                ),
            ],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let mut cache = SceneCache::new();
    let scene = build(&mut cache, &snapshot, &SceneEnv::default());
    let plan = scene.compositor_plan();
    assert_eq!(plan.layers().len(), 1);
    assert_eq!(plan.layers()[0].id, CompositorAnimationId(node(3)));
    assert!(
        plan.has_unoffloadable_cpu_animation(),
        "occluded spinner must keep CPU animation active"
    );
}

#[test]
fn rounded_clip_preserved_and_reduced_motion_clears_compositor_layers() {
    let snapshot = PresentationSnapshot::new(
        vec![view_node(
            1,
            "flex items-center justify-center overflow-hidden rounded-xl bg-card",
            "width: 120px; height: 120px",
            vec![icon_node(
                2,
                "loader-2",
                "size-5 animate-spin text-foreground",
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let mut cache = SceneCache::new();
    let scene = build(&mut cache, &snapshot, &SceneEnv::default());
    let plan = scene.compositor_plan();
    assert_eq!(plan.layers().len(), 1);
    assert!(
        plan.layers()[0]
            .clip_chain
            .iter()
            .any(|c| c.radii.iter().any(|&r| r > 0.0)),
        "ancestor rounded-xl overflow-hidden clip must be preserved in clip_chain"
    );

    let reduced = SceneEnv::default().with_reduced_motion(true);
    let reduced_scene = build(&mut cache, &snapshot, &reduced);
    assert!(!reduced_scene.is_animating());
    assert!(reduced_scene.compositor_plan().layers().is_empty());
    assert!(
        !reduced_scene
            .compositor_plan()
            .has_unoffloadable_cpu_animation()
    );
}

#[test]
fn paint_cache_omissions_damage_on_mount_suppress_steady_and_damage_on_unmount() {
    let snapshot = PresentationSnapshot::new(
        vec![view_node(
            1,
            "flex items-center justify-center bg-background",
            "width: 200px; height: 120px",
            vec![icon_node(
                2,
                "loader-2",
                "size-5 animate-spin text-foreground",
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let env = SceneEnv::default();
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();

    // 1. 首帧未省略：完整绘制后提交基线。
    let s0 = build(&mut cache, &snapshot, &env);
    let st0 = paint.prepare_with_omissions(&s0, &[]);
    assert!(!st0.damage().is_empty());
    paint.commit();

    let layer = &s0.compositor_plan().layers()[0];
    let omitted = [layer.item_index];

    // 2. 挂载离载（进入 omitted）：同一场景必须产生非空 damage 以擦除主交换链上的旧图标。
    let st_mount = paint.prepare_with_omissions(&s0, &omitted);
    assert!(
        !st_mount.damage().is_empty(),
        "entering omitted_items must damage spinner area to erase main swapchain pixels"
    );
    paint.commit();

    // 3. 稳态旋转推进：持续 omitted 期间，推进时钟不应产生任何主交换链 damage。
    cache.advance(Duration::from_millis(16));
    let s1 = build(&mut cache, &snapshot, &env);
    let st_steady = paint.prepare_with_omissions(&s1, &omitted);
    assert!(
        st_steady.damage().is_empty(),
        "steady omitted spinner must produce zero main-swapchain damage"
    );
    paint.commit();

    // 4. 卸载回退（退出 omitted）：必须产生非空 damage 以在主交换链重绘图标。
    let st_unmount = paint.prepare_with_omissions(&s1, &[]);
    assert!(
        !st_unmount.damage().is_empty(),
        "leaving omitted_items must damage spinner area to restore main swapchain pixels"
    );
}
