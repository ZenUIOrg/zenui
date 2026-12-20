//! S06 真实 GPU 像素回读集成测试（挂入 `tests/gpu.rs` 串行执行）：
//! 验证 Oklab 颜色过渡中间帧像素、布局宽度过渡重排像素、`@keyframes` 变换/透明度像素，以及
//! 卸载后 `inert` Presence 退出幽灵的真实折叠半透明像素与退场完成后的彻底清屏。

use std::time::Duration;

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_render::{
    GpuContext, GpuRenderer, InteractionPaths, RenderError, RenderTargetConfig, Scene, SceneCache,
    SceneEnv, Viewport, wgpu,
};

fn gpu_context() -> Option<GpuContext> {
    match GpuContext::new() {
        Ok(ctx) => Some(ctx),
        Err(error @ (RenderError::NoAdapter | RenderError::NoDevice { .. })) => {
            eprintln!("skipping S06 GPU test: {error}");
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

struct S06Pixels {
    data: Vec<u8>,
    row: u32,
    width: u32,
    height: u32,
}

impl S06Pixels {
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

fn render_pixels(
    ctx: &GpuContext,
    renderer: &mut GpuRenderer,
    scene: &Scene,
    format: wgpu::TextureFormat,
    width: u16,
    height: u16,
) -> S06Pixels {
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("s06 test target"),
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
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut render_encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("s06 render encoder"),
        });
    renderer
        .render(scene, &view, &mut render_encoder)
        .expect("render s06 scene");
    ctx.queue().submit([render_encoder.finish()]);

    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let row = (u32::from(width) * 4).div_ceil(align) * align;
    let buffer = ctx.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("s06 readback"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("s06 readback encoder"),
        });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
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
    ctx.queue().submit(Some(encoder.finish()));
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    ctx.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll device");
    rx.recv().expect("recv map").expect("map readback");
    let data = slice.get_mapped_range().expect("mapped range").to_vec();
    buffer.unmap();
    S06Pixels {
        data,
        row,
        width: u32::from(width),
        height: u32::from(height),
    }
}

#[test]
fn s06_gpu_oklab_transition_layout_animation_keyframes_and_inert_presence_exit_pixels() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    #[component]
    fn GpuMotionScene() -> MountResult<MountPlan> {
        let active = signal(false);
        let ghost_alive = signal(true);
        css! {
            @keyframes kf-shift {
                from { transform: translateX(0px); }
                to { transform: translateX(80px); }
            }
            .oklab-box {
                position: absolute;
                left: 10px;
                top: 10px;
                width: 40px;
                height: 40px;
                background-color: rgb(255, 0, 0);
                transition: background-color 200ms linear;
            }
            .oklab-box[data-active="true"] {
                background-color: rgb(0, 0, 255);
            }
            .layout-box {
                position: absolute;
                left: 10px;
                top: 60px;
                width: 40px;
                height: 30px;
                background-color: rgb(0, 180, 0);
                transition: width 200ms linear;
            }
            .layout-box[data-active="true"] {
                width: 140px;
            }
            .kf-blue {
                position: absolute;
                left: 10px;
                top: 100px;
                width: 30px;
                height: 30px;
                background-color: rgb(0, 80, 255);
                animation: kf-shift 200ms linear forwards;
            }
            .ghost-box {
                position: absolute;
                left: 10px;
                top: 140px;
                width: 60px;
                height: 50px;
                opacity: 1;
                background-color: rgb(220, 40, 40);
                transition: height 200ms linear, opacity 200ms linear;
            }
            .ghost-box[data-ending-style] {
                height: 0px;
                opacity: 0;
            }
        }
        view! {
            <view style="position: relative; width: 240px; height: 220px; background-color: rgb(255, 255, 255)">
                <button aria:label="Go" style="position: absolute; left: 200px; top: 0px; width: 20px; height: 20px" on:click={move || {
                    active.set(true);
                    ghost_alive.set(false);
                }}>"G"</button>
                <view class="oklab-box" data:active={move || active.get().to_string()} />
                <view class="layout-box" data:active={move || active.get().to_string()} />
                <view class="kf-blue" />
                <Show when={move || ghost_alive.get()}>
                    <view aria:label="GhostBox" class="ghost-box" />
                </Show>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <GpuMotionScene /> })
        .expect("mount");

    let format = wgpu::TextureFormat::Bgra8Unorm;
    let width = 240u16;
    let height = 220u16;
    let vp = Viewport::new(f32::from(width), f32::from(height), 1.0).expect("vp");
    let env = SceneEnv::default().with_theme(white_canvas_theme());
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let mut renderer = GpuRenderer::new(
        &ctx,
        RenderTargetConfig::new(format, width, height).expect("config"),
    );

    // 帧 0：初始态（红块、40px 绿块、x=10..40 蓝块、完整红幽灵）。
    let snap0 = runtime.presentation().expect("snap0");
    let ghost_id = snap0.find_label("GhostBox").unwrap().id();
    let s0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s0");
    let _ = render_pixels(&ctx, &mut renderer, &s0, format, width, height);

    // 触发状态切换 + 卸载 GhostBox，推进到 t=100ms（全部 50% 中间态）。
    runtime.click_label("Go").expect("go");
    let snap1 = runtime.presentation().expect("snap1");
    let _ = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("t0");
    cache.advance(Duration::from_millis(100));
    let s_mid = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("mid");
    assert!(
        s_mid.node(ghost_id).is_none(),
        "GhostBox is unmounted from live elements"
    );
    let px_mid = render_pixels(&ctx, &mut renderer, &s_mid, format, width, height);

    // 1. Oklab 中间像素：与 `interpolate_color_oklab(red, blue, 0.5)` 一致，显著偏离 sRGB [128, 0, 128]。
    let expected_oklab = zenui_style::cascade::animate::interpolate_color_oklab(
        zenui_style::cascade::ColorRgba([255, 0, 0, 255]),
        zenui_style::cascade::ColorRgba([0, 0, 255, 255]),
        0.5,
    )
    .to_array();
    let oklab_px = px_mid.rgba(30, 30);
    for ch in 0..3 {
        assert!(
            (i16::from(oklab_px[ch]) - i16::from(expected_oklab[ch])).abs() <= 3,
            "Oklab GPU pixel mismatch: got={oklab_px:?}, expected={expected_oklab:?}"
        );
    }

    // 2. 布局宽度过渡（40 -> 140px，t=100ms 时 width=90px -> x ∈ [10..100]）：
    //    x=75 为绿色，x=115 仍为白色。
    let layout_inside = px_mid.rgba(75, 75);
    assert!(
        layout_inside[1] > 160 && layout_inside[0] < 20,
        "layout width mid-frame must paint green at x=75: {layout_inside:?}"
    );
    assert_eq!(
        px_mid.rgba(115, 75),
        [255, 255, 255, 255],
        "layout width mid-frame must not reach x=115 yet"
    );

    // 3. `@keyframes` translateX(0 -> 80px) 在 t=100ms 时位于 x ∈ [50..80]：x=65 为蓝色。
    let kf_px = px_mid.rgba(65, 115);
    assert!(
        kf_px[2] > 230 && kf_px[0] < 20,
        "@keyframes translateX mid-frame must paint blue at x=65: {kf_px:?}"
    );

    // 4. 卸载 Presence 幽灵（height 50->0 -> 25px，y ∈ [140..165]，opacity 0.5 合成于白底）：
    //    y=150 呈现半透明淡红（红通道高、绿蓝通道约 140..180），y=175 已折叠回纯白！
    let ghost_top = px_mid.rgba(30, 150);
    assert!(
        ghost_top[0] > 220 && ghost_top[1] > 120 && ghost_top[1] < 210,
        "inert exiting presence ghost must paint semi-transparent collapsed rect at y=150: {ghost_top:?}"
    );
    assert_eq!(
        px_mid.rgba(30, 175),
        [255, 255, 255, 255],
        "collapsed bottom half of exiting ghost (y=175) must already expose white background"
    );

    // 推进至退出完成后（t=250ms）：幽灵彻底消失，y=150 恢复纯白！
    cache.advance(Duration::from_millis(150));
    let s_done = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("done");
    assert!(!s_done.is_animating());
    let px_done = render_pixels(&ctx, &mut renderer, &s_done, format, width, height);
    assert_eq!(
        px_done.rgba(30, 150),
        [255, 255, 255, 255],
        "finished presence exit ghost must vanish completely"
    );
}
