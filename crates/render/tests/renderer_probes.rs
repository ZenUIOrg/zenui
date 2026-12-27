//! 依赖能力探针：不经过 `Scene`，直接覆盖 renderer 依赖栈的底层契约。
//!
//! 这些用例从已退役的 `examples/native_poc` 迁入：Parley 的复杂脚本分词与
//! 合成字形、vello_cpu 的预乘像素，以及 vello_gpu 的外部纹理绑定和离屏
//! readback。产品入口开始使用对应能力后，应替换为针对产品路径的测试。
//!
//! GPU 用例只在 Windows 上运行；没有可用 adapter 时跳过，与 `tests/gpu.rs`
//! 的处理一致。

#![allow(dead_code)]

use glifo::{FontEmbolden, Glyph};
use parley::layout::PositionedLayoutItem;
use parley::{FontContext, Layout, LayoutContext};
use vello_cpu::{Pixmap, RenderContext, Resources};
use vello_gpu::color::AlphaColor;
use vello_gpu::color::palette::css::WHITE;
use vello_gpu::kurbo::{Affine, Diagonal2};
use zenui_test_support::TUFFY;

#[test]
fn complex_script_dictionary_changes_word_boundaries() {
    let mut analysis = parley_engine::Analysis::default();
    parley_engine::Analyzer::new().analyze(
        "中文文本测试",
        &parley_engine::AnalysisOptions::default(),
        &mut analysis,
        &parley_engine::AnalysisDataSources::default(),
    );
    let boundaries: Vec<_> = analysis
        .char_info()
        .iter()
        .map(|info| info.is_word_boundary())
        .collect();
    assert_eq!(
        boundaries,
        [true, false, true, false, true, false],
        "the compiled dictionary splits the six CJK characters into three words"
    );
}

#[test]
fn synthetic_bold_and_italic_change_the_raster() {
    use parley::fontique::{Blob, Collection, CollectionOptions};
    use parley::{FontFamily, FontStyle, FontWeight, StyleProperty};
    use std::sync::Arc;

    fn render(style: FontStyle, weight: FontWeight, synthesize: bool) -> Vec<u32> {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        let registered = collection.register_fonts(Blob::new(Arc::new(TUFFY.to_vec())), None);
        assert_eq!(collection.family_names().collect::<Vec<_>>(), ["Tuffy"]);
        assert_eq!(registered.len(), 1);
        assert_eq!(registered[0].1.len(), 1);
        assert_eq!(registered[0].1[0].style(), FontStyle::Normal);
        let mut fonts = FontContext {
            collection,
            source_cache: Default::default(),
        };
        let mut contexts = LayoutContext::new();
        let mut builder = contexts.ranged_builder(&mut fonts, "I", 1., true);
        builder.push_default(FontFamily::named("Tuffy"));
        builder.push_default(StyleProperty::FontSize(64.));
        builder.push_default(StyleProperty::FontStyle(style));
        builder.push_default(StyleProperty::FontWeight(weight));
        let mut layout = builder.build("I");
        layout.break_all_lines(None);
        for run in layout
            .lines()
            .flat_map(|line| line.items())
            .filter_map(|item| match item {
                PositionedLayoutItem::GlyphRun(run) => Some(run),
                _ => None,
            })
        {
            let synthesis = run.run().synthesis();
            assert_eq!(
                synthesis.embolden(),
                synthesize,
                "style={style:?} weight={weight:?} synthesis={synthesis:?} font={:?}",
                run.run().font()
            );
            assert_eq!(synthesis.skew().is_some(), style == FontStyle::Italic);
        }
        let mut resources = Resources::new();
        let mut context = RenderContext::new(128, 128);
        context.set_transform(vello_gpu::kurbo::Affine::translate((64., 0.)));
        draw_cpu(&mut context, &mut resources, &layout);
        context.flush();
        let mut pixels = Pixmap::new(128, 128);
        context.render(&mut pixels, &mut resources);
        pixels
            .data()
            .iter()
            .map(|pixel| u32::from(pixel.a))
            .collect()
    }

    let regular = render(FontStyle::Normal, FontWeight::NORMAL, false);
    let bold = render(FontStyle::Normal, FontWeight::BLACK, true);
    let italic = render(FontStyle::Italic, FontWeight::NORMAL, false);
    assert!(!regular.iter().all(|alpha| *alpha == 0));
    assert!(
        regular.iter().sum::<u32>() < bold.iter().sum(),
        "faux bold adds outline coverage"
    );
    assert_ne!(
        regular, bold,
        "the raster exposes actual emboldened outlines"
    );
    assert_ne!(regular, italic, "the raster exposes skewed outlines");

    let center = |pixels: &[u32], top: usize, bottom: usize| {
        let (weight, sum) = (top..bottom)
            .flat_map(|y| (0..128).map(move |x| (y, x)))
            .fold((0_u32, 0_u64), |(weight, sum), (y, x)| {
                let alpha = pixels[y * 128 + x];
                (weight + alpha, sum + u64::from(alpha) * x as u64)
            });
        assert!(weight > 0);
        sum as f64 / f64::from(weight)
    };
    let rows = |pixels: &[u32]| {
        (0..128)
            .filter(|y| (0..128).any(|x| pixels[y * 128 + x] > 0))
            .collect::<Vec<_>>()
    };
    let min_y = *rows(&regular).first().unwrap();
    let max_y = *rows(&regular).last().unwrap();
    let quarter = (max_y - min_y + 1) / 4;
    let top_delta =
        center(&italic, min_y, min_y + quarter) - center(&regular, min_y, min_y + quarter);
    let center_y = (min_y + max_y) / 2;
    let mid_delta =
        center(&italic, center_y - 1, center_y + 2) - center(&regular, center_y - 1, center_y + 2);
    assert!(
        mid_delta >= 0. && mid_delta < top_delta,
        "top={top_delta} middle={mid_delta}"
    );
}

