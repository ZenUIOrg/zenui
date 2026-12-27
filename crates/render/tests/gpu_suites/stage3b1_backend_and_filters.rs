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
use zenui_render::gpu::WgpuBackend;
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
    let Ok(device) = WgpuBackend.create_headless_device(&req) else {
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

    // 1. `write_buffer` 拒绝非 4 字节对齐偏移/长度及越界写入（不 panic）。
    let buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage3b1 validation buf"),
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        })
        .expect("buf");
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
    let mut bad_rc = dev.create_command_recorder(Some("bad root const"));
    bad_rc.set_root_constants(2, &[1, 2, 3]);
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_rc)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    let mut empty_rc = dev.create_command_recorder(Some("empty root const"));
    empty_rc.set_root_constants(0, &[]);
    dev.submit(dev.finish_recorder(empty_rc))
        .expect("empty root constants should be no-op");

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
    // 单行拷贝若 `bytes_per_row` 未按 256 对齐必须锁存 `InvalidDescriptor`。
    let mut bad_row_align = dev.create_command_recorder(Some("single row unaligned bpr"));
    bad_row_align.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: tex_rgba,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        buf_rw,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 16,
            rows_per_image: Some(1),
        },
        Extent3d::d2(4, 1),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_row_align)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    // 2D 拷贝显式提供小于高度的 `rows_per_image` 必须拒绝。
    let mut bad_2d_rpi = dev.create_command_recorder(Some("2d small rows_per_image"));
    bad_2d_rpi.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: tex_rgba,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        buf_rw,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: Some(1),
        },
        Extent3d::d2(4, 4),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_2d_rpi)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    // 零尺寸拷贝仍须先校验偏移与步幅对齐，合法参数才走空操作。
    let mut bad_zero_oob = dev.create_command_recorder(Some("zero extent oob offset"));
    bad_zero_oob.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: tex_rgba,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        buf_rw,
        TextureDataLayout {
            offset: 4096,
            bytes_per_row: 256,
            rows_per_image: None,
        },
        Extent3d::d2(0, 4),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_zero_oob)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    let mut bad_zero_bpr = dev.create_command_recorder(Some("zero extent bad bpr"));
    bad_zero_bpr.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: tex_rgba,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        buf_rw,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 16,
            rows_per_image: None,
        },
        Extent3d::d2(0, 4),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_zero_bpr)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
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
    let mut bad_3d_copy = dev.create_command_recorder(Some("3d missing rows_per_image"));
    bad_3d_copy.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: tex_3d,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        buf_rw,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: None,
        },
        Extent3d::d3(4, 4, 2),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_3d_copy)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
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
    let mut bad_fp16_off = dev.create_command_recorder(Some("fp16 offset 4"));
    bad_fp16_off.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: tex_fp16,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        buf_rw,
        TextureDataLayout {
            offset: 4,
            bytes_per_row: 256,
            rows_per_image: Some(1),
        },
        Extent3d::d2(4, 1),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_fp16_off)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    let tex_r8 = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 copy r8"),
            4,
            1,
            TextureFormat::R8Unorm,
            TextureUsages::COPY_SRC,
        ))
        .expect("tex_r8");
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
    let mut bad_d24 = dev.create_command_recorder(Some("depth24plus copy"));
    bad_d24.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: tex_d24,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        buf_rw,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: Some(4),
        },
        Extent3d::d2(4, 4),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_d24)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    let tex_d32 = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b1 copy d32"),
            4,
            4,
            TextureFormat::Depth32Float,
            TextureUsages::COPY_SRC,
        ))
        .expect("tex_d32");
    let mut bad_d32_partial = dev.create_command_recorder(Some("depth32 partial copy"));
    bad_d32_partial.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: tex_d32,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        buf_rw,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: Some(2),
        },
        Extent3d::d2(2, 2),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_d32_partial)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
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
    dev.destroy_texture(tex_d32);
    dev.destroy_texture(tex_d24);
    dev.destroy_texture(tex_r8);
    dev.destroy_texture(tex_fp16);
    dev.destroy_texture(tex_3d);
    dev.destroy_texture(tex_rgba);
    dev.destroy_buffer(buf_rw);
    dev.destroy_buffer(buf);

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
