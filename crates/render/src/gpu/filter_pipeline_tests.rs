//! `FilterPipelines` 与 `S09Pipelines` 白盒单元测试：
//! 1. 通过纯 CPU `SpyCommandRecorder` 校验每页首次写入 `ScratchB`/`ScratchC`/`LevelOutput`
//!    均强制发出 `LoadOp::Clear(TRANSPARENT)`，而同页后续写入复用 `LoadOp::Load`；
//! 2. 校验 `mask_accum_a`/`mask_accum_b` 均采用单通道 `TextureFormat::R8Unorm`，而 `mask_layer_tex`
//!    保留目标 RGBA 格式；
//! 3. 校验析构 `FilterPipelines` 后 `RenderDevice::live_resource_counts()` 严格归零（零句柄泄漏）。

use std::ops::Range;

use zenui_gpu::{
    AliasingBarrier, BindGroupId, BufferId, ClearColor, CommandRecorder, ComputePassDescriptor,
    ComputePipelineId, Extent3d, IndexFormat, LiveResourceCounts, LoadOp, RectU32, RenderDevice,
    RenderPassDescriptor, RenderPipelineId, ResourceBarrier, TextureCopyOrigin, TextureDataLayout,
    TextureFormat, TextureViewId, ViewportRect,
};

use super::{FilterPassKind, FilterPipelines};
use crate::gpu::GpuContext;
use crate::gpu::filter_graph::{ScheduledPass, TexRole};

#[derive(Default)]
struct SpyCommandRecorder {
    passes: Vec<(TextureViewId, LoadOp<ClearColor>)>,
}

impl CommandRecorder for SpyCommandRecorder {
    fn begin_render_pass(&mut self, desc: &RenderPassDescriptor<'_>) {
        if let Some(att) = desc.color_attachments.first() {
            self.passes.push((att.view, att.load_op));
        }
    }

    fn end_render_pass(&mut self) {}
    fn begin_compute_pass(&mut self, _desc: &ComputePassDescriptor<'_>) {}
    fn end_compute_pass(&mut self) {}
    fn set_pipeline(&mut self, _pipeline: RenderPipelineId) {}
    fn set_compute_pipeline(&mut self, _pipeline: ComputePipelineId) {}
    fn set_bind_slots(&mut self, _group: u32, _bind_group: BindGroupId, _offsets: &[u32]) {}
    fn set_vertex_buffer(&mut self, _slot: u32, _buf: BufferId, _offset: u64, _size: Option<u64>) {}
    fn set_index_buffer(
        &mut self,
        _buf: BufferId,
        _fmt: IndexFormat,
        _offset: u64,
        _size: Option<u64>,
    ) {
    }
    fn set_root_constants(&mut self, _offset: u32, _data: &[u8]) {}
    fn set_scissor_rect(&mut self, _rect: RectU32) {}
    fn set_viewport(&mut self, _viewport: ViewportRect) {}
    fn draw(&mut self, _vertices: Range<u32>, _instances: Range<u32>) {}
    fn draw_indexed(&mut self, _indices: Range<u32>, _base: i32, _instances: Range<u32>) {}
    fn dispatch(&mut self, _x: u32, _y: u32, _z: u32) {}
    fn copy_buffer_to_buffer(&mut self, _: BufferId, _: u64, _: BufferId, _: u64, _: u64) {}
    fn copy_texture_region(&mut self, _: TextureCopyOrigin, _: TextureCopyOrigin, _: Extent3d) {}
    fn copy_texture_to_buffer(
        &mut self,
        _: TextureCopyOrigin,
        _: BufferId,
        _: TextureDataLayout,
        _: Extent3d,
    ) {
    }
    fn clear_resource(&mut self, _view: TextureViewId, _color: ClearColor) {}
    fn resource_barrier(&mut self, _barriers: &[ResourceBarrier]) {}
    fn aliasing_barrier(&mut self, _barriers: &[AliasingBarrier]) {}
}

#[test]
fn first_write_clears_scratch_b_c_and_output_mask_accum_uses_r8_and_drop_has_zero_leaks() {
    let Ok(ctx) = GpuContext::new() else {
        eprintln!("skipping filter pipeline spy test: no adapter");
        return;
    };
    let device = ctx.backend_device();
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);

