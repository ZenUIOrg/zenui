//! 依赖能力探针：不经过复杂组件树，直接覆盖渲染栈的底层契约。
//!
//! 覆盖 Parley 复杂脚本分词与合成字形、`vello_cpu` 预乘软件参考像素，以及原生 `zenui-gpu` /
//! [`zenui_render::GpuRenderer`] 的外部 [`SurfaceLease`] 纹理合成、字形光栅化与离屏回读。
//!
//! GPU 用例只在 Windows 上运行；没有可用 adapter 时跳过，与 `tests/gpu.rs`
//! 的处理一致。

#![allow(dead_code)]

use glifo::{FontEmbolden, Glyph};
use parley::layout::PositionedLayoutItem;
use parley::{FontContext, Layout, LayoutContext};
use vello_common::color::AlphaColor;
use vello_common::color::palette::css::WHITE;
use vello_common::kurbo::{Affine, Diagonal2, Rect as KurboRect};
use vello_cpu::{Pixmap, RenderContext, Resources};
use zenui_test_support::TUFFY;

#[cfg(feature = "complex-scripts")]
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

#[cfg(not(feature = "complex-scripts"))]
#[test]
fn default_without_complex_scripts_falls_back_to_per_char_cjk_boundaries() {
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
        [true, true, true, true, true, true],
        "without compiled dictionaries Parley WB999 treats each CJK character as a word boundary"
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
        context.set_transform(Affine::translate((64., 0.)));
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
    context.fill_rect(&KurboRect::new(0., 0., 16., 16.));
    context.flush();
    let mut pixels = Pixmap::new(16, 16);
    context.render(&mut pixels, &mut resources);
    let pixel = pixels.data()[0];
    [pixel.r, pixel.g, pixel.b, pixel.a]
}

