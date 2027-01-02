//! `SparseStrips` 24 字节实例打包、纵向合批与 1D FP16 梯度 LUT 单测（`#![forbid(unsafe_code)]`）。

use vello_common::color::{AlphaColor, Srgb};
use vello_common::fearless_simd::Level;
use vello_common::geometry::RectU16;
use vello_common::kurbo::{Affine, BezPath, Point, Rect, Shape, Stroke};
use vello_common::peniko::{
    ColorStop, ColorStops, Extend, Fill, Gradient, LinearGradientPosition, RadialGradientPosition,
    SweepGradientPosition,
};
use vello_common::strip_generator::{StripGenerator, StripStorage};
use zenui_gpu::{
    ClearColor, ColorAttachment, CommandRecorder, DeviceRequest, Extent3d, LoadOp, RenderBackend,
    RenderDevice, RenderPassDescriptor, StoreOp, TargetOpacityClass, TextureDescriptor,
    TextureFormat, TextureUsages, TextureViewDescriptor,
};

use super::*;
use crate::gpu::PlatformBackend;
use crate::gpu::clip_chain::DummyClipChainBuffer;
use crate::gpu::clip_mask::{
    ClipMaskPool, ClipMaskShelfPlanner, PendingClipSlotDraw, VIEWPORT_UNIFORM_SIZE,
    create_viewport_bgl, pack_viewport_uniform_full,
};
use crate::gpu::sdf_image::create_image_bind_group_layout;

#[test]
fn gpu_strip_packs_exact_24_bytes_and_coalesces_vertical_dense_spans() {
    let mut batch = SparseStripBatch::new();
    let paint = batch.encode_solid(AlphaColor::<Srgb>::from_rgba8(200, 100, 50, 255));
    let mut strip_gen = StripGenerator::new(64, 64, Level::new());
    let mut storage = StripStorage::default();
    let rect = Rect::new(8.0, 8.0, 40.0, 40.0);
    strip_gen.generate_filled_path(
        rect.to_path(0.1),
        Fill::NonZero,
        Affine::IDENTITY,
        None,
        &mut storage,
        None,
    );
    let range = batch.push_strip_storage(&storage, RectU16::new(0, 0, 16, 16), paint, 0);
    assert!(range.end > range.start);
    assert_eq!(
        batch.strip_bytes().len(),
        (batch.strip_count() as usize) * STRIP_INSTANCE_STRIDE
    );
    // 32×32 整数对齐矩形（8 个 4px 行）：8 行内部实心带纵向合并为 1 条 `h == 32` 实心条带
    // （左右边缘各 8 条稀疏带 + 1 条合并实心带 = 17 条，远少于未合批的 24 条）。
    let mut found_coalesced_dense = false;
    for chunk in batch.strip_bytes().as_chunks::<STRIP_INSTANCE_STRIDE>().0 {
        let xy = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let wh = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let clip_flags = u32::from_le_bytes([chunk[16], chunk[17], chunk[18], chunk[19]]);
        let flags = (clip_flags >> 16) as u16;
        let y = (xy >> 16) as u16;
        let w = (wh & 0xffff) as u16;
        let h = (wh >> 16) as u16;
        if (flags & STRIP_FLAG_DENSE) != 0 && y == 8 && w >= 24 && h == 32 {
            found_coalesced_dense = true;
        }
    }
    assert!(
        found_coalesced_dense && range.len() <= 17,
        "vertical dense-span coalescing must merge all 8 interior rows into a single h=32 dense strip (got {} strips)",
        range.len()
    );
}

