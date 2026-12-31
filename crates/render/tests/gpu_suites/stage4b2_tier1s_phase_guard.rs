//! `Tier-1S` 跨帧 Tier-0/Tier-1 阶段一致性与边界拒收回归测试：
//! 1. 夹击滚动容器的静止 `VelloOnly` 兄弟节点（`border: 2px dotted`）不得触发 `Tier-1S`
//!    跨帧阶段切换（`Bgra8Unorm` 与 `Rgba16Float` 均要求 `scroll_blitted == false` 且 `0 LSB`）；
//! 2. 滚动新入视口的 `VelloOnly` 子项（虚点边框）不得激活 `Tier-1S` 且保持 `0 LSB`；
//! 3. 触发内圆角夹紧的圆角实线边框（`border-radius: 3px; border: 4px solid`）被 `Tier-1S` 拒收。

use zenui::prelude::*;
use zenui_presentation::{PresentationSnapshot, SnapshotNode};
use zenui_render::zenui_gpu::{
    Extent3d, RenderDevice, TextureDescriptor, TextureFormat, TextureUsages, TextureViewDescriptor,
};
use zenui_render::{
    GpuRenderer, InteractionPaths, PaintCache, PersistentTarget, RenderTargetConfig, Scene,
    SceneCache, SceneEnv, ScrollDecoupleRejection, ScrollOffset, Viewport,
};

use super::context;

fn unpack_readback(rb: &zenui_render::zenui_gpu::ReadbackPixels, w: u32, h: u32) -> Vec<u8> {
    let bpp = rb.format.bytes_per_pixel() as usize;
    let mut out = Vec::with_capacity((w as usize) * (h as usize) * bpp);
    for y in 0..h as usize {
        let row = y * (rb.bytes_per_row as usize);
        out.extend_from_slice(&rb.bytes[row..row + (w as usize) * bpp]);
    }
    out
}

fn render_fresh(
    renderer: &mut GpuRenderer,
    scene: &Scene,
    w: u32,
    h: u32,
    format: TextureFormat,
) -> Vec<u8> {
    let dev = renderer.backend_device().clone();
    let tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("tier1s guard fresh"),
            w,
            h,
            format,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("fresh tex");
    let view = dev
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("fresh view");
    let mut rec = dev.create_command_recorder(Some("tier1s guard fresh rec"));
    renderer
        .render_with_recorder(scene, view, &mut rec)
        .expect("render fresh");
    dev.submit(dev.finish_recorder(rec)).expect("submit fresh");
    let rb = dev
        .readback_texture(tex, Extent3d::d2(w, h), format)
        .expect("readback fresh");
    dev.destroy_texture_view(view);
    dev.destroy_texture(tex);
    unpack_readback(&rb, w, h)
}

fn readback_persistent(
    renderer: &GpuRenderer,
    persistent: &PersistentTarget,
    w: u32,
    h: u32,
    format: TextureFormat,
) -> Vec<u8> {
    let tex = persistent.texture_id().expect("persistent texture");
    let rb = renderer
        .backend_device()
        .readback_texture(tex, Extent3d::d2(w, h), format)
        .expect("readback persistent");
    unpack_readback(&rb, w, h)
}

fn max_byte_diff(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| x.abs_diff(y))
        .max()
        .unwrap_or(0)
}

fn mount_snapshot(f: impl FnOnce() -> MountResult<MountPlan> + 'static) -> PresentationSnapshot {
    let mut app = Runtime::new();
    app.mount(f).expect("mount");
    app.presentation().expect("snapshot")
}

fn find_node_by_label(snap: &PresentationSnapshot, target: &str) -> NodeId {
    fn visit(node: &SnapshotNode, target: &str) -> Option<NodeId> {
        let SnapshotNode::Element(el) = node else {
            return None;
        };
        if el.semantics().label() == Some(target) {
            return Some(el.id());
        }
        for child in el.children() {
            if let Some(found) = visit(child, target) {
                return Some(found);
            }
        }
        None
    }
    for root in snap.roots() {
        if let Some(found) = visit(root, target) {
            return found;
        }
    }
    panic!("missing label `{target}`");
}

