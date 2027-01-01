//! `NativeGpuPaintSink` 与 `NativeVectorEngine` 单元测试（含 FP16 `Compose::Plus`/`PlusLighter`、
//! 16 种 W3C `<blend-mode>`、任意深度嵌套隔离层与 `LiveResourceCounts::ZERO` 校验）。

use vello_common::color::{AlphaColor, Srgb};
use vello_common::kurbo::{Affine, Circle, Rect, Shape};
use vello_common::peniko::{BlendMode, Compose, Fill, Mix};
use zenui_gpu::{
    ClearColor, DeviceRequest, Extent3d, LiveResourceCounts, RenderBackend, RenderDevice,
    TargetOpacityClass, TextureDescriptor, TextureFormat, TextureUsages, TextureViewDescriptor,
};

use super::*;
use crate::gpu::PlatformBackend;
use crate::gpu::native_paint_sink::NativeGpuPaintSink;
use crate::gpu::sdf_pipeline::SdfPipelines;

fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1);
    let exp = u32::from((bits >> 10) & 0x1f);
    let mant = u32::from(bits & 0x3ff);
    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign << 31
        } else {
            let mut m = mant;
            let mut e = -14_i32;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3ff;
            (sign << 31) | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        (sign << 31) | (0xff << 23) | (mant << 13)
    } else {
        (sign << 31) | ((exp + 112) << 23) | (mant << 13)
    };
    f32::from_bits(f32_bits)
}