fn draw_cpu(context: &mut RenderContext, resources: &mut Resources, layout: &Layout<()>) {
    context.set_paint(WHITE);
    for line in layout.lines() {
        for item in line.items() {
            if let PositionedLayoutItem::GlyphRun(run) = item {
                let coords: Vec<i16> = run
                    .run()
                    .normalized_coords()
                    .iter()
                    .map(|coord| coord.to_bits())
                    .collect();
                let synthesis = run.run().synthesis();
                let embolden = if synthesis.embolden() {
                    FontEmbolden::new(Diagonal2::new(1., 1.))
                } else {
                    FontEmbolden::default()
                };
                let skew = synthesis
                    .skew()
                    .map(|angle| Affine::skew(-f64::from(angle).to_radians().tan(), 0.));
                let glyphs = run.positioned_glyphs().map(|glyph| Glyph {
                    id: glyph.id,
                    x: glyph.x,
                    y: glyph.y,
                });
                context
                    .glyph_run(resources, run.run().font())
                    .font_size(run.run().font_size())
                    .normalized_coords(&coords)
                    .font_embolden(embolden)
                    .glyph_transform(skew.unwrap_or(Affine::IDENTITY))
                    .atlas_cache(false)
                    .fill_glyphs(glyphs)
                    .expect("glyph run rasterization");
            }
        }
    }
}

#[test]
fn software_semi_transparency_is_premultiplied() {
    assert_eq!(transparent_cpu(), [128, 0, 0, 128]);
}

fn transparent_cpu() -> [u8; 4] {
    let mut resources = Resources::new();
    let mut context = RenderContext::new(16, 16);
    context.set_paint(AlphaColor::from_rgba8(255, 0, 0, 128));
    context.fill_rect(&vello_gpu::kurbo::Rect::new(0., 0., 16., 16.));
    context.flush();
    let mut pixels = Pixmap::new(16, 16);
    context.render(&mut pixels, &mut resources);
    let pixel = pixels.data()[0];
    [pixel.r, pixel.g, pixel.b, pixel.a]
}

#[cfg(windows)]
mod windows_gpu_probe {
    use parley::layout::PositionedLayoutItem;
    use parley::{FontContext, Layout, LayoutContext, LineHeight, StyleProperty};
    use vello_gpu::color::AlphaColor;
    use vello_gpu::color::palette::css::WHITE;
    use vello_gpu::kurbo::{Affine, Diagonal2, Rect};
    use vello_gpu::{
        ClearSettings, Image, ImageSource, RenderOptions, RenderSize, RenderTarget,
        RenderTargetConfig, Scene, TargetInit, TextureBindings, TextureId, TextureRegion,
    };

    const WIDTH: u32 = 128;
    const HEIGHT: u32 = 64;
    const ROW: u32 = 512;
    const EXTERNAL_ID: u64 = 7;
    const TEXT: &str = "Zenui 中文 wrap";

