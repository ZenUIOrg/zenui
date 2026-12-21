//! S08 文本引擎扩展 GPU 确定性像素测试：
//! - `-webkit-font-smoothing: auto | antialiased | none` 像素级差异（`none` 二值无灰阶抗锯齿，
//!   `auto` 垂直微调 vs `antialiased` 无微调灰阶抗锯齿）；
//! - `font-variant-caps: small-caps`、`hyphens: manual` 断行连字符像素级验证；
//! - 离屏负 `text-indent` 探入视口墨迹渲染与 S07 局部编码 0 像素偏差。

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_render::{
    FontAsset, GpuContext, GpuRenderer, InteractionPaths, PaintCache, PersistentTarget,
    RenderError, RenderTargetConfig, Scene, SceneCache, SceneEnv, TextAssets, Viewport, wgpu,
};
use zenui_test_support::TUFFY;

fn gpu_context() -> Option<GpuContext> {
    match GpuContext::new() {
        Ok(ctx) => Some(ctx),
        Err(error @ (RenderError::NoAdapter | RenderError::NoDevice { .. })) => {
            eprintln!("skipping S08 GPU test: {error}");
            None
        }
        Err(error) => panic!("unexpected GPU context error: {error}"),
    }
}

fn white_theme() -> Theme {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color([255, 255, 255, 255]),
        )
        .expect("bg");
    theme
        .set(
            TokenId::Color(ColorToken::Surface),
            TokenValue::Color([255, 255, 255, 255]),
        )
        .expect("surface");
    theme
}

fn tuffy_cache() -> SceneCache {
    SceneCache::with_text_assets(TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY)))
        .expect("tuffy")
}

struct Frame {
    data: Vec<u8>,
    row: u32,
}

impl Frame {
    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y * self.row + x * 4) as usize;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }

    fn region_pixels(&self, x0: u32, y0: u32, x1: u32, y1: u32) -> Vec<[u8; 4]> {
        let mut out = Vec::with_capacity(((x1 - x0) * (y1 - y0)) as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                out.push(self.pixel(x, y));
            }
        }
        out
    }
}

fn readback_texture(ctx: &GpuContext, texture: &wgpu::Texture, width: u16, height: u16) -> Frame {
    let row = (u32::from(width) * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = ctx.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("s08-readback"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("s08-copy"),
        });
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
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = ctx.device().poll(wgpu::PollType::wait_indefinitely());
    rx.recv().expect("recv").expect("map");
    let data = slice.get_mapped_range().expect("mapped range").to_vec();
    buffer.unmap();
    Frame { data, row }
}

fn render_fresh(ctx: &GpuContext, scene: &Scene, width: u16, height: u16) -> Frame {
    let cfg =
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, width, height).expect("fresh cfg");
    let mut renderer = GpuRenderer::new(ctx, cfg);
    let mut paint = PaintCache::new();
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("s08-fresh"),
        size: wgpu::Extent3d {
            width: u32::from(width),
            height: u32::from(height),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("s08-fresh-enc"),
        });
    let _ = renderer
        .render_prepared(scene, &mut paint, &view, &mut encoder)
        .expect("render fresh");
    ctx.queue().submit([encoder.finish()]);
    readback_texture(ctx, &texture, width, height)
}

