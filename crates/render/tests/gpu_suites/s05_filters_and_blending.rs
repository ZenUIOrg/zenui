//! S05 真实 GPU 像素回读集成测试（挂入 `tests/gpu.rs` 串行执行）：10 个标准 CSS `filter` 函数
//! （含逐算子 sRGB 夹紧、`currentColor`/高对比度、大半径降采样金字塔、极小 slot、旋转/镜像各向异性阴影、
//! 离屏反向输入传播、嵌套与同深度多槽位隔离、`filter → clip-path → opacity → mix-blend-mode`
//! W3C 合成序）、16 种 `mix-blend-mode` + `plus-lighter`、层叠上下文隔离矩阵、多层隔离
//! `background-blend-mode`、Tailwind 4.3.5 端到端工具类与离屏纹理池空闲回收。

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_presentation::PresentationSnapshot;
use zenui_render::{
    GpuContext, GpuRenderer, HighContrastColors, InteractionPaths, PaintCache, RenderError,
    RenderTargetConfig, Scene, SceneEnv, Viewport, wgpu,
};

fn gpu_context() -> Option<GpuContext> {
    match GpuContext::new() {
        Ok(ctx) => Some(ctx),
        Err(error @ (RenderError::NoAdapter | RenderError::NoDevice { .. })) => {
            eprintln!("skipping S05 GPU test: {error}");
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

fn black_canvas_theme() -> Theme {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color([0, 0, 0, 255]),
        )
        .expect("set background");
    theme
        .set(
            TokenId::Color(ColorToken::Surface),
            TokenValue::Color([0, 0, 0, 255]),
        )
        .expect("set surface");
    theme
}

struct S05Pixels {
    data: Vec<u8>,
    row: u32,
    width: u32,
    height: u32,
}

impl S05Pixels {
    /// 读取 `Bgra8Unorm` 像素并按 RGBA 顺序返回（便于与 CSS `rgb(r, g, b)` 直接对照）。
    fn rgba(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(x < self.width && y < self.height, "({x},{y}) out of bounds");
        let i = (y * self.row + x * 4) as usize;
        let b = self.data[i];
        let g = self.data[i + 1];
        let r = self.data[i + 2];
        let a = self.data[i + 3];
        [r, g, b, a]
    }
}

fn render_scene(
    ctx: &GpuContext,
    scene: &Scene,
    format: wgpu::TextureFormat,
    width: u16,
    height: u16,
) -> S05Pixels {
    let config = RenderTargetConfig::new(format, width, height).expect("target config");
    let mut renderer = GpuRenderer::new(ctx, config);
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("s05 test target"),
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
    let view = texture.create_view(&Default::default());
    let mut encoder = ctx.device().create_command_encoder(&Default::default());
    renderer
        .render(scene, &view, &mut encoder)
        .expect("render scene");
    ctx.queue().submit([encoder.finish()]);
    readback_texture(ctx, &texture, width, height)
}

fn readback_texture(
    ctx: &GpuContext,
    texture: &wgpu::Texture,
    width: u16,
    height: u16,
) -> S05Pixels {
    let unpadded = u32::from(width) * 4;
    let row =
        unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = ctx.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("s05 readback"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = ctx.device().create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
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
    S05Pixels {
        data,
        row,
        width: u32::from(width),
        height: u32::from(height),
    }
}

fn build_scene(snap: &PresentationSnapshot, w: u16, h: u16, env: &SceneEnv) -> Scene {
    let vp = Viewport::new(f32::from(w), f32::from(h), 1.0).expect("viewport");
    Scene::build_with(snap, vp, env, &InteractionPaths::default()).expect("build scene")
}

fn assert_rgb_near(actual: [u8; 4], expected: [u8; 3], tol: i16, label: &str) {
    for c in 0..3 {
        let diff = (i16::from(actual[c]) - i16::from(expected[c])).abs();
        assert!(
            diff <= tol,
            "{label}: channel {c} expected {} ± {tol}, got {} (actual RGBA = {actual:?})",
            expected[c],
            actual[c]
        );
    }
}

#[test]
fn s05_gpu_all_ten_css_filter_functions_and_per_op_clamping() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 480px; height: 240px">
                <view style="position: absolute; left: 20px; top: 20px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: blur(4px)" />
                <view style="position: absolute; left: 90px; top: 20px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: brightness(0.5)" />
                <view style="position: absolute; left: 160px; top: 20px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: brightness(2) brightness(0.5)" />
                <view style="position: absolute; left: 230px; top: 20px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: contrast(0)" />
                <view style="position: absolute; left: 300px; top: 20px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: contrast(2)" />
                <view style="position: absolute; left: 370px; top: 20px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: grayscale(100%)" />

                <view style="position: absolute; left: 20px; top: 120px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: sepia(100%)" />
                <view style="position: absolute; left: 90px; top: 120px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: saturate(0)" />
                <view style="position: absolute; left: 160px; top: 120px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: hue-rotate(180deg)" />
                <view style="position: absolute; left: 230px; top: 120px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: invert(100%)" />
                <view style="position: absolute; left: 300px; top: 120px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: opacity(50%)" />
                <view style="position: absolute; left: 370px; top: 120px; width: 40px; height: 40px; background: rgb(200, 100, 50); filter: drop-shadow(16px 8px 0px rgb(0, 255, 0))" />
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let env = SceneEnv::default().with_theme(white_canvas_theme());
    let scene = build_scene(&snap, 480, 240, &env);
    let px = render_scene(&ctx, &scene, wgpu::TextureFormat::Bgra8Unorm, 480, 240);

    // 1. blur(4px)
    assert_rgb_near(px.rgba(40, 40), [200, 100, 50], 4, "blur interior");
    let blur_halo = px.rgba(63, 40);
    assert!(
        blur_halo[2] < 245 && blur_halo[2] > 60,
        "blur(4px) must spill outward into background, got {blur_halo:?}"
    );
    // 2. brightness(0.5)
    assert_rgb_near(px.rgba(110, 40), [100, 50, 25], 3, "brightness(0.5)");
    // 3. brightness(2) brightness(0.5): 逐算子 sRGB [0,1] 夹紧 -> 128 而非 200
    assert_rgb_near(
        px.rgba(180, 40),
        [128, 100, 50],
        3,
        "brightness(2) brightness(0.5) per-op sRGB clamping",
    );
    // 4. contrast(0)
    assert_rgb_near(px.rgba(250, 40), [128, 128, 128], 3, "contrast(0)");
    // 5. contrast(2)
    assert_rgb_near(px.rgba(320, 40), [255, 73, 0], 4, "contrast(2)");
    // 6. grayscale(100%)
    assert_rgb_near(px.rgba(390, 40), [118, 118, 118], 3, "grayscale(100%)");
    // 7. sepia(100%)
    assert_rgb_near(px.rgba(40, 140), [165, 147, 114], 4, "sepia(100%)");
    // 8. saturate(0)
    assert_rgb_near(px.rgba(110, 140), [118, 118, 118], 3, "saturate(0)");
    // 9. hue-rotate(180deg)
    let hue = px.rgba(180, 140);
    assert!(
        hue[2] > hue[0] + 40 && hue[1] > hue[0] + 20,
        "hue-rotate(180deg) should shift red-dominant toward cyan, got {hue:?}"
    );
    // 10. invert(100%) + 透明背景保持零 alpha
    assert_rgb_near(px.rgba(250, 140), [55, 155, 205], 3, "invert(100%)");
    assert_rgb_near(
        px.rgba(225, 140),
        [255, 255, 255],
        2,
        "invert(100%) outside transparent pixels stay untouched",
    );
    // 11. opacity(50%) over white
    assert_rgb_near(px.rgba(320, 140), [228, 178, 153], 4, "opacity(50%)");
    // 12. drop-shadow(16px 8px 0px green)
    assert_rgb_near(px.rgba(390, 140), [200, 100, 50], 3, "drop-shadow box");
    assert_rgb_near(
        px.rgba(418, 148),
        [0, 255, 0],
        3,
        "drop-shadow offset (+16, +8)",
    );
}

#[test]
fn s05_gpu_filter_chain_order_and_current_color_and_forced_colors() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 420px; height: 140px">
                <view style="position: absolute; left: 20px; top: 20px; width: 40px; height: 40px; background: rgb(255, 0, 0); filter: grayscale(100%) drop-shadow(20px 0px 0px rgb(255, 0, 0))" />
                <view style="position: absolute; left: 110px; top: 20px; width: 40px; height: 40px; background: rgb(255, 0, 0); filter: drop-shadow(20px 0px 0px rgb(255, 0, 0)) grayscale(100%)" />
                <view style="position: absolute; left: 200px; top: 20px; width: 40px; height: 40px; background: rgb(0, 0, 0); filter: opacity(50%) drop-shadow(20px 0px 0px rgb(255, 0, 0))" />
                <view style="position: absolute; left: 280px; top: 20px; width: 40px; height: 40px; color: rgb(0, 0, 255); background: rgb(0, 0, 0); filter: drop-shadow(20px 0px 0px)" />
                // 省略 `color` 与阴影色时，继承主题根前景色（高对比度下自动切换为系统 `window_text` 绿色）。
                <view style="position: absolute; left: 350px; top: 20px; width: 40px; height: 40px; background: rgb(0, 0, 0); filter: drop-shadow(20px 0px 0px)" />
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let env = SceneEnv::default().with_theme(white_canvas_theme());
    let scene = build_scene(&snap, 420, 140, &env);
    let px = render_scene(&ctx, &scene, wgpu::TextureFormat::Bgra8Unorm, 420, 140);

    assert_rgb_near(
        px.rgba(40, 40),
        [54, 54, 54],
        3,
        "grayscale before shadow box",
    );
    assert_rgb_near(
        px.rgba(70, 40),
        [255, 0, 0],
        3,
        "grayscale before shadow keeps red shadow",
    );
    assert_rgb_near(
        px.rgba(160, 40),
        [54, 54, 54],
        3,
        "grayscale after shadow grays shadow",
    );
    assert_rgb_near(
        px.rgba(250, 40),
        [255, 128, 128],
        5,
        "opacity before drop-shadow softens shadow",
    );
    assert_rgb_near(
        px.rgba(330, 40),
        [0, 0, 255],
        3,
        "drop-shadow currentColor uses author color",
    );

    let hc_colors = HighContrastColors {
        window: [0, 0, 0, 255],
        window_text: [0, 255, 0, 255],
        button_face: [0, 0, 0, 255],
        button_highlight: [0, 0, 0, 255],
        button_shadow: [0, 0, 0, 255],
        gray_text: [128, 128, 128, 255],
        highlight: [255, 255, 0, 255],
        highlight_text: [0, 0, 0, 255],
        window_frame: [255, 255, 255, 255],
    };
    let hc_theme = Theme::high_contrast(hc_colors);
    let hc_env = SceneEnv::default()
        .with_theme(hc_theme)
        .with_high_contrast(true);
    let hc_scene = build_scene(&snap, 420, 140, &hc_env);
    let hc_px = render_scene(&ctx, &hc_scene, wgpu::TextureFormat::Bgra8Unorm, 420, 140);
    assert_rgb_near(
        hc_px.rgba(400, 40),
        [0, 255, 0],
        4,
        "drop-shadow currentColor under high-contrast theme follows Theme::Foreground (window_text)",
    );
}

#[test]
fn s05_gpu_large_blur_pyramid_tiny_slot_rotated_and_mirrored_shadows() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 420px; height: 220px">
                <view style="position: absolute; left: 50px; top: 60px; width: 40px; height: 40px; background: rgb(255, 0, 0); filter: blur(24px)" />
                <view style="position: absolute; left: 160px; top: 80px; width: 4px; height: 4px; background: rgb(0, 0, 255); filter: blur(13px); clip-path: inset(0)" />
                <view style="position: absolute; left: 220px; top: 50px; width: 40px; height: 40px; background: rgb(0, 0, 255); transform: rotate(90deg); filter: drop-shadow(24px 0px 0px rgb(255, 0, 0))" />
                <view style="position: absolute; left: 340px; top: 50px; width: 40px; height: 40px; background: rgb(0, 0, 255); transform: scaleX(-1); filter: drop-shadow(20px 0px 0px rgb(0, 255, 0))" />
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let env = SceneEnv::default().with_theme(black_canvas_theme());
    let scene = build_scene(&snap, 420, 220, &env);
    let px = render_scene(&ctx, &scene, wgpu::TextureFormat::Bgra8Unorm, 420, 220);

    let center = px.rgba(70, 80);
    let far_halo = px.rgba(108, 80);
    assert!(
        center[0] > 80,
        "blur(24px) center should retain red energy, got {center:?}"
    );
    assert!(
        far_halo[0] > 15 && far_halo[0] < center[0],
        "blur(24px) pyramid should produce smooth wide halo at +18px, got {far_halo:?}"
    );
    let tiny = px.rgba(162, 82);
    assert!(
        tiny[2] >= 2 && tiny[0] <= 1 && tiny[1] <= 1,
        "small-slot blur(13px) pyramid path must retain non-zero blue energy, got {tiny:?}"
    );

    assert_rgb_near(px.rgba(240, 70), [0, 0, 255], 4, "rotated box interior");
    assert_rgb_near(
        px.rgba(240, 102),
        [255, 0, 0],
        5,
        "rotate(90deg) drop-shadow(+24px, 0) projects downward (+Y)",
    );
    assert_rgb_near(
        px.rgba(272, 70),
        [0, 0, 0],
        3,
        "rotate(90deg) right side stays clear",
    );

    assert_rgb_near(px.rgba(360, 70), [0, 0, 255], 3, "mirrored box interior");
    assert_rgb_near(
        px.rgba(330, 70),
        [0, 255, 0],
        4,
        "scaleX(-1) drop-shadow(+20px, 0) projects left (-X)",
    );
    assert_rgb_near(
        px.rgba(390, 70),
        [0, 0, 0],
        3,
        "scaleX(-1) right side stays clear",
    );
}