#[cfg(all(windows, feature = "gpu"))]
mod windows_gpu_probe {
    use zenui::{Runtime, view};
    use zenui_render::gpu::PlatformBackend;
    use zenui_render::zenui_gpu::{
        ClearColor, ColorSpace, CommandRecorder, DeviceRequest, Extent3d, ExternalAlphaMode,
        ExternalOrientation, ExternalSyncKind, ExternalTextureDesc, LiveResourceCounts,
        RenderBackend, RenderDevice, SurfaceLease, TextureDescriptor, TextureFormat, TextureUsages,
        TextureViewDescriptor,
    };
    use zenui_render::{
        GpuContext, GpuRenderer, InteractionPaths, RenderTargetConfig, Scene, SceneEnv, Viewport,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::{ColorToken, TokenId, TokenValue};

    const WIDTH: u32 = 128;
    const HEIGHT: u32 = 64;

    #[test]
    fn zenui_gpu_backend_clear_and_readback_roundtrip_leaves_zero_live_resources() {
        let Ok(device) =
            PlatformBackend::default().create_headless_device(&DeviceRequest::default())
        else {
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
        let Ok(context) = GpuContext::new() else {
            eprintln!("skipping GPU probe: no adapter");
            return;
        };
        let device = context.backend_device().clone();
        let cfg = RenderTargetConfig::from_gpu_format(
            TextureFormat::Bgra8Unorm,
            WIDTH as u16,
            HEIGHT as u16,
        )
        .expect("cfg");
        let mut renderer = GpuRenderer::from_backend_device(device.clone(), cfg);

        // 1. 外部纹理清成纯绿并通过 `SurfaceLease` 经原生 `sdf_image` 合成至目标视图。
        let ext_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("external green probe"),
                32,
                32,
                TextureFormat::Rgba8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
            ))
            .expect("ext tex");
        let ext_view = device
            .create_texture_view(ext_tex, &TextureViewDescriptor::default())
            .expect("ext view");
        let mut clear_rec = device.create_command_recorder(Some("clear ext green"));
        clear_rec.clear_resource(ext_view, ClearColor::from_premul_rgba8([0, 255, 0, 255]));
        device
            .submit(device.finish_recorder(clear_rec))
            .expect("submit ext clear");

        let ext_desc = ExternalTextureDesc {
            width: 32,
            height: 32,
            format: TextureFormat::Rgba8Unorm,
            color_space: ColorSpace::LegacySrgb8,
            alpha_mode: ExternalAlphaMode::Opaque,
            source_crop: None,
            orientation: ExternalOrientation::TopLeft,
            sync: ExternalSyncKind::SameQueue,
        };
        let ext_handle = device
            .register_external_texture_view(ext_desc, ext_view)
            .expect("register external view");
        let lease = SurfaceLease::new(
            ext_handle,
            device.epoch().get(),
            1,
            device.adapter_luid(),
            ext_desc,
        );

        let target_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("native probe target"),
                WIDTH,
                HEIGHT,
                TextureFormat::Bgra8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("target tex");
        let target_view = device
            .create_texture_view(target_tex, &TextureViewDescriptor::default())
            .expect("target view");

        renderer
            .composite_external_surface_lease(
                &lease,
                [4.0, 4.0, 36.0, 36.0],
                [0.0; 4],
                1.0,
                false,
                target_view,
                Some(ClearColor::from_straight_rgba8([15, 23, 42, 255])),
            )
            .expect("composite external lease");
        let rb_ext = device
            .readback_texture(
                target_tex,
                Extent3d::d2(WIDTH, HEIGHT),
                TextureFormat::Bgra8Unorm,
            )
            .expect("readback ext");
        let bgra_to_rgba = |p: [u8; 4]| [p[2], p[1], p[0], p[3]];
        assert_eq!(
            bgra_to_rgba(rb_ext.pixel_4(16, 20).expect("ext px")),
            [0, 255, 0, 255],
            "native SurfaceLease external texture image"
        );
        assert_eq!(
            bgra_to_rgba(rb_ext.pixel_4(127, 63).expect("bg px")),
            [15, 23, 42, 255],
            "opaque 2d background"
        );

        // 2. 原生文本与半透明叠加探针 + 透明目标预乘参考一致校验。
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 128px; height: 64px; background-color: rgb(15, 23, 42); position: relative">
                    <text style="position: absolute; left: 40px; top: 4px; width: 84px; color: #ffffff; font-size: 18px">
                        "Zenui 中文 wrap"
                    </text>
                    <view style="position: absolute; left: 0px; top: 50px; width: 20px; height: 10px; background-color: rgba(255, 0, 0, 0.502)" />
                </view>
            }
        })
        .expect("mount text probe");
        let snap = app.presentation().expect("snap");
        let sc = Scene::build_with(
            &snap,
            Viewport::new(WIDTH as f32, HEIGHT as f32, 1.0).expect("vp"),
            &SceneEnv::default(),
            &InteractionPaths::default(),
        )
        .expect("scene");
        let mut rec = device.create_command_recorder(Some("native text probe"));
        renderer
            .render_with_recorder(&sc, target_view, &mut rec)
            .expect("render native text probe");
        device
            .submit(device.finish_recorder(rec))
            .expect("submit text probe");
        let rb_scene = device
            .readback_texture(
                target_tex,
                Extent3d::d2(WIDTH, HEIGHT),
                TextureFormat::Bgra8Unorm,
            )
            .expect("readback scene");
        let bright_glyph_px = (40..WIDTH)
            .flat_map(|x| (0..46).map(move |y| (x, y)))
            .filter(|&(x, y)| bgra_to_rgba(rb_scene.pixel_4(x, y).expect("px"))[0] > 100)
            .count();
        assert!(
            bright_glyph_px > 20,
            "native glyph pipeline must produce visible white glyph pixels, got {bright_glyph_px}"
        );
        let mixed = bgra_to_rgba(rb_scene.pixel_4(5, 55).expect("mixed"));
        assert!(
            mixed[0] > 100 && mixed[0] < 200 && mixed[3] == 255,
            "premultiplied overlay over opaque background, got {mixed:?}"
        );

        let mut alpha_app = Runtime::new();
        alpha_app
            .mount(|| {
                view! {
                    <view style="width: 128px; height: 64px; background-color: rgba(0, 0, 0, 0); position: relative">
                        <view style="position: absolute; left: 0px; top: 0px; width: 16px; height: 16px; background-color: rgba(255, 0, 0, 0.5019608)" />
                    </view>
                }
            })
            .expect("mount alpha probe");
        let alpha_snap = alpha_app.presentation().expect("alpha snap");
        let mut transparent_theme = Theme::light();
        transparent_theme
            .set(
                TokenId::Color(ColorToken::Background),
                TokenValue::Color([0, 0, 0, 0]),
            )
            .expect("transparent bg token");
        let alpha_sc = Scene::build_with(
            &alpha_snap,
            Viewport::new(WIDTH as f32, HEIGHT as f32, 1.0).expect("vp"),
            &SceneEnv::default().with_theme(transparent_theme),
            &InteractionPaths::default(),
        )
        .expect("alpha scene");
        let mut alpha_rec = device.create_command_recorder(Some("native alpha probe"));
        renderer
            .render_with_recorder(&alpha_sc, target_view, &mut alpha_rec)
            .expect("render alpha probe");
        device
            .submit(device.finish_recorder(alpha_rec))
            .expect("submit alpha probe");
        let rb_alpha = device
            .readback_texture(
                target_tex,
                Extent3d::d2(WIDTH, HEIGHT),
                TextureFormat::Bgra8Unorm,
            )
            .expect("readback alpha");
        let gpu_alpha = bgra_to_rgba(rb_alpha.pixel_4(8, 8).expect("alpha px"));
        let cpu_ref = super::transparent_cpu();
        for ch in 0..4 {
            assert!(
                gpu_alpha[ch].abs_diff(cpu_ref[ch]) <= 1,
                "GPU transparent target {gpu_alpha:?} must match software premultiplied reference {cpu_ref:?}"
            );
        }

        device.unregister_external_texture(ext_handle);
        device.destroy_texture_view(ext_view);
        device.destroy_texture(ext_tex);
        device.destroy_texture_view(target_view);
        device.destroy_texture(target_tex);
        drop(renderer);
        assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
    }
}