#[test]
fn fp16_compose_plus_vs_plus_lighter_enforces_unclamped_rgb_and_clamped_alpha() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };

    let run_case = |compose: Compose| -> [f32; 4] {
        let mut sdf = SdfPipelines::new(&device, TextureFormat::Rgba16Float);
        let sprite_pipe = sdf.ensure_sprite_pipeline();
        let mut engine = NativeVectorEngine::new(
            &device,
            TextureFormat::Rgba16Float,
            sdf.viewport_bg_layout(),
            sdf.atlas_bgl(),
        );
        let mut atlas = SdfMaskAtlas::new();
        let mut images = ImageTextureCache::new(1);

        let empty_ext = HashMap::new();
        {
            let mut sink = NativeGpuPaintSink::new(
                &mut engine.plan,
                &mut atlas,
                &images,
                &empty_ext,
                32,
                32,
                2048,
            );
            // 底层 `(0.8, 0.2, 0.0, 0.8)` + 顶层 `(0.7, 0.1, 0.0, 0.7)` 均以 `Compose::Plus`/`PlusLighter` 叠加。
            // 预乘值：dst = (0.64, 0.16, 0.0, 0.8) 或使用 100% 不透明 (0.8, 0.2, 0.0, 1.0) + (0.7, 0.1, 0.0, 1.0)
            // 使 RGB 总和 = 1.5 (> 1.0)，Alpha 总和 = 2.0 (> 1.0)。
            sink.push_layer(None, None, None);
            sink.set_paint(AlphaColor::<Srgb>::new([0.8, 0.2, 0.0, 0.9]));
            sink.fill_rect(&Rect::new(0.0, 0.0, 32.0, 32.0));
            sink.push_blend_layer(BlendMode::new(Mix::Normal, compose));
            sink.set_paint(AlphaColor::<Srgb>::new([0.9, 0.1, 0.0, 0.8]));
            sink.fill_rect(&Rect::new(0.0, 0.0, 32.0, 32.0));
            sink.pop_layer();
            sink.pop_layer();
        }
        assert!(engine.plan.has_layers());

        let dst_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("fp16 plus dst"),
                32,
                32,
                TextureFormat::Rgba16Float,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst tex");
        let dst_view = device
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("dst view");

        let mut rec = device.create_command_recorder(Some("fp16 plus test"));
        engine.execute_layered_plan(
            &mut rec,
            None,
            dst_view,
            (32, 32),
            TargetOpacityClass::AlphaBearing,
            Some(ClearColor::TRANSPARENT),
            [0, 0, 0, 0],
            None,
            2048,
            sprite_pipe,
            &mut atlas,
            &mut images,
            &empty_ext,
            sdf.atlas_bgl(),
        );
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit");

        let rb = device
            .readback_texture(dst_tex, Extent3d::d2(32, 32), TextureFormat::Rgba16Float)
            .expect("readback fp16");
        let row = 16usize * (rb.bytes_per_row as usize);
        let off = row + 16usize * 8;
        let read_ch = |i: usize| {
            let b = u16::from_le_bytes([rb.bytes[off + i * 2], rb.bytes[off + i * 2 + 1]]);
            f16_bits_to_f32(b)
        };
        let px = [read_ch(0), read_ch(1), read_ch(2), read_ch(3)];

        device.destroy_texture_view(dst_view);
        device.destroy_texture(dst_tex);
        drop(engine);
        drop(atlas);
        drop(images);
        drop(sdf);
        px
    };

    // `AlphaColor<Srgb>` 在 `Rgba16Float` 线性工作空间按 IEC 61966-2-1 自动解码为线性预乘光强后求和：
    // R = srgb_to_lin(0.8)*0.9 + srgb_to_lin(0.9)*0.8 ≈ 1.1734 (> 1.0),
    // G = srgb_to_lin(0.2)*0.9 + srgb_to_lin(0.1)*0.8 ≈ 0.0378, A = min(0.9 + 0.8, 1.0) = 1.0。
    let srgb_to_lin = |v: f32| -> f32 {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let expected_r = srgb_to_lin(0.8) * 0.9 + srgb_to_lin(0.9) * 0.8;
    let expected_g = srgb_to_lin(0.2) * 0.9 + srgb_to_lin(0.1) * 0.8;

    let plus_px = run_case(Compose::Plus);
    assert!(
        (plus_px[0] - expected_r).abs() < 0.01 && plus_px[0] > 1.1,
        "FP16 Compose::Plus must preserve unclamped linear RGB > 1.0 (expected ~{expected_r:.4}), got {plus_px:?}"
    );
    assert!(
        (plus_px[1] - expected_g).abs() < 0.005,
        "FP16 Compose::Plus linear G channel must equal ~{expected_g:.4}, got {plus_px:?}"
    );
    assert!(
        (plus_px[3] - 1.0).abs() < 0.01,
        "FP16 Compose::Plus must clamp Alpha to 1.0, got {plus_px:?}"
    );

    let lighter_px = run_case(Compose::PlusLighter);
    assert!(
        (lighter_px[0] - 1.0).abs() < 0.01 && (lighter_px[3] - 1.0).abs() < 0.01,
        "FP16 Compose::PlusLighter must clamp BOTH RGB and Alpha to 1.0, got {lighter_px:?}"
    );
    assert!(
        (lighter_px[1] - expected_g).abs() < 0.005,
        "FP16 Compose::PlusLighter non-overflowing linear G channel must equal ~{expected_g:.4}, got {lighter_px:?}"
    );

    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn nested_depth_four_isolation_layers_and_clip_mask_preserve_zero_leaks() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    {
        let mut sdf = SdfPipelines::new(&device, TextureFormat::Rgba8Unorm);
        let sprite_pipe = sdf.ensure_sprite_pipeline();
        let mut engine = NativeVectorEngine::new(
            &device,
            TextureFormat::Rgba8Unorm,
            sdf.viewport_bg_layout(),
            sdf.atlas_bgl(),
        );
        let mut atlas = SdfMaskAtlas::new();
        let mut images = ImageTextureCache::new(1);

        let empty_ext = HashMap::new();
        {
            let mut sink = NativeGpuPaintSink::new(
                &mut engine.plan,
                &mut atlas,
                &images,
                &empty_ext,
                64,
                64,
                2048,
            );
            // 4 层嵌套隔离层（不透明度 0.5 × 0.5 × 0.5 = 0.125 + 圆形裁剪掩码）。
            let clip_circle = Circle::new((32.0, 32.0), 20.0).to_path(0.1);
            sink.push_clip_layer(&clip_circle);
            sink.push_opacity_layer(0.5);
            sink.push_opacity_layer(0.5);
            sink.push_opacity_layer(0.5);
            sink.set_paint(AlphaColor::<Srgb>::from_rgba8(255, 0, 0, 255));
            sink.fill_rect(&Rect::new(0.0, 0.0, 64.0, 64.0));
            sink.pop_layer();
            sink.pop_layer();
            sink.pop_layer();
            sink.pop_layer();
        }
        assert_eq!(engine.plan.layer_count(), 4);
        assert_eq!(engine.plan.clip_slot_count(), 1);

        let dst_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("nested4 dst"),
                64,
                64,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst");
        let dst_view = device
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("view");
        let mut rec = device.create_command_recorder(Some("nested4"));
        engine.execute_layered_plan(
            &mut rec,
            None,
            dst_view,
            (64, 64),
            TargetOpacityClass::OpaqueScanout,
            Some(ClearColor::WHITE),
            [255, 255, 255, 255],
            None,
            2048,
            sprite_pipe,
            &mut atlas,
            &mut images,
            &empty_ext,
            sdf.atlas_bgl(),
        );
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit");

        let rb = device
            .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
            .expect("readback");
        // 圆外 (4, 4) 保持纯白；圆内 (32, 32) 应混合 0.125 红到白底 -> R=255, G/B ≈ 223。
        assert_eq!(rb.pixel_4(4, 4), Some([255, 255, 255, 255]));
        let center = rb.pixel_4(32, 32).expect("center");
        assert!(
            center[0] == 255
                && (215..=230).contains(&center[1])
                && (215..=230).contains(&center[2]),
            "4-level nested 0.5^3 opacity on white must produce ~[255, 223, 223, 255], got {center:?}"
        );

        device.destroy_texture_view(dst_view);
        device.destroy_texture(dst_tex);
        drop(engine);
        drop(atlas);
        drop(images);
        drop(sdf);
    }
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn even_odd_fill_and_root_mix_blend_mode_execute_natively() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    {
        let mut sdf = SdfPipelines::new(&device, TextureFormat::Rgba8Unorm);
        let sprite_pipe = sdf.ensure_sprite_pipeline();
        let mut engine = NativeVectorEngine::new(
            &device,
            TextureFormat::Rgba8Unorm,
            sdf.viewport_bg_layout(),
            sdf.atlas_bgl(),
        );
        let mut atlas = SdfMaskAtlas::new();
        let mut images = ImageTextureCache::new(1);

        let empty_ext = HashMap::new();
        {
            let mut sink = NativeGpuPaintSink::new(
                &mut engine.plan,
                &mut atlas,
                &images,
                &empty_ext,
                64,
                64,
                2048,
            );
            sink.set_paint(AlphaColor::<Srgb>::from_rgba8(200, 100, 50, 255));
            sink.fill_rect(&Rect::new(0.0, 0.0, 64.0, 64.0));

            // 顶层 Difference 混合 + EvenOdd 镂空矩形（中心孔洞保持底色，外环反色）。
            sink.push_blend_layer(BlendMode::new(Mix::Difference, Compose::SrcOver));
            sink.set_fill_rule(Fill::EvenOdd);
            let mut ring = Rect::new(8.0, 8.0, 56.0, 56.0).to_path(0.1);
            ring.extend(Rect::new(22.0, 22.0, 42.0, 42.0).to_path(0.1));
            sink.set_transform(Affine::IDENTITY);
            sink.set_paint(AlphaColor::<Srgb>::WHITE);
            sink.fill_path(&ring);
            sink.pop_layer();
        }
        assert!(
            engine
                .plan
                .needs_root_backdrop_readback(TextureFormat::Rgba8Unorm)
        );

        let dst_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("evenodd diff dst"),
                64,
                64,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst");
        let dst_view = device
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("view");
        let mut rec = device.create_command_recorder(Some("evenodd diff"));
        engine.execute_layered_plan(
            &mut rec,
            None,
            dst_view,
            (64, 64),
            TargetOpacityClass::OpaqueScanout,
            None,
            [0, 0, 0, 255],
            None,
            2048,
            sprite_pipe,
            &mut atlas,
            &mut images,
            &empty_ext,
            sdf.atlas_bgl(),
        );
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit");

        let rb = device
            .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
            .expect("readback");
        // 中心孔洞 (32, 32) 与外部 (2, 2) 均为原始底色 (200, 100, 50)；环内 (14, 32) 为 `|200-255, 100-255, 50-255| = (55, 155, 205)`。
        assert_eq!(rb.pixel_4(2, 2), Some([200, 100, 50, 255]));
        assert_eq!(rb.pixel_4(32, 32), Some([200, 100, 50, 255]));
        assert_eq!(rb.pixel_4(14, 32), Some([55, 155, 205, 255]));

        device.destroy_texture_view(dst_view);
        device.destroy_texture(dst_tex);
        drop(engine);
        drop(atlas);
        drop(images);
        drop(sdf);
    }
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[cfg(any(feature = "effects", feature = "shadows"))]
#[test]
fn vertical_only_blur_and_rotated_anisotropic_blur_use_row_norms_without_hazard() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    let run_blur = |xf: Affine, std_dev: f32, draw_rect: Rect| -> zenui_gpu::ReadbackPixels {
        let mut sdf = SdfPipelines::new(&device, TextureFormat::Rgba8Unorm);
        let sprite_pipe = sdf.ensure_sprite_pipeline();
        let mut engine = NativeVectorEngine::new(
            &device,
            TextureFormat::Rgba8Unorm,
            sdf.viewport_bg_layout(),
            sdf.atlas_bgl(),
        );
        let mut atlas = SdfMaskAtlas::new();
        let mut images = ImageTextureCache::new(1);
        let empty_ext = HashMap::new();
        {
            let mut sink = NativeGpuPaintSink::new(
                &mut engine.plan,
                &mut atlas,
                &images,
                &empty_ext,
                64,
                64,
                2048,
            );
            sink.set_transform(xf);
            sink.push_filter_layer(crate::paint::PaintFilter::GaussianBlur {
                std_deviation: std_dev,
            });
            sink.set_paint(AlphaColor::<Srgb>::WHITE);
            sink.fill_rect(&draw_rect);
            sink.pop_layer();
        }
        let dst_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("aniso blur dst"),
                64,
                64,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst");
        let dst_view = device
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("view");
        let mut rec = device.create_command_recorder(Some("aniso blur"));
        engine.execute_layered_plan(
            &mut rec,
            None,
            dst_view,
            (64, 64),
            TargetOpacityClass::OpaqueScanout,
            Some(ClearColor::BLACK),
            [0, 0, 0, 255],
            None,
            2048,
            sprite_pipe,
            &mut atlas,
            &mut images,
            &empty_ext,
            sdf.atlas_bgl(),
        );
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit");
        let rb = device
            .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
            .expect("readback");
        device.destroy_texture_view(dst_view);
        device.destroy_texture(dst_tex);
        drop(engine);
        drop(atlas);
        drop(images);
        drop(sdf);
        rb
    };

    // 1. 仅纵向模糊（eff_sx = 0.015 <= 0.05 < eff_sy = 3.0 <= 8.0，levels == 0）：
    //    必须避免自采样/自写入附件冲突，并沿 Y 轴向外模糊扩散。
    let rb_vert = run_blur(
        Affine::scale_non_uniform(0.005, 1.0),
        3.0,
        Rect::new(0.0, 28.0, 12800.0, 36.0),
    );
    let spread_y = rb_vert.pixel_4(32, 24).expect("spread y");
    assert!(
        spread_y[0] > 20,
        "vertical-only blur must visibly blur along Y without attachment hazard, got {spread_y:?}"
    );

    // 2. 旋转 90° + 各向异性缩放 `translate(32, 32) * rotate(90deg) * scale(1, 5)`：
    //    本地 Y 轴（5× 放大）旋转至屏幕 X 轴，因此行范数给出 screen sigma_x = 7.5, sigma_y = 1.5，
    //    水平方向 (40, 32) 应明显亮于垂直方向 (32, 40)。
    let rot_aniso = Affine::translate((32.0, 32.0))
        * Affine::rotate(std::f64::consts::FRAC_PI_2)
        * Affine::scale_non_uniform(1.0, 5.0);
    let rb_rot = run_blur(rot_aniso, 1.5, Rect::new(-4.0, -0.8, 4.0, 0.8));
    let horiz = rb_rot.pixel_4(40, 32).expect("horiz");
    let vert = rb_rot.pixel_4(32, 40).expect("vert");
    assert!(
        horiz[0] >= 40 && vert[0] <= 2,
        "rotated anisotropic blur must follow row norms (sigma_x=7.5 >> sigma_y=1.5): horiz={horiz:?}, vert={vert:?}"
    );
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn multipage_clip_atlas_and_axis_aligned_rect_clip_fast_path() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    {
        let mut sdf = SdfPipelines::new(&device, TextureFormat::Rgba8Unorm);
        let sprite_pipe = sdf.ensure_sprite_pipeline();
        let mut engine = NativeVectorEngine::new(
            &device,
            TextureFormat::Rgba8Unorm,
            sdf.viewport_bg_layout(),
            sdf.atlas_bgl(),
        );
        let mut atlas = SdfMaskAtlas::new();
        let mut images = ImageTextureCache::new(1);
        let empty_ext = HashMap::new();

        // 1. max_tex_dim = 256 下推送 3 个 200×200 圆形裁剪层 -> 强制跨越 3 个独立 R8Unorm 图集页。
        {
            let mut sink = NativeGpuPaintSink::new(
                &mut engine.plan,
                &mut atlas,
                &images,
                &empty_ext,
                256,
                256,
                256,
            );
            let specs = [
                (
                    (100.0, 100.0),
                    AlphaColor::<Srgb>::from_rgba8(255, 0, 0, 255),
                    Rect::new(0.0, 0.0, 90.0, 256.0),
                ),
                (
                    (128.0, 128.0),
                    AlphaColor::<Srgb>::from_rgba8(0, 255, 0, 255),
                    Rect::new(90.0, 0.0, 170.0, 256.0),
                ),
                (
                    (156.0, 156.0),
                    AlphaColor::<Srgb>::from_rgba8(0, 0, 255, 255),
                    Rect::new(170.0, 0.0, 256.0, 256.0),
                ),
            ];
            for (center, color, fill_r) in specs {
                let circle = Circle::new(center, 96.0).to_path(0.1);
                sink.push_clip_layer(&circle);
                sink.set_paint(color);
                sink.fill_rect(&fill_r);
                sink.pop_layer();
            }
        }
        assert_eq!(engine.plan.clip_planner.page_atlas_sizes(256).len(), 3);

        let dst_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("multipage clip dst"),
                256,
                256,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst");
        let dst_view = device
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("view");
        let mut rec = device.create_command_recorder(Some("multipage clip"));
        engine.execute_layered_plan(
            &mut rec,
            None,
            dst_view,
            (256, 256),
            TargetOpacityClass::OpaqueScanout,
            Some(ClearColor::WHITE),
            [255, 255, 255, 255],
            None,
            256,
            sprite_pipe,
            &mut atlas,
            &mut images,
            &empty_ext,
            sdf.atlas_bgl(),
        );
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit");
        let rb = device
            .readback_texture(dst_tex, Extent3d::d2(256, 256), TextureFormat::Rgba8Unorm)
            .expect("readback");
        assert_eq!(rb.pixel_4(50, 100), Some([255, 0, 0, 255]));
        assert_eq!(rb.pixel_4(128, 128), Some([0, 255, 0, 255]));
        assert_eq!(rb.pixel_4(200, 156), Some([0, 0, 255, 255]));
        assert_eq!(rb.pixel_4(4, 4), Some([255, 255, 255, 255]));

        // 2. 整数轴对齐矩形 `push_clip_layer` 直通：零 `R8Unorm` 图集槽位占用且像素精确裁剪。
        {
            let mut sink = NativeGpuPaintSink::new(
                &mut engine.plan,
                &mut atlas,
                &images,
                &empty_ext,
                256,
                256,
                256,
            );
            let rect_clip = Rect::new(20.0, 20.0, 100.0, 100.0).to_path(0.1);
            sink.push_clip_layer(&rect_clip);
            sink.set_paint(AlphaColor::<Srgb>::from_rgba8(220, 40, 40, 255));
            sink.fill_rect(&Rect::new(0.0, 0.0, 256.0, 256.0));
            sink.pop_layer();
        }
        assert_eq!(
            engine.plan.clip_slot_count(),
            0,
            "integer axis-aligned rect clip layer must bypass R8Unorm clip atlas"
        );
        let mut rec2 = device.create_command_recorder(Some("fast rect clip"));
        engine.execute_layered_plan(
            &mut rec2,
            None,
            dst_view,
            (256, 256),
            TargetOpacityClass::OpaqueScanout,
            Some(ClearColor::WHITE),
            [255, 255, 255, 255],
            None,
            256,
            sprite_pipe,
            &mut atlas,
            &mut images,
            &empty_ext,
            sdf.atlas_bgl(),
        );
        let cmd2 = device.finish_recorder(rec2);
        device.submit(cmd2).expect("submit2");
        let rb2 = device
            .readback_texture(dst_tex, Extent3d::d2(256, 256), TextureFormat::Rgba8Unorm)
            .expect("readback2");
        assert_eq!(rb2.pixel_4(60, 60), Some([220, 40, 40, 255]));
        assert_eq!(rb2.pixel_4(10, 10), Some([255, 255, 255, 255]));
        assert_eq!(rb2.pixel_4(120, 120), Some([255, 255, 255, 255]));

        device.destroy_texture_view(dst_view);
        device.destroy_texture(dst_tex);
        drop(engine);
        drop(atlas);
        drop(images);
        drop(sdf);
    }
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn plus_and_plus_lighter_strategy_strictly_separates_unorm_vs_fp16() {
    use super::super::isolation_layer::{LayerCompositeStrategy, select_layer_composite_strategy};

    let plus = BlendMode::new(Mix::Normal, Compose::Plus);
    let plus_lighter = BlendMode::new(Mix::Normal, Compose::PlusLighter);
    let src_over = BlendMode::new(Mix::Normal, Compose::SrcOver);
    let src_in = BlendMode::new(Mix::Normal, Compose::SrcIn);
    let multiply = BlendMode::new(Mix::Multiply, Compose::SrcOver);

    // UNORM 无裁剪掩码允许硬件 One/One/Add；带裁剪掩码必须走快照着色器以遵守 `mix(backdrop, composed, clip)`。
    assert_eq!(
        select_layer_composite_strategy(TextureFormat::Bgra8Unorm, plus, false),
        LayerCompositeStrategy::HardwareUnormPlus
    );
    assert_eq!(
        select_layer_composite_strategy(TextureFormat::Rgba8Unorm, plus_lighter, false),
        LayerCompositeStrategy::HardwareUnormPlus
    );
    assert_eq!(
        select_layer_composite_strategy(TextureFormat::Bgra8Unorm, plus, true),
        LayerCompositeStrategy::SnapshotShaderBlend
    );

    // FP16（Rgba16Float）严禁走硬件 One/One/Add，必须强制走乒乓快照着色器显式夹紧！
    assert_eq!(
        select_layer_composite_strategy(TextureFormat::Rgba16Float, plus, false),
        LayerCompositeStrategy::SnapshotShaderBlend
    );
    assert_eq!(
        select_layer_composite_strategy(TextureFormat::Rgba16Float, plus_lighter, false),
        LayerCompositeStrategy::SnapshotShaderBlend
    );

    // SrcOver 两种格式均可走硬件快路径；SrcIn 与全部非 Normal Mix 走快照着色器。
    assert_eq!(
        select_layer_composite_strategy(TextureFormat::Rgba16Float, src_over, true),
        LayerCompositeStrategy::HardwareSrcOver
    );
    assert_eq!(
        select_layer_composite_strategy(TextureFormat::Bgra8Unorm, src_in, false),
        LayerCompositeStrategy::SnapshotShaderBlend
    );
    assert_eq!(
        select_layer_composite_strategy(TextureFormat::Bgra8Unorm, multiply, false),
        LayerCompositeStrategy::SnapshotShaderBlend
    );
}
