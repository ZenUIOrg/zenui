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
            pipes.atlas_bgl(),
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
                pipes.atlas_bgl(),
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
            let l = SurfaceLease::new(quad_handle, 1, 1, device.adapter_luid(), d);
            let mut rec = device.create_command_recorder(Some("orient"));
            let (bg, ib) = encode_external_surface_lease_draw(
                &device,
                pipes.viewport_bg(),
                pipes.atlas_bgl(),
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
        let l = SurfaceLease::new(alpha_handle, 1, 1, device.adapter_luid(), d);
        let mut rec = device.create_command_recorder(Some("alpha mode"));
        let (bg, ib) = encode_external_surface_lease_draw(
            &device,
            pipes.viewport_bg(),
            pipes.atlas_bgl(),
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