#[test]
fn s05_gpu_w3c_order_offscreen_shadow_and_nested_sibling_isolation() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 420px; height: 220px">
                <view style="position: absolute; left: -40px; top: 20px; width: 30px; height: 40px; background: rgb(0, 0, 255); filter: drop-shadow(60px 0px 0px rgb(255, 0, 0))" />
                <view style="position: absolute; left: 90px; top: 20px; width: 40px; height: 40px; background: rgb(0, 255, 0); filter: drop-shadow(20px 0px 0px rgb(255, 0, 0)); clip-path: inset(0)" />
                <view style="position: absolute; left: 190px; top: 20px; width: 40px; height: 40px; overflow: hidden; background: rgb(0, 0, 255); filter: drop-shadow(16px 0px 0px rgb(255, 255, 0))">
                    <view style="width: 100px; height: 40px; background: rgb(0, 255, 255)" />
                </view>
                <view style="position: absolute; left: 290px; top: 20px; width: 60px; height: 60px; filter: invert(100%)">
                    <view style="width: 60px; height: 60px; background: rgb(200, 100, 50); filter: brightness(0.5)" />
                </view>
                <view style="position: absolute; left: 20px; top: 120px; width: 40px; height: 40px; background: rgb(255, 0, 0); filter: blur(4px)" />
                <view style="position: absolute; left: 100px; top: 120px; width: 40px; height: 40px; background: rgb(0, 255, 0); filter: blur(4px)" />
                <view style="position: absolute; left: 180px; top: 120px; width: 40px; height: 40px; background: rgb(0, 0, 255); filter: blur(4px)" />
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let env = SceneEnv::default().with_theme(black_canvas_theme());
    let scene = build_scene(&snap, 420, 220, &env);
    let px = render_scene(&ctx, &scene, wgpu::TextureFormat::Bgra8Unorm, 420, 220);

    assert_rgb_near(
        px.rgba(35, 40),
        [255, 0, 0],
        3,
        "offscreen element casts drop-shadow into viewport",
    );
    assert_rgb_near(
        px.rgba(110, 40),
        [0, 255, 0],
        3,
        "clip-path keeps box interior",
    );
    assert_rgb_near(
        px.rgba(140, 40),
        [0, 0, 0],
        3,
        "clip-path applies AFTER filter and clips drop-shadow",
    );
    assert_rgb_near(
        px.rgba(210, 40),
        [0, 255, 255],
        3,
        "own overflow clips child inside box",
    );
    assert_rgb_near(
        px.rgba(238, 40),
        [255, 255, 0],
        3,
        "filter drop-shadow extends outside own overflow: hidden",
    );
    assert_rgb_near(
        px.rgba(255, 40),
        [0, 0, 0],
        3,
        "child overflow clipped before filter does not cast shadow past +16px",
    );
    assert_rgb_near(
        px.rgba(320, 50),
        [155, 205, 230],
        4,
        "nested child filter composited before parent filter",
    );
    assert_rgb_near(
        px.rgba(40, 140),
        [255, 0, 0],
        3,
        "sibling atlas slot 0 pure red",
    );
    assert_rgb_near(
        px.rgba(120, 140),
        [0, 255, 0],
        3,
        "sibling atlas slot 1 pure green",
    );
    assert_rgb_near(
        px.rgba(200, 140),
        [0, 0, 255],
        3,
        "sibling atlas slot 2 pure blue",
    );
}

