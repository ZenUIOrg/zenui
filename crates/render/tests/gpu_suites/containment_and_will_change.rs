//! `will-change` Backdrop Root 隔离、`contain: paint`/`layout` 非 Backdrop Root 透传与
//! 圆角绘制裁剪、以及 `will-change: opacity` Tier 1B 跨 `1.0` 持久目标像素等价 GPU 测试。

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_presentation::{PresentationSnapshot, SnapshotElement, SnapshotNode};
use zenui_render::{
    GpuContext, GpuRenderer, InteractionPaths, PaintCache, PersistentTarget, RenderError,
    RenderTargetConfig, Scene, SceneCache, SceneEnv, Viewport, planned_encode_ops_for_target, wgpu,
};

fn gpu_context() -> Option<GpuContext> {
    match GpuContext::new() {
        Ok(ctx) => Some(ctx),
        Err(error @ (RenderError::NoAdapter | RenderError::NoDevice { .. })) => {
            eprintln!("skipping containment/will-change GPU test: {error}");
            None
        }
        Err(error) => panic!("unexpected GPU context error: {error}"),
    }
}

fn solid_canvas_theme(rgb: [u8; 4]) -> Theme {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color(rgb),
        )
        .expect("set background");
    theme
        .set(TokenId::Color(ColorToken::Surface), TokenValue::Color(rgb))
        .expect("set surface");
    theme
}

struct Pixels {
    data: Vec<u8>,
    row: u32,
    width: u32,
    height: u32,
}

impl Pixels {
    fn rgba(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(x < self.width && y < self.height, "({x},{y}) out of bounds");
        let i = (y * self.row + x * 4) as usize;
        [
            self.data[i + 2],
            self.data[i + 1],
            self.data[i],
            self.data[i + 3],
        ]
    }
}

fn readback(ctx: &GpuContext, texture: &wgpu::Texture, width: u16, height: u16) -> Pixels {
    let unpadded = u32::from(width) * 4;
    let row =
        unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = ctx.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("containment gpu readback"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = ctx.device().create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(u32::from(height)),
            },
        },
        wgpu::Extent3d {
            width: u32::from(width),
            height: u32::from(height),
            depth_or_array_layers: 1,
        },
    );
    ctx.queue().submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |res| res.expect("map readback"));
    ctx.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("gpu poll");
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .expect("mapped bytes")
        .to_vec();
    buffer.unmap();
    Pixels {
        data,
        row,
        width: u32::from(width),
        height: u32::from(height),
    }
}