#[test]
fn s08_gpu_font_smoothing_typography_and_negative_indent_partial_encode_parity() {
    #[component]
    fn S08GpuView() -> MountResult<MountPlan> {
        css! {
            .toggle-box {
                position: absolute;
                left: 10px;
                top: 230px;
                width: 60px;
                height: 32px;
                background-color: #0000ff;
            }
            .toggle-box:hover {
                background-color: #ff0000;
            }
        }
        view! {
            <view style="position: relative; width: 320px; height: 280px; background-color: #ffffff; color: #000000; font-size: 20px">
                <text style="position: absolute; left: 10px; top: 8px; -webkit-font-smoothing: auto">
                    {"Smoothing OQ8"}
                </text>
                <text style="position: absolute; left: 10px; top: 44px; -webkit-font-smoothing: antialiased">
                    {"Smoothing OQ8"}
                </text>
                <text style="position: absolute; left: 10px; top: 80px; -webkit-font-smoothing: none">
                    {"Smoothing OQ8"}
                </text>
                <text style="position: absolute; left: 10px; top: 120px; font-variant-caps: normal">
                    {"Hello"}
                </text>
                <text style="position: absolute; left: 120px; top: 120px; font-variant-caps: small-caps">
                    {"Hello"}
                </text>
                <text style="position: absolute; left: 10px; top: 160px; width: 78px; hyphens: manual">
                    {"inter\u{00AD}national"}
                </text>
                <text style="position: absolute; left: 120px; top: 160px; width: 78px; hyphens: none">
                    {"inter\u{00AD}national"}
                </text>
                <text style="position: absolute; left: 330px; top: 220px; width: 120px; text-indent: -80px">
                    {"EDGE"}
                </text>
                <view aria:label="ToggleBox" class="toggle-box" />
            </view>
        }
    }

    let Some(ctx) = gpu_context() else {
        return;
    };
    let mut app = Runtime::new();
    let _win = app
        .open_window("main", |_| view! { <S08GpuView /> })
        .expect("open window");

    let env = SceneEnv::default().with_theme(white_theme());
    let paths0 = InteractionPaths::default();
    let vp = Viewport::new(320.0, 280.0, 1.0).expect("vp");
    let mut cache = tuffy_cache();

    let snap0 = app.presentation().expect("snap0");
    let sc0 = Scene::build_cached(&snap0, vp, &env, &paths0, &mut cache).expect("sc0");

    let cfg =
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 320, 280).expect("persist cfg");
    let mut renderer = GpuRenderer::new(&ctx, cfg);
    let mut paint = PaintCache::new();
    let mut target = PersistentTarget::new();

    let mut enc0 = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("s08-f0"),
        });
    let st0 = renderer
        .render_prepared_persistent(&sc0, &mut paint, &mut target, &mut enc0)
        .expect("frame 0");
    ctx.queue().submit([enc0.finish()]);
    target.commit_submitted(sc0.build_id(), !st0.partial_encode());
    paint.commit();
    let frame0 = readback_texture(&ctx, target.texture().expect("tex0"), 320, 280);

    // 1. `-webkit-font-smoothing: none` produces ONLY binary 0 or 255 ink channels (zero AA gray pixels),
    //    whereas `antialiased` and `auto` produce intermediate anti-aliased edge pixels.
    let row_auto = frame0.region_pixels(10, 8, 220, 38);
    let row_anti = frame0.region_pixels(10, 44, 220, 74);
    let row_none = frame0.region_pixels(10, 80, 220, 110);

    let count_ink = |pxs: &[[u8; 4]]| pxs.iter().filter(|p| p[0] < 250).count();
    let count_gray = |pxs: &[[u8; 4]]| pxs.iter().filter(|p| p[0] > 5 && p[0] < 250).count();

    assert!(
        count_ink(&row_auto) > 50,
        "auto smoothing must paint glyphs"
    );
    assert!(
        count_ink(&row_anti) > 50,
        "antialiased smoothing must paint glyphs"
    );
    assert!(
        count_ink(&row_none) > 50,
        "none smoothing must paint glyphs"
    );
    assert!(
        count_gray(&row_anti) > 30,
        "antialiased smoothing must have grayscale AA edge pixels, got {}",
        count_gray(&row_anti)
    );
    assert_eq!(
        count_gray(&row_none),
        0,
        "font-smoothing: none must emit strictly binary aliased pixels with 0 grayscale AA pixels"
    );
    assert_ne!(
        row_auto, row_anti,
        "hinted auto vs unhinted antialiased must produce distinct glyph pixels"
    );

    // 2. Small-caps vs normal, and manual hyphen break vs none, must differ measurably.
    let norm_caps = frame0.region_pixels(10, 120, 100, 152);
    let small_caps = frame0.region_pixels(120, 120, 210, 152);
    assert_ne!(
        norm_caps, small_caps,
        "small-caps must render differently from normal"
    );

    let hy_manual = frame0.region_pixels(10, 160, 100, 215);
    let hy_none = frame0.region_pixels(120, 160, 210, 215);
    assert_ne!(
        hy_manual, hy_none,
        "hyphens: manual break must render differently from none"
    );

    // 3. Negative `text-indent` from off-screen `left: 330px` must paint visible ink inside `x in 250..320`.
    let edge_ink = count_ink(&frame0.region_pixels(250, 218, 320, 254));
    assert!(
        edge_ink > 15,
        "off-screen negative text-indent must render visible ink inside viewport, got {edge_ink}"
    );

    // 4. S07 partial encode after hovering sibling box must match fresh full-frame render 0-pixel-diff!
    let toggle_id = snap0.find_label("ToggleBox").expect("toggle").id();
    let env1 = env.with_hovered(Some(toggle_id));
    let paths1 = InteractionPaths::new(vec![toggle_id], Vec::new(), Vec::new(), 1);
    let sc1 = Scene::build_cached(&snap0, vp, &env1, &paths1, &mut cache).expect("sc1");
    let mut enc1 = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("s08-f1"),
        });
    let st1 = renderer
        .render_prepared_persistent(&sc1, &mut paint, &mut target, &mut enc1)
        .expect("frame 1");
    ctx.queue().submit([enc1.finish()]);
    target.commit_submitted(sc1.build_id(), !st1.partial_encode());
    paint.commit();
    assert!(
        st1.partial_encode(),
        "hovering sibling box must hit partial encode"
    );
    let partial_frame = readback_texture(&ctx, target.texture().expect("tex1"), 320, 280);
    let fresh_frame = render_fresh(&ctx, &sc1, 320, 280);
    assert_eq!(
        partial_frame.data, fresh_frame.data,
        "partial encode with S08 text & negative text-indent must match fresh full render bit-for-bit"
    );
}