#[test]
fn s05_gpu_mix_blend_modes_plus_lighter_and_stacking_context_isolation() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    // 1. 一次网格覆盖全部 16 种标准 `<blend-mode>` + `plus-lighter`（底座 rgb(200, 100, 50)，顶层 rgb(100, 200, 150)）。
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 540px; height: 90px; background: rgb(200, 100, 50)">
                <view style="position: absolute; left: 5px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: normal" />
                <view style="position: absolute; left: 35px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: multiply" />
                <view style="position: absolute; left: 65px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: screen" />
                <view style="position: absolute; left: 95px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: darken" />
                <view style="position: absolute; left: 125px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: lighten" />
                <view style="position: absolute; left: 155px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: difference" />
                <view style="position: absolute; left: 185px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: exclusion" />
                <view style="position: absolute; left: 215px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: overlay" />
                <view style="position: absolute; left: 245px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: color-dodge" />
                <view style="position: absolute; left: 275px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: color-burn" />
                <view style="position: absolute; left: 305px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: hard-light" />
                <view style="position: absolute; left: 335px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: soft-light" />
                <view style="position: absolute; left: 365px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: plus-lighter" />
                <view style="position: absolute; left: 395px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: hue" />
                <view style="position: absolute; left: 425px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: saturation" />
                <view style="position: absolute; left: 455px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: color" />
                <view style="position: absolute; left: 485px; top: 5px; width: 20px; height: 20px; background: rgb(100, 200, 150); mix-blend-mode: luminosity" />
            </view>
        }
    })
    .expect("mount modes");

    let env = SceneEnv::default().with_theme(white_canvas_theme());
    let snap = rt.presentation().expect("snap");
    let scene = build_scene(&snap, 540, 90, &env);
    let px = render_scene(&ctx, &scene, wgpu::TextureFormat::Bgra8Unorm, 540, 90);

    let expected_modes: [(u32, &str, [u8; 3]); 17] = [
        (15, "normal", [100, 200, 150]),
        (45, "multiply", [78, 78, 29]),
        (75, "screen", [222, 222, 171]),
        (105, "darken", [100, 100, 50]),
        (135, "lighten", [200, 200, 150]),
        (165, "difference", [100, 100, 100]),
        (195, "exclusion", [143, 143, 141]),
        (225, "overlay", [188, 157, 59]),
        (255, "color-dodge", [255, 255, 121]),
        (285, "color-burn", [115, 57, 0]),
        (315, "hard-light", [157, 188, 86]),
        (345, "soft-light", [191, 134, 61]),
        (375, "plus-lighter", [255, 255, 200]),
        (405, "hue", [28, 178, 103]),
        (435, "saturation", [175, 108, 75]),
        (465, "color", [60, 160, 110]),
        (495, "luminosity", [240, 140, 90]),
    ];
    for (x, mode, expected) in expected_modes {
        assert_rgb_near(
            px.rgba(x, 15),
            expected,
            5,
            &format!("mix-blend-mode: {mode}"),
        );
    }

    // 2. 顶层未隔离 `mix-blend-mode: difference` 直接与窗口根 `palette.background`（纯白）混合 -> 青色 (0, 255, 255)。
    let mut rt_root = Runtime::new();
    rt_root
        .mount(|| {
            view! {
                <view style="width: 60px; height: 60px">
                    <view style="width: 40px; height: 40px; background: rgb(255, 0, 0); mix-blend-mode: difference" />
                </view>
            }
        })
        .expect("mount root blend");
    let snap_root = rt_root.presentation().expect("snap");
    let scene_root = build_scene(&snap_root, 60, 60, &env);
    let px_root = render_scene(&ctx, &scene_root, wgpu::TextureFormat::Bgra8Unorm, 60, 60);
    assert_rgb_near(
        px_root.rgba(20, 20),
        [0, 255, 255],
        3,
        "top-level mix-blend-mode blends with root palette.background",
    );

    // 3. 层叠上下文隔离矩阵：全部包裹器显式设 `background: transparent`，
    //    非 SC 包裹器允许红块与后方蓝底做 `difference` 得洋红 (255, 0, 255)；
    //    5 类 SC 触发器建立透明隔离层阻断穿透，红块保持纯红 (255, 0, 0)！
    let mut rt_iso = Runtime::new();
    rt_iso
        .mount(|| {
            view! {
                <view style="position: relative; width: 360px; height: 60px; background: rgb(0, 0, 255)">
                    <view style="position: absolute; left: 10px; top: 10px; width: 40px; height: 40px; background: transparent">
                        <view style="width: 40px; height: 40px; background: rgb(255, 0, 0); mix-blend-mode: difference" />
                    </view>
                    <view style="position: absolute; left: 70px; top: 10px; width: 40px; height: 40px; background: transparent; isolation: isolate">
                        <view style="width: 40px; height: 40px; background: rgb(255, 0, 0); mix-blend-mode: difference" />
                    </view>
                    <view style="position: absolute; left: 130px; top: 10px; width: 40px; height: 40px; background: transparent; z-index: 0">
                        <view style="width: 40px; height: 40px; background: rgb(255, 0, 0); mix-blend-mode: difference" />
                    </view>
                    <view style="position: absolute; left: 190px; top: 10px; width: 40px; height: 40px; background: transparent; transform: translateX(0px)">
                        <view style="width: 40px; height: 40px; background: rgb(255, 0, 0); mix-blend-mode: difference" />
                    </view>
                    <view style="position: absolute; left: 250px; top: 10px; width: 40px; height: 40px; background: transparent; opacity: 0.99">
                        <view style="width: 40px; height: 40px; background: rgb(255, 0, 0); mix-blend-mode: difference" />
                    </view>
                    <view style="position: absolute; left: 310px; top: 10px; width: 40px; height: 40px; background: transparent; filter: blur(0px)">
                        <view style="width: 40px; height: 40px; background: rgb(255, 0, 0); mix-blend-mode: difference" />
                    </view>
                </view>
            }
        })
        .expect("mount iso");
    let snap_iso = rt_iso.presentation().expect("snap");
    let scene_iso = build_scene(&snap_iso, 360, 60, &env);
    let px_iso = render_scene(&ctx, &scene_iso, wgpu::TextureFormat::Bgra8Unorm, 360, 60);

    assert_rgb_near(
        px_iso.rgba(30, 30),
        [255, 0, 255],
        3,
        "non-SC wrapper lets mix-blend-mode blend with backdrop",
    );
    for (x, trigger) in [
        (90, "isolation: isolate"),
        (150, "z-index: 0"),
        (210, "transform: translateX(0px)"),
        (270, "opacity: 0.99"),
        (330, "identity filter: blur(0px)"),
    ] {
        assert_rgb_near(
            px_iso.rgba(x, 30),
            [255, 0, 0],
            5,
            &format!("{trigger} establishes stacking context isolating descendant mix-blend-mode"),
        );
    }
}