    {
        let mut pipes = FilterPipelines::new(device, TextureFormat::Bgra8Unorm);
        pipes.ensure_scratch_a(64, 64);
        pipes.ensure_scratch_b(64, 64);
        pipes.ensure_scratch_c(64, 64);
        pipes.ensure_level_output(0, 64, 64);

        // 验证 `mask_accum_a/b` 使用单通道 `R8Unorm`，而 `mask_layer_tex` 保持目标 RGBA 格式。
        pipes.s09.ensure_mask_layer_tex(&mut pipes.bg_cache, 64, 64);
        pipes.s09.ensure_mask_accum_a(&mut pipes.bg_cache, 64, 64);
        pipes.s09.ensure_mask_accum_b(&mut pipes.bg_cache, 64, 64);
        assert_eq!(
            pipes.s09.mask_layer_tex.as_ref().unwrap().format,
            TextureFormat::Bgra8Unorm
        );
        assert_eq!(
            pipes.s09.mask_accum_a.as_ref().unwrap().format,
            TextureFormat::R8Unorm
        );
        assert_eq!(
            pipes.s09.mask_accum_b.as_ref().unwrap().format,
            TextureFormat::R8Unorm
        );

        let view_b = pipes.scratch_b.as_ref().unwrap().view;
        let view_c = pipes.scratch_c.as_ref().unwrap().view;
        let view_out = pipes.level_outputs[0].view;

        let schedule = [
            ScheduledPass {
                kind: FilterPassKind::Scale,
                src0: TexRole::ScratchA,
                src1: None,
                dst: TexRole::ScratchB,
                uniform_offset: 0,
            },
            ScheduledPass {
                kind: FilterPassKind::Blur,
                src0: TexRole::ScratchB,
                src1: None,
                dst: TexRole::ScratchC,
                uniform_offset: 0,
            },
            ScheduledPass {
                kind: FilterPassKind::Blur,
                src0: TexRole::ScratchC,
                src1: None,
                dst: TexRole::ScratchB,
                uniform_offset: 0,
            },
            ScheduledPass {
                kind: FilterPassKind::Scale,
                src0: TexRole::ScratchB,
                src1: None,
                dst: TexRole::LevelOutput,
                uniform_offset: 0,
            },
            ScheduledPass {
                kind: FilterPassKind::Color,
                src0: TexRole::ScratchB,
                src1: None,
                dst: TexRole::ScratchC,
                uniform_offset: 0,
            },
            ScheduledPass {
                kind: FilterPassKind::Color,
                src0: TexRole::ScratchC,
                src1: None,
                dst: TexRole::LevelOutput,
                uniform_offset: 0,
            },
        ];

        let mut spy = SpyCommandRecorder::default();
        let mut cleared_output = false;
        pipes.encode_scheduled_passes(&mut spy, &schedule, false, 0, &mut cleared_output);
        assert!(cleared_output);
        assert_eq!(
            spy.passes,
            vec![
                (view_b, LoadOp::Clear(ClearColor::TRANSPARENT)),
                (view_c, LoadOp::Clear(ClearColor::TRANSPARENT)),
                (view_b, LoadOp::Load),
                (view_out, LoadOp::Clear(ClearColor::TRANSPARENT)),
                (view_c, LoadOp::Load),
                (view_out, LoadOp::Load),
            ]
        );
    }

    assert_eq!(
        device.live_resource_counts(),
        LiveResourceCounts::ZERO,
        "dropping FilterPipelines must destroy every GPU buffer, texture, sampler, layout, bind group, and pipeline"
    );
}
