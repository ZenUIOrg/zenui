//! Stage 3B-1 端到端 GPU 回归与 4K 模糊基准套件（挂入 `tests/gpu.rs` 串行执行）：
//! 1. 纯 `zenui-gpu::RenderBackend` / `RenderDevice` / `CommandRecorder` 渲染与零句柄泄漏校验；
//! 2. 硬件双线性 `filter.wgsl` 零串槽渗色、跨帧零脏 gutter 残留与多级降采样金字塔边界安全回归；
//! 3. `mask_accum_a/b` 迁移至 `R8Unorm` 后多层 `luminance`/`alpha` 与 `subtract`/`intersect`/`exclude` 像素精确度；
//! 4. WARP 软件回退适配器无头设备创建与清屏回读闭环；
//! 5. 4K (`3840×2160`) 硬件双线性模糊显式基准用例（`--release -- --ignored --nocapture`）。

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_presentation::PresentationSnapshot;
use zenui_render::gpu::PlatformBackend;
use zenui_render::zenui_gpu::{
    ClearColor, CommandRecorder, DeviceRequest, Extent3d, LiveResourceCounts, RenderBackend,
    RenderDevice, TextureDescriptor, TextureFormat, TextureUsages, TextureViewDescriptor,
};
use zenui_render::{
    GpuContext, GpuRenderer, InteractionPaths, PaintCache, PersistentTarget, RenderError,
    RenderTargetConfig, Scene, SceneEnv, Viewport,
};

fn gpu_context() -> Option<GpuContext> {
    match GpuContext::new() {
        Ok(ctx) => Some(ctx),
        Err(error @ (RenderError::NoAdapter | RenderError::NoDevice { .. })) => {
            eprintln!("skipping Stage 3B-1 GPU test: {error}");
            None
        }
        Err(error) => panic!("unexpected GPU context error: {error}"),
    }
}

fn white_canvas_theme() -> Theme {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color([255, 255, 255, 255]),
        )
        .expect("set background");
    theme
        .set(
            TokenId::Color(ColorToken::Surface),
            TokenValue::Color([255, 255, 255, 255]),
        )
        .expect("set surface");
    theme
}

fn build_scene(snap: &PresentationSnapshot, w: u16, h: u16, env: &SceneEnv) -> Scene {
    let vp = Viewport::new(f32::from(w), f32::from(h), 1.0).expect("viewport");
    Scene::build_with(snap, vp, env, &InteractionPaths::default()).expect("build scene")
}

/// 将 `Bgra8Unorm` 回读字节转为 `[r, g, b, a]`。
fn bgra_to_rgba(bgra: [u8; 4]) -> [u8; 4] {
    [bgra[2], bgra[1], bgra[0], bgra[3]]
}

#[test]
fn stage3b1_gpu_renderer_via_zenui_gpu_recorder_and_zero_leak_on_drop() {
    let Some(ctx) = gpu_context() else {
        return;
    };
    let backend = ctx.backend_device();
    assert_eq!(backend.live_resource_counts(), LiveResourceCounts::ZERO);

    let env = SceneEnv::default().with_theme(white_canvas_theme());
    let w = 256u16;
    let h = 160u16;
    {
        let config =
            RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("config");
        let mut renderer = GpuRenderer::new(&ctx, config);
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();

        let target_tex = backend
            .create_texture(&TextureDescriptor::d2(
                Some("stage3b1 recorder target"),
                u32::from(w),
                u32::from(h),
                TextureFormat::Bgra8Unorm,
                TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::COPY_SRC
                    | TextureUsages::COPY_DST,
            ))
            .expect("target texture");
        let target_view = backend
            .create_texture_view(target_tex, &TextureViewDescriptor::default())
            .expect("target view");

        // 帧 1：覆盖 SDF 矩形/阴影/文字 + 隔离不透明度组 + CSS filter + mask + backdrop-filter。
        let mut rt = Runtime::new();
        rt.mount(|| {
            view! {
                <view style="position: relative; width: 256px; height: 160px">
                    <view style="position: absolute; left: 10px; top: 10px; width: 50px; height: 50px; background: rgb(220, 40, 40); border-radius: 8px; opacity: 0.6" />
                    <view style="position: absolute; left: 80px; top: 16px; width: 48px; height: 48px; background: rgb(0, 180, 0); filter: blur(6px) drop-shadow(6px 6px 2px rgb(0, 0, 200))" />
                    <view style="position: absolute; left: 150px; top: 16px; width: 64px; height: 64px; background: rgb(255, 160, 0); mask-image: linear-gradient(90deg, rgb(255, 255, 255), rgba(0, 0, 0, 0)), linear-gradient(180deg, rgb(255, 255, 255), rgba(0, 0, 0, 0)); mask-mode: luminance, alpha; mask-composite: intersect" />
                    <view style="position: absolute; left: 20px; top: 96px; width: 120px; height: 40px; background: rgb(30, 80, 220)" />
                    <view style="position: absolute; left: 40px; top: 102px; width: 80px; height: 28px; background: rgba(255, 255, 255, 0.25); backdrop-filter: blur(6px)" />
                </view>
            }
        })
        .expect("mount");
        let scene = build_scene(&rt.presentation().expect("snap"), w, h, &env);

        let mut rec = backend.create_command_recorder(Some("stage3b1 direct frame"));
        renderer
            .render_with_recorder(&scene, target_view, &mut rec)
            .expect("render via CommandRecorder");
        let cmd = backend.finish_recorder(rec);
        backend.submit(cmd).expect("submit direct frame");

        let px = ctx
            .readback_texture(
                target_tex,
                Extent3d::d2(u32::from(w), u32::from(h)),
                TextureFormat::Bgra8Unorm,
            )
            .expect("readback direct frame");
        let green_center = bgra_to_rgba(px.pixel_4(104, 40).expect("pixel"));
        assert!(
            green_center[1] > 120 && green_center[0] < 120,
            "blurred green box must render via RenderBackend recorder, got {green_center:?}"
        );

        // 帧 2：经 `PersistentTarget` + `render_prepared_persistent_with_recorder` 渲染并回读。
        let mut rec2 = backend.create_command_recorder(Some("stage3b1 persistent frame"));
        renderer
            .render_prepared_persistent_with_recorder(
                &scene,
                &mut paint,
                &mut persistent,
                &mut rec2,
            )
            .expect("render persistent via CommandRecorder");
        let cmd2 = backend.finish_recorder(rec2);
        backend.submit(cmd2).expect("submit persistent frame");
        persistent.commit_submitted(scene.build_id(), true);

        let p_tex_id = persistent
            .texture_id()
            .expect("managed persistent texture id");
        let p_px = ctx
            .readback_texture(
                p_tex_id,
                Extent3d::d2(u32::from(w), u32::from(h)),
                TextureFormat::Bgra8Unorm,
            )
            .expect("readback persistent frame");
        assert_eq!(
            p_px.pixel_4(104, 40),
            px.pixel_4(104, 40),
            "persistent target pixel must match direct render"
        );

        backend.destroy_texture_view(target_view);
        backend.destroy_texture(target_tex);
    }

    assert_eq!(
        backend.live_resource_counts(),
        LiveResourceCounts::ZERO,
        "dropping GpuRenderer and PersistentTarget must leave zero leaked GPU handles"
    );
}