#[test]
fn s05_gpu_background_blend_mode_multi_layer_and_isolation() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 240px; height: 80px; background: rgb(0, 0, 255)">
                <view style="position: absolute; left: 10px; top: 10px; width: 60px; height: 60px; background-color: rgb(255, 0, 0); background-image: linear-gradient(rgb(0, 255, 0), rgb(0, 255, 0)); background-blend-mode: screen" />
                <view style="position: absolute; left: 90px; top: 10px; width: 60px; height: 60px; background-color: rgb(200, 200, 200); background-image: linear-gradient(rgb(255, 0, 0), rgb(255, 0, 0)), linear-gradient(rgb(0, 255, 0), rgb(0, 255, 0)); background-blend-mode: screen, multiply" />
                <view style="position: absolute; left: 170px; top: 10px; width: 60px; height: 60px; background-color: transparent; background-image: linear-gradient(rgb(255, 0, 0), rgb(255, 0, 0)); background-blend-mode: difference" />
            </view>
        }
    })
    .expect("mount bg blend");

    let snap = rt.presentation().expect("snap");
    let env = SceneEnv::default().with_theme(black_canvas_theme());
    let scene = build_scene(&snap, 240, 80, &env);
    let px = render_scene(&ctx, &scene, wgpu::TextureFormat::Bgra8Unorm, 240, 80);

    assert_rgb_near(
        px.rgba(40, 40),
        [255, 255, 0],
        3,
        "background-blend-mode: screen",
    );
    assert_rgb_near(
        px.rgba(120, 40),
        [255, 200, 0],
        4,
        "multi-layer background-blend-mode: screen, multiply",
    );
    assert_rgb_near(
        px.rgba(200, 40),
        [255, 0, 0],
        3,
        "background-blend-mode isolates from elements behind the box",
    );
}