#[test]
fn gradient_lut_deduplicates_identical_stops_and_supports_all_three_kinds() {
    let mut batch = SparseStripBatch::new();
    let stops: ColorStops = [
        ColorStop {
            offset: 0.0,
            color: AlphaColor::<Srgb>::from_rgba8(255, 0, 0, 255).into(),
        },
        ColorStop {
            offset: 0.5,
            color: AlphaColor::<Srgb>::from_rgba8(0, 255, 0, 255).into(),
        },
        ColorStop {
            offset: 1.0,
            color: AlphaColor::<Srgb>::from_rgba8(0, 0, 255, 255).into(),
        },
    ]
    .as_slice()
    .into();

    let lin = Gradient {
        kind: LinearGradientPosition {
            start: Point::new(0.0, 0.0),
            end: Point::new(64.0, 0.0),
        }
        .into(),
        stops: stops.clone(),
        extend: Extend::Repeat,
        ..Default::default()
    };
    let rad = Gradient {
        kind: RadialGradientPosition {
            start_center: Point::new(32.0, 32.0),
            start_radius: 0.0,
            end_center: Point::new(32.0, 32.0),
            end_radius: 32.0,
        }
        .into(),
        stops: stops.clone(),
        extend: Extend::Reflect,
        ..Default::default()
    };
    let swp = Gradient {
        kind: SweepGradientPosition {
            center: Point::new(32.0, 32.0),
            start_angle: 0.0,
            end_angle: std::f32::consts::TAU,
        }
        .into(),
        stops,
        extend: Extend::Pad,
        ..Default::default()
    };

    let p_lin = batch.encode_gradient(&lin, Affine::IDENTITY).expect("lin");
    let lut_len_after_first = batch.grad_lut_f16().len();
    assert!(lut_len_after_first >= 512 * 4);
    let p_rad = batch.encode_gradient(&rad, Affine::IDENTITY).expect("rad");
    let p_swp = batch.encode_gradient(&swp, Affine::IDENTITY).expect("swp");
    // 同色标梯度共享同一份 1D FP16 LUT 条目，零重复烘焙。
    assert_eq!(batch.grad_lut_f16().len(), lut_len_after_first);
    assert_eq!(
        p_lin.paint_idx_and_kind >> 28,
        StripPaintKind::LinearGradient as u32
    );
    assert_eq!(
        p_rad.paint_idx_and_kind >> 28,
        StripPaintKind::RadialGradient as u32
    );
    assert_eq!(
        p_swp.paint_idx_and_kind >> 28,
        StripPaintKind::SweepGradient as u32
    );
}

#[test]
fn sparse_strips_and_nested_r8_clip_mask_render_stroked_path_with_zero_leaks() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    {
        let vp_bgl = create_viewport_bgl(&device);
        let image_bgl = create_image_bind_group_layout(&device);
        let mut ss_pipes =
            SparseStripPipelines::new(&device, TextureFormat::Rgba8Unorm, vp_bgl, image_bgl);
        let mut clip_pool = ClipMaskPool::new(&device);
        let mut clip_planner = ClipMaskShelfPlanner::default();
        let mut batch = SparseStripBatch::new();

        // 构造一个嵌套 R8Unorm 裁剪槽（圆形裁切）并绘制对角描边路径。
        let mut strip_gen = StripGenerator::new(64, 64, Level::new());
        let mut storage = StripStorage::default();
        let clip_slot = clip_planner.alloc_slot(0, 0, 64, 64, 1024).expect("slot");
        let clip_circle = vello_common::kurbo::Circle::new((32.0, 32.0), 20.0).to_path(0.1);
        strip_gen.generate_filled_path(
            clip_circle.elements().iter().copied(),
            Fill::NonZero,
            Affine::IDENTITY,
            None,
            &mut storage,
            None,
        );
        let dummy_paint = batch.encode_solid(AlphaColor::<Srgb>::WHITE);
        let clip_range =
            batch.push_strip_storage(&storage, RectU16::new(0, 0, 16, 16), dummy_paint, 0);

        let mut stroke_path = BezPath::new();
        stroke_path.move_to((4.0, 32.0));
        stroke_path.line_to((60.0, 32.0));
        storage.clear();
        strip_gen.generate_stroked_path(
            stroke_path.elements().iter().copied(),
            &Stroke::new(10.0),
            Affine::IDENTITY,
            None,
            &mut storage,
            None,
        );
        batch.set_clip_slots(clip_planner.slots());
        let red = batch.encode_solid(AlphaColor::<Srgb>::from_rgba8(255, 0, 0, 255));
        let draw_range =
            batch.push_strip_storage(&storage, RectU16::new(0, 0, 16, 16), red, clip_slot.slot_id);

        let uploaded = ss_pipes.upload_batch(&batch).expect("uploaded");
        let vp_buf = device
            .create_buffer(&BufferDescriptor {
                label: Some("ss test vp"),
                size: VIEWPORT_UNIFORM_SIZE,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("vp buf");
        let vp_bytes = pack_viewport_uniform_full(
            64,
            64,
            [0, 0, 0, 255],
            [0.0, 0.0],
            uploaded.lut_width_bits,
            None,
            TextureFormat::Rgba8Unorm,
        );
        device.write_buffer(vp_buf, 0, &vp_bytes).expect("write vp");

        let dst_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("ss test dst"),
                64,
                64,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst tex");
        let dst_view = device
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("dst view");

        let mut rec = device.create_command_recorder(Some("ss clip test"));
        let page_sizes = clip_planner.page_atlas_sizes(1024);
        let clip_atlas_views = clip_pool.encode_atlas_pages(
            &mut rec,
            &page_sizes,
            uploaded.strip_vb,
            uploaded.alphas_sb,
            &[PendingClipSlotDraw {
                slot: clip_slot,
                strip_start: clip_range.start,
                strip_end: clip_range.end,
            }],
        );
        let clip_atlas_view = clip_atlas_views[usize::from(clip_slot.page)];
        let dummy_cc = DummyClipChainBuffer::new(&device);
        let vp_bg = device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("ss test vp bg"),
                layout: vp_bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer: vp_buf,
                            offset: 0,
                            size: Some(VIEWPORT_UNIFORM_SIZE),
                        },
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::TextureView(clip_atlas_view),
                    },
                    BindSlotEntry {
                        binding: 2,
                        resource: BindSlotResource::Buffer {
                            buffer: dummy_cc.buffer(),
                            offset: 0,
                            size: None,
                        },
                    },
                ],
            })
            .expect("vp bg");

        let att = ColorAttachment {
            view: dst_view,
            load_op: LoadOp::Clear(ClearColor::BLACK),
            store_op: StoreOp::Store,
        };
        rec.begin_render_pass(&RenderPassDescriptor {
            label: Some("ss main"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::OpaqueScanout,
        });
        ss_pipes.record_run_in_open_pass(&mut rec, uploaded, vp_bg, 0, draw_range, None);
        rec.end_render_pass();
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit");

        let pixels = device
            .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
            .expect("readback");
        // 圆内中心 (32, 32) 应为红色描边，圆外 (8, 32) 应被 R8Unorm 裁剪掩码精确裁成纯黑。
        assert_eq!(pixels.pixel_4(32, 32), Some([255, 0, 0, 255]));
        assert_eq!(pixels.pixel_4(8, 32), Some([0, 0, 0, 255]));

        device.destroy_bind_group(vp_bg);
        drop(dummy_cc);
        device.destroy_buffer(vp_buf);
        device.destroy_texture_view(dst_view);
        device.destroy_texture(dst_tex);
        drop(clip_pool);
        drop(ss_pipes);
        device.destroy_bind_slot_layout(image_bgl);
        device.destroy_bind_slot_layout(vp_bgl);
    }
    assert_eq!(
        device.live_resource_counts(),
        zenui_gpu::LiveResourceCounts::ZERO
    );
}