fn render_full(
    ctx: &GpuContext,
    renderer: &mut GpuRenderer,
    scene: &Scene,
    width: u16,
    height: u16,
) -> Pixels {
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let target = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("containment full target"),
        size: wgpu::Extent3d {
            width: u32::from(width),
            height: u32::from(height),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut encoder = ctx.device().create_command_encoder(&Default::default());
    renderer
        .render(scene, &view, &mut encoder)
        .expect("render full");
    ctx.queue().submit([encoder.finish()]);
    readback(ctx, &target, width, height)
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
fn gpu_will_change_backdrop_root_vs_contain_paint_and_layout_passthrough_and_rounded_clip() {
    let Some(ctx) = gpu_context() else { return };
    let config =
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 320, 120).expect("target config");
    let mut renderer = GpuRenderer::new(&ctx, config);

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="position: relative; width: 320px; height: 120px; background: #ff0000">
                // Box A (x=10..60): `will-change: opacity`（即使 opacity == 1）创建 Backdrop Root：
                // 仅反色自身内部左半蓝条（变黄），阻断右半透明区后方的外层红底（保持纯红）。
                <view style="position: absolute; left: 10px; top: 10px; width: 50px; height: 50px; background: transparent; will-change: opacity">
                    <view style="position: absolute; left: 0px; top: 0px; width: 25px; height: 50px; background: #0000ff" />
                    <view style="position: absolute; left: 0px; top: 0px; width: 50px; height: 50px; background: transparent; backdrop-filter: invert(100%)" />
                </view>
                // Box B (x=70..120): `will-change: filter` 创建 Backdrop Root（同样左半反色内蓝变黄、右半阻断外红）。
                <view style="position: absolute; left: 70px; top: 10px; width: 50px; height: 50px; background: transparent; will-change: filter">
                    <view style="position: absolute; left: 0px; top: 0px; width: 25px; height: 50px; background: #0000ff" />
                    <view style="position: absolute; left: 0px; top: 0px; width: 50px; height: 50px; background: transparent; backdrop-filter: invert(100%)" />
                </view>
                // Box C (x=130..180): `contain: paint` 不构成 Backdrop Root，外层红底透传并反色成青色 (0, 255, 255)。
                <view style="position: absolute; left: 130px; top: 10px; width: 50px; height: 50px; background: transparent; contain: paint">
                    <view style="width: 50px; height: 50px; background: transparent; backdrop-filter: invert(100%)" />
                </view>
                // Box D (x=190..240): `contain: layout` 不构成 Backdrop Root，外层红底透传并反色成青色 (0, 255, 255)。
                <view style="position: absolute; left: 190px; top: 10px; width: 50px; height: 50px; background: transparent; contain: layout">
                    <view style="width: 50px; height: 50px; background: transparent; backdrop-filter: invert(100%)" />
                </view>
                // Box E (x=250..300): `contain: paint; border: 6px solid blue; border-radius: 16px`
                // 按内边距盒 + 内圆角（10px）裁剪绿色溢出子项：内边距区见绿、6px 边框环见蓝（不被子项覆盖）、外圆角与盒外见红。
                <view style="position: absolute; left: 250px; top: 10px; width: 50px; height: 50px; background: transparent; contain: paint; border: 6px solid #0000ff; border-radius: 16px">
                    <view style="width: 80px; height: 80px; background: #00ff00" />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = app.presentation().expect("snapshot");
    let env = SceneEnv::default().with_theme(solid_canvas_theme([255, 0, 0, 255]));
    let scene = Scene::build_with(
        &snap,
        Viewport::new(320.0, 120.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
    )
    .expect("scene");
    let px = render_full(&ctx, &mut renderer, &scene, 320, 120);

    // A / B：左半内蓝条经 `invert(100%)` 变为纯黄 `(255, 255, 0)`（证明 backdrop-filter 活跃非空洞），
    // 右半透明区阻断外层红底保持纯红 `(255, 0, 0)`（证明确为 Backdrop Root）。
    let pa_inner = px.rgba(20, 35);
    let pa_outer = px.rgba(48, 35);
    let pb_inner = px.rgba(80, 35);
    let pb_outer = px.rgba(108, 35);
    assert!(
        pa_inner[0] > 240 && pa_inner[1] > 240 && pa_inner[2] < 15,
        "will-change: opacity backdrop-filter must invert inner blue -> yellow, got {pa_inner:?}"
    );
    assert!(
        pa_outer[0] > 240 && pa_outer[1] < 15 && pa_outer[2] < 15,
        "will-change: opacity must create Backdrop Root and block outer red backdrop, got {pa_outer:?}"
    );
    assert!(
        pb_inner[0] > 240 && pb_inner[1] > 240 && pb_inner[2] < 15,
        "will-change: filter backdrop-filter must invert inner blue -> yellow, got {pb_inner:?}"
    );
    assert!(
        pb_outer[0] > 240 && pb_outer[1] < 15 && pb_outer[2] < 15,
        "will-change: filter must create Backdrop Root and block outer red backdrop, got {pb_outer:?}"
    );

    // C / D：`contain: paint` 与 `contain: layout` 不创建 Backdrop Root -> 外层红底反色为青 `(0, 255, 255)`。
    let pc = px.rgba(155, 35);
    let pd = px.rgba(215, 35);
    assert!(
        pc[0] < 15 && pc[1] > 240 && pc[2] > 240,
        "contain: paint must NOT create Backdrop Root (backdrop-filter sees red -> cyan), got {pc:?}"
    );
    assert!(
        pd[0] < 15 && pd[1] > 240 && pd[2] > 240,
        "contain: layout must NOT create Backdrop Root (backdrop-filter sees red -> cyan), got {pd:?}"
    );

    // E：`contain: paint` + 非零边框圆角按内边距盒与内圆角（10px）裁剪绿色溢出子项。
    let pe_in = px.rgba(275, 35);
    let pe_border = px.rgba(253, 35);
    let pe_inner_arc = px.rgba(257, 17);
    let pe_corner = px.rgba(251, 11);
    let pe_out = px.rgba(310, 35);
    assert!(
        pe_in[0] < 15 && pe_in[1] > 240 && pe_in[2] < 15,
        "inside contain: paint padding box must be green, got {pe_in:?}"
    );
    assert!(
        pe_border[0] < 15 && pe_border[1] < 15 && pe_border[2] > 240,
        "border ring outside contain: paint padding box must stay blue (not painted over by green child), got {pe_border:?}"
    );
    assert!(
        pe_inner_arc[0] < 15 && pe_inner_arc[1] < 15 && pe_inner_arc[2] > 240,
        "inner 10px rounded corner pocket at (257, 17) must stay blue border (proving inner-radius arc clips green child), got {pe_inner_arc:?}"
    );
    assert!(
        pe_corner[0] > 240 && pe_corner[1] < 15 && pe_corner[2] < 15,
        "rounded corner outside contain: paint outer radius must stay red, got {pe_corner:?}"
    );
    assert!(
        pe_out[0] > 240 && pe_out[1] < 15 && pe_out[2] < 15,
        "overflow outside contain: paint box must be clipped back to red, got {pe_out:?}"
    );
}

#[test]
fn gpu_will_change_opacity_tier1b_persistent_target_matches_full_render_pixel_for_pixel() {
    let Some(ctx) = gpu_context() else { return };
    let config =
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 200, 120).expect("target config");
    let mut renderer = GpuRenderer::new(&ctx, config);

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="position: relative; width: 200px; height: 120px; background: #204080">
                <view
                    aria:label="card"
                    class="opacity-100 hover:opacity-50"
                    style="position: absolute; left: 20px; top: 20px; width: 80px; height: 60px; background: #ff4020; will-change: opacity; clip-path: inset(4px round 6px)"
                />
                <view style="position: absolute; left: 120px; top: 20px; width: 60px; height: 60px; background: #30c050" />
            </view>
        }
    })
    .expect("mount");

    let snap = app.presentation().expect("snapshot");
    let card = snap
        .find_label("card")
        .map(SnapshotElement::id)
        .expect("card");
    let viewport = Viewport::new(200.0, 120.0, 1.0).expect("vp");
    let base_env = SceneEnv::default().with_theme(solid_canvas_theme([32, 64, 128, 255]));
    let hover_env = base_env.clone().with_hovered(Some(card));
    let hover_paths = InteractionPaths::new(path_to_root(&snap, card), vec![], vec![], 1);

    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let mut persistent = PersistentTarget::new();

    // Frame 0: opacity = 1.0 基线。
    let s0 = Scene::build_cached(
        &snap,
        viewport,
        &base_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s0");
    let _ = paint.prepare(&s0);
    let mut enc0 = ctx.device().create_command_encoder(&Default::default());
    let st0 = renderer
        .render_prepared_persistent(&s0, &mut paint, &mut persistent, &mut enc0)
        .expect("render 0");
    ctx.queue().submit([enc0.finish()]);
    persistent.commit_submitted(s0.build_id(), !st0.partial_encode());
    paint.commit();

    // Frame 1 (1.0 -> 0.5) 与 Frame 2 (0.5 -> 1.0) 均验证 Tier 1B 增量发射 + 局部编码 + 0 像素差异。
    for (step, (env, paths)) in [
        (&hover_env, &hover_paths),
        (&base_env, &InteractionPaths::default()),
    ]
    .into_iter()
    .enumerate()
    {
        let sc = Scene::build_cached(&snap, viewport, env, paths, &mut cache).expect("scene");
        assert_eq!(sc.layout_stats().full_rebuilds(), 0, "step {step}");
        assert!(
            sc.layout_stats().nodes_emitted() <= 2,
            "step {step} expected Tier 1B, emitted={}",
            sc.layout_stats().nodes_emitted()
        );
        let _ = paint.prepare(&sc);
        let planned = planned_encode_ops_for_target(&sc, &paint, &persistent, 1.0);
        let mut enc = ctx.device().create_command_encoder(&Default::default());
        let rstats = renderer
            .render_prepared_persistent(&sc, &mut paint, &mut persistent, &mut enc)
            .expect("render persistent");
        ctx.queue().submit([enc.finish()]);
        persistent.commit_submitted(sc.build_id(), !rstats.partial_encode());
        paint.commit();
        assert!(
            planned.1 && rstats.partial_encode(),
            "step {step} must partial-encode"
        );
        assert_eq!(
            (rstats.ops_encoded(), rstats.partial_encode()),
            planned,
            "step {step} ops_encoded parity"
        );

        let persistent_px = readback(&ctx, persistent.texture().expect("tex"), 200, 120);
        let oracle_scene = Scene::build_with(&snap, viewport, env, paths).expect("oracle");
        let oracle_px = render_full(&ctx, &mut renderer, &oracle_scene, 200, 120);
        let mut diffs = 0u32;
        for y in 0..120 {
            for x in 0..200 {
                if persistent_px.rgba(x, y) != oracle_px.rgba(x, y) {
                    diffs += 1;
                }
            }
        }
        assert_eq!(
            diffs, 0,
            "step {step}: persistent Tier 1B pixels must match full oracle"
        );
    }
}