#[test]
fn s05_gpu_tailwind_utilities_srgb_target_and_idle_pool_reclaim() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    let mut rt_tw = Runtime::new();
    rt_tw
        .mount(|| {
            view! {
                <view style="position: relative; width: 260px; height: 80px; background: rgb(0, 0, 255)">
                    <view class="brightness-50" style="position: absolute; left: 10px; top: 10px; width: 40px; height: 40px; background: rgb(200, 100, 50)" />
                    <view class="grayscale" style="position: absolute; left: 60px; top: 10px; width: 40px; height: 40px; background: rgb(200, 100, 50)" />
                    <view class="invert" style="position: absolute; left: 110px; top: 10px; width: 40px; height: 40px; background: rgb(200, 100, 50)" />
                    <view class="mix-blend-difference" style="position: absolute; left: 160px; top: 10px; width: 40px; height: 40px; background: rgb(255, 0, 0)" />
                    <view class="bg-blend-screen" style="position: absolute; left: 210px; top: 10px; width: 40px; height: 40px; background-color: rgb(255, 0, 0); background-image: linear-gradient(rgb(0, 255, 0), rgb(0, 255, 0))" />
                </view>
            }
        })
        .expect("mount tw");

    let snap_tw = rt_tw.presentation().expect("snap");
    let env = SceneEnv::default().with_theme(black_canvas_theme());
    let scene_tw = build_scene(&snap_tw, 260, 80, &env);
    let px = render_scene(&ctx, &scene_tw, wgpu::TextureFormat::Bgra8Unorm, 260, 80);

    assert_rgb_near(px.rgba(30, 30), [100, 50, 25], 3, "tw brightness-50");
    assert_rgb_near(px.rgba(80, 30), [118, 118, 118], 3, "tw grayscale");
    assert_rgb_near(px.rgba(130, 30), [55, 155, 205], 3, "tw invert");
    assert_rgb_near(
        px.rgba(180, 30),
        [255, 0, 255],
        3,
        "tw mix-blend-difference",
    );
    assert_rgb_near(px.rgba(230, 30), [255, 255, 0], 3, "tw bg-blend-screen");

    let srgb_px = render_scene(
        &ctx,
        &scene_tw,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        260,
        80,
    );
    assert!(
        srgb_px.rgba(130, 30)[2] > srgb_px.rgba(130, 30)[0],
        "Bgra8UnormSrgb filtered render should preserve inverted channel order"
    );

    let mut rt_idle = Runtime::new();
    rt_idle
        .mount(|| {
            view! {
                <view style="width: 260px; height: 80px; background: rgb(0, 0, 0)" />
            }
        })
        .expect("mount idle");
    let snap_idle = rt_idle.presentation().expect("snap idle");
    let scene_idle = build_scene(&snap_idle, 260, 80, &env);

    let config = RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 260, 80).expect("cfg");
    let mut renderer = GpuRenderer::new(&ctx, config);
    let mut paint = PaintCache::new();
    let tex = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("s05 idle target"),
        size: wgpu::Extent3d {
            width: 260,
            height: 80,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());

    let render_once = |r: &mut GpuRenderer, p: &mut PaintCache, s: &Scene| {
        let mut enc = ctx.device().create_command_encoder(&Default::default());
        r.render_prepared(s, p, &view, &mut enc).expect("render");
        ctx.queue().submit([enc.finish()]);
    };
    render_once(&mut renderer, &mut paint, &scene_tw);
    let before = readback_texture(&ctx, &tex, 260, 80);
    for _ in 0..65 {
        render_once(&mut renderer, &mut paint, &scene_idle);
    }
    render_once(&mut renderer, &mut paint, &scene_tw);
    let after = readback_texture(&ctx, &tex, 260, 80);
    assert_eq!(
        before.data, after.data,
        "re-allocating filter pool after 65 idle frames must produce bit-identical pixels"
    );
}

