//! `sdf_image` 与双源混合 `sdf_lcd_text` 单元测试（覆盖 `source_crop` 半纹素防渗、
//! 全部 5 种 `ExternalOrientation`、全部 3 种 `ExternalAlphaMode`、胶囊圆角防重叠、
//! 外部纹理注册实测校验与 RGB/BGR 双源混合零反色）。

use super::*;
use crate::gpu::PlatformBackend;
use crate::gpu::atlas_pool::AtlasPageKind;
use crate::gpu::sdf_atlas::{AtlasSlot, GlyphSmoothingMode, SdfMaskAtlas};
use crate::gpu::sdf_pipeline::{SPRITE_ATTRS, SPRITE_STRIDE, SdfPipelines};
use skrifa::FontRef;
use skrifa::charmap::Charmap;
use zenui_gpu::{
    ColorSpace, DeviceRequest, Extent3d, ExternalSyncKind, ExternalTextureDesc, LiveResourceCounts,
    Origin3d, RectU32, RenderBackend, TextureCopyOrigin, TextureDataLayout, TextureDescriptor,
    TextureUsages, TextureViewDescriptor,
};

#[test]
fn gpu_external_surface_lease_crop_orientation_alpha_and_rounded_clip_zero_leaks() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    // 创建 4×2 源纹理：左半 `[255, 0, 0, 128]`（直通半透红），右半 `[0, 255, 0, 255]`（绿）；
    // 测试 `source_crop = (2, 0, 2, 2)` 仅裁剪右半绿色且在 `Linear` 采样下零红色渗入！
    let src_tex = device
        .create_texture(&TextureDescriptor::d2(
            Some("ext src"),
            4,
            2,
            TextureFormat::Rgba8Unorm,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        ))
        .expect("src tex");
    let mut src_bytes = vec![0_u8; 4 * 2 * 4];
    for y in 0..2 {
        for x in 0..4 {
            let off = (y * 4 + x) * 4;
            if x < 2 {
                src_bytes[off..off + 4].copy_from_slice(&[255, 0, 0, 128]);
            } else {
                src_bytes[off..off + 4].copy_from_slice(&[0, 255, 0, 255]);
            }
        }
    }
    device
        .write_texture_region(
            TextureCopyOrigin {
                texture: src_tex,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            &src_bytes,
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 16,
                rows_per_image: Some(2),
            },
            Extent3d::d2(4, 2),
        )
        .expect("upload src");
    let src_view = device
        .create_texture_view(src_tex, &TextureViewDescriptor::default())
        .expect("src view");

    let desc = ExternalTextureDesc {
        width: 4,
        height: 2,
        format: TextureFormat::Rgba8Unorm,
        color_space: ColorSpace::LegacySrgb8,
        alpha_mode: ExternalAlphaMode::Straight,
        source_crop: Some(RectU32::new(2, 0, 2, 2)),
        orientation: ExternalOrientation::TopLeft,
        sync: ExternalSyncKind::SameQueue,
    };
    // 校验 `register_external_texture_view` 拒绝尺寸/格式/裁剪越界与缺失 `TEXTURE_BINDING` 用途。
    let mut bad_dim = desc;
    bad_dim.width = 8;
    assert!(
        device
            .register_external_texture_view(bad_dim, src_view)
            .is_err()
    );
    let mut bad_fmt = desc;
    bad_fmt.format = TextureFormat::Bgra8Unorm;
    assert!(
        device
            .register_external_texture_view(bad_fmt, src_view)
            .is_err()
    );
    let mut bad_crop = desc;
    bad_crop.source_crop = Some(RectU32::new(3, 0, 2, 2));
    assert!(
        device
            .register_external_texture_view(bad_crop, src_view)
            .is_err()
    );
    let no_bind_tex = device
        .create_texture(&TextureDescriptor::d2(
            Some("ext no bind"),
            4,
            2,
            TextureFormat::Rgba8Unorm,
            TextureUsages::COPY_DST,
        ))
        .expect("no bind tex");
    let no_bind_view = device
        .create_texture_view(no_bind_tex, &TextureViewDescriptor::default())
        .expect("no bind view");
    assert!(
        device
            .register_external_texture_view(desc, no_bind_view)
            .is_err()
    );
    device.destroy_texture_view(no_bind_view);
    device.destroy_texture(no_bind_tex);

    let ext_handle = device
        .register_external_texture_view(desc, src_view)
        .expect("register ext");
    let mut lease = SurfaceLease::new(ext_handle, 1, 1, device.adapter_luid(), desc);
    assert!(!lease.is_transient_aliasable());

    let dst_tex = device
        .create_texture(&TextureDescriptor::d2(
            Some("ext dst"),
            64,
            64,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("dst tex");
    let dst_view = device
        .create_texture_view(dst_tex, &TextureViewDescriptor::default())
        .expect("dst view");

    {
        let mut pipes = SdfPipelines::new(&device, TextureFormat::Rgba8Unorm);
        let samplers = SharedAtlasSamplers::new(&device);
        pipes.upload_viewport_for_size((64, 64), [0, 0, 255, 255]);
        let img_pipe = pipes.ensure_image_pipeline();
        let mut rec = device.create_command_recorder(Some("ext lease draw"));
        // 传入超大胶囊圆角 `[9999.0; 4]`，验证 CSS 防重叠夹紧后内接圆（r=24）完整保留而不消失。
        let (ext_bg, inst_buf) = encode_external_surface_lease_draw(
            &device,
            pipes.viewport_bg(),
            pipes.image_bgl(),
            &samplers,
            img_pipe,
            &lease,
            [8.0, 8.0, 56.0, 56.0],
            [9999.0; 4],
            1.0,
            true,
            dst_view,
            (64, 64),
            Some(ClearColor::from_straight_rgba8([0, 0, 255, 255])),
            &mut rec,
        )
        .expect("encode lease");
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit lease");
        device.destroy_bind_group(ext_bg);
        device.destroy_buffer(inst_buf);

        // 失效后的租约必须被消费前校验拒绝。
        lease.invalidate();
        let mut rec2 = device.create_command_recorder(Some("invalid lease"));
        assert!(
            encode_external_surface_lease_draw(
                &device,
                pipes.viewport_bg(),
                pipes.image_bgl(),
                &samplers,
                img_pipe,
                &lease,
                [8.0, 8.0, 56.0, 56.0],
                [0.0; 4],
                1.0,
                true,
                dst_view,
                (64, 64),
                None,
                &mut rec2,
            )
            .is_err()
        );
        let _ = device.finish_recorder(rec2);
    }

    let rb = device
        .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
        .expect("readback");
    // 圆角外侧角点 `(9, 9)` 保持蓝色背景；中心 `(32, 32)` 为裁剪后的纯绿且零红渗入。
    assert_eq!(rb.pixel_4(9, 9), Some([0, 0, 255, 255]));
    assert_eq!(rb.pixel_4(32, 32), Some([0, 255, 0, 255]));
    // 在 `TopLeft` 紧邻裁剪左边界 `(8, 32)`（local_u = 0.5/48，未夹紧时 u=0.505 会混入左侧红色纹素）：
    // 半纹素 `uv_clamp` 必须将红通道严格阻断为 0。
    let left_seam = rb.pixel_4(8, 32).expect("left seam");
    assert_eq!(
        left_seam[0], 0,
        "linear uv_clamp must block red bleed right at source_crop left boundary: {left_seam:?}"
    );
    assert!(
        left_seam[1] > 180,
        "left seam must stay green: {left_seam:?}"
    );

    // 独立验证全部 5 种 `ExternalOrientation`（4 象限异色纹理：TL=红 TR=绿 BL=蓝 BR=黄）与 3 种 `ExternalAlphaMode`。
    let quad_tex = device
        .create_texture(&TextureDescriptor::d2(
            Some("ext quad"),
            2,
            2,
            TextureFormat::Rgba8Unorm,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        ))
        .expect("quad tex");
    let quad_bytes: [u8; 16] = [
        255, 0, 0, 255, // (0,0) TL Red
        0, 255, 0, 255, // (1,0) TR Green
        0, 0, 255, 255, // (0,1) BL Blue
        255, 255, 0, 255, // (1,1) BR Yellow
    ];
    device
        .write_texture_region(
            TextureCopyOrigin {
                texture: quad_tex,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            &quad_bytes,
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 8,
                rows_per_image: Some(2),
            },
            Extent3d::d2(2, 2),
        )
        .expect("upload quad");
    let quad_view = device
        .create_texture_view(quad_tex, &TextureViewDescriptor::default())
        .expect("quad view");
    let base_quad_desc = ExternalTextureDesc {
        width: 2,
        height: 2,
        format: TextureFormat::Rgba8Unorm,
        color_space: ColorSpace::LegacySrgb8,
        alpha_mode: ExternalAlphaMode::Premultiplied,
        source_crop: None,
        orientation: ExternalOrientation::TopLeft,
        sync: ExternalSyncKind::SameQueue,
    };
    let quad_handle = device
        .register_external_texture_view(base_quad_desc, quad_view)
        .expect("register quad");
    // 按 `sdf_image.wgsl::orient_uv` 验证全部 5 种方向（顺时针旋转语义）的 TL/TR 采样象限（五组两两唯一）。
    let orient_cases: [(ExternalOrientation, [u8; 4], [u8; 4]); 5] = [
        (
            ExternalOrientation::TopLeft,
            [255, 0, 0, 255],
            [0, 255, 0, 255],
        ),
        (
            ExternalOrientation::BottomLeft,
            [0, 0, 255, 255],
            [255, 255, 0, 255],
        ),
        (
            ExternalOrientation::Rotate90,
            [0, 0, 255, 255],
            [255, 0, 0, 255],
        ),
        (
            ExternalOrientation::Rotate180,
            [255, 255, 0, 255],
            [0, 0, 255, 255],
        ),
        (
            ExternalOrientation::Rotate270,
            [0, 255, 0, 255],
            [255, 255, 0, 255],
        ),
    ];
    {
        let mut pipes = SdfPipelines::new(&device, TextureFormat::Rgba8Unorm);
        let samplers = SharedAtlasSamplers::new(&device);
        pipes.upload_viewport_for_size((64, 64), [0, 0, 0, 255]);
        let img_pipe = pipes.ensure_image_pipeline();
        for (orient, exp_tl, exp_tr) in orient_cases {
            let mut d = base_quad_desc;
            d.orientation = orient;
            let orient_handle = device
                .register_external_texture_view(d, quad_view)
                .expect("register orient");
            let l = SurfaceLease::new(orient_handle, 1, 1, device.adapter_luid(), d);
            let mut rec = device.create_command_recorder(Some("orient"));
            let (bg, ib) = encode_external_surface_lease_draw(
                &device,
                pipes.viewport_bg(),
                pipes.image_bgl(),
                &samplers,
                img_pipe,
                &l,
                [0.0, 0.0, 64.0, 64.0],
                [0.0; 4],
                1.0,
                false,
                dst_view,
                (64, 64),
                Some(ClearColor::from_straight_rgba8([0, 0, 0, 255])),
                &mut rec,
            )
            .expect("orient draw");
            let cmd = device.finish_recorder(rec);
            device.submit(cmd).expect("submit orient");
            device.destroy_bind_group(bg);
            device.destroy_buffer(ib);
            device.unregister_external_texture(orient_handle);
            let out = device
                .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
                .expect("rb orient");
            assert_eq!(
                out.pixel_4(8, 8),
                Some(exp_tl),
                "TL mismatch for {orient:?}"
            );
            assert_eq!(
                out.pixel_4(56, 8),
                Some(exp_tr),
                "TR mismatch for {orient:?}"
            );
        }
    }
    device.unregister_external_texture(quad_handle);
    device.destroy_texture_view(quad_view);
    device.destroy_texture(quad_tex);

    // 验证半透明像素 `[200, 0, 0, 128]` 在 3 种 `ExternalAlphaMode` 下显著区分。
    let alpha_tex = device
        .create_texture(&TextureDescriptor::d2(
            Some("ext alpha"),
            1,
            1,
            TextureFormat::Rgba8Unorm,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        ))
        .expect("alpha tex");
    device
        .write_texture_region(
            TextureCopyOrigin {
                texture: alpha_tex,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            &[200, 0, 0, 128],
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 4,
                rows_per_image: Some(1),
            },
            Extent3d::d2(1, 1),
        )
        .expect("upload alpha");
    let alpha_view = device
        .create_texture_view(alpha_tex, &TextureViewDescriptor::default())
        .expect("alpha view");
    let base_alpha_desc = ExternalTextureDesc {
        width: 1,
        height: 1,
        format: TextureFormat::Rgba8Unorm,
        color_space: ColorSpace::LegacySrgb8,
        alpha_mode: ExternalAlphaMode::Premultiplied,
        source_crop: None,
        orientation: ExternalOrientation::TopLeft,
        sync: ExternalSyncKind::SameQueue,
    };
    let alpha_handle = device
        .register_external_texture_view(base_alpha_desc, alpha_view)
        .expect("register alpha");
    let draw_alpha_mode = |mode: ExternalAlphaMode| -> [u8; 4] {
        let mut pipes = SdfPipelines::new(&device, TextureFormat::Rgba8Unorm);
        let samplers = SharedAtlasSamplers::new(&device);
        pipes.upload_viewport_for_size((64, 64), [0, 0, 255, 255]);
        let img_pipe = pipes.ensure_image_pipeline();
        let mut d = base_alpha_desc;
        d.alpha_mode = mode;
        let mode_handle = device
            .register_external_texture_view(d, alpha_view)
            .expect("register alpha mode");
        let l = SurfaceLease::new(mode_handle, 1, 1, device.adapter_luid(), d);
        let mut rec = device.create_command_recorder(Some("alpha mode"));
        let (bg, ib) = encode_external_surface_lease_draw(
            &device,
            pipes.viewport_bg(),
            pipes.image_bgl(),
            &samplers,
            img_pipe,
            &l,
            [0.0, 0.0, 64.0, 64.0],
            [0.0; 4],
            1.0,
            false,
            dst_view,
            (64, 64),
            Some(ClearColor::from_straight_rgba8([0, 0, 255, 255])),
            &mut rec,
        )
        .expect("alpha draw");
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit alpha");
        device.destroy_bind_group(bg);
        device.destroy_buffer(ib);
        device.unregister_external_texture(mode_handle);
        device
            .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
            .expect("rb alpha")
            .pixel_4(32, 32)
            .expect("center")
    };
    let p_premul = draw_alpha_mode(ExternalAlphaMode::Premultiplied);
    let p_straight = draw_alpha_mode(ExternalAlphaMode::Straight);
    let p_opaque = draw_alpha_mode(ExternalAlphaMode::Opaque);
    // Premultiplied: R≈200, B≈127；Straight: R≈100, B≈127；Opaque: R≈200, B==0。
    assert!(
        p_premul[0] > 180 && p_premul[2] > 100,
        "premul={p_premul:?}"
    );
    assert!(
        p_straight[0] < 120 && p_straight[0] > 80 && p_straight[2] > 100,
        "straight={p_straight:?}"
    );
    assert!(p_opaque[0] > 180 && p_opaque[2] == 0, "opaque={p_opaque:?}");
    device.unregister_external_texture(alpha_handle);
    device.destroy_texture_view(alpha_view);
    device.destroy_texture(alpha_tex);

    device.unregister_external_texture(ext_handle);
    device.destroy_texture_view(src_view);
    device.destroy_texture(src_tex);
    device.destroy_texture_view(dst_view);
    device.destroy_texture(dst_tex);
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn gpu_dual_source_lcd_rgb_vs_bgr_swizzles_only_spatial_coverage_not_foreground_color() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    if !device.capabilities().dual_source_blending {
        eprintln!("skipping dual-source LCD test: adapter lacks DUAL_SOURCE_BLENDING");
        return;
    }
    let blob = parley::fontique::Blob::new(std::sync::Arc::new(zenui_test_support::TUFFY));
    let font = parley::FontData::new(blob, 0);
    let font_ref = FontRef::from_index(font.data.data(), 0).expect("tuffy");
    let gid = Charmap::new(&font_ref).map('H').expect("gid").to_u32();

    let render_with_layout = |layout: SubpixelLayout, fg: [f32; 4]| -> Vec<[u8; 4]> {
        let mut atlas = SdfMaskAtlas::new();
        atlas.begin_frame();
        let AtlasSlot::Occupied(ar) = atlas
            .get_or_rasterize_lcd_glyph(
                &font,
                gid,
                36.0,
                GlyphSmoothingMode::HintedSmooth,
                0,
                0.0,
                0.0,
                &[],
            )
            .expect("lcd glyph")
        else {
            panic!("expected occupied LCD glyph");
        };
        assert_eq!(ar.kind, AtlasPageKind::LcdRgba8);

        let dst_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("lcd dst"),
                64,
                64,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("lcd dst");
        let dst_view = device
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("lcd view");
        let mut pipes = SdfPipelines::new(&device, TextureFormat::Rgba8Unorm);
        pipes.upload_viewport_for_size((64, 64), [255, 255, 255, 255]);
        atlas.flush_to_gpu(&device, pipes.atlas_bgl());
        let lcd_pipe = create_lcd_text_pipeline(
            &device,
            pipes.viewport_bg_layout(),
            pipes.atlas_bgl(),
            TextureFormat::Rgba8Unorm,
            &SPRITE_ATTRS,
            SPRITE_STRIDE,
        )
        .expect("lcd pipeline");

        let is_bgr = subpixel_lcd_is_bgr(
            TargetOpacityClass::OpaqueScanout,
            device.capabilities().dual_source_blending,
            layout,
        )
        .expect("eligible");
        let mut inst_bytes = Vec::with_capacity(SPRITE_STRIDE as usize);
        let fields = [
            [12.0_f32, 8.0, f32::from(ar.w), 0.0],
            [0.0, f32::from(ar.h), 0.0, if is_bgr { 1.0 } else { 0.0 }],
            ar.uv_tight(),
            [0.0, 0.0, 64.0, 64.0],
            fg,
        ];
        for v in fields {
            for f in v {
                inst_bytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        inst_bytes.extend_from_slice(&[0_u8; 16]);
        let vb = device
            .create_buffer(&BufferDescriptor {
                label: Some("lcd vb"),
                size: SPRITE_STRIDE,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            })
            .expect("vb");
        device.write_buffer(vb, 0, &inst_bytes).expect("write vb");

        let mut rec = device.create_command_recorder(Some("lcd draw"));
        let att = ColorAttachment {
            view: dst_view,
            load_op: LoadOp::Clear(ClearColor::WHITE),
            store_op: StoreOp::Store,
        };
        rec.begin_render_pass(&RenderPassDescriptor {
            label: Some("lcd pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::OpaqueScanout,
        });
        rec.set_pipeline(lcd_pipe);
        rec.set_bind_slots(0, pipes.viewport_bg(), &[0]);
        rec.set_bind_slots(
            1,
            atlas
                .page_bind_group(AtlasPageKind::LcdRgba8, ar.page)
                .expect("bg"),
            &[],
        );
        rec.set_vertex_buffer(0, vb, 0, None);
        rec.draw(0..4, 0..1);
        rec.end_render_pass();
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit lcd");

        let rb = device
            .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
            .expect("readback lcd");
        let mut out = Vec::with_capacity(64 * 64);
        for y in 0..64 {
            for x in 0..64 {
                out.push(rb.pixel_4(x, y).expect("px"));
            }
        }
        device.destroy_buffer(vb);
        device.destroy_render_pipeline(lcd_pipe);
        drop(atlas);
        drop(pipes);
        device.destroy_texture_view(dst_view);
        device.destroy_texture(dst_tex);
        out
    };

    // 1. 纯红文字在 RGB 与 BGR 屏上内部实心笔画均必须严格保持纯红 `[255, 0, 0, 255]`，绝不反色变蓝！
    let red_rgb = render_with_layout(SubpixelLayout::Rgb, [1.0, 0.0, 0.0, 1.0]);
    let red_bgr = render_with_layout(SubpixelLayout::Bgr, [1.0, 0.0, 0.0, 1.0]);
    let count_pure_red = |pxs: &[[u8; 4]]| {
        pxs.iter()
            .filter(|p| p[0] > 240 && p[1] < 15 && p[2] < 15 && p[3] == 255)
            .count()
    };
    let count_pure_blue = |pxs: &[[u8; 4]]| {
        pxs.iter()
            .filter(|p| p[2] > 240 && p[0] < 15 && p[1] < 15)
            .count()
    };
    assert!(
        count_pure_red(&red_rgb) > 10,
        "RGB screen must keep solid red ink"
    );
    assert!(
        count_pure_red(&red_bgr) > 10,
        "BGR screen must keep solid red ink"
    );
    assert_eq!(
        count_pure_blue(&red_bgr),
        0,
        "BGR screen must NEVER invert red text to blue"
    );

    // 2. 黑字在白底上，RGB 与 BGR 屏的亚像素彩边镜像互换（R/B 边缘通道差异），且 Alpha 恒为 255。
    let black_rgb = render_with_layout(SubpixelLayout::Rgb, [0.0, 0.0, 0.0, 1.0]);
    let black_bgr = render_with_layout(SubpixelLayout::Bgr, [0.0, 0.0, 0.0, 1.0]);
    assert!(black_rgb.iter().all(|p| p[3] == 255));
    assert!(black_bgr.iter().all(|p| p[3] == 255));
    assert!(
        black_rgb
            .iter()
            .zip(black_bgr.iter())
            .any(|(a, b)| a[0] == b[2] && a[2] == b[0] && a[0] != a[2]),
        "BGR spatial coverage swizzle must mirror R/B subpixel fringes on black text"
    );
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn gpu_external_surface_srgb_target_zero_double_gamma_forged_desc_and_unsignaled_fence() {
    let Ok(ctx) = crate::gpu::GpuContext::new() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();

    // 1. 未发信的高位围栏必须返回 `Ok(false)`，绝不误报就绪。
    assert!(!dev.wait_fence(999_999, 0).expect("wait_fence unsignaled"));

    // 2. `Bgra8UnormSrgb` 渲染目标由硬件写出时编码 sRGB：`Bgra8UnormSrgb` 与 `Rgba16Float` 外部表面均不得二次伽马编码。
    let cfg = crate::gpu::RenderTargetConfig::new(TextureFormat::Bgra8UnormSrgb, 32, 32)
        .expect("srgb target cfg");
    let mut renderer = crate::gpu::GpuRenderer::new(&ctx, cfg);

    let dst_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("srgb dst"),
            32,
            32,
            TextureFormat::Bgra8UnormSrgb,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("dst tex");
    let dst_view = dev
        .create_texture_view(dst_tex, &TextureViewDescriptor::default())
        .expect("dst view");

    // 源 A：`Bgra8UnormSrgb` [188, 188, 188, 255] -> 读回目标仍应接近 188（而非二次编码的 223）。
    let srgb_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("srgb src"),
            4,
            4,
            TextureFormat::Bgra8UnormSrgb,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        ))
        .expect("srgb tex");
    let srgb_pixels: Vec<u8> = [188_u8, 188, 188, 255].repeat(16);
    dev.write_texture_region(
        TextureCopyOrigin {
            texture: srgb_tex,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        &srgb_pixels,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 16,
            rows_per_image: Some(4),
        },
        Extent3d::d2(4, 4),
    )
    .expect("upload srgb");
    let srgb_view = dev
        .create_texture_view(srgb_tex, &TextureViewDescriptor::default())
        .expect("srgb view");
    let srgb_desc = ExternalTextureDesc {
        width: 4,
        height: 4,
        format: TextureFormat::Bgra8UnormSrgb,
        color_space: ColorSpace::LegacySrgb8,
        alpha_mode: ExternalAlphaMode::Opaque,
        source_crop: None,
        orientation: ExternalOrientation::TopLeft,
        sync: ExternalSyncKind::SameQueue,
    };
    let srgb_lease = renderer
        .register_external_surface_lease(srgb_view, srgb_desc, 1, 1)
        .expect("register srgb");

    let mut rec = dev.create_command_recorder(Some("srgb target enc"));
    renderer
        .encode_external_surface(
            &mut rec,
            dst_view,
            (32, 32),
            &crate::gpu::ExternalSurfaceDraw {
                lease: srgb_lease,
                dst_rect: crate::layout::geometry::Rect::new(0.0, 0.0, 32.0, 32.0),
                clip_rect: crate::layout::geometry::Rect::new(0.0, 0.0, 32.0, 32.0),
                corner_radii: [0.0; 4],
                opacity: 1.0,
                linear_filter: false,
            },
        )
        .expect("encode srgb -> srgb");
    dev.submit(dev.finish_recorder(rec)).expect("submit srgb");
    renderer.clear_post_ephemeral_bgs();
    let rb_a = dev
        .readback_texture(dst_tex, Extent3d::d2(32, 32), TextureFormat::Bgra8UnormSrgb)
        .expect("rb srgb a");
    let pa = rb_a.pixel_4(16, 16).expect("pa");
    assert!(
        (i32::from(pa[0]) - 188).abs() <= 2
            && (i32::from(pa[1]) - 188).abs() <= 2
            && (i32::from(pa[2]) - 188).abs() <= 2,
        "Bgra8UnormSrgb -> Bgra8UnormSrgb double-gamma detected: {pa:?}"
    );

    // 源 B：`Rgba16Float` 线性 0.25 -> `composite_external_surface_lease` 写出至 `Bgra8UnormSrgb` 应为 ~137（而非二次编码 194）。
    let f16_quarter: u16 = 0x3400; // IEEE-754 binary16 for 0.25
    let f16_one: u16 = 0x3C00; // IEEE-754 binary16 for 1.0
    let mut fp16_bytes = Vec::with_capacity(4 * 4 * 8);
    for _ in 0..16 {
        fp16_bytes.extend_from_slice(&f16_quarter.to_le_bytes());
        fp16_bytes.extend_from_slice(&f16_quarter.to_le_bytes());
        fp16_bytes.extend_from_slice(&f16_quarter.to_le_bytes());
        fp16_bytes.extend_from_slice(&f16_one.to_le_bytes());
    }
    let fp16_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("fp16 src"),
            4,
            4,
            TextureFormat::Rgba16Float,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        ))
        .expect("fp16 tex");
    dev.write_texture_region(
        TextureCopyOrigin {
            texture: fp16_tex,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        &fp16_bytes,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 32,
            rows_per_image: Some(4),
        },
        Extent3d::d2(4, 4),
    )
    .expect("upload fp16");
    let fp16_view = dev
        .create_texture_view(fp16_tex, &TextureViewDescriptor::default())
        .expect("fp16 view");
    let fp16_desc = ExternalTextureDesc {
        width: 4,
        height: 4,
        format: TextureFormat::Rgba16Float,
        color_space: ColorSpace::LinearScRgb,
        alpha_mode: ExternalAlphaMode::Opaque,
        source_crop: None,
        orientation: ExternalOrientation::TopLeft,
        sync: ExternalSyncKind::SameQueue,
    };
    let fp16_lease = renderer
        .register_external_surface_lease(fp16_view, fp16_desc, 1, 1)
        .expect("register fp16");
    renderer
        .composite_external_surface_lease(
            &fp16_lease,
            [0.0, 0.0, 32.0, 32.0],
            [0.0; 4],
            1.0,
            false,
            dst_view,
            None,
        )
        .expect("composite fp16 -> srgb");
    let rb_b = dev
        .readback_texture(dst_tex, Extent3d::d2(32, 32), TextureFormat::Bgra8UnormSrgb)
        .expect("rb srgb b");
    let pb = rb_b.pixel_4(16, 16).expect("pb");
    assert!(
        (i32::from(pb[0]) - 137).abs() <= 2
            && (i32::from(pb[1]) - 137).abs() <= 2
            && (i32::from(pb[2]) - 137).abs() <= 2,
        "Rgba16Float(0.25) -> Bgra8UnormSrgb double-gamma detected: {pb:?}"
    );

    // 3. 篡改任意描述符字段（`alpha_mode` / `color_space` / `orientation` / `source_crop` / `sync`）须被 `composite_external_surface_lease` 严拒。
    let forged_descs = [
        ExternalTextureDesc {
            alpha_mode: ExternalAlphaMode::Premultiplied,
            ..srgb_desc
        },
        ExternalTextureDesc {
            color_space: ColorSpace::LinearScRgb,
            ..srgb_desc
        },
        ExternalTextureDesc {
            orientation: ExternalOrientation::BottomLeft,
            ..srgb_desc
        },
        ExternalTextureDesc {
            source_crop: Some(zenui_gpu::RectU32::new(0, 0, 2, 2)),
            ..srgb_desc
        },
        ExternalTextureDesc {
            sync: ExternalSyncKind::SharedFence { value: 999_999 },
            ..srgb_desc
        },
    ];
    for fd in forged_descs {
        let forged = SurfaceLease::new(srgb_lease.handle(), 1, 1, dev.adapter_luid(), fd);
        let err = renderer
            .composite_external_surface_lease(
                &forged,
                [0.0, 0.0, 32.0, 32.0],
                [0.0; 4],
                1.0,
                false,
                dst_view,
                None,
            )
            .expect_err("forged descriptor must be rejected");
        assert!(
            err.to_string().contains("diverged"),
            "unexpected forged error: {err}"
        );
    }

    renderer.unregister_external_surface_lease(fp16_lease.handle());
    renderer.unregister_external_surface_lease(srgb_lease.handle());
    drop(renderer);
    dev.destroy_texture_view(fp16_view);
    dev.destroy_texture(fp16_tex);
    dev.destroy_texture_view(srgb_view);
    dev.destroy_texture(srgb_tex);
    dev.destroy_texture_view(dst_view);
    dev.destroy_texture(dst_tex);
    assert_eq!(dev.live_resource_counts(), baseline);
}

#[test]
fn mip_sliced_views_reject_multi_mip_render_targets_and_cropped_external_leases() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    let baseline = device.live_resource_counts();

    let tex = device
        .create_texture(&TextureDescriptor {
            label: Some("mip slice contract tex"),
            size: Extent3d::d2(16, 8),
            mip_level_count: 5,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_DST
                | TextureUsages::COPY_SRC,
        })
        .expect("mip tex");
    let full_view = device
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("full mip chain view");
    assert_eq!(
        device.texture_view_info(full_view),
        Some((TextureFormat::Rgba8Unorm, 16, 8))
    );
    assert_eq!(device.texture_view_mip_levels(full_view), Some(5));

    let mip1_view = device
        .create_texture_view(
            tex,
            &TextureViewDescriptor {
                label: Some("mip1 slice"),
                base_mip_level: 1,
                mip_level_count: Some(1),
                ..Default::default()
            },
        )
        .expect("mip1 slice");
    assert_eq!(
        device.texture_view_info(mip1_view),
        Some((TextureFormat::Rgba8Unorm, 8, 4))
    );
    assert_eq!(device.texture_view_mip_levels(mip1_view), Some(1));

    // 多层 mip 视图禁止作为渲染通道附件。
    let mut rec_bad = device.create_command_recorder(Some("bad multi-mip rp"));
    rec_bad.begin_render_pass(&RenderPassDescriptor {
        label: Some("bad multi-mip"),
        color_attachments: &[ColorAttachment {
            view: full_view,
            load_op: LoadOp::Clear(ClearColor::BLACK),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec_bad.end_render_pass();
    let bad_cmd = device.finish_recorder(rec_bad);
    assert!(
        device.submit(bad_cmd).is_err(),
        "multi-mip view must fail closed as a render pass attachment"
    );

    // 携带 `source_crop` 的外部表面租约禁止绑定多层 mip 视图（防 mip 邻域渗色）。
    let mut renderer = super::super::GpuRenderer::from_backend_device(
        device.clone(),
        super::super::RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 32, 32).expect("cfg"),
    );
    let cropped_desc = ExternalTextureDesc {
        width: 16,
        height: 8,
        format: TextureFormat::Rgba8Unorm,
        color_space: ColorSpace::LegacySrgb8,
        alpha_mode: ExternalAlphaMode::Premultiplied,
        source_crop: Some(zenui_gpu::RectU32::new(2, 2, 8, 4)),
        orientation: ExternalOrientation::TopLeft,
        sync: ExternalSyncKind::SameQueue,
    };
    assert!(
        renderer
            .register_external_surface_lease(full_view, cropped_desc, 1, 1)
            .is_err(),
        "cropped external surface lease must reject multi-mip view"
    );

    // 单层 mip 切片视图（base=0, count=1）允许带 `source_crop` 登记。
    let mip0_single = device
        .create_texture_view(
            tex,
            &TextureViewDescriptor {
                label: Some("mip0 single"),
                base_mip_level: 0,
                mip_level_count: Some(1),
                ..Default::default()
            },
        )
        .expect("mip0 single");
    let ok_lease = renderer
        .register_external_surface_lease(mip0_single, cropped_desc, 1, 1)
        .expect("single-mip cropped lease must succeed");
    renderer.unregister_external_surface_lease(ok_lease.handle());

    drop(renderer);
    device.destroy_texture_view(mip0_single);
    device.destroy_texture_view(mip1_view);
    device.destroy_texture_view(full_view);
    device.destroy_texture(tex);
    assert_eq!(device.live_resource_counts(), baseline);
}

#[test]
fn mip_downsample_generates_trilinear_chain_and_averages_checkerboard_without_leaks() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    let baseline = device.live_resource_counts();

    // 16×16 1px 交替红/绿棋盘格：mip 0 只有纯红或纯绿像素；经 GPU 2×2 降采样链生成 mip 1..4 后，
    // 在 mip 2（4×4）采样或三线性缩绘到 4×4 时必然混合为均色 (≈127, ≈127, 0, 255)。
    let mut pixels = vec![0u8; 16 * 16 * 4];
    for y in 0..16usize {
        for x in 0..16usize {
            let off = (y * 16 + x) * 4;
            if (x + y) % 2 == 0 {
                pixels[off..off + 4].copy_from_slice(&[255, 0, 0, 255]);
            } else {
                pixels[off..off + 4].copy_from_slice(&[0, 255, 0, 255]);
            }
        }
    }
    let tex = device
        .create_texture(&TextureDescriptor {
            label: Some("checker mip tex"),
            size: Extent3d::d2(16, 16),
            mip_level_count: 5,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_DST
                | TextureUsages::COPY_SRC,
        })
        .expect("checker tex");
    device
        .write_texture_region(
            TextureCopyOrigin {
                texture: tex,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            &pixels,
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 16 * 4,
                rows_per_image: Some(16),
            },
            Extent3d::d2(16, 16),
        )
        .expect("upload mip0");

    let samplers = SharedAtlasSamplers::new(&device);
    let mut mip_gen = super::super::mip_downsample::MipDownsampleState::new(&device);
    let mut rec = device.create_command_recorder(Some("checker mip gen"));
    mip_gen
        .record_mip_chain(tex, 16, 16, 5, samplers.linear, &mut rec)
        .expect("record mip chain");
    // 将 mip 2（4×4）拷出至独立 4×4 纹理用于回读验证降采样结果。
    let rb_tex = device
        .create_texture(&TextureDescriptor::d2(
            Some("mip2 readback"),
            4,
            4,
            TextureFormat::Rgba8Unorm,
            TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
        ))
        .expect("rb tex");
    rec.copy_texture_region(
        TextureCopyOrigin {
            texture: tex,
            mip_level: 2,
            origin: Origin3d::ZERO,
        },
        TextureCopyOrigin {
            texture: rb_tex,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        Extent3d::d2(4, 4),
    );
    let cmd = device.finish_recorder(rec);
    device.submit(cmd).expect("submit mip gen");
    mip_gen.clear_ephemeral();

    let rb = device
        .readback_texture(rb_tex, Extent3d::d2(4, 4), TextureFormat::Rgba8Unorm)
        .expect("readback mip2");
    for y in 0..4u32 {
        for x in 0..4u32 {
            let px = rb.pixel_4(x, y).expect("pixel");
            assert!(
                (i32::from(px[0]) - 128).abs() <= 2
                    && (i32::from(px[1]) - 128).abs() <= 2
                    && px[2] == 0
                    && px[3] == 255,
                "mip2 ({x},{y}) expected averaged (128,128,0,255), got {px:?}"
            );
        }
    }

    drop(mip_gen);
    drop(samplers);
    device.destroy_texture(rb_tex);
    device.destroy_texture(tex);
    assert_eq!(device.live_resource_counts(), baseline);
}

#[test]
fn minified_pixelated_image_reads_crisp_mip0_while_trilinear_averages_checkerboard() {
    use zenui_asset::{ImageAsset, ImageInfo, ImageRegistry};
    use zenui_presentation::{
        Appearance, NodeId, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement,
        SnapshotNode, SnapshotSemantics, SnapshotValue,
    };
    use zenui_style::cascade::{
        CapabilityMatrix, CompiledSheet, Compose, ComposeInput, Sheet, SheetRef,
    };

    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    let baseline = device.live_resource_counts();

    let mut pixels = vec![0u8; 16 * 16 * 4];
    for y in 0..16usize {
        for x in 0..16usize {
            let off = (y * 16 + x) * 4;
            if (x + y) % 2 == 0 {
                pixels[off..off + 4].copy_from_slice(&[255, 0, 0, 255]);
            } else {
                pixels[off..off + 4].copy_from_slice(&[0, 255, 0, 255]);
            }
        }
    }
    let checker = ImageAsset::from_pixels(ImageInfo::new(16, 16).expect("info"), pixels)
        .expect("checker asset");
    let env = crate::scene::SceneEnv::default()
        .with_images(ImageRegistry::new().with("checker", checker));

    let css = r#"
        [data-k="root"] { position: relative; width: 32px; height: 16px; background-color: #000000; }
        [data-k="pix"] { position: absolute; left: 2px; top: 2px; width: 4px; height: 4px; object-fit: fill; image-rendering: pixelated; }
        [data-k="tri"] { position: absolute; left: 16px; top: 2px; width: 4px; height: 4px; object-fit: fill; image-rendering: auto; }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("parse css");
    let sref = SheetRef::new(Sheet::try_intern_compiled(sheet).expect("intern css"));
    let mut compose = ComposeInput::new();
    compose.push_scope(sref);
    let styles = Compose::run(compose).expect("compose");
    let nid = |raw: u32| NodeId::mint(1, NodeRef::new(raw, 1).expect("node ref"));
    let attr =
        |k: &'static str, v: &'static str| SnapshotAttr::new(k, SnapshotValue::static_text(v));
    let root = SnapshotElement::new(
        nid(1),
        "view",
        vec![attr("data-k", "root")],
        None,
        SnapshotSemantics::default(),
        vec![
            SnapshotNode::Element(
                SnapshotElement::new(
                    nid(2),
                    "image",
                    vec![attr("name", "checker"), attr("data-k", "pix")],
                    None,
                    SnapshotSemantics::default(),
                    Vec::new(),
                )
                .with_style_set(styles),
            ),
            SnapshotNode::Element(
                SnapshotElement::new(
                    nid(3),
                    "image",
                    vec![attr("name", "checker"), attr("data-k", "tri")],
                    None,
                    SnapshotSemantics::default(),
                    Vec::new(),
                )
                .with_style_set(styles),
            ),
        ],
    )
    .with_style_set(styles);
    let snap = PresentationSnapshot::new(
        vec![SnapshotNode::Element(root)],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let vp = crate::layout::geometry::Viewport::new(32.0, 16.0, 1.0).expect("vp");
    let scene = crate::scene::Scene::build_with(
        &snap,
        vp,
        &env,
        &crate::scene::InteractionPaths::default(),
    )
    .expect("scene");

    let target_tex = device
        .create_texture(&TextureDescriptor::d2(
            Some("pixelated vs trilinear target"),
            32,
            16,
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target tex");
    let target_view = device
        .create_texture_view(target_tex, &TextureViewDescriptor::default())
        .expect("target view");
    let mut renderer = super::super::GpuRenderer::from_backend_device(
        device.clone(),
        super::super::RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 32, 16).expect("cfg"),
    );
    renderer
        .render_to_view(&scene, target_view)
        .expect("render pixelated vs trilinear");

    let rb = device
        .readback_texture(target_tex, Extent3d::d2(32, 16), TextureFormat::Bgra8Unorm)
        .expect("readback");

    // 1. 左侧 `image-rendering: pixelated` 4×4 缩小盒必须直采 mip 0（BGRA 纯红 [0,0,255,255] 或纯绿 [0,255,0,255]，绝不落入均色黄）
    for y in 2..6u32 {
        for x in 2..6u32 {
            let p = rb.pixel_4(x, y).expect("pix");
            let is_pure_red = p[2] > 240 && p[1] < 15 && p[0] < 15 && p[3] == 255;
            let is_pure_green = p[1] > 240 && p[2] < 15 && p[0] < 15 && p[3] == 255;
            assert!(
                is_pure_red || is_pure_green,
                "minified pixelated image at ({x},{y}) must sample crisp mip 0, got BGRA {p:?}"
            );
        }
    }

    // 2. 右侧 `image-rendering: auto`（三线性）4×4 缩小盒必须采样降采样 mip 链产出 BGRA 均色黄 (0, ≈128, ≈128, 255)
    for y in 3..5u32 {
        for x in 17..19u32 {
            let p = rb.pixel_4(x, y).expect("tri");
            assert!(
                p[0] < 10
                    && (i32::from(p[1]) - 128).abs() <= 8
                    && (i32::from(p[2]) - 128).abs() <= 8
                    && p[3] == 255,
                "minified auto/trilinear image at ({x},{y}) must sample averaged mip chain, got BGRA {p:?}"
            );
        }
    }

    drop(renderer);
    device.destroy_texture_view(target_view);
    device.destroy_texture(target_tex);
    assert_eq!(device.live_resource_counts(), baseline);
}

#[test]
fn select_icon_raster_side_absorbs_rotation_ulp_without_bucket_jump() {
    assert_eq!(super::select_icon_raster_side(16.0, true), Some(16.0));
    assert_eq!(super::select_icon_raster_side(16.000_002, true), Some(16.0));
    assert_eq!(super::select_icon_raster_side(16.05, true), Some(23.0));
    assert_eq!(
        super::select_icon_raster_side(256.000_004, true),
        Some(256.0)
    );
    assert_eq!(super::select_icon_raster_side(256.5, true), None);
}

#[test]
fn failed_frame_image_upload_rolls_back_cache_so_next_frame_generates_intact_mips() {
    use zenui_asset::{ImageAsset, ImageInfo, ImageRegistry};
    use zenui_presentation::{
        Appearance, NodeId, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement,
        SnapshotNode, SnapshotSemantics, SnapshotValue,
    };
    use zenui_style::cascade::{
        CapabilityMatrix, CompiledSheet, Compose, ComposeInput, Sheet, SheetRef,
    };

    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    let baseline = device.live_resource_counts();
    let max_dim = device.capabilities().max_texture_dimension_2d;
    let Some(oversized_w) = max_dim.checked_add(1).filter(|&w| w <= u32::from(u16::MAX)) else {
        // 适配器 2D 纹理上限达到 u16::MAX 时无法经 ImageInfo 构造超限图像。
        return;
    };

    let mut checker_px = vec![0u8; 16 * 16 * 4];
    for y in 0..16usize {
        for x in 0..16usize {
            let off = (y * 16 + x) * 4;
            if (x + y) % 2 == 0 {
                checker_px[off..off + 4].copy_from_slice(&[255, 0, 0, 255]);
            } else {
                checker_px[off..off + 4].copy_from_slice(&[0, 255, 0, 255]);
            }
        }
    }
    let checker = ImageAsset::from_pixels(ImageInfo::new(16, 16).expect("info"), checker_px)
        .expect("checker asset");
    let oversized = ImageAsset::from_pixels(
        ImageInfo::new(oversized_w, 1).expect("oversized info"),
        vec![255u8; (oversized_w as usize) * 4],
    )
    .expect("oversized asset");
    let env = crate::scene::SceneEnv::default().with_images(
        ImageRegistry::new()
            .with("checker", checker)
            .with("too-wide", oversized),
    );

    let css = r#"
        [data-k="root"] { position: relative; width: 32px; height: 16px; background-color: #000000; }
        [data-k="tri"] { position: absolute; left: 4px; top: 4px; width: 4px; height: 4px; object-fit: fill; image-rendering: auto; }
        [data-k="bad"] { position: absolute; left: 12px; top: 4px; width: 4px; height: 4px; object-fit: fill; }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("parse css");
    let sref = SheetRef::new(Sheet::try_intern_compiled(sheet).expect("intern css"));
    let mut compose = ComposeInput::new();
    compose.push_scope(sref);
    let styles = Compose::run(compose).expect("compose");
    let nid = |raw: u32| NodeId::mint(1, NodeRef::new(raw, 1).expect("node ref"));
    let attr =
        |k: &'static str, v: &'static str| SnapshotAttr::new(k, SnapshotValue::static_text(v));
    let make_scene = |include_bad: bool, rev: u64| {
        let mut children = vec![SnapshotNode::Element(
            SnapshotElement::new(
                nid(2),
                "image",
                vec![attr("name", "checker"), attr("data-k", "tri")],
                None,
                SnapshotSemantics::default(),
                Vec::new(),
            )
            .with_style_set(styles),
        )];
        if include_bad {
            children.push(SnapshotNode::Element(
                SnapshotElement::new(
                    nid(3),
                    "image",
                    vec![attr("name", "too-wide"), attr("data-k", "bad")],
                    None,
                    SnapshotSemantics::default(),
                    Vec::new(),
                )
                .with_style_set(styles),
            ));
        }
        let root = SnapshotElement::new(
            nid(1),
            "view",
            vec![attr("data-k", "root")],
            None,
            SnapshotSemantics::default(),
            children,
        )
        .with_style_set(styles);
        let snap = PresentationSnapshot::new(
            vec![SnapshotNode::Element(root)],
            None,
            Appearance::Light,
            Vec::new(),
            rev,
        );
        let vp = crate::layout::geometry::Viewport::new(32.0, 16.0, 1.0).expect("vp");
        crate::scene::Scene::build_with(&snap, vp, &env, &crate::scene::InteractionPaths::default())
            .expect("scene")
    };

    let scene_fail = make_scene(true, 1);
    let scene_ok = make_scene(false, 2);

    let target_tex = device
        .create_texture(&TextureDescriptor::d2(
            Some("failed frame mip rollback target"),
            32,
            16,
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target tex");
    let target_view = device
        .create_texture_view(target_tex, &TextureViewDescriptor::default())
        .expect("target view");
    let mut renderer = super::super::GpuRenderer::from_backend_device(
        device.clone(),
        super::super::RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 32, 16).expect("cfg"),
    );

    // Frame 1：先上传 checker（含未提交 mip_downsample 命令）再命中 too-wide 的 ImageTooLarge 错误，
    // 必须原子回滚 checker 缓存项而非滞留未生成 mip 的纹理。
    let err = renderer
        .render_to_view(&scene_fail, target_view)
        .expect_err("oversized second image must fail frame 1");
    assert!(
        matches!(err, crate::gpu::RenderError::ImageTooLarge { .. }),
        "expected ImageTooLarge, got {err:?}"
    );
    assert_eq!(
        renderer.image_texture_stats().resident(),
        0,
        "failed frame must roll back unsubmitted image uploads from cache"
    );

    // Frame 2：仅渲染 checker（4×4 缩小盒），必须重新上传并完整执行 mip_downsample 产出均色黄 BGRA (0, ≈128, ≈128, 255)。
    renderer
        .render_to_view(&scene_ok, target_view)
        .expect("frame 2 without oversized image must succeed");
    assert_eq!(renderer.image_texture_stats().resident(), 1);
    let rb = device
        .readback_texture(target_tex, Extent3d::d2(32, 16), TextureFormat::Bgra8Unorm)
        .expect("readback");
    for y in 5..7u32 {
        for x in 5..7u32 {
            let p = rb.pixel_4(x, y).expect("px");
            assert!(
                p[0] < 10
                    && (i32::from(p[1]) - 128).abs() <= 8
                    && (i32::from(p[2]) - 128).abs() <= 8
                    && p[3] == 255,
                "frame 2 after failed frame must sample intact mip chain at ({x},{y}), got BGRA {p:?}"
            );
        }
    }

    drop(renderer);
    device.destroy_texture_view(target_view);
    device.destroy_texture(target_tex);
    assert_eq!(device.live_resource_counts(), baseline);
}