    #[test]
    fn zenui_gpu_backend_clear_and_readback_roundtrip_leaves_zero_live_resources() {
        use zenui_render::gpu::WgpuBackend;
        use zenui_render::zenui_gpu::{
            ClearColor, CommandRecorder, DeviceRequest, Extent3d, LiveResourceCounts,
            RenderBackend, RenderDevice, TextureDescriptor, TextureFormat, TextureUsages,
            TextureViewDescriptor,
        };

        let Ok(device) = WgpuBackend.create_headless_device(&DeviceRequest::default()) else {
            eprintln!("skipping zenui-gpu backend probe: no adapter");
            return;
        };
        let tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("probe target"),
                32,
                16,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("create target texture");
        let view = device
            .create_texture_view(tex, &TextureViewDescriptor::default())
            .expect("create target view");
        let mut rec = device.create_command_recorder(Some("probe clear"));
        rec.clear_resource(view, ClearColor::from_premul_rgba8([0, 255, 0, 255]));
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit clear");

        let readback = device
            .readback_texture(tex, Extent3d::d2(32, 16), TextureFormat::Rgba8Unorm)
            .expect("readback cleared texture");
        assert_eq!(readback.pixel_4(0, 0), Some([0, 255, 0, 255]));
        assert_eq!(readback.pixel_4(31, 15), Some([0, 255, 0, 255]));

        device.destroy_texture_view(view);
        device.destroy_texture(tex);
        assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
    }