fn assert_scroll_rejected_and_bit_exact(
    ctx: &zenui_render::GpuContext,
    snap: &PresentationSnapshot,
    scroll_node: Option<NodeId>,
    scroll_y: i32,
    format: TextureFormat,
) {
    let vp = Viewport::new(320.0, 200.0, 1.0).expect("vp");
    let cfg = RenderTargetConfig::new(format, 320, 200).expect("cfg");
    let mut renderer = GpuRenderer::new(ctx, cfg);
    let dev = renderer.backend_device().clone();
    let mut persistent = PersistentTarget::new();
    let mut paint = PaintCache::new();
    let mut scache = SceneCache::new();

    let env0 = SceneEnv::default();
    let scene0 = Scene::build_cached(snap, vp, &env0, &InteractionPaths::default(), &mut scache)
        .expect("scene0");
    let mut rec0 = dev.create_command_recorder(Some("tier1s guard f0"));
    let st0 = renderer
        .render_prepared_persistent_with_recorder(&scene0, &mut paint, &mut persistent, &mut rec0)
        .expect("render f0");
    dev.submit(dev.finish_recorder(rec0)).expect("submit f0");
    paint.commit();
    persistent.commit_submitted(scene0.build_id(), !st0.partial_encode());

    let env1 = match scroll_node {
        Some(id) => {
            SceneEnv::default().with_scroll_offsets(vec![(id, ScrollOffset::new(0, scroll_y))])
        }
        None => SceneEnv::default().with_scroll_offset(scroll_y),
    };
    let scene1 = Scene::build_cached(snap, vp, &env1, &InteractionPaths::default(), &mut scache)
        .expect("scene1");
    let mut rec1 = dev.create_command_recorder(Some("tier1s guard f1"));
    let st1 = renderer
        .render_prepared_persistent_with_recorder(&scene1, &mut paint, &mut persistent, &mut rec1)
        .expect("render f1");
    dev.submit(dev.finish_recorder(rec1)).expect("submit f1");
    paint.commit();
    persistent.commit_submitted(scene1.build_id(), !st1.partial_encode());

    assert!(
        !st1.scroll_blitted(),
        "VelloOnly neighbor/entry must block Tier-1S scroll blit on {format:?}"
    );
    let actual = readback_persistent(&renderer, &persistent, 320, 200, format);
    let expected = render_fresh(&mut renderer, &scene1, 320, 200, format);
    assert_eq!(
        max_byte_diff(&actual, &expected),
        0,
        "fallback scroll render on {format:?} must be 0-LSB bit-identical to full-frame render"
    );
}

#[test]
fn gpu_stage4b2_tier1s_blocks_vello_phase_switch_and_inner_clamped_border() {
    let Some(ctx) = context() else { return };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();

    // 1. 静止 `VelloOnly` 兄弟（前后夹击滚动容器）不得在滚动后触发 Tier-0 <-> Tier-1 阶段切换。
    let bracketed_snap = mount_snapshot(|| {
        view! {
            <view style="position: relative; width: 320px; height: 200px; background: #000000">
                <view style="position: absolute; top: 0px; left: 0px; width: 200px; height: 200px; border: 2px dotted #ffffff; background: #111111" />
                <view
                    label="scroller"
                    style="position: absolute; top: 0px; left: 0px; width: 200px; height: 200px; overflow-y: scroll; display: flex; flex-direction: column; background: #000000"
                >
                    <text style="width: 200px; height: 24px; margin-top: 60px; background: #ffffff; color: #000000; font-size: 16px">"Hello Tier-1S"</text>
                    <view style="width: 200px; height: 300px; background: #000000" />
                </view>
                <view style="position: absolute; top: 20px; left: 200px; width: 20px; height: 30px; border: 2px dotted #ffffff; background: #222222" />
            </view>
        }
    });
    let scroller_id = find_node_by_label(&bracketed_snap, "scroller");
    for format in [TextureFormat::Bgra8Unorm, TextureFormat::Rgba16Float] {
        assert_scroll_rejected_and_bit_exact(&ctx, &bracketed_snap, Some(scroller_id), 40, format);
    }

    // 2. 帧 0 纯 Tier-0 SDF，帧 1 滚动新入视口的 `VelloOnly` 子项必须同时被规划器与 GPU 门禁拒收。
    let newly_entering_vello = mount_snapshot(|| {
        view! {
            <view style="width: 320px; background: #000000; display: flex; flex-direction: column">
                <text style="width: 200px; height: 24px; margin-top: 60px; background: #ffffff; color: #000000; font-size: 16px">"Pure Frame 0"</text>
                <view style="width: 200px; height: 140px; background: #1e293b" />
                <view style="width: 200px; height: 40px; border: 2px dotted #ffffff; background: #222222" />
                <view style="width: 200px; height: 200px; background: #000000" />
            </view>
        }
    });
    assert_scroll_rejected_and_bit_exact(
        &ctx,
        &newly_entering_vello,
        None,
        40,
        TextureFormat::Bgra8Unorm,
    );

    // 3. 触发内圆角夹紧（单角 `25px` 扣除 `10px` 边框后 `15 > inner_w=10`）与非等宽圆角实线边框必须被拒收。
    let clamped_border_snap = mount_snapshot(|| {
        view! {
            <view style="width: 320px; background: #000000; display: flex; flex-direction: column">
                <view style="width: 30px; height: 30px; margin-top: 60px; border-top-left-radius: 25px; border: 10px solid #ffffff; background: #3b82f6" />
                <view style="width: 200px; height: 300px; background: #000000" />
            </view>
        }
    });
    let vp = Viewport::new(320.0, 200.0, 1.0).expect("vp");
    let mut scache = SceneCache::new();
    let mut paint = PaintCache::new();
    let s0 = Scene::build_cached(
        &clamped_border_snap,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut scache,
    )
    .expect("s0");
    paint.prepare(&s0);
    paint.commit();
    let s1 = Scene::build_cached(
        &clamped_border_snap,
        vp,
        &SceneEnv::default().with_scroll_offset(30),
        &InteractionPaths::default(),
        &mut scache,
    )
    .expect("s1");
    paint.prepare(&s1);
    assert_eq!(
        paint.plan_tier1s_scroll((320, 200), false),
        Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation)
    );
    assert_scroll_rejected_and_bit_exact(
        &ctx,
        &clamped_border_snap,
        None,
        30,
        TextureFormat::Bgra8Unorm,
    );

    assert_eq!(dev.live_resource_counts(), baseline);
}