#[test]
fn clip_mask_pool_scissors_non_4px_aligned_slot_without_corrupting_neighbor() {
    let Ok(device) = PlatformBackend::default().create_headless_device(&DeviceRequest::default())
    else {
        return;
    };
    {
        let vp_bgl = create_viewport_bgl(&device);
        let image_bgl = create_image_bind_group_layout(&device);
        let mut ss_pipes =
            SparseStripPipelines::new(&device, TextureFormat::Rgba8Unorm, vp_bgl, image_bgl);
        let mut clip_pool = ClipMaskPool::new(&device);
        let mut clip_planner = ClipMaskShelfPlanner::default();
        let mut batch = SparseStripBatch::new();

        // 槽位 1（65×65，非 4px 对齐）：光栅化覆盖至 x=70 的矩形，使 4×4 瓦片对齐条带向右溢出至 x=68；
        // 槽位 2（65×65，紧邻槽位 1 同货架右侧，atlas_x = 68）：仅在中心有小圆，左边缘 x=100 应保持为 0。
        // 若缺少每槽 `set_scissor_rect`，槽位 1 溢出条带会击穿保护环直接污染槽位 2 左边缘！
        let slot1 = clip_planner.alloc_slot(0, 0, 65, 65, 1024).expect("slot1");
        let slot2 = clip_planner
            .alloc_slot(100, 0, 65, 65, 1024)
            .expect("slot2");
        assert_eq!(slot1.page, 0);
        assert_eq!(slot2.page, 0);
        assert_eq!(slot1.atlas_x, 1);
        assert_eq!(slot2.atlas_x, 68);

        let dummy_paint = batch.encode_solid(AlphaColor::<Srgb>::WHITE);
        let mut gen1 = StripGenerator::new(65, 65, Level::new());
        let mut storage = StripStorage::default();
        gen1.generate_filled_path(
            Rect::new(0.0, 0.0, 70.0, 65.0).to_path(0.1),
            Fill::NonZero,
            Affine::IDENTITY,
            None,
            &mut storage,
            None,
        );
        let r1 = batch.push_strip_storage(&storage, RectU16::new(0, 0, 17, 17), dummy_paint, 0);

        let mut gen2 = StripGenerator::new(165, 65, Level::new());
        storage.clear();
        gen2.generate_filled_path(
            Rect::new(124.0, 24.0, 140.0, 40.0).to_path(0.1),
            Fill::NonZero,
            Affine::IDENTITY,
            None,
            &mut storage,
            None,
        );
        let r2 = batch.push_strip_storage(&storage, RectU16::new(25, 0, 42, 17), dummy_paint, 0);

        // 用槽位 2 裁切一块横跨 [100..165, 0..65] 的纯红矩形，检查左边缘 (100, 32) 与中心 (132, 32)。
        batch.set_clip_slots(clip_planner.slots());
        let red = batch.encode_solid(AlphaColor::<Srgb>::from_rgba8(255, 0, 0, 255));
        let draw_range = batch.push_dense_rect_strip(100, 0, 65, 65, red, slot2.slot_id);

        let uploaded = ss_pipes.upload_batch(&batch).expect("uploaded");
        let vp_buf = device
            .create_buffer(&BufferDescriptor {
                label: Some("ss scissor test vp"),
                size: VIEWPORT_UNIFORM_SIZE,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("vp buf");
        let vp_bytes = pack_viewport_uniform_full(
            180,
            68,
            [0, 0, 0, 255],
            [0.0, 0.0],
            uploaded.lut_width_bits,
            None,
            TextureFormat::Rgba8Unorm,
        );
        device.write_buffer(vp_buf, 0, &vp_bytes).expect("write vp");

        let dst_tex = device
            .create_texture(&TextureDescriptor::d2(
                Some("ss scissor dst"),
                180,
                68,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst tex");
        let dst_view = device
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("dst view");

        let mut rec = device.create_command_recorder(Some("ss scissor test"));
        let page_sizes = clip_planner.page_atlas_sizes(1024);
        let views = clip_pool.encode_atlas_pages(
            &mut rec,
            &page_sizes,
            uploaded.strip_vb,
            uploaded.alphas_sb,
            &[
                PendingClipSlotDraw {
                    slot: slot1,
                    strip_start: r1.start,
                    strip_end: r1.end,
                },
                PendingClipSlotDraw {
                    slot: slot2,
                    strip_start: r2.start,
                    strip_end: r2.end,
                },
            ],
        );
        let dummy_cc = DummyClipChainBuffer::new(&device);
        let vp_bg = device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("ss scissor vp bg"),
                layout: vp_bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer: vp_buf,
                            offset: 0,
                            size: Some(VIEWPORT_UNIFORM_SIZE),
                        },
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::TextureView(views[0]),
                    },
                    BindSlotEntry {
                        binding: 2,
                        resource: BindSlotResource::Buffer {
                            buffer: dummy_cc.buffer(),
                            offset: 0,
                            size: None,
                        },
                    },
                ],
            })
            .expect("vp bg");

        let att = ColorAttachment {
            view: dst_view,
            load_op: LoadOp::Clear(ClearColor::BLACK),
            store_op: StoreOp::Store,
        };
        rec.begin_render_pass(&RenderPassDescriptor {
            label: Some("ss scissor main"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::OpaqueScanout,
        });
        ss_pipes.record_run_in_open_pass(&mut rec, uploaded, vp_bg, 0, draw_range, None);
        rec.end_render_pass();
        let cmd = device.finish_recorder(rec);
        device.submit(cmd).expect("submit");

        let pixels = device
            .readback_texture(dst_tex, Extent3d::d2(180, 68), TextureFormat::Rgba8Unorm)
            .expect("readback");
        assert_eq!(
            pixels.pixel_4(100, 32),
            Some([0, 0, 0, 255]),
            "slot 1 overhang must be scissored and never bleed into adjacent slot 2 edge"
        );
        assert_eq!(
            pixels.pixel_4(132, 32),
            Some([255, 0, 0, 255]),
            "slot 2 interior must remain fully uncovered red"
        );

        device.destroy_bind_group(vp_bg);
        drop(dummy_cc);
        device.destroy_buffer(vp_buf);
        device.destroy_texture_view(dst_view);
        device.destroy_texture(dst_tex);
        drop(clip_pool);
        drop(ss_pipes);
        device.destroy_bind_slot_layout(image_bgl);
        device.destroy_bind_slot_layout(vp_bgl);
    }
    assert_eq!(
        device.live_resource_counts(),
        zenui_gpu::LiveResourceCounts::ZERO
    );
}
