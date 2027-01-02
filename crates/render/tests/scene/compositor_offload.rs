//! 验收：平台无关硬件合成器动效离载规划、单一隔离不透明度组精确底衬校验（≤ 1 LSB）、
//! 遮挡与 `backdrop-filter` 退回、`transform-box` 枢轴、离屏扫掠守卫、关键帧停点线性校验、
//! 圆角裁剪提取、减少动态关闭与 `PaintCache::prepare_with_omissions` 省略脏区契约。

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

fn icon_node_with_css(slot: u32, name: &str, classes: &str, css: &str) -> SnapshotNode {
    let attr = match name {
        "loader-2" => SnapshotAttr::new("glyph", SnapshotValue::Icon(zenui_icons_lucide::LOADER_2)),
        _ => SnapshotAttr::new("name", SnapshotValue::text(name.to_owned())),
    };
    SnapshotNode::Element(tw_fixture::element(
        node(slot),
        "icon",
        classes,
        css,
        vec![attr],
        None,
        SnapshotSemantics::default(),
        Vec::new(),
    ))
}

fn icon_node(slot: u32, name: &str, classes: &str) -> SnapshotNode {
    icon_node_with_css(slot, name, classes, "")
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

#[test]
fn stepped_and_intermediate_stop_spin_keyframes_are_rejected() {
    #[component]
    fn SteppedSpinApp() -> MountResult<MountPlan> {
        css! {
            @keyframes step-spin {
                0% { transform: rotate(0deg); animation-timing-function: steps(12, end); }
                100% { transform: rotate(360deg); }
            }
            @keyframes kink-spin {
                0% { transform: rotate(0deg); }
                12.5% { transform: rotate(200deg); }
                25% { transform: rotate(90deg); }
                50% { transform: rotate(180deg); }
                75% { transform: rotate(270deg); }
                100% { transform: rotate(360deg); }
            }
            .step-icon {
                width: 20px;
                height: 20px;
                animation: step-spin 1s linear infinite;
            }
            .kink-icon {
                width: 20px;
                height: 20px;
                animation: kink-spin 1s linear infinite;
            }
        }
        view! {
            <view class="flex flex-row gap-6 items-center justify-center bg-background" style="width: 300px; height: 120px">
                <icon glyph={zenui_icons_lucide::LOADER_2} class="step-icon text-foreground" />
                <icon glyph={zenui_icons_lucide::LOADER_2} class="kink-icon text-foreground" />
            </view>
        }
    }

    let mut runtime = Runtime::new();
    runtime
        .mount(|| view! { <SteppedSpinApp /> })
        .expect("mount stepped spin");
    let snapshot = runtime.presentation().expect("snapshot");
    let mut cache = SceneCache::new();
    let scene = build(&mut cache, &snapshot, &SceneEnv::default());
    let plan = scene.compositor_plan();
    assert!(
        plan.layers().is_empty(),
        "stepped and intermediate-stop spin keyframes must NOT offload as linear continuous spin"
    );
    assert!(
        plan.has_unoffloadable_cpu_animation(),
        "stepped and intermediate-stop spin keyframes must remain on CPU animation loop"
    );
    assert!(scene.cpu_frame_delay(&[]).is_some());
}

#[test]
fn backdrop_filter_under_opacity_group_or_sampling_spinner_rejects_offload() {
    // 1. `opacity-50` 旋转图标位于 `backdrop-invert` 容器之上：底衬色非恒定纯白，必须拒绝。
    let under_backdrop = PresentationSnapshot::new(
        vec![view_node(
            1,
            "flex items-center justify-center bg-white",
            "width: 300px; height: 200px",
            vec![view_node(
                2,
                "flex items-center justify-center p-6",
                "backdrop-filter: invert(1)",
                vec![view_node(
                    3,
                    "flex items-center justify-center p-2 opacity-50",
                    "",
                    vec![icon_node(
                        4,
                        "loader-2",
                        "size-4 animate-spin text-foreground",
                    )],
                )],
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let mut cache1 = SceneCache::new();
    let scene1 = build(&mut cache1, &under_backdrop, &SceneEnv::default());
    assert!(
        scene1.compositor_plan().layers().is_empty(),
        "opacity-group spinner over backdrop-filter must be rejected"
    );
    assert!(scene1.compositor_plan().has_unoffloadable_cpu_animation());

    // 2. 后绘相邻兄弟带 `backdrop-filter: blur(16px)`：虽边框盒距图标 6px 不重叠，但模糊输入域覆盖图标，必须拒绝。
    let adjacent_blur = PresentationSnapshot::new(
        vec![view_node(
            1,
            "relative bg-background",
            "width: 300px; height: 200px",
            vec![
                icon_node_with_css(
                    2,
                    "loader-2",
                    "animate-spin text-foreground",
                    "position: absolute; left: 40px; top: 40px; width: 16px; height: 16px",
                ),
                view_node(
                    3,
                    "bg-white/30",
                    "position: absolute; left: 64px; top: 30px; width: 80px; height: 60px; backdrop-filter: blur(16px)",
                    Vec::new(),
                ),
            ],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let mut cache2 = SceneCache::new();
    let scene2 = build(&mut cache2, &adjacent_blur, &SceneEnv::default());
    assert!(
        scene2.compositor_plan().layers().is_empty(),
        "spinner inside later backdrop-filter blur input outset must stay in main swapchain"
    );
    assert!(scene2.compositor_plan().has_unoffloadable_cpu_animation());
}

#[test]
fn transform_box_content_box_computes_exact_pivot_at_zero_and_quarter_turn() {
    let snapshot = PresentationSnapshot::new(
        vec![view_node(
            1,
            "relative bg-background",
            "width: 300px; height: 200px",
            vec![icon_node_with_css(
                2,
                "loader-2",
                "animate-spin text-foreground",
                "position: absolute; left: 40px; top: 50px; width: 32px; height: 16px; padding-left: 16px; transform-box: content-box; transform-origin: 50% 50%",
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let env = SceneEnv::default();
    let mut cache = SceneCache::new();
    let s0 = build(&mut cache, &snapshot, &env);
    let l0 = &s0.compositor_plan().layers()[0];
    // 边框盒 `[40..72, 50..66]`，左侧 `padding-left: 16px`，`content-box` 中心为 `(40 + 16 + 8, 50 + 8) = (64, 58)`。
    assert!(
        (l0.pivot_world.x - 64.0).abs() < 1e-3,
        "got {:?}",
        l0.pivot_world
    );
    assert!(
        (l0.pivot_world.y - 58.0).abs() < 1e-3,
        "got {:?}",
        l0.pivot_world
    );

    // 推进 250ms（90°）后，世界枢轴与未旋转原点必须保持完全不变，不随旋转相位漂移。
    cache.advance(Duration::from_millis(250));
    let s1 = build(&mut cache, &snapshot, &env);
    let l1 = &s1.compositor_plan().layers()[0];
    assert!(
        (l1.pivot_world.x - 64.0).abs() < 1e-3,
        "got {:?}",
        l1.pivot_world
    );
    assert!(
        (l1.pivot_world.y - 58.0).abs() < 1e-3,
        "got {:?}",
        l1.pivot_world
    );
    assert!(
        (l1.icon_origin_world.x - l0.icon_origin_world.x).abs() < 1e-3
            && (l1.icon_origin_world.y - l0.icon_origin_world.y).abs() < 1e-3,
        "unrotated icon origin must stay invariant across spin angles"
    );
}

#[test]
fn offscreen_spinner_sweeping_into_viewport_via_translate_or_origin_is_not_frozen() {
    // Case A：祖先平移把 `0°` 位置移到 `[-16..0]`（首帧离屏），但 `45°` 角会扫入视口正区间。
    let ancestor_translated = PresentationSnapshot::new(
        vec![view_node(
            1,
            "relative bg-background",
            "width: 600px; height: 400px",
            vec![view_node(
                2,
                "relative",
                "transform: translateX(100px)",
                vec![icon_node_with_css(
                    3,
                    "loader-2",
                    "animate-spin text-foreground",
                    "position: absolute; left: -116px; top: 100px; width: 16px; height: 16px",
                )],
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    // Case B：偏心 `transform-origin: 80px 8px`，`0°` 处于 `[-40..-24]` 离屏，但 `180°` 会扫入视口 `[104..120]`。
    let off_center_origin = PresentationSnapshot::new(
        vec![view_node(
            1,
            "relative bg-background",
            "width: 600px; height: 400px",
            vec![icon_node_with_css(
                2,
                "loader-2",
                "animate-spin text-foreground",
                "position: absolute; left: -40px; top: 100px; width: 16px; height: 16px; transform-origin: 80px 8px",
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    for (label, snap) in [
        ("ancestor translateX", ancestor_translated),
        ("off-center transform-origin", off_center_origin),
    ] {
        let mut cache = SceneCache::new();
        let scene = build(&mut cache, &snap, &SceneEnv::default());
        assert!(
            scene.compositor_plan().offscreen_covered().is_empty(),
            "{label} spinner sweeping into viewport must NOT be marked OffscreenCovered"
        );
        assert!(
            scene.cpu_frame_delay(&[]).is_some(),
            "{label} spinner must keep CPU animation active so it rotates into view"
        );
    }
}

#[test]
fn overlapping_sweep_spinners_reject_earlier_layer_for_independence() {
    let snapshot = PresentationSnapshot::new(
        vec![view_node(
            1,
            "relative bg-background",
            "width: 300px; height: 200px",
            vec![
                icon_node_with_css(
                    2,
                    "loader-2",
                    "animate-spin text-foreground",
                    "position: absolute; left: 40px; top: 40px; width: 16px; height: 16px",
                ),
                icon_node_with_css(
                    3,
                    "loader-2",
                    "animate-spin text-primary",
                    "position: absolute; left: 58px; top: 40px; width: 16px; height: 16px",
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
    // 两个 16×16 图标间距 2px，0° 时彼此不相交，但 45° 保守扫掠盒相交：早绘节点退回 CPU，晚绘节点保留。
    assert_eq!(plan.layers().len(), 1);
    assert_eq!(plan.layers()[0].id, CompositorAnimationId(node(3)));
    assert!(plan.has_unoffloadable_cpu_animation());
}

#[test]
fn scrolled_offscreen_spinners_classify_as_offscreen_covered_with_zero_cpu_delay() {
    for (label, css) in [
        (
            "positive y=2000",
            "position: absolute; left: 100px; top: 2000px; width: 16px; height: 16px",
        ),
        (
            "negative y=-2000",
            "position: absolute; left: 100px; top: -2000px; width: 16px; height: 16px",
        ),
    ] {
        let snapshot = PresentationSnapshot::new(
            vec![view_node(
                1,
                "relative bg-background",
                "width: 600px; height: 400px",
                vec![icon_node_with_css(
                    2,
                    "loader-2",
                    "animate-spin text-foreground",
                    css,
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
            "{label} offscreen spinner must not allocate a DComp layer"
        );
        assert_eq!(
            plan.offscreen_covered(),
            &[CompositorAnimationId(node(2))],
            "{label} genuinely offscreen spinner must be classified as OffscreenCovered"
        );
        assert_eq!(
            scene.cpu_frame_delay(&[]),
            None,
            "{label} offscreen spinner must sleep at 0 Hz CPU"
        );
    }
}

#[test]
fn offscreen_spinner_with_outline_or_ancestor_drop_shadow_bleed_is_not_frozen() {
    // 1. 自带宽外轮廓的离屏旋转图标：0° 刚好在视口外，45° 旋转后外轮廓进入视口。
    let outlined = PresentationSnapshot::new(
        vec![view_node(
            1,
            "relative bg-background",
            "width: 600px; height: 400px",
            vec![view_node(
                2,
                "relative",
                "transform: translate(-30px, 100px)",
                vec![icon_node_with_css(
                    3,
                    "loader-2",
                    "animate-spin text-foreground",
                    "position: absolute; left: 0px; top: 0px; width: 16px; height: 16px; outline: 12px solid red",
                )],
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    // 2. 祖先带 `filter: drop-shadow(50px 0px 0px red)` 的离屏偏心旋转图标：180° 时阴影投射进视口。
    let filtered_ancestor = PresentationSnapshot::new(
        vec![view_node(
            1,
            "relative bg-background",
            "width: 600px; height: 400px; filter: drop-shadow(50px 0px 0px red)",
            vec![icon_node_with_css(
                2,
                "loader-2",
                "animate-spin text-foreground",
                "position: absolute; left: -70px; top: 100px; width: 16px; height: 16px; transform-origin: 30px 8px",
            )],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    for (label, snap) in [
        ("outline bleed", outlined),
        ("ancestor drop-shadow", filtered_ancestor),
    ] {
        let mut cache = SceneCache::new();
        let scene = build(&mut cache, &snap, &SceneEnv::default());
        assert!(
            scene.compositor_plan().offscreen_covered().is_empty(),
            "{label} offscreen spinner must NOT be frozen as OffscreenCovered"
        );
        assert!(
            scene.cpu_frame_delay(&[]).is_some(),
            "{label} offscreen spinner must keep CPU animation active"
        );
    }
}