    #[test]
    fn external_texture_and_gpu_alpha_match_the_software_reference() {
        let Some(context) = gpu() else {
            eprintln!("skipping GPU probe: no adapter");
            return;
        };
        let device = context.device();
        let queue = context.queue();
        let external = texture(
            device,
            "external opaque viewport placeholder",
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let view = external.create_view(&Default::default());
        record_clear_viewport(device, queue, &view);
        let target = texture(
            device,
            "sparse strips readback target",
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC,
        );
        let target_view = target.create_view(&Default::default());
        let (mut renderer, mut resources) = vello_gpu::Renderer::new(
            device,
            queue,
            &RenderTargetConfig {
                format: wgpu::TextureFormat::Rgba8Unorm,
                width: WIDTH as u16,
                height: HEIGHT as u16,
            },
        );
        let depth_view = renderer.create_depth_texture_view(&RenderSize {
            width: WIDTH as u16,
            height: HEIGHT as u16,
        });
        let mut bindings = TextureBindings::new();
        bindings.insert(TextureId(EXTERNAL_ID), view);
        let mut fonts = FontContext::new();
        let mut contexts = LayoutContext::new();
        let layout = build_layout(&mut fonts, &mut contexts, Some(80.));
        let mut scene = Scene::new(WIDTH as u16, HEIGHT as u16);
        scene.set_paint(AlphaColor::from_rgba8(15, 23, 42, 255));
        scene.fill_rect(&Rect::new(0., 0., WIDTH.into(), HEIGHT.into()));
        scene.set_paint(external_texture_paint());
        scene.fill_rect(&Rect::new(4., 4., 36., 36.));
        scene.set_transform(Affine::translate((40., 0.)));
        draw_gpu(&mut scene, &mut resources, &layout);
        scene.reset_transform();
        scene.set_paint(AlphaColor::from_rgba8(255, 0, 0, 128));
        scene.fill_rect(&Rect::new(0., 50., 20., 60.));
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer
            .render(
                &scene,
                &mut resources,
                &mut encoder,
                RenderTarget {
                    view: &target_view,
                    depth_view: Some(&depth_view),
                },
                &bindings,
                render_options(),
            )
            .expect("render the probe scene");
        queue.submit([encoder.finish()]);
        let pixels = readback(&target, device, queue);
        let at = |x, y| pixel(&pixels, x, y);
        assert_eq!(
            at(16, 20),
            [0, 255, 0, 255],
            "ordinary external texture image"
        );
        assert_eq!(at(127, 63), [15, 23, 42, 255], "opaque 2d background");
        assert!(
            (46..128)
                .flat_map(|x| (0..44).map(move |y| (x, y)))
                .filter(|(x, y)| at(*x, *y)[0] > 100)
                .count()
                > 20,
            "Parley glyph runs produce visible white glyph pixels"
        );
        let mixed = at(5, 55);
        assert!(
            mixed[0] > 100 && mixed[0] < 200 && mixed[3] == 255,
            "premultiplied overlay over opaque background, got {mixed:?}"
        );

        let mut alpha = Scene::new(WIDTH as u16, HEIGHT as u16);
        alpha.set_paint(AlphaColor::from_rgba8(255, 0, 0, 128));
        alpha.fill_rect(&Rect::new(0., 0., 16., 16.));
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer
            .render(
                &alpha,
                &mut resources,
                &mut encoder,
                RenderTarget {
                    view: &target_view,
                    depth_view: Some(&depth_view),
                },
                &bindings,
                render_options(),
            )
            .expect("render the alpha probe");
        queue.submit([encoder.finish()]);
        let gpu_alpha = pixel(&readback(&target, device, queue), 8, 8);
        assert_eq!(
            gpu_alpha,
            super::transparent_cpu(),
            "GPU transparent target vs software premultiplied reference"
        );
    }

    fn gpu() -> Option<zenui_render::GpuContext> {
        zenui_render::GpuContext::new().ok()
    }

    fn build_layout(
        fonts: &mut FontContext,
        contexts: &mut LayoutContext<()>,
        max_width: Option<f32>,
    ) -> Layout<()> {
        let mut builder = contexts.ranged_builder(fonts, TEXT, 1., true);
        builder.push_default(StyleProperty::FontSize(24.));
        builder.push_default(LineHeight::FontSizeRelative(1.25));
        let mut layout = builder.build(TEXT);
        layout.break_all_lines(max_width);
        layout
    }

    fn draw_gpu(scene: &mut Scene, resources: &mut vello_gpu::Resources, layout: &Layout<()>) {
        scene.set_paint(WHITE);
        for line in layout.lines() {
            for item in line.items() {
                if let PositionedLayoutItem::GlyphRun(run) = item {
                    let coords: Vec<i16> = run
                        .run()
                        .normalized_coords()
                        .iter()
                        .map(|coord| coord.to_bits())
                        .collect();
                    let synthesis = run.run().synthesis();
                    let embolden = if synthesis.embolden() {
                        glifo::FontEmbolden::new(Diagonal2::new(1., 1.))
                    } else {
                        glifo::FontEmbolden::default()
                    };
                    let skew = synthesis
                        .skew()
                        .map(|angle| Affine::skew(-f64::from(angle).to_radians().tan(), 0.));
                    let glyphs = run.positioned_glyphs().map(|glyph| glifo::Glyph {
                        id: glyph.id,
                        x: glyph.x,
                        y: glyph.y,
                    });
                    scene
                        .glyph_run(resources, run.run().font())
                        .font_size(run.run().font_size())
                        .normalized_coords(&coords)
                        .font_embolden(embolden)
                        .glyph_transform(skew.unwrap_or(Affine::IDENTITY))
                        .atlas_cache(false)
                        .fill_glyphs(glyphs)
                        .expect("glyph run rasterization");
                }
            }
        }
    }

    fn external_texture_paint() -> Image {
        Image {
            image: ImageSource::external_texture(
                TextureId(EXTERNAL_ID),
                TextureRegion::Full,
                false,
            ),
            sampler: vello_gpu::peniko::ImageSampler::default(),
        }
    }

    fn render_options() -> RenderOptions<'static> {
        let mut options = RenderOptions::default();
        options.target_init = TargetInit::Clear(ClearSettings::Viewport {
            color: AlphaColor::TRANSPARENT,
        });
        options
    }

    fn texture(device: &wgpu::Device, label: &str, usage: wgpu::TextureUsages) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage,
            view_formats: &[],
        })
    }

    fn record_clear_viewport(device: &wgpu::Device, queue: &wgpu::Queue, view: &wgpu::TextureView) {
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.,
                            g: 1.,
                            b: 0.,
                            a: 1.,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        queue.submit([encoder.finish()]);
    }

    fn readback(target: &wgpu::Texture, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<u8> {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("native pixel readback"),
            size: u64::from(ROW) * u64::from(HEIGHT),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ROW),
                    rows_per_image: Some(HEIGHT),
                },
            },
            target.size(),
        );
        queue.submit([encoder.finish()]);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |result| result.expect("map readback"));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("GPU wait");
        let data = buffer
            .slice(..)
            .get_mapped_range()
            .expect("mapped bytes")
            .to_vec();
        buffer.unmap();
        data
    }

    fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
        let index = (y * ROW + x * 4) as usize;
        pixels[index..index + 4].try_into().unwrap()
    }
}