#[test]
fn s05_gpu_clip_filter_order_nested_offscreen_multi_op_and_s03_shadow_isolation() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 420px; height: 220px">
                // (A) 祖先 `overflow: hidden` 之外的滤镜元素与文本字形，借 `drop-shadow` 投射进可见裁剪框内。
                <view style="position: absolute; left: 50px; top: 10px; width: 80px; height: 60px; overflow: hidden">
                    <view style="position: absolute; left: -30px; top: 10px; width: 20px; height: 20px; background: rgb(255, 0, 0); filter: drop-shadow(50px 0px 0px rgb(0, 255, 0))" />
                    <view style="position: absolute; left: -35px; top: 32px; width: 30px; height: 24px; color: rgb(255, 255, 255); font-size: 18px; filter: drop-shadow(55px 0px 0px rgb(0, 255, 255))">"H"</view>
                </view>
                // (B) 父级同时具 `filter` 与 `clip-path`：子元素位于后置 `clip-path` 之外，其滤镜阴影落入 `clip-path` 内。
                <view style="position: absolute; left: 150px; top: 10px; width: 100px; height: 60px; background: transparent; filter: drop-shadow(50px 0px 0px rgb(0, 255, 0)); clip-path: inset(0 0 0 40px)">
                    <view style="position: absolute; left: 5px; top: 10px; width: 20px; height: 20px; background: rgb(255, 0, 0)" />
                </view>
                // (C) 嵌套离屏子滤镜：外层 `brightness(0.5)` 包裹位于视口外的内层 `drop-shadow(+60px)`，必须输出暗绿 (0, 128, 0)。
                <view style="position: absolute; left: -50px; top: 90px; width: 30px; height: 30px; background: transparent; filter: brightness(0.5)">
                    <view style="width: 30px; height: 30px; background: rgb(255, 0, 0); filter: drop-shadow(60px 0px 0px rgb(0, 255, 0))" />
                </view>
                // (D) 祖先 `overflow: hidden` + 外层 `drop-shadow` + 内层位于裁剪外的活跃滤镜子元素。
                <view style="position: absolute; left: 60px; top: 90px; width: 80px; height: 50px; overflow: hidden; background: transparent">
                    <view style="width: 80px; height: 50px; background: transparent; filter: drop-shadow(50px 0px 0px rgb(0, 255, 0))">
                        <view style="position: absolute; left: -30px; top: 10px; width: 20px; height: 20px; background: rgb(255, 0, 0); filter: brightness(1.5)" />
                    </view>
                </view>
                // (E) 多算子滤镜链中间域保留：`drop-shadow(-30px)` 落于视口左外 `[-20..0]`，再经 `blur(10px)` 晕染入视口 `[0..10]`。
                <view style="position: absolute; left: 10px; top: 155px; width: 20px; height: 40px; background: rgb(0, 0, 255); filter: drop-shadow(-30px 0px 0px rgb(255, 0, 0)) blur(10px)" />
                // (F) 同页相邻滤镜槽内含 S03 模糊 `text-shadow` 与非均匀圆角模糊 `inset box-shadow`：零跨槽渗色且内阴影完整。
                <view style="position: absolute; left: 170px; top: 90px; width: 50px; height: 40px; color: rgb(255, 255, 255); font-size: 28px; text-shadow: 12px 0 12px rgb(255, 0, 0); filter: brightness(0.95)">"M"</view>
                <view style="position: absolute; left: 240px; top: 90px; width: 50px; height: 40px; background: rgb(0, 0, 0); filter: brightness(0.95)" />
                <view style="position: absolute; left: 310px; top: 90px; width: 60px; height: 60px; background: rgb(255, 255, 255); border-radius: 12px 4px 12px 4px; box-shadow: inset 0 0 16px rgb(255, 0, 0); filter: brightness(0.99)" />
                // (G) `background-clip: text` + `background-blend-mode: screen`（红底 + 绿渐变 -> 黄色字形）。
                <view style="position: absolute; left: 170px; top: 155px; width: 100px; height: 44px; font-size: 32px; font-weight: 700; color: transparent; background-color: rgb(255, 0, 0); background-image: linear-gradient(rgb(0, 255, 0), rgb(0, 255, 0)); background-blend-mode: screen; background-clip: text">"H"</view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let env = SceneEnv::default().with_theme(black_canvas_theme());
    let scene = build_scene(&snap, 420, 220, &env);
    let px = render_scene(&ctx, &scene, wgpu::TextureFormat::Bgra8Unorm, 420, 220);

    // (A) Ancestor overflow: hidden — off-clip box and text cast shadows inside clip.
    assert_rgb_near(
        px.rgba(80, 30),
        [0, 255, 0],
        4,
        "filtered box outside ancestor overflow: hidden casts green shadow inside clip",
    );
    assert_rgb_near(
        px.rgba(30, 30),
        [0, 0, 0],
        3,
        "source box outside ancestor overflow: hidden remains clipped",
    );
    let mut cyan_text_shadow_pixels = 0u32;
    for y in 42..68 {
        for x in 65..105 {
            let c = px.rgba(x, y);
            if c[1] > 100 && c[2] > 100 && c[0] < 30 {
                cyan_text_shadow_pixels += 1;
            }
        }
    }
    assert!(
        cyan_text_shadow_pixels >= 10,
        "filtered text glyph outside ancestor overflow: hidden must cast cyan shadow inside clip, found {cyan_text_shadow_pixels} pixels"
    );

    // (B) Parent filter + post-filter clip-path.
    assert_rgb_near(
        px.rgba(215, 30),
        [0, 255, 0],
        4,
        "child outside parent post-filter clip-path casts green shadow inside clip-path",
    );
    assert_rgb_near(
        px.rgba(165, 30),
        [0, 0, 0],
        3,
        "source outside parent post-filter clip-path remains clipped",
    );

    // (C) Nested offscreen child filter under outer brightness(0.5).
    assert_rgb_near(
        px.rgba(25, 105),
        [0, 128, 0],
        4,
        "nested offscreen child drop-shadow must be darkened by outer brightness(0.5)",
    );

    // (D) Nested filtered child outside ancestor overflow: hidden under outer drop-shadow.
    assert_rgb_near(
        px.rgba(90, 110),
        [0, 255, 0],
        4,
        "nested filtered child outside ancestor overflow: hidden must cast outer green shadow inside clip",
    );

    // (E) Multi-op intermediate offscreen shadow blurred back into viewport.
    let multi_edge = px.rgba(2, 175);
    assert!(
        multi_edge[0] >= 40,
        "drop-shadow(-30px 0 red) blur(10px) must preserve offscreen red shadow halo at x=2, got {multi_edge:?}"
    );

    // (F) Sibling black slot has zero cross-slot bleed from blurry text-shadow; inset box-shadow stays intact.
    for y in 92..128 {
        for x in 242..288 {
            let c = px.rgba(x, y);
            assert!(
                c[0] <= 1 && c[1] <= 1 && c[2] <= 1,
                "blurry text-shadow inside CSS filter must not bleed into sibling slot at ({x},{y}): {c:?}"
            );
        }
    }
    let inset_edge = px.rgba(314, 120);
    assert!(
        inset_edge[0] > inset_edge[1].saturating_add(35)
            && inset_edge[0] > inset_edge[2].saturating_add(35),
        "blurred inset box-shadow inside CSS filter must keep red edge tint, got {inset_edge:?}"
    );

    // (G) background-clip: text + background-blend-mode: screen -> yellow glyph pixels.
    let mut yellow_glyph_pixels = 0u32;
    for y in 155..198 {
        for x in 170..230 {
            let c = px.rgba(x, y);
            if c[0] > 180 && c[1] > 180 && c[2] < 30 {
                yellow_glyph_pixels += 1;
            }
        }
    }
    assert!(
        yellow_glyph_pixels >= 20,
        "background-clip: text + background-blend-mode: screen must render yellow glyph, found {yellow_glyph_pixels} pixels"
    );
}