#[test]
fn stage3b1_hardware_bilinear_zero_cross_slot_bleed_and_zero_dirty_gutter_across_frames() {
    let Some(ctx) = gpu_context() else {
        return;
    };
    let backend = ctx.backend_device();
    let env = SceneEnv::default().with_theme(white_canvas_theme());
    let w = 256u16;
    let h = 160u16;
    let config =
        RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("config");
    let mut renderer = GpuRenderer::new(&ctx, config);
    let target_tex = backend
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 bleed target"),
            u32::from(w),
            u32::from(h),
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target tex");
    let target_view = backend
        .create_texture_view(target_tex, &TextureViewDescriptor::default())
        .expect("target view");

    // 帧 1：用满屏亮洋红 `rgb(255, 0, 255)` + 大半径金字塔模糊 `blur(16px)` 充分写脏 `ScratchB`/`ScratchC`/`LevelOutput`。
    let mut rt1 = Runtime::new();
    rt1.mount(|| {
        view! {
            <view style="position: relative; width: 256px; height: 160px">
                <view style="position: absolute; left: 0px; top: 0px; width: 256px; height: 160px; background: rgb(255, 0, 255); filter: blur(16px)" />
            </view>
        }
    })
    .expect("mount frame 1");
    let scene1 = build_scene(&rt1.presentation().expect("snap1"), w, h, &env);
    let mut rec1 = backend.create_command_recorder(Some("dirty pool frame 1"));
    renderer
        .render_with_recorder(&scene1, target_view, &mut rec1)
        .expect("render frame 1");
    backend
        .submit(backend.finish_recorder(rec1))
        .expect("submit frame 1");

    // 帧 2（复用同一渲染器与池化纹理）：同深度并排排布纯红 `blur(3px)`、纯蓝 `blur(12px)`（金字塔）与 1×1 极小过滤元素。
    let mut rt2 = Runtime::new();
    rt2.mount(|| {
        view! {
            <view style="position: relative; width: 256px; height: 160px">
                <view style="position: absolute; left: 16px; top: 30px; width: 44px; height: 44px; background: rgb(255, 0, 0); filter: blur(3px)" />
                <view style="position: absolute; left: 130px; top: 30px; width: 44px; height: 44px; background: rgb(0, 0, 255); filter: blur(12px)" />
                <view style="position: absolute; left: 220px; top: 120px; width: 1px; height: 1px; background: rgb(0, 200, 0); filter: blur(2px)" />
            </view>
        }
    })
    .expect("mount frame 2");
    let scene2 = build_scene(&rt2.presentation().expect("snap2"), w, h, &env);
    let mut rec2 = backend.create_command_recorder(Some("clean slots frame 2"));
    renderer
        .render_with_recorder(&scene2, target_view, &mut rec2)
        .expect("render frame 2");
    backend
        .submit(backend.finish_recorder(rec2))
        .expect("submit frame 2");

    let px = ctx
        .readback_texture(
            target_tex,
            Extent3d::d2(u32::from(w), u32::from(h)),
            TextureFormat::Bgra8Unorm,
        )
        .expect("readback frame 2");

    // 1. 纯红槽位中心与水平光晕不得混入任何上一帧洋红（B 通道）或隔壁蓝槽位渗色。
    let red_center = bgra_to_rgba(px.pixel_4(38, 52).expect("red center"));
    assert!(
        red_center[0] >= 250 && red_center[1] <= 5 && red_center[2] <= 5,
        "red blur(3px) center must stay pure red without magenta/blue bleed, got {red_center:?}"
    );
    // 红色在白底上模糊：R 恒 255，G 与 B 必须同步从 0 单调升向 255（绝不出现 B > G + 4 的洋红/蓝色渗入）。
    for x in 58..72 {
        let p = bgra_to_rgba(px.pixel_4(x, 52).expect("red halo"));
        assert!(
            p[0] >= 250 && (i16::from(p[1]) - i16::from(p[2])).abs() <= 4,
            "red halo at x={x} must remain clean red-on-white without blue/magenta bleed, got {p:?}"
        );
    }
    let red_halo_near = bgra_to_rgba(px.pixel_4(61, 52).expect("near halo"));
    let red_halo_far = bgra_to_rgba(px.pixel_4(66, 52).expect("far halo"));
    assert!(
        red_halo_near[1] < red_halo_far[1] && red_halo_near[1] > 50 && red_halo_near[1] < 245,
        "red blur(3px) halo must decay monotonically: near={red_halo_near:?} far={red_halo_far:?}"
    );

    // 2. 纯蓝金字塔模糊槽位中心与四周不得混入任何红色或上一帧洋红（R 必须接近 G）。
    let blue_center = bgra_to_rgba(px.pixel_4(152, 52).expect("blue center"));
    assert!(
        blue_center[2] >= 245 && (i16::from(blue_center[0]) - i16::from(blue_center[1])).abs() <= 4,
        "blue blur(12px) pyramid center must have zero red/magenta bleed, got {blue_center:?}"
    );
    for x in 105..195 {
        let p = bgra_to_rgba(px.pixel_4(x, 52).expect("blue halo"));
        assert!(
            (i16::from(p[0]) - i16::from(p[1])).abs() <= 4,
            "blue blur(12px) pyramid at x={x} must have zero red/magenta bleed, got {p:?}"
        );
    }

    // 3. 远离所有槽位的白底必须严格为纯白（零上一帧洋红残留）。
    let bg_corner = bgra_to_rgba(px.pixel_4(2, 155).expect("bg corner"));
    assert_eq!(
        bg_corner,
        [255, 255, 255, 255],
        "white background must have zero magenta residue from frame 1"
    );

    backend.destroy_texture_view(target_view);
    backend.destroy_texture(target_tex);
    drop(renderer);
    assert_eq!(backend.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn stage3b1_r8unorm_mask_accum_multilayer_luminance_and_composites() {
    let Some(ctx) = gpu_context() else {
        return;
    };
    let backend = ctx.backend_device();
    let env = SceneEnv::default().with_theme(white_canvas_theme());
    let w = 240u16;
    let h = 100u16;
    let config =
        RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("config");
    let mut renderer = GpuRenderer::new(&ctx, config);
    let target_tex = backend
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 r8 mask target"),
            u32::from(w),
            u32::from(h),
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target tex");
    let target_view = backend
        .create_texture_view(target_tex, &TextureViewDescriptor::default())
        .expect("target view");

    // 左侧：2 层蒙版（上层左半白 0–50%、右半黑 50–100%；下层 0–25% 黑、25–100% 白，`mask-mode: luminance, luminance`，`mask-composite: subtract`）：
    // W3C 顺序底到顶：step 0 (bottom: 0–25% = 0, 25–100% = 1) -> accum_a；step 1 (top: 0–50% = 1, 50–100% = 0, subtract: s*(1-d))
    // 若 R8Unorm 误读 `.a`（恒为 1.0），subtract/exclude/intersect 都会被破坏！
    // 右侧：3 层蒙版触发 `accum_a -> accum_b -> accum_a` 完整乒乓（`exclude`）。
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 240px; height: 100px">
                <view style="position: absolute; left: 10px; top: 10px; width: 80px; height: 80px; background: rgb(255, 0, 0); mask-image: linear-gradient(90deg, rgb(255, 255, 255) 0% 50%, rgb(0, 0, 0) 50% 100%), linear-gradient(90deg, rgb(0, 0, 0) 0% 25%, rgb(255, 255, 255) 25% 100%); mask-mode: luminance, luminance; mask-composite: subtract" />
                <view style="position: absolute; left: 120px; top: 10px; width: 80px; height: 80px; background: rgb(0, 0, 255); mask-image: linear-gradient(90deg, rgb(255, 255, 255) 0% 50%, rgb(0, 0, 0) 50% 100%), linear-gradient(180deg, rgb(255, 255, 255) 0% 50%, rgb(0, 0, 0) 50% 100%), linear-gradient(90deg, rgb(0, 0, 0), rgb(0, 0, 0)); mask-mode: luminance, luminance, luminance; mask-composite: exclude, add" />
            </view>
        }
    })
    .expect("mount mask test");
    let scene = build_scene(&rt.presentation().expect("snap"), w, h, &env);
    let mut rec = backend.create_command_recorder(Some("stage3b1 r8 mask"));
    renderer
        .render_with_recorder(&scene, target_view, &mut rec)
        .expect("render mask scene");
    backend
        .submit(backend.finish_recorder(rec))
        .expect("submit mask scene");

    let px = ctx
        .readback_texture(
            target_tex,
            Extent3d::d2(u32::from(w), u32::from(h)),
            TextureFormat::Bgra8Unorm,
        )
        .expect("readback mask scene");

    // 左侧元素 [10..90]:
    // - x = 20 (12.5%): top=1, bottom=0 -> subtract `s*(1-d) = 1` -> 纯红！
    // - x = 40 (37.5%): top=1, bottom=1 -> subtract `s*(1-d) = 0` -> 透明 -> 纯白！
    // - x = 70 (75%): top=0, bottom=1 -> subtract `s*(1-d) = 0` -> 透明 -> 纯白！
    let left_keep = bgra_to_rgba(px.pixel_4(20, 50).expect("left_keep"));
    let left_sub = bgra_to_rgba(px.pixel_4(40, 50).expect("left_sub"));
    let left_zero = bgra_to_rgba(px.pixel_4(70, 50).expect("left_zero"));
    assert!(
        left_keep[0] >= 250 && left_keep[1] <= 5 && left_keep[2] <= 5,
        "R8Unorm subtract kept region must be red, got {left_keep:?}"
    );
    assert!(
        left_sub[0] >= 250 && left_sub[1] >= 250 && left_sub[2] >= 250,
        "R8Unorm subtract erased overlap must be white, got {left_sub:?}"
    );
    assert!(
        left_zero[0] >= 250 && left_zero[1] >= 250 && left_zero[2] >= 250,
        "R8Unorm subtract non-source region must be white, got {left_zero:?}"
    );

    // 右侧 3 层乒乓元素 [120..200] × [10..90]：
    // layer2 (bottom)=0 -> accum_a=0; layer1 (add, top half=1) -> accum_b (top=1, bot=0);
    // layer0 (exclude, left half=1) -> accum_a: top-left=0 (白), top-right=1 (蓝), bot-left=1 (蓝), bot-right=0 (白)。
    let tl = bgra_to_rgba(px.pixel_4(140, 30).expect("tl"));
    let tr = bgra_to_rgba(px.pixel_4(180, 30).expect("tr"));
    let bl = bgra_to_rgba(px.pixel_4(140, 70).expect("bl"));
    let br = bgra_to_rgba(px.pixel_4(180, 70).expect("br"));
    assert!(
        tl[0] >= 250 && tl[1] >= 250 && tl[2] >= 250,
        "TL exclude=0 -> white, got {tl:?}"
    );
    assert!(
        tr[2] >= 250 && tr[0] <= 5 && tr[1] <= 5,
        "TR exclude=1 -> blue, got {tr:?}"
    );
    assert!(
        bl[2] >= 250 && bl[0] <= 5 && bl[1] <= 5,
        "BL exclude=1 -> blue, got {bl:?}"
    );
    assert!(
        br[0] >= 250 && br[1] >= 250 && br[2] >= 250,
        "BR exclude=0 -> white, got {br:?}"
    );

    backend.destroy_texture_view(target_view);
    backend.destroy_texture(target_tex);
    drop(renderer);
    assert_eq!(backend.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn stage3b1_warp_fallback_adapter_creates_valid_headless_device() {
    let req = DeviceRequest {
        force_fallback_adapter: true,
        label: Some(String::from("stage3b1 warp test")),
        ..DeviceRequest::default()
    };
    let Ok(device) = PlatformBackend::default().create_headless_device(&req) else {
        eprintln!("skipping WARP fallback probe: no software adapter");
        return;
    };
    assert!(
        device.adapter_info().fallback,
        "forced fallback adapter must report fallback=true: {:?}",
        device.adapter_info()
    );
    let tex = device
        .create_texture(&TextureDescriptor::d2(
            Some("warp clear"),
            16,
            16,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("warp tex");
    let view = device
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("warp view");
    let mut rec = device.create_command_recorder(Some("warp clear"));
    rec.clear_resource(view, ClearColor::from_premul_rgba8([32, 64, 192, 255]));
    device
        .submit(device.finish_recorder(rec))
        .expect("warp submit");
    let px = device
        .readback_texture(tex, Extent3d::d2(16, 16), TextureFormat::Rgba8Unorm)
        .expect("warp readback");
    assert_eq!(px.pixel_4(8, 8), Some([32, 64, 192, 255]));
    device.destroy_texture_view(view);
    device.destroy_texture(tex);
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn stage3b1_upload_ring_alignment_growth_and_pass_buffer_handle_retention() {
    use zenui_render::zenui_gpu::{
        BindGroupDescriptor, BindSlotEntry, BindSlotResource, BindingSlotKind, BufferDescriptor,
        BufferUsages, ColorAttachment, GpuError, LoadOp, RenderPassDescriptor, ShaderStageFlags,
        StaticBindLayoutDescriptor, StaticBindSlotEntry, StoreOp, TargetOpacityClass,
    };

    let Some(ctx) = gpu_context() else {
        return;
    };
    let dev = ctx.backend_device();
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);

    // 1. `write_buffer` 拒绝非 4 字节对齐、越界、缺 `COPY_DST` 以及空切片绕过校验（不 panic）。
    let buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage3b1 validation buf"),
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        })
        .expect("buf");
    let buf_no_dst = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage3b1 no copy_dst"),
            size: 16,
            usage: BufferUsages::UNIFORM,
        })
        .expect("buf_no_dst");
    assert!(matches!(
        dev.write_buffer(buf, 2, &[0u8; 4]),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.write_buffer(buf, 0, &[1, 2, 3]),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.write_buffer(buf, 12, &[0u8; 8]),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.write_buffer(buf_no_dst, 0, &[0u8; 4]),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.write_buffer(buf_no_dst, 0, &[]),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.write_buffer(buf, 2, &[]),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.write_buffer(buf, 32, &[]),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    dev.write_buffer(buf, 0, &[])
        .expect("valid empty write_buffer should succeed");
    dev.destroy_buffer(buf_no_dst);
    assert!(matches!(
        dev.write_buffer(buf_no_dst, 0, &[]),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 2. `create_bind_group` 拒绝 `size: Some(0)`，不再静默回退为整块缓冲绑定。
    let bgl = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("stage3b1 bgl"),
            entries: &[StaticBindSlotEntry {
                binding: 0,
                visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                kind: BindingSlotKind::UniformBuffer {
                    dynamic_offset: false,
                    min_size: 4,
                },
            }],
        })
        .expect("bgl");
    assert!(matches!(
        dev.create_bind_group(&BindGroupDescriptor {
            label: Some("zero size bg"),
            layout: bgl,
            entries: &[BindSlotEntry {
                binding: 0,
                resource: BindSlotResource::Buffer {
                    buffer: buf,
                    offset: 0,
                    size: Some(0),
                },
            }],
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.create_bind_group(&BindGroupDescriptor {
            label: Some("oob size bg"),
            layout: bgl,
            entries: &[BindSlotEntry {
                binding: 0,
                resource: BindSlotResource::Buffer {
                    buffer: buf,
                    offset: 8,
                    size: Some(16),
                },
            }],
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    dev.destroy_bind_slot_layout(bgl);

    // 2b. 拷贝与根常量参数校验（同缓冲、越界、单行非 256 对齐、3D 缺 rows_per_image、2D 过小 rows_per_image、零尺寸非法偏移/步幅、格式偏移对齐、禁拷深度格式）均锁存 `InvalidDescriptor`，绝不触发 wgpu panic。
    let mut bad_copy = dev.create_command_recorder(Some("oob copy"));
    bad_copy.copy_buffer_to_buffer(buf, 0, buf, 0, 1024);
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_copy)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    let buf_rw = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage3b1 copy rw buf"),
            size: 2048,
            usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        })
        .expect("buf_rw");
    let mut same_buf_copy = dev.create_command_recorder(Some("same buf copy"));
    same_buf_copy.copy_buffer_to_buffer(buf_rw, 0, buf_rw, 16, 16);
    assert!(matches!(
        dev.submit(dev.finish_recorder(same_buf_copy)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    let mut bad_rc = dev.create_command_recorder(Some("bad root const outside pass"));
    bad_rc.set_root_constants(2, &[1, 2, 3]);
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_rc)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    let mut empty_rc_outside = dev.create_command_recorder(Some("empty root const outside pass"));
    empty_rc_outside.set_root_constants(0, &[]);
    assert!(matches!(
        dev.submit(dev.finish_recorder(empty_rc_outside)),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    use zenui_render::zenui_gpu::{
        Origin3d, TextureCopyOrigin, TextureDataLayout, TextureDimension,
    };
    let tex_rgba = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 copy rgba8"),
            4,
            4,
            TextureFormat::Rgba8Unorm,
            TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
        ))
        .expect("tex_rgba");
    let copy_t2b_err = |label: &str,
                        tex: zenui_render::zenui_gpu::TextureId,
                        layout: TextureDataLayout,
                        ext: Extent3d| {
        let mut r = dev.create_command_recorder(Some(label));
        r.copy_texture_to_buffer(
            TextureCopyOrigin {
                texture: tex,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            buf_rw,
            layout,
            ext,
        );
        assert!(
            matches!(
                dev.submit(dev.finish_recorder(r)),
                Err(GpuError::InvalidDescriptor { .. })
            ),
            "expected InvalidDescriptor for copy_texture_to_buffer case: {label}"
        );
    };
    // 单行非 256 对齐、2D 过小 `rows_per_image`、零尺寸非法偏移/步幅均须拒绝。
    copy_t2b_err(
        "single row unaligned bpr",
        tex_rgba,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 16,
            rows_per_image: Some(1),
        },
        Extent3d::d2(4, 1),
    );
    copy_t2b_err(
        "2d small rows_per_image",
        tex_rgba,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: Some(1),
        },
        Extent3d::d2(4, 4),
    );
    copy_t2b_err(
        "zero extent oob offset",
        tex_rgba,
        TextureDataLayout {
            offset: 4096,
            bytes_per_row: 256,
            rows_per_image: None,
        },
        Extent3d::d2(0, 4),
    );
    copy_t2b_err(
        "zero extent bad bpr",
        tex_rgba,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 16,
            rows_per_image: None,
        },
        Extent3d::d2(0, 4),
    );
    let mut ok_zero_copy = dev.create_command_recorder(Some("zero extent valid"));
    ok_zero_copy.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: tex_rgba,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        buf_rw,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: None,
        },
        Extent3d::d2(0, 4),
    );
    dev.submit(dev.finish_recorder(ok_zero_copy))
        .expect("valid zero-extent copy should succeed as no-op");
    // 同纹理同 mip 重叠拷贝拒绝。
    let mut same_tex_copy = dev.create_command_recorder(Some("same tex overlap"));
    same_tex_copy.copy_texture_region(
        TextureCopyOrigin {
            texture: tex_rgba,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        TextureCopyOrigin {
            texture: tex_rgba,
            mip_level: 0,
            origin: Origin3d::d2(1, 0),
        },
        Extent3d::d2(2, 2),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(same_tex_copy)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    // 3D 纹理多层拷贝缺少 `rows_per_image` 必须拒绝。
    let tex_3d = dev
        .create_texture(&TextureDescriptor {
            label: Some("stage3b1 copy 3d"),
            size: Extent3d::d3(4, 4, 2),
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D3,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
        })
        .expect("tex_3d");
    copy_t2b_err(
        "3d missing rows_per_image",
        tex_3d,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: None,
        },
        Extent3d::d3(4, 4, 2),
    );
    // 3D 同纹理 Z 切片拷贝：D3D12 同一 mip 为单子资源禁止同子资源自拷贝，非 Windows `wgpu` 后端允许非重叠 Z 切片拷贝；
    // 重叠 Z 切片与 D2<->D3 跨维度在全部后端均必须拒绝。
    let orig = |texture, origin| TextureCopyOrigin {
        texture,
        mip_level: 0,
        origin,
    };
    let mut z_copy = dev.create_command_recorder(Some("3d disjoint z copy"));
    z_copy.copy_texture_region(
        orig(tex_3d, Origin3d::ZERO),
        orig(tex_3d, Origin3d { x: 0, y: 0, z: 1 }),
        Extent3d::d3(4, 4, 1),
    );
    #[cfg(target_os = "windows")]
    assert!(
        matches!(
            dev.submit(dev.finish_recorder(z_copy)),
            Err(GpuError::InvalidDescriptor { .. })
        ),
        "D3D12 forbids same-subresource 3D texture copy"
    );
    #[cfg(not(target_os = "windows"))]
    dev.submit(dev.finish_recorder(z_copy))
        .expect("disjoint D3 z-slice same-texture copy should succeed");
    for (label, src, dst) in [
        (
            "3d overlap z copy",
            orig(tex_3d, Origin3d::ZERO),
            orig(tex_3d, Origin3d::ZERO),
        ),
        (
            "d2 to d3 cross dim copy",
            orig(tex_rgba, Origin3d::ZERO),
            orig(tex_3d, Origin3d::ZERO),
        ),
    ] {
        let mut r = dev.create_command_recorder(Some(label));
        r.copy_texture_region(src, dst, Extent3d::d3(4, 4, 1));
        assert!(
            matches!(
                dev.submit(dev.finish_recorder(r)),
                Err(GpuError::InvalidDescriptor { .. })
            ),
            "expected InvalidDescriptor for {label}"
        );
    }
    // `Rgba16Float`（8B 纹素）要求缓冲偏移按 8 对齐；`R8Unorm`（1B 纹素）允许奇数偏移。
    let tex_fp16 = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 copy fp16"),
            4,
            1,
            TextureFormat::Rgba16Float,
            TextureUsages::COPY_SRC,
        ))
        .expect("tex_fp16");
    copy_t2b_err(
        "fp16 offset 4",
        tex_fp16,
        TextureDataLayout {
            offset: 4,
            bytes_per_row: 256,
            rows_per_image: Some(1),
        },
        Extent3d::d2(4, 1),
    );
    let tex_r8 = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 copy r8"),
            4,
            1,
            TextureFormat::R8Unorm,
            TextureUsages::COPY_SRC,
        ))
        .expect("tex_r8");
    #[cfg(target_os = "windows")]
    {
        // D3D12 严格要求 `D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT = 512` 字节对齐。
        copy_t2b_err(
            "r8 unaligned d3d12 offset 1",
            tex_r8,
            TextureDataLayout {
                offset: 1,
                bytes_per_row: 256,
                rows_per_image: Some(1),
            },
            Extent3d::d2(4, 1),
        );
        let mut ok_r8_off = dev.create_command_recorder(Some("r8 offset 512"));
        ok_r8_off.copy_texture_to_buffer(
            TextureCopyOrigin {
                texture: tex_r8,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            buf_rw,
            TextureDataLayout {
                offset: 512,
                bytes_per_row: 256,
                rows_per_image: Some(1),
            },
            Extent3d::d2(4, 1),
        );
        dev.submit(dev.finish_recorder(ok_r8_off))
            .expect("R8Unorm 512-byte aligned offset should be accepted on D3D12");
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut ok_r8_off = dev.create_command_recorder(Some("r8 offset 1"));
        ok_r8_off.copy_texture_to_buffer(
            TextureCopyOrigin {
                texture: tex_r8,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            buf_rw,
            TextureDataLayout {
                offset: 1,
                bytes_per_row: 256,
                rows_per_image: Some(1),
            },
            Extent3d::d2(4, 1),
        );
        dev.submit(dev.finish_recorder(ok_r8_off))
            .expect("R8Unorm offset 1 should be accepted");
    }
    // `Depth24Plus` 禁止读回拷贝；`Depth32Float` 禁止局部子矩形拷贝。
    let tex_d24 = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 copy d24"),
            4,
            4,
            TextureFormat::Depth24Plus,
            TextureUsages::COPY_SRC,
        ))
        .expect("tex_d24");
    copy_t2b_err(
        "depth24plus copy",
        tex_d24,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: Some(4),
        },
        Extent3d::d2(4, 4),
    );
    let tex_d32 = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 copy d32"),
            4,
            4,
            TextureFormat::Depth32Float,
            TextureUsages::COPY_SRC,
        ))
        .expect("tex_d32");
    copy_t2b_err(
        "depth32 partial copy",
        tex_d32,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: Some(2),
        },
        Extent3d::d2(2, 2),
    );
    // `write_texture_region` 与 `readback_texture` 共享同一边界校验，越界不 panic。
    assert!(matches!(
        dev.write_texture_region(
            TextureCopyOrigin {
                texture: tex_rgba,
                mip_level: 0,
                origin: Origin3d::d2(2, 0),
            },
            &[0u8; 64],
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 16,
                rows_per_image: Some(4),
            },
            Extent3d::d2(4, 4),
        ),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.readback_texture(tex_rgba, Extent3d::d2(8, 4), TextureFormat::Rgba8Unorm),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.readback_texture(
            tex_rgba,
            Extent3d::d2(u32::MAX, 1),
            TextureFormat::Rgba8Unorm
        ),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.readback_texture(tex_rgba, Extent3d::d2(4, 4), TextureFormat::Bgra8Unorm),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.readback_texture(tex_d24, Extent3d::d2(4, 4), TextureFormat::Depth24Plus),
        Err(GpuError::InvalidDescriptor { .. } | GpuError::UnsupportedFormat { .. })
    ));
    assert!(matches!(
        dev.readback_texture(tex_rgba, Extent3d::d2(0, 4), TextureFormat::Rgba8Unorm),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    dev.destroy_texture(tex_d32);
    dev.destroy_texture(tex_d24);
    dev.destroy_texture(tex_r8);
    dev.destroy_texture(tex_fp16);
    dev.destroy_texture(tex_3d);
    dev.destroy_texture(tex_rgba);
    dev.destroy_buffer(buf_rw);
    dev.destroy_buffer(buf);

    // 2c. 通道状态与资源创建全量校验（`wgpu` 单源错误作用域 + 客户端 panic 守卫），零 panic 且零句柄泄漏。
    use zenui_render::zenui_gpu::{
        BlendMode, ColorTargetState, ColorWrites, ComputePassDescriptor, IndexFormat,
        PrimitiveTopology, RectU32, RenderPipelineDescriptor, ShaderModuleDescriptor,
        ShaderSourcePayload, VertexBufferLayout, VertexStepMode, ViewportRect,
    };
    #[cfg(target_os = "windows")]
    assert!(dev.capabilities().max_root_constants_bytes >= 64);
    #[cfg(not(target_os = "windows"))]
    assert_eq!(dev.capabilities().max_root_constants_bytes, 0);
    assert!(matches!(
        dev.create_buffer(&BufferDescriptor {
            label: Some("zero buf"),
            size: 0,
            usage: BufferUsages::UNIFORM,
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.create_buffer(&BufferDescriptor {
            label: Some("huge buf"),
            size: u64::MAX,
            usage: BufferUsages::UNIFORM,
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.create_buffer(&BufferDescriptor {
            label: Some("empty usage buf"),
            size: 16,
            usage: BufferUsages::EMPTY,
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.create_texture(&TextureDescriptor::d2(
            Some("zero tex"),
            0,
            4,
            TextureFormat::Rgba8Unorm,
            TextureUsages::COPY_SRC,
        )),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.create_texture(&TextureDescriptor {
            label: Some("bad samples"),
            size: Extent3d::d2(4, 4),
            mip_level_count: 1,
            sample_count: 3,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::RENDER_ATTACHMENT,
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    let color_targets = [ColorTargetState {
        format: TextureFormat::Rgba8Unorm,
        blend: BlendMode::Replace,
        write_mask: ColorWrites::ALL,
    }];
    let pipe_bgl = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("stage3b1 clear vp bgl"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: true,
                        min_size: 80,
                    },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture2d { filterable: false },
                },
            ],
        })
        .expect("pipe bgl");
    let valid_shader = ShaderModuleDescriptor {
        label: Some("stage3b1 minimal shader"),
        source: ShaderSourcePayload::Aot(zenui_render::gpu::aot_shaders::SDF_CLEAR.payload()),
        vertex_entry: Some("vs_clear"),
        fragment_entry: Some("fs_clear"),
        compute_entry: None,
        sha256: Some(zenui_render::gpu::aot_shaders::SDF_CLEAR.artifact_sha256),
    };
    let base_pipe = RenderPipelineDescriptor {
        label: Some("stage3b1 minimal pipe"),
        bind_slot_layouts: &[pipe_bgl],
        root_constants_bytes: 0,
        shader: valid_shader,
        vertex_buffers: &[],
        topology: PrimitiveTopology::TriangleList,
        color_targets: &color_targets,
        depth_stencil: None,
    };
    let pipe = dev
        .create_render_pipeline(&base_pipe)
        .expect("minimal render pipeline");
    // 无效着色器载荷、超上限 bind_slot_layouts/vertex_buffers、超上限根常量、`VertexAttribute.offset` 溢出均须明确报错而不 panic。
    let dummy_bgl = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("stage3b1 dummy bgl"),
            entries: &[],
        })
        .expect("dummy bgl");
    let too_many_bgls = [dummy_bgl; 9];
    let too_many_vbs = [VertexBufferLayout {
        array_stride: 4,
        step_mode: VertexStepMode::Vertex,
        attributes: &[],
    }; 17];
    use zenui_render::zenui_gpu::{VertexAttribute, VertexFormat};
    let overflow_attrs = [VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: u64::MAX - 3,
        shader_location: 0,
    }];
    let overflow_vbs = [VertexBufferLayout {
        array_stride: 16,
        step_mode: VertexStepMode::Vertex,
        attributes: &overflow_attrs,
    }];
    let bad_shader_desc = RenderPipelineDescriptor {
        label: Some("bad shader"),
        shader: ShaderModuleDescriptor {
            source: ShaderSourcePayload::Wgsl("not valid wgsl @@@"),
            ..valid_shader
        },
        ..base_pipe
    };
    assert!(
        matches!(
            dev.create_render_pipeline(&bad_shader_desc),
            Err(GpuError::InvalidDescriptor { .. } | GpuError::ShaderBundleInvalid { .. })
        ),
        "expected InvalidDescriptor or ShaderBundleInvalid for invalid shader payload"
    );
    let over_rc_bytes = dev
        .capabilities()
        .max_root_constants_bytes
        .saturating_add(4);
    for bad_desc in [
        RenderPipelineDescriptor {
            label: Some("too many bgls"),
            bind_slot_layouts: &too_many_bgls,
            ..base_pipe
        },
        RenderPipelineDescriptor {
            label: Some("too many vbs"),
            vertex_buffers: &too_many_vbs,
            ..base_pipe
        },
        RenderPipelineDescriptor {
            label: Some("rc over limit"),
            root_constants_bytes: over_rc_bytes,
            ..base_pipe
        },
        RenderPipelineDescriptor {
            label: Some("attr offset overflow"),
            vertex_buffers: &overflow_vbs,
            ..base_pipe
        },
    ] {
        assert!(
            matches!(
                dev.create_render_pipeline(&bad_desc),
                Err(GpuError::InvalidDescriptor { .. })
            ),
            "expected InvalidDescriptor for pipeline: {:?}",
            bad_desc.label
        );
    }

    let pass_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 pass test target"),
            8,
            8,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT,
        ))
        .expect("pass_tex");
    let pass_view = dev
        .create_texture_view(pass_tex, &TextureViewDescriptor::default())
        .expect("pass_view");
    let pass_att = ColorAttachment {
        view: pass_view,
        load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
        store_op: StoreOp::Store,
    };
    let pass_desc = RenderPassDescriptor {
        label: Some("stage3b1 state check pass"),
        color_attachments: &[pass_att],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::AlphaBearing,
    };
    let vb = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage3b1 vb"),
            size: 16,
            usage: BufferUsages::VERTEX,
        })
        .expect("vb");
    let ib = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage3b1 ib"),
            size: 16,
            usage: BufferUsages::INDEX,
        })
        .expect("ib");
    let ub = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage3b1 ub only"),
            size: 16,
            usage: BufferUsages::UNIFORM,
        })
        .expect("ub");
    let empty_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("stage3b1 empty bg"),
            layout: dummy_bgl,
            entries: &[],
        })
        .expect("empty_bg");

    let run_pass_err = |label: &str, f: &dyn Fn(&mut dyn CommandRecorder)| {
        let mut r = dev.create_command_recorder(Some(label));
        r.begin_render_pass(&pass_desc);
        f(&mut r);
        r.end_render_pass();
        assert!(
            matches!(
                dev.submit(dev.finish_recorder(r)),
                Err(GpuError::InvalidDescriptor { .. })
            ),
            "expected InvalidDescriptor for case: {label}"
        );
    };
    run_pass_err("vb empty Some(0)", &|r| {
        r.set_vertex_buffer(0, vb, 0, Some(0))
    });
    run_pass_err("vb empty offset==size", &|r| {
        r.set_vertex_buffer(0, vb, 16, None)
    });
    run_pass_err("vb oob overflow", &|r| {
        r.set_vertex_buffer(0, vb, u64::MAX, Some(4))
    });
    run_pass_err("vb missing VERTEX usage", &|r| {
        r.set_vertex_buffer(0, ub, 0, None)
    });
    run_pass_err("vb unaligned offset", &|r| {
        r.set_vertex_buffer(0, vb, 2, Some(4))
    });
    run_pass_err("vb slot oob", &|r| r.set_vertex_buffer(32, vb, 0, None));
    run_pass_err("ib empty Some(0)", &|r| {
        r.set_index_buffer(ib, IndexFormat::Uint16, 0, Some(0))
    });
    run_pass_err("ib empty offset==size", &|r| {
        r.set_index_buffer(ib, IndexFormat::Uint32, 16, None)
    });
    run_pass_err("ib missing INDEX usage", &|r| {
        r.set_index_buffer(ub, IndexFormat::Uint16, 0, None)
    });
    run_pass_err("ib u16 unaligned", &|r| {
        r.set_index_buffer(ib, IndexFormat::Uint16, 1, Some(4))
    });
    run_pass_err("ib u32 unaligned", &|r| {
        r.set_index_buffer(ib, IndexFormat::Uint32, 2, Some(4))
    });
    run_pass_err("viewport neg width", &|r| {
        r.set_viewport(ViewportRect {
            x: 0.0,
            y: 0.0,
            width: -1.0,
            height: 4.0,
            min_depth: 0.0,
            max_depth: 1.0,
        })
    });
    run_pass_err("viewport nan", &|r| {
        r.set_viewport(ViewportRect {
            x: f32::NAN,
            y: 0.0,
            width: 4.0,
            height: 4.0,
            min_depth: 0.0,
            max_depth: 1.0,
        })
    });
    run_pass_err("viewport inverted depth", &|r| {
        r.set_viewport(ViewportRect {
            x: 0.0,
            y: 0.0,
            width: 4.0,
            height: 4.0,
            min_depth: 0.8,
            max_depth: 0.2,
        })
    });
    run_pass_err("scissor oob", &|r| {
        r.set_scissor_rect(RectU32::new(0, 0, 16, 8))
    });
    run_pass_err("bind slot group oob", &|r| {
        r.set_bind_slots(16, empty_bg, &[])
    });
    run_pass_err("root const before pipeline", &|r| {
        r.set_root_constants(0, &[])
    });
    run_pass_err("root const nonzero on zero-limit pipe", &|r| {
        r.set_pipeline(pipe);
        r.set_root_constants(0, &[0u8; 4]);
    });
    run_pass_err("root const offset>0 on zero-limit pipe", &|r| {
        r.set_pipeline(pipe);
        r.set_root_constants(4, &[]);
    });
    run_pass_err("draw inverted vertices", &|r| {
        r.set_pipeline(pipe);
        r.draw(std::ops::Range { start: 5, end: 2 }, 0..1);
    });
    run_pass_err("draw_indexed inverted indices", &|r| {
        r.set_pipeline(pipe);
        r.draw_indexed(std::ops::Range { start: 3, end: 1 }, 0, 0..1);
    });
    run_pass_err("dispatch inside render pass", &|r| r.dispatch(1, 1, 1));
    // 合法通道内绑定管线后空根常量返回 `Ok(())`（不触发 DX12 `immediates_info.unwrap()`）。
    let mut ok_pass = dev.create_command_recorder(Some("ok empty root const"));
    ok_pass.begin_render_pass(&pass_desc);
    ok_pass.set_pipeline(pipe);
    ok_pass.set_root_constants(0, &[]);
    ok_pass.end_render_pass();
    dev.submit(dev.finish_recorder(ok_pass))
        .expect("empty root constants with bound pipeline should succeed");
    // 计算通道内误调绘制，以及未闭合结束/嵌套开启/通道内拷贝与 `clear_resource` 均锁存 `InvalidDescriptor`。
    let run_rec_err = |label: &str, f: &dyn Fn(&mut dyn CommandRecorder)| {
        let mut r = dev.create_command_recorder(Some(label));
        f(&mut r);
        assert!(
            matches!(
                dev.submit(dev.finish_recorder(r)),
                Err(GpuError::InvalidDescriptor { .. })
            ),
            "expected InvalidDescriptor for recorder sequence: {label}"
        );
    };
    run_rec_err("draw in compute pass", &|r| {
        r.begin_compute_pass(&ComputePassDescriptor {
            label: Some("cp mismatch"),
        });
        r.draw(0..3, 0..1);
        r.end_compute_pass();
    });
    run_rec_err("unclosed pass", &|r| r.begin_render_pass(&pass_desc));
    run_rec_err("nested render pass", &|r| {
        r.begin_render_pass(&pass_desc);
        r.begin_render_pass(&pass_desc);
        r.end_render_pass();
    });
    run_rec_err("nested compute in render", &|r| {
        r.begin_render_pass(&pass_desc);
        r.begin_compute_pass(&ComputePassDescriptor { label: None });
        r.end_compute_pass();
    });
    run_rec_err("copy inside render pass", &|r| {
        r.begin_render_pass(&pass_desc);
        r.copy_buffer_to_buffer(vb, 0, ib, 0, 16);
        r.end_render_pass();
    });
    run_rec_err("clear inside render pass", &|r| {
        r.begin_render_pass(&pass_desc);
        r.clear_resource(pass_view, ClearColor::TRANSPARENT);
        r.end_render_pass();
    });
    // 目标格式不匹配在录制路径必须立即返回 `Err(RenderError)` 而绝不 panic。
    {
        let mut rt = Runtime::new();
        rt.mount(
            || view! { <view style="width: 16px; height: 16px; background: rgb(10, 20, 30)" /> },
        )
        .expect("mount mismatch");
        let scene = build_scene(
            &rt.presentation().expect("snap"),
            16,
            16,
            &SceneEnv::default().with_theme(white_canvas_theme()),
        );
        let mut paint = PaintCache::new();
        let cfg = RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, 16, 16)
            .expect("bgra cfg");
        let mut renderer = GpuRenderer::new(&ctx, cfg);
        let wrong_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("wrong fmt target"),
                16,
                16,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT,
            ))
            .expect("wrong fmt tex");
        let wrong_view = dev
            .create_texture_view(wrong_tex, &TextureViewDescriptor::default())
            .expect("wrong fmt view");
        let mut rec = dev.create_command_recorder(Some("wrong fmt rec"));
        assert!(
            renderer
                .render_prepared_with_recorder(&scene, &mut paint, wrong_view, &mut rec)
                .is_err(),
            "mismatched target format must return RenderError instead of panicking on submit"
        );
        drop(rec);
        dev.destroy_texture_view(wrong_view);
        dev.destroy_texture(wrong_tex);
    }

    dev.destroy_bind_group(empty_bg);
    dev.destroy_bind_slot_layout(dummy_bgl);
    dev.destroy_bind_slot_layout(pipe_bgl);
    dev.destroy_buffer(ub);
    dev.destroy_buffer(ib);
    dev.destroy_buffer(vb);
    dev.destroy_texture_view(pass_view);
    dev.destroy_texture(pass_tex);
    dev.destroy_render_pipeline(pipe);

    // 2d. 多线程并发错误作用域隔离：坏调用线程绝不污染并发正常线程。
    let dev_ok = dev.clone();
    let dev_err = dev.clone();
    let t_err = std::thread::spawn(move || {
        for _ in 0..32 {
            assert!(matches!(
                dev_err.create_buffer(&BufferDescriptor {
                    label: None,
                    size: u64::MAX,
                    usage: BufferUsages::UNIFORM,
                }),
                Err(GpuError::InvalidDescriptor { .. })
            ));
        }
    });
    let t_ok = std::thread::spawn(move || {
        for _ in 0..32 {
            let b = dev_ok
                .create_buffer(&BufferDescriptor {
                    label: Some("concurrent ok buf"),
                    size: 16,
                    usage: BufferUsages::COPY_DST | BufferUsages::UNIFORM,
                })
                .expect("concurrent valid create_buffer must not observe sibling error");
            dev_ok
                .write_buffer(b, 0, &[1, 2, 3, 4])
                .expect("concurrent valid write_buffer must succeed");
            dev_ok.destroy_buffer(b);
        }
    });
    t_err.join().expect("err thread");
    t_ok.join().expect("ok thread");
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);

    // 3. `stage_upload_slice`：支持非 4 字节数据长度与非 4 字节对齐要求、拒绝 0 对齐、帧内扩容延退旧缓冲并在 `reset_upload_ring` 回收。
    assert!(matches!(
        dev.stage_upload_slice(0, &[1, 2, 3, 4]),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    let s1 = dev.stage_upload_slice(4, &[1, 2, 3]).expect("3B slice");
    assert_eq!(s1.offset % 4, 0);
    assert_eq!(s1.size, 3);
    let s2 = dev
        .stage_upload_slice(6, &[4, 5, 6, 7, 8, 9])
        .expect("6B slice with align=6");
    assert_eq!(s2.offset % 6, 0);
    assert_eq!(s2.offset % 4, 0);
    assert_eq!(s2.size, 6);
    // 触发超过默认 64 KiB 上限的帧内扩容。
    let big = vec![0x5Au8; 80 * 1024 + 3];
    let s3 = dev
        .stage_upload_slice(256, &big)
        .expect("grown upload ring slice");
    assert_eq!(s3.offset, 0);
    assert_eq!(s3.size, big.len() as u64);
    assert_ne!(s3.buffer, s1.buffer);
    dev.reset_upload_ring();
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);

    // 4. `PassBuffer` 录制期急切持有 `wgpu` 句柄：通道开启后立即销毁句柄表中的 view 仍可正确回放清屏。
    let tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 eager handle tex"),
            8,
            8,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("tex");
    let view = dev
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("view");
    let mut rec = dev.create_command_recorder(Some("eager retention"));
    let att = ColorAttachment {
        view,
        load_op: LoadOp::Clear(ClearColor::from_premul_rgba8([12, 180, 96, 255])),
        store_op: StoreOp::Store,
    };
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("eager retention pass"),
        color_attachments: &[att],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::AlphaBearing,
    });
    // 销毁表内视图槽位早于 `end_render_pass`，验证已捕获的句柄仍有效。
    dev.destroy_texture_view(view);
    rec.end_render_pass();
    dev.submit(dev.finish_recorder(rec))
        .expect("submit eager retained pass");
    let px = dev
        .readback_texture(tex, Extent3d::d2(8, 8), TextureFormat::Rgba8Unorm)
        .expect("readback eager retained");
    assert_eq!(px.pixel_4(4, 4), Some([12, 180, 96, 255]));
    dev.destroy_texture(tex);

    // 5. 对已销毁的句柄录制通道必须锁存 `GpuError::InvalidDescriptor` 并在 `submit` 时返回错误。
    let mut bad_rec = dev.create_command_recorder(Some("stale view pass"));
    bad_rec.clear_resource(view, ClearColor::TRANSPARENT);
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_rec)),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
#[ignore = "4K GPU blur timing benchmark; run with --release -- --ignored --nocapture"]
fn bench_4k_blur_hardware_bilinear() {
    let Some(ctx) = gpu_context() else {
        return;
    };
    let backend = ctx.backend_device();
    let env = SceneEnv::default().with_theme(white_canvas_theme());
    let w = 3840u16;
    let h = 2160u16;
    let config =
        RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("4k config");
    let mut renderer = GpuRenderer::new(&ctx, config);
    let target_tex = backend
        .create_texture(&TextureDescriptor::d2(
            Some("4k blur bench target"),
            u32::from(w),
            u32::from(h),
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("4k target");
    let target_view = backend
        .create_texture_view(target_tex, &TextureViewDescriptor::default())
        .expect("4k view");

    for (label, use_pyramid) in [
        ("4K blur(4px) direct linear-tap", false),
        ("4K blur(12px) 2x pyramid", true),
    ] {
        let mut rt = Runtime::new();
        rt.mount(move || {
            if use_pyramid {
                view! {
                    <view style="position: relative; width: 3840px; height: 2160px">
                        <view style="position: absolute; left: 40px; top: 40px; width: 3760px; height: 2080px; background: linear-gradient(45deg, rgb(255, 64, 64), rgb(64, 128, 255)); filter: blur(12px)" />
                    </view>
                }
            } else {
                view! {
                    <view style="position: relative; width: 3840px; height: 2160px">
                        <view style="position: absolute; left: 40px; top: 40px; width: 3760px; height: 2080px; background: linear-gradient(45deg, rgb(255, 64, 64), rgb(64, 128, 255)); filter: blur(4px)" />
                    </view>
                }
            }
        })
        .expect("mount 4k");
        let scene = build_scene(&rt.presentation().expect("4k snap"), w, h, &env);
        let mut paint = PaintCache::new();

        // 预热 3 帧（编译管线 + 分配池化纹理）。
        for _ in 0..3 {
            let mut rec = backend.create_command_recorder(Some("4k warmup"));
            renderer
                .render_prepared_with_recorder(&scene, &mut paint, target_view, &mut rec)
                .expect("warmup");
            backend
                .submit(backend.finish_recorder(rec))
                .expect("submit warmup");
            backend.signal_and_wait_fence(10_000).expect("wait warmup");
        }

        const ITERS: usize = 20;
        let start = std::time::Instant::now();
        for _ in 0..ITERS {
            let mut rec = backend.create_command_recorder(Some("4k bench"));
            renderer
                .render_prepared_with_recorder(&scene, &mut paint, target_view, &mut rec)
                .expect("bench frame");
            backend
                .submit(backend.finish_recorder(rec))
                .expect("submit bench");
            backend.signal_and_wait_fence(10_000).expect("wait bench");
        }
        let elapsed = start.elapsed();
        let avg_ms = elapsed.as_secs_f64() * 1000.0 / (ITERS as f64);
        println!(
            "[BENCH] {label} on {} ({}): {avg_ms:.2} ms/frame avg over {ITERS} frames",
            backend.adapter_info().name,
            backend.adapter_info().backend
        );
    }

    backend.destroy_texture_view(target_view);
    backend.destroy_texture(target_tex);
}