#[test]
fn s05_gpu_blurred_drop_shadow_preserves_opposite_side_halo_unclipped_and_clipped() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 320px; height: 180px">
                // 1. 非零大偏移模糊 `drop-shadow(80px 0px 10px green)`：阴影核在 `x=180..200`，
                //    反侧左侧光晕 `x=150..178` 须从 `ScratchC` 未偏移坐标 `x=70..98` 完整采样，不可在 `x=179` 截断。
                <view style="position: absolute; left: 100px; top: 30px; width: 20px; height: 20px; background: rgb(255, 0, 0); filter: drop-shadow(80px 0px 10px rgb(0, 255, 0))" />
                // 2. 祖先 `overflow: hidden` 裁切下的模糊 `drop-shadow(30px 0px 10px green)`：
                //    可见裁剪左缘 `x=60..75` 仍须保留未偏移模糊左尾（不可掉成 0）。
                <view style="position: absolute; left: 60px; top: 100px; width: 80px; height: 50px; overflow: hidden; background: transparent">
                    <view style="position: absolute; left: -15px; top: 15px; width: 15px; height: 20px; background: rgb(255, 0, 0); filter: drop-shadow(30px 0px 10px rgb(0, 255, 0))" />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let env = SceneEnv::default().with_theme(black_canvas_theme());
    let scene = build_scene(&snap, 320, 180, &env);
    let px = render_scene(&ctx, &scene, wgpu::TextureFormat::Bgra8Unorm, 320, 180);

    let shadow_core = px.rgba(190, 40);
    let left_halo_near = px.rgba(172, 40);
    let left_halo_far = px.rgba(162, 40);
    assert!(
        shadow_core[1] > 100,
        "blurred drop-shadow core must be bright green, got {shadow_core:?}"
    );
    assert!(
        left_halo_near[1] >= 25 && left_halo_near[1] < shadow_core[1],
        "opposite-side left blur halo at x=172 must not be truncated by slot left edge, got {left_halo_near:?}"
    );
    assert!(
        left_halo_far[1] >= 4 && left_halo_far[1] < left_halo_near[1],
        "far opposite-side blur tail at x=162 must decay smoothly, got {left_halo_far:?}"
    );

    let clipped_halo = px.rgba(66, 125);
    assert!(
        clipped_halo[1] >= 20,
        "ancestor overflow-clipped blurred drop-shadow must preserve left blur halo at x=66, got {clipped_halo:?}"
    );
}
