//! Apple Metal 3/4 原生命令录制器与命令缓冲实现（`#[cfg(target_os = "macos")]`）。
//!
//! 关键不变量：
//! - 严守通道锁闭、附件格式/尺寸/用途校验、RTV+SRV 别名与 RO+RW 存储冲突校验；
//! - 为含动态存储数组的管线在 `buffer(30)` 自动绑定设备期 `>= 64 B` 零值 `_mslBufferSizes` 哑缓冲；
//! - 顶点/实例缓冲统一按 `RESERVED_MSL_VERTEX_BUFFER_BASE + slot`（`20..30`）绑定，零槽位冲突；
//! - 全部验证逻辑统一复用 `zenui-gpu` 单一真源校验器。

use std::collections::HashSet;
use std::ops::Range;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::{
    MTLBlitCommandEncoder, MTLBuffer, MTLClearColor, MTLCommandBuffer, MTLCommandEncoder,
    MTLComputeCommandEncoder, MTLOrigin, MTLRenderCommandEncoder, MTLRenderPassDescriptor,
    MTLScissorRect, MTLSize, MTLViewport,
};
use zenui_gpu::{
    AliasingBarrier, BarrierResource, BindGroupId, BufferCopyValidation, BufferId, ClearColor,
    ColorAttachment, CommandRecorder, ComputePassDescriptor, ComputePipelineId,
    DepthStencilAttachment, Extent3d, GpuError, IndexFormat, LoadOp,
    RESERVED_MSL_SIZES_BUFFER_SLOT, RectU32, RenderPassDescriptor, RenderPipelineId,
    ResourceBarrier, StoreOp, TargetOpacityClass, TextureCopyOrigin, TextureDataLayout,
    TextureDimension, TextureFormat, TextureId, TextureUsages, TextureViewId, ViewportRect,
    mip_extent, validate_copy_buffer_to_buffer, validate_copy_texture_region,
    validate_copy_texture_to_buffer, validate_draw_indexed_bounds, validate_draw_ranges,
    validate_dynamic_offsets, validate_index_buffer_binding, validate_root_constants_write,
    validate_scissor_rect, validate_vertex_buffer_binding, validate_viewport,
};

use crate::abi::{MAX_MSL_VERTEX_BUFFER_SLOTS, map_vertex_buffer_slot};
use crate::native::{
    MetalBindGroup, MetalComputePipeline, MetalDevice, MetalRenderPipeline, MetalResolvedResource,
};
use crate::native_conv::{
    to_mtl_index_type, to_mtl_load_action, to_mtl_primitive, to_mtl_store_action,
};

struct ActiveMetalRenderState {
    encoder: Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>,
    pass_width: u32,
    pass_height: u32,
    color_formats: Vec<TextureFormat>,
    depth_format: Option<TextureFormat>,
    attachment_tex_ids: HashSet<TextureId>,
    opacity_class: TargetOpacityClass,
    pipeline: Option<MetalRenderPipeline>,
    bound_vb_mask: u16,
    index_buffer: Option<(
        Retained<ProtocolObject<dyn MTLBuffer>>,
        u64,
        u64,
        IndexFormat,
    )>,
}

enum ActiveMetalPass {
    None,
    Render(Box<ActiveMetalRenderState>),
    Compute {
        encoder: Retained<ProtocolObject<dyn MTLComputeCommandEncoder>>,
        pipeline: Option<MetalComputePipeline>,
    },
}

/// 录制单帧命令的原生 Metal 命令录制器。
pub struct MetalCommandRecorder {
    pub(crate) device: MetalDevice,
    pub(crate) cmd_buf: Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>>,
    pub(crate) error: Option<GpuError>,
    active_pass: ActiveMetalPass,
    bound_groups: [Option<MetalBindGroup>; 8],
    bound_dyn_offsets: [Vec<u32>; 8],
    root_constants: [u8; 128],
    pending_aliasing_init: HashSet<u64>,
}

/// 已结束录制的原生 Metal 命令缓冲。
pub struct MetalCommandBuffer {
    pub(crate) cmd_buf: Result<Retained<ProtocolObject<dyn MTLCommandBuffer>>, GpuError>,
}

impl Drop for MetalCommandRecorder {
    fn drop(&mut self) {
        self.end_active_pass_silent();
    }
}

impl MetalCommandRecorder {
    fn end_active_pass_silent(&mut self) {
        match std::mem::replace(&mut self.active_pass, ActiveMetalPass::None) {
            ActiveMetalPass::None => {}
            ActiveMetalPass::Render(rp) => rp.encoder.endEncoding(),
            ActiveMetalPass::Compute { encoder, .. } => encoder.endEncoding(),
        }
    }

    pub(crate) fn new(
        device: MetalDevice,
        cmd_buf: Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>>,
    ) -> Self {
        let error = if cmd_buf.is_none() {
            Some(GpuError::OutOfMemory {
                message: String::from("MTLCommandQueue::commandBuffer returned nil"),
            })
        } else {
            None
        };
        Self {
            device,
            cmd_buf,
            error,
            active_pass: ActiveMetalPass::None,
            bound_groups: std::array::from_fn(|_| None),
            bound_dyn_offsets: std::array::from_fn(|_| Vec::new()),
            root_constants: [0u8; 128],
            pending_aliasing_init: HashSet::new(),
        }
    }

    pub(crate) fn finish(mut self) -> MetalCommandBuffer {
        if !matches!(self.active_pass, ActiveMetalPass::None) {
            self.end_active_pass_silent();
            self.latch_invalid("finish_recorder called while a Metal pass is still active");
        }
        if let Some(err) = self.error.take() {
            return MetalCommandBuffer { cmd_buf: Err(err) };
        }
        match self.cmd_buf.take() {
            Some(cb) => MetalCommandBuffer { cmd_buf: Ok(cb) },
            None => MetalCommandBuffer {
                cmd_buf: Err(GpuError::Validation {
                    message: String::from("Metal command buffer missing"),
                }),
            },
        }
    }

    fn latch_invalid(&mut self, msg: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(GpuError::InvalidDescriptor {
                message: msg.into(),
            });
        }
    }

    fn latch_err(&mut self, err: GpuError) {
        if self.error.is_none() {
            self.error = Some(err);
        }
    }

    fn validate_render_draw(
        &self,
        rp: &ActiveMetalRenderState,
        require_index: Option<&Range<u32>>,
    ) -> Result<Option<(u64, u32)>, GpuError> {
        let Some(ref pipe) = rp.pipeline else {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("draw requires a bound Metal render pipeline"),
            });
        };
        if pipe.color_formats != rp.color_formats || pipe.depth_format != rp.depth_format {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("Metal render pipeline attachment formats mismatch pass"),
            });
        }
        if pipe.uses_dual_source_lcd && rp.opacity_class == TargetOpacityClass::AlphaBearing {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("DualSourceLcd blending is forbidden on AlphaBearing target"),
            });
        }
        for slot in 0..pipe.vertex_buffer_count {
            if (rp.bound_vb_mask & (1u16 << slot)) == 0 {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("Metal draw missing bound vertex buffer at slot {slot}"),
                });
            }
        }
        for (g, expected_fp) in pipe.group_layout_fingerprints.iter().enumerate() {
            let Some(ref bg) = self.bound_groups[g] else {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("Metal draw missing bind group at slot {g}"),
                });
            };
            if bg.layout_fingerprint != *expected_fp {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("Metal bind group layout mismatch at slot {g}"),
                });
            }
            for tex_id in &bg.sampled_textures {
                if rp.attachment_tex_ids.contains(tex_id) {
                    return Err(GpuError::InvalidDescriptor {
                        message: format!(
                            "Metal render pass samples and writes texture {} simultaneously",
                            tex_id.raw()
                        ),
                    });
                }
            }
        }
        if let Some(indices) = require_index {
            let Some((_, _, bound_bytes, fmt)) = rp.index_buffer else {
                return Err(GpuError::InvalidDescriptor {
                    message: String::from("Metal draw_indexed requires a bound index buffer"),
                });
            };
            let (rel_off, count) = validate_draw_indexed_bounds(indices, fmt, bound_bytes)?;
            return Ok(Some((rel_off, count)));
        }
        Ok(None)
    }

    fn bind_render_resources(&mut self) {
        let ActiveMetalPass::Render(ref rp) = self.active_pass else {
            return;
        };
        let Some(ref pipe) = rp.pipeline else {
            return;
        };
        let encoder = &rp.encoder;
        if pipe.slot_plan.needs_dummy_sizes_buffer {
            let dummy = self.device.dummy_sizes_buffer();
            // SAFETY: 设备期哑缓冲在命令缓冲完成前由 `MetalDevice` 持续保活，槽位 30 与 MSL ABI 精确匹配。
            unsafe {
                encoder.setVertexBuffer_offset_atIndex(
                    Some(dummy),
                    0,
                    RESERVED_MSL_SIZES_BUFFER_SLOT as usize,
                );
                encoder.setFragmentBuffer_offset_atIndex(
                    Some(dummy),
                    0,
                    RESERVED_MSL_SIZES_BUFFER_SLOT as usize,
                );
            }
        }
        if let Some(rc_slot) = pipe.root_constants_slot {
            let rc_len = (pipe.root_constants_bytes as usize).min(self.root_constants.len());
            if rc_len > 0 {
                let ptr = NonNull::new(self.root_constants.as_ptr() as *mut std::ffi::c_void)
                    .expect("root constants ptr non-null");
                // SAFETY: `self.root_constants[..rc_len]` 有效，槽位经槽位规划确认 `< 20`。
                unsafe {
                    encoder.setVertexBytes_length_atIndex(ptr, rc_len, rc_slot as usize);
                    encoder.setFragmentBytes_length_atIndex(ptr, rc_len, rc_slot as usize);
                }
            }
        }
        let group_count = pipe.group_layout_fingerprints.len();
        for (group_idx, bg_opt) in self.bound_groups.iter().enumerate().take(group_count) {
            let Some(bg) = bg_opt else {
                continue;
            };
            let dyn_offs = &self.bound_dyn_offsets[group_idx];
            let mut dyn_cursor = 0usize;
            for entry in &bg.entries {
                let key = (group_idx as u32, entry.binding);
                match &entry.resource {
                    MetalResolvedResource::Buffer {
                        raw,
                        offset,
                        is_dynamic_uniform,
                    } => {
                        let extra = if *is_dynamic_uniform {
                            let d = dyn_offs.get(dyn_cursor).copied().unwrap_or(0);
                            dyn_cursor += 1;
                            u64::from(d)
                        } else {
                            0
                        };
                        let Some(slot) = pipe
                            .slot_plan
                            .buffer_slots
                            .iter()
                            .find_map(|&(k, s)| (k == key).then_some(s))
                        else {
                            continue;
                        };
                        let total_off = offset.saturating_add(extra) as usize;
                        // SAFETY: 缓冲在绑定组内持强引用，偏移与窗口已由 `validate_dynamic_offsets` 校验，槽位 `< 20`。
                        unsafe {
                            encoder.setVertexBuffer_offset_atIndex(
                                Some(raw),
                                total_off,
                                slot as usize,
                            );
                            encoder.setFragmentBuffer_offset_atIndex(
                                Some(raw),
                                total_off,
                                slot as usize,
                            );
                        }
                    }
                    MetalResolvedResource::Texture(tex) => {
                        let Some(slot) = pipe
                            .slot_plan
                            .texture_slots
                            .iter()
                            .find_map(|&(k, s)| (k == key).then_some(s))
                        else {
                            continue;
                        };
                        // SAFETY: 纹理在绑定组内持强引用，槽位无冲突。
                        unsafe {
                            encoder.setVertexTexture_atIndex(Some(tex), slot as usize);
                            encoder.setFragmentTexture_atIndex(Some(tex), slot as usize);
                        }
                    }
                    MetalResolvedResource::Sampler(samp) => {
                        let Some(slot) = pipe
                            .slot_plan
                            .sampler_slots
                            .iter()
                            .find_map(|&(k, s)| (k == key).then_some(s))
                        else {
                            continue;
                        };
                        // SAFETY: 采样器在绑定组内持强引用，槽位无冲突。
                        unsafe {
                            encoder.setVertexSamplerState_atIndex(Some(samp), slot as usize);
                            encoder.setFragmentSamplerState_atIndex(Some(samp), slot as usize);
                        }
                    }
                }
            }
        }
    }

    fn bind_compute_resources(&mut self) {
        let ActiveMetalPass::Compute {
            ref encoder,
            pipeline: Some(ref pipe),
        } = self.active_pass
        else {
            return;
        };
        if pipe.slot_plan.needs_dummy_sizes_buffer {
            let dummy = self.device.dummy_sizes_buffer();
            // SAFETY: 绑定设备期 `_mslBufferSizes` 哑缓冲至计算阶段 `buffer(30)`。
            unsafe {
                encoder.setBuffer_offset_atIndex(
                    Some(dummy),
                    0,
                    RESERVED_MSL_SIZES_BUFFER_SLOT as usize,
                );
            }
        }
        if let Some(rc_slot) = pipe.root_constants_slot {
            let rc_len = (pipe.root_constants_bytes as usize).min(self.root_constants.len());
            if rc_len > 0 {
                let ptr = NonNull::new(self.root_constants.as_ptr() as *mut std::ffi::c_void)
                    .expect("root constants ptr non-null");
                // SAFETY: `self.root_constants[..rc_len]` 有效，槽位 `< 20`。
                unsafe {
                    encoder.setBytes_length_atIndex(ptr, rc_len, rc_slot as usize);
                }
            }
        }
        let group_count = pipe.group_layout_fingerprints.len();
        for (group_idx, bg_opt) in self.bound_groups.iter().enumerate().take(group_count) {
            let Some(bg) = bg_opt else {
                continue;
            };
            let dyn_offs = &self.bound_dyn_offsets[group_idx];
            let mut dyn_cursor = 0usize;
            for entry in &bg.entries {
                let key = (group_idx as u32, entry.binding);
                match &entry.resource {
                    MetalResolvedResource::Buffer {
                        raw,
                        offset,
                        is_dynamic_uniform,
                    } => {
                        let extra = if *is_dynamic_uniform {
                            let d = dyn_offs.get(dyn_cursor).copied().unwrap_or(0);
                            dyn_cursor += 1;
                            u64::from(d)
                        } else {
                            0
                        };
                        let Some(slot) = pipe
                            .slot_plan
                            .buffer_slots
                            .iter()
                            .find_map(|&(k, s)| (k == key).then_some(s))
                        else {
                            continue;
                        };
                        let total_off = offset.saturating_add(extra) as usize;
                        // SAFETY: 缓冲在绑定组内持强引用，偏移与窗口已校验，槽位 `< 20`。
                        unsafe {
                            encoder.setBuffer_offset_atIndex(Some(raw), total_off, slot as usize);
                        }
                    }
                    MetalResolvedResource::Texture(tex) => {
                        let Some(slot) = pipe
                            .slot_plan
                            .texture_slots
                            .iter()
                            .find_map(|&(k, s)| (k == key).then_some(s))
                        else {
                            continue;
                        };
                        // SAFETY: 纹理在绑定组内持强引用。
                        unsafe {
                            encoder.setTexture_atIndex(Some(tex), slot as usize);
                        }
                    }
                    MetalResolvedResource::Sampler(samp) => {
                        let Some(slot) = pipe
                            .slot_plan
                            .sampler_slots
                            .iter()
                            .find_map(|&(k, s)| (k == key).then_some(s))
                        else {
                            continue;
                        };
                        // SAFETY: 采样器在绑定组内持强引用。
                        unsafe {
                            encoder.setSamplerState_atIndex(Some(samp), slot as usize);
                        }
                    }
                }
            }
        }
    }
}

impl CommandRecorder for MetalCommandRecorder {
    fn begin_render_pass(&mut self, desc: &RenderPassDescriptor<'_>) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::None) {
            self.latch_invalid("begin_render_pass called while another pass is active");
            return;
        }
        if desc.color_attachments.len() > 8 {
            self.latch_invalid(format!(
                "Metal render pass color attachment count {} > 8",
                desc.color_attachments.len()
            ));
            return;
        }
        if desc.color_attachments.is_empty() && desc.depth_stencil_attachment.is_none() {
            self.latch_invalid("Metal render pass requires at least one color or depth attachment");
            return;
        }
        let Some(ref cb) = self.cmd_buf else {
            return;
        };

        let rp = MTLRenderPassDescriptor::new();
        let mut color_formats = Vec::with_capacity(desc.color_attachments.len());
        let mut attachment_tex_ids = HashSet::with_capacity(desc.color_attachments.len() + 1);
        let mut pass_dims: Option<(u32, u32)> = None;

        for (i, att) in desc.color_attachments.iter().enumerate() {
            let Some((tex_id, tex, meta, base_mip, mip_count)) =
                self.device.get_texture_view_meta(att.view)
            else {
                self.latch_invalid(format!("unknown color attachment view {}", att.view.raw()));
                return;
            };
            if mip_count != 1 {
                self.latch_invalid(format!(
                    "Metal color attachment {} must target exactly 1 mip level",
                    att.view.raw()
                ));
                return;
            }
            if meta.dimension != TextureDimension::D2
                || meta.format.is_depth()
                || !meta.usage.contains(TextureUsages::RENDER_ATTACHMENT)
            {
                self.latch_invalid(format!(
                    "Metal color attachment {} must be 2D color texture with RENDER_ATTACHMENT",
                    att.view.raw()
                ));
                return;
            }
            if !attachment_tex_ids.insert(tex_id) {
                self.latch_invalid(format!(
                    "duplicate Metal color attachment texture {}",
                    tex_id.raw()
                ));
                return;
            }
            let mip_size = mip_extent(&meta, base_mip);
            let dims = (mip_size.width, mip_size.height);
            match pass_dims {
                None => pass_dims = Some(dims),
                Some(prev) if prev != dims => {
                    self.latch_invalid("Metal render pass attachment dimensions mismatch");
                    return;
                }
                Some(_) => {}
            }
            if self.pending_aliasing_init.contains(&tex_id.raw())
                && matches!(att.load_op, LoadOp::Load)
            {
                self.latch_invalid(format!(
                    "Metal aliased color attachment {} forbids LoadOp::Load before initialization",
                    tex_id.raw()
                ));
                return;
            }
            if !matches!(att.load_op, LoadOp::Load) {
                self.pending_aliasing_init.remove(&tex_id.raw());
            }
            color_formats.push(meta.format);
            // SAFETY: 索引 `i < color_attachments.len() <= 8` 在 Metal 颜色附件数组合法范围内。
            let ca = unsafe { rp.colorAttachments().objectAtIndexedSubscript(i) };
            ca.setTexture(Some(&tex));
            ca.setLoadAction(to_mtl_load_action(att.load_op));
            ca.setStoreAction(to_mtl_store_action(att.store_op));
            if let LoadOp::Clear(c) = att.load_op {
                ca.setClearColor(MTLClearColor {
                    red: c.r,
                    green: c.g,
                    blue: c.b,
                    alpha: c.a,
                });
            }
        }

        let mut depth_format = None;
        if let Some(ds) = desc.depth_stencil_attachment {
            let Some((tex_id, tex, meta, base_mip, mip_count)) =
                self.device.get_texture_view_meta(ds.view)
            else {
                self.latch_invalid(format!("unknown depth attachment view {}", ds.view.raw()));
                return;
            };
            if mip_count != 1 {
                self.latch_invalid(format!(
                    "Metal depth attachment {} must target exactly 1 mip level",
                    ds.view.raw()
                ));
                return;
            }
            if meta.dimension != TextureDimension::D2
                || !meta.format.is_depth()
                || !meta.usage.contains(TextureUsages::RENDER_ATTACHMENT)
            {
                self.latch_invalid(format!(
                    "Metal depth attachment {} must be 2D depth with RENDER_ATTACHMENT",
                    ds.view.raw()
                ));
                return;
            }
            let mip_size = mip_extent(&meta, base_mip);
            let dims = (mip_size.width, mip_size.height);
            match pass_dims {
                None => pass_dims = Some(dims),
                Some(prev) if prev != dims => {
                    self.latch_invalid("Metal render pass depth attachment dimensions mismatch");
                    return;
                }
                Some(_) => {}
            }
            if self.pending_aliasing_init.contains(&tex_id.raw())
                && matches!(ds.depth_load_op, LoadOp::Load)
            {
                self.latch_invalid(format!(
                    "Metal aliased depth attachment {} forbids LoadOp::Load before initialization",
                    tex_id.raw()
                ));
                return;
            }
            if !matches!(ds.depth_load_op, LoadOp::Load) {
                self.pending_aliasing_init.remove(&tex_id.raw());
            }
            attachment_tex_ids.insert(tex_id);
            depth_format = Some(meta.format);
            let da = rp.depthAttachment();
            da.setTexture(Some(&tex));
            da.setLoadAction(to_mtl_load_action(ds.depth_load_op));
            da.setStoreAction(to_mtl_store_action(ds.depth_store_op));
            if let LoadOp::Clear(depth) = ds.depth_load_op {
                da.setClearDepth(f64::from(depth.clamp(0.0, 1.0)));
            }
        }

        let (pass_width, pass_height) = pass_dims.expect("non-empty pass has dimensions");
        let Some(encoder) = cb.renderCommandEncoderWithDescriptor(&rp) else {
            self.latch_invalid("MTLCommandBuffer::renderCommandEncoderWithDescriptor returned nil");
            return;
        };
        self.root_constants = [0u8; 128];
        self.bound_groups = std::array::from_fn(|_| None);
        for v in &mut self.bound_dyn_offsets {
            v.clear();
        }
        self.active_pass = ActiveMetalPass::Render(Box::new(ActiveMetalRenderState {
            encoder,
            pass_width,
            pass_height,
            color_formats,
            depth_format,
            attachment_tex_ids,
            opacity_class: desc.opacity_class,
            pipeline: None,
            bound_vb_mask: 0,
            index_buffer: None,
        }));
    }

    fn end_render_pass(&mut self) {
        match std::mem::replace(&mut self.active_pass, ActiveMetalPass::None) {
            ActiveMetalPass::Render(rp) => rp.encoder.endEncoding(),
            ActiveMetalPass::Compute { encoder, .. } => {
                encoder.endEncoding();
                self.latch_invalid("end_render_pass called during active compute pass");
            }
            ActiveMetalPass::None => {
                self.latch_invalid("end_render_pass called without active render pass");
            }
        }
    }

    fn begin_compute_pass(&mut self, _desc: &ComputePassDescriptor<'_>) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::None) {
            self.latch_invalid("begin_compute_pass called while another pass is active");
            return;
        }
        let Some(ref cb) = self.cmd_buf else {
            return;
        };
        let Some(encoder) = cb.computeCommandEncoder() else {
            self.latch_invalid("MTLCommandBuffer::computeCommandEncoder returned nil");
            return;
        };
        self.root_constants = [0u8; 128];
        self.bound_groups = std::array::from_fn(|_| None);
        for v in &mut self.bound_dyn_offsets {
            v.clear();
        }
        self.active_pass = ActiveMetalPass::Compute {
            encoder,
            pipeline: None,
        };
    }

    fn end_compute_pass(&mut self) {
        match std::mem::replace(&mut self.active_pass, ActiveMetalPass::None) {
            ActiveMetalPass::Compute { encoder, .. } => encoder.endEncoding(),
            ActiveMetalPass::Render(rp) => {
                rp.encoder.endEncoding();
                self.latch_invalid("end_compute_pass called during active render pass");
            }
            ActiveMetalPass::None => {
                self.latch_invalid("end_compute_pass called without active compute pass");
            }
        }
    }

    fn set_pipeline(&mut self, pipeline: RenderPipelineId) {
        if self.error.is_some() {
            return;
        }
        let Some(pipe) = self.device.get_render_pipeline(pipeline) else {
            self.latch_invalid(format!("unknown Metal render pipeline {}", pipeline.raw()));
            return;
        };
        if let ActiveMetalPass::Render(ref mut rp) = self.active_pass {
            if pipe.color_formats != rp.color_formats || pipe.depth_format != rp.depth_format {
                self.latch_invalid("Metal render pipeline attachment formats mismatch pass");
                return;
            }
            if pipe.uses_dual_source_lcd && rp.opacity_class == TargetOpacityClass::AlphaBearing {
                self.latch_invalid("DualSourceLcd blending is forbidden on AlphaBearing target");
                return;
            }
            rp.encoder.setRenderPipelineState(&pipe.pso);
            if let Some(ref ds) = pipe.depth_stencil {
                rp.encoder.setDepthStencilState(Some(ds));
            } else if let Some(def_ds) = self.device.default_depth_stencil() {
                rp.encoder.setDepthStencilState(Some(def_ds));
            }
            rp.pipeline = Some(pipe);
        } else {
            self.latch_invalid("set_pipeline requires active render pass");
        }
    }

    fn set_compute_pipeline(&mut self, pipeline: ComputePipelineId) {
        if self.error.is_some() {
            return;
        }
        let Some(pipe) = self.device.get_compute_pipeline(pipeline) else {
            self.latch_invalid(format!("unknown Metal compute pipeline {}", pipeline.raw()));
            return;
        };
        if let ActiveMetalPass::Compute {
            ref encoder,
            pipeline: ref mut slot,
        } = self.active_pass
        {
            encoder.setComputePipelineState(&pipe.pso);
            *slot = Some(pipe);
        } else {
            self.latch_invalid("set_compute_pipeline requires active compute pass");
        }
    }

    fn set_bind_slots(&mut self, group: u32, bind_group: BindGroupId, dynamic_offsets: &[u32]) {
        if self.error.is_some() {
            return;
        }
        if matches!(self.active_pass, ActiveMetalPass::None) {
            self.latch_invalid("set_bind_slots requires active render or compute pass");
            return;
        }
        if group as usize >= self.bound_groups.len() {
            self.latch_invalid(format!("bind group index {group} out of range"));
            return;
        }
        let Some(bg) = self.device.get_bind_group(bind_group) else {
            self.latch_invalid(format!("unknown bind group {}", bind_group.raw()));
            return;
        };
        if let Err(err) = validate_dynamic_offsets(&bg.dynamic_ubos, dynamic_offsets, 256) {
            self.latch_err(err);
            return;
        }
        self.bound_groups[group as usize] = Some(bg);
        self.bound_dyn_offsets[group as usize].clear();
        self.bound_dyn_offsets[group as usize].extend_from_slice(dynamic_offsets);
    }

    fn set_root_constants(&mut self, offset_bytes: u32, data: &[u8]) {
        if self.error.is_some() {
            return;
        }
        let limit = match self.active_pass {
            ActiveMetalPass::Render(ref rp) => match rp.pipeline {
                Some(ref p) => p.root_constants_bytes,
                None => {
                    self.latch_invalid("set_root_constants requires a bound render pipeline");
                    return;
                }
            },
            ActiveMetalPass::Compute { ref pipeline, .. } => match *pipeline {
                Some(ref p) => p.root_constants_bytes,
                None => {
                    self.latch_invalid("set_root_constants requires a bound compute pipeline");
                    return;
                }
            },
            ActiveMetalPass::None => {
                self.latch_invalid("set_root_constants requires active render or compute pass");
                return;
            }
        };
        match validate_root_constants_write(offset_bytes, data.len(), limit) {
            Ok(true) => return,
            Ok(false) => {}
            Err(err) => {
                self.latch_err(err);
                return;
            }
        }
        let start = offset_bytes as usize;
        let end = start + data.len();
        self.root_constants[start..end].copy_from_slice(data);
    }

    fn set_vertex_buffer(&mut self, slot: u32, buffer: BufferId, offset: u64, size: Option<u64>) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::Render(_)) {
            self.latch_invalid("set_vertex_buffer requires active render pass");
            return;
        }
        let Some((buf, buf_size, buf_usage)) = self.device.get_buffer_meta(buffer) else {
            self.latch_invalid(format!("unknown vertex buffer {}", buffer.raw()));
            return;
        };
        if let Err(err) = validate_vertex_buffer_binding(
            slot,
            MAX_MSL_VERTEX_BUFFER_SLOTS,
            buf_size,
            buf_usage,
            offset,
            size,
        ) {
            self.latch_err(err);
            return;
        }
        let mtl_slot = match map_vertex_buffer_slot(slot) {
            Ok(s) => s,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        if let ActiveMetalPass::Render(ref mut rp) = self.active_pass {
            // SAFETY: 顶点缓冲存活，`mtl_slot` 在 `20..30`，偏移 4 字节对齐且 `< buf_size`。
            unsafe {
                rp.encoder.setVertexBuffer_offset_atIndex(
                    Some(&buf),
                    offset as usize,
                    mtl_slot as usize,
                );
            }
            rp.bound_vb_mask |= 1u16 << slot;
        }
    }

    fn set_index_buffer(
        &mut self,
        buffer: BufferId,
        format: IndexFormat,
        offset: u64,
        size: Option<u64>,
    ) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::Render(_)) {
            self.latch_invalid("set_index_buffer requires active render pass");
            return;
        }
        let Some((buf, buf_size, buf_usage)) = self.device.get_buffer_meta(buffer) else {
            self.latch_invalid(format!("unknown index buffer {}", buffer.raw()));
            return;
        };
        let bound_bytes =
            match validate_index_buffer_binding(format, buf_size, buf_usage, offset, size) {
                Ok(b) => b,
                Err(err) => {
                    self.latch_err(err);
                    return;
                }
            };
        if let ActiveMetalPass::Render(ref mut rp) = self.active_pass {
            rp.index_buffer = Some((buf, offset, bound_bytes, format));
        }
    }

    fn set_viewport(&mut self, viewport: ViewportRect) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::Render(_)) {
            self.latch_invalid("set_viewport requires active render pass");
            return;
        }
        if let Err(err) = validate_viewport(viewport) {
            self.latch_err(err);
            return;
        }
        if let ActiveMetalPass::Render(ref rp) = self.active_pass {
            rp.encoder.setViewport(MTLViewport {
                originX: f64::from(viewport.x),
                originY: f64::from(viewport.y),
                width: f64::from(viewport.width),
                height: f64::from(viewport.height),
                znear: f64::from(viewport.min_depth),
                zfar: f64::from(viewport.max_depth),
            });
        }
    }

    fn set_scissor_rect(&mut self, rect: RectU32) {
        if self.error.is_some() {
            return;
        }
        let (pw, ph) = match self.active_pass {
            ActiveMetalPass::Render(ref rp) => (rp.pass_width, rp.pass_height),
            _ => {
                self.latch_invalid("set_scissor_rect requires active render pass");
                return;
            }
        };
        if let Err(err) = validate_scissor_rect(rect, pw, ph) {
            self.latch_err(err);
            return;
        }
        if let ActiveMetalPass::Render(ref rp) = self.active_pass {
            rp.encoder.setScissorRect(MTLScissorRect {
                x: rect.x as usize,
                y: rect.y as usize,
                width: rect.width as usize,
                height: rect.height as usize,
            });
        }
    }

    fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        if self.error.is_some() {
            return;
        }
        let is_empty = match validate_draw_ranges(&vertices, &instances) {
            Ok(e) => e,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        let state_res = match self.active_pass {
            ActiveMetalPass::Render(ref rp) => self.validate_render_draw(rp, None),
            _ => Err(GpuError::InvalidDescriptor {
                message: String::from("draw requires active render pass"),
            }),
        };
        if let Err(err) = state_res {
            self.latch_err(err);
            return;
        }
        if is_empty {
            return;
        }
        self.bind_render_resources();
        if let ActiveMetalPass::Render(ref rp) = self.active_pass
            && let Some(ref pipe) = rp.pipeline
        {
            let prim = to_mtl_primitive(pipe.topology);
            // SAFETY: 管线、顶点缓冲与兼容绑定组均已校验并绑定，绘制区间非空且不反转。
            unsafe {
                rp.encoder
                    .drawPrimitives_vertexStart_vertexCount_instanceCount_baseInstance(
                        prim,
                        vertices.start as usize,
                        (vertices.end - vertices.start) as usize,
                        (instances.end - instances.start) as usize,
                        instances.start as usize,
                    );
            }
        }
    }

    fn draw_indexed(&mut self, indices: Range<u32>, base_vertex: i32, instances: Range<u32>) {
        if self.error.is_some() {
            return;
        }
        let is_empty = match validate_draw_ranges(&indices, &instances) {
            Ok(e) => e,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        let validated = match self.active_pass {
            ActiveMetalPass::Render(ref rp) => self.validate_render_draw(rp, Some(&indices)),
            _ => Err(GpuError::InvalidDescriptor {
                message: String::from("draw_indexed requires active render pass"),
            }),
        };
        let (rel_off, count) = match validated {
            Ok(Some(v)) => v,
            Ok(None) => return,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        if is_empty {
            return;
        }
        self.bind_render_resources();
        if let ActiveMetalPass::Render(ref rp) = self.active_pass
            && let (Some(pipe), Some((ib, ib_off, _, fmt))) = (&rp.pipeline, &rp.index_buffer)
        {
            let abs_off = ib_off.saturating_add(rel_off) as usize;
            // SAFETY: 管线、兼容绑定组与索引缓冲均已校验，`abs_off + count * elem_size <= ib.length()` 且按元素对齐。
            unsafe {
                rp.encoder.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset_instanceCount_baseVertex_baseInstance(
                    to_mtl_primitive(pipe.topology),
                    count as usize,
                    to_mtl_index_type(*fmt),
                    ib,
                    abs_off,
                    (instances.end - instances.start) as usize,
                    base_vertex as isize,
                    instances.start as usize,
                );
            }
        }
    }

    fn dispatch(&mut self, workgroups_x: u32, workgroups_y: u32, workgroups_z: u32) {
        if self.error.is_some() {
            return;
        }
        let pipe = match self.active_pass {
            ActiveMetalPass::Compute {
                pipeline: Some(ref p),
                ..
            } => p.clone(),
            _ => {
                self.latch_invalid("dispatch requires active compute pass and compute pipeline");
                return;
            }
        };
        let mut ro_bufs = HashSet::new();
        let mut rw_bufs = HashSet::new();
        for (g, expected_fp) in pipe.group_layout_fingerprints.iter().enumerate() {
            let Some(ref bg) = self.bound_groups[g] else {
                self.latch_invalid(format!("Metal dispatch missing bind group at slot {g}"));
                return;
            };
            if bg.layout_fingerprint != *expected_fp {
                self.latch_invalid(format!(
                    "Metal compute bind group layout mismatch at slot {g}"
                ));
                return;
            }
            ro_bufs.extend(bg.ro_storage_buffers.iter().copied());
            rw_bufs.extend(bg.rw_storage_buffers.iter().copied());
        }
        for b in &rw_bufs {
            if ro_bufs.contains(b) {
                self.latch_invalid(format!(
                    "Metal compute dispatch binds buffer {} as both read-only and read-write storage",
                    b.raw()
                ));
                return;
            }
        }
        if workgroups_x == 0 || workgroups_y == 0 || workgroups_z == 0 {
            return;
        }
        self.bind_compute_resources();
        if let ActiveMetalPass::Compute {
            ref encoder,
            pipeline: Some(ref p),
        } = self.active_pass
        {
            let grid = MTLSize {
                width: workgroups_x as usize,
                height: workgroups_y as usize,
                depth: workgroups_z as usize,
            };
            let tg = MTLSize {
                width: p.workgroup_size[0] as usize,
                height: p.workgroup_size[1] as usize,
                depth: p.workgroup_size[2] as usize,
            };
            encoder.dispatchThreadgroups_threadsPerThreadgroup(grid, tg);
        }
    }

    fn copy_buffer_to_buffer(
        &mut self,
        src: BufferId,
        src_offset: u64,
        dst: BufferId,
        dst_offset: u64,
        size: u64,
    ) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::None) {
            self.latch_invalid("copy_buffer_to_buffer cannot run inside an active pass");
            return;
        }
        let (Some((s_buf, s_size, s_usage)), Some((d_buf, d_size, d_usage)), Some(cb)) = (
            self.device.get_buffer_meta(src),
            self.device.get_buffer_meta(dst),
            self.cmd_buf.as_ref(),
        ) else {
            self.latch_invalid("copy_buffer_to_buffer unknown buffer or command buffer");
            return;
        };
        let is_noop = match validate_copy_buffer_to_buffer(&BufferCopyValidation {
            src,
            src_size: s_size,
            src_usage: s_usage,
            src_offset,
            dst,
            dst_size: d_size,
            dst_usage: d_usage,
            dst_offset,
            size,
        }) {
            Ok(n) => n,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        if is_noop {
            return;
        }
        let Some(blit) = cb.blitCommandEncoder() else {
            self.latch_invalid("blitCommandEncoder returned nil");
            return;
        };
        // SAFETY: 源与目标缓冲非同缓冲、具备拷贝用途、4 字节对齐且范围在界内。
        unsafe {
            blit.copyFromBuffer_sourceOffset_toBuffer_destinationOffset_size(
                &s_buf,
                src_offset as usize,
                &d_buf,
                dst_offset as usize,
                size as usize,
            );
        }
        blit.endEncoding();
    }

    fn copy_texture_to_buffer(
        &mut self,
        src: TextureCopyOrigin,
        dst: BufferId,
        layout: TextureDataLayout,
        extent: Extent3d,
    ) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::None) {
            self.latch_invalid("copy_texture_to_buffer cannot run inside an active pass");
            return;
        }
        let (Some((tex, meta)), Some((buf, buf_size, buf_usage)), Some(cb)) = (
            self.device.get_texture_meta(src.texture),
            self.device.get_buffer_meta(dst),
            self.cmd_buf.as_ref(),
        ) else {
            self.latch_invalid("copy_texture_to_buffer unknown handle");
            return;
        };
        let tr = match validate_copy_texture_to_buffer(
            &meta, buf_usage, buf_size, src, layout, extent,
        ) {
            Ok(Some(v)) => v,
            Ok(None) => return,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        let Some(blit) = cb.blitCommandEncoder() else {
            self.latch_invalid("blitCommandEncoder returned nil");
            return;
        };
        let dst_bpi = if extent.depth_or_array_layers > 1 {
            tr.bytes_per_image
        } else {
            0
        };
        // SAFETY: `validate_copy_texture_to_buffer` 已验证用途、非深度、256B 行对齐、`offset % bpp` 与边界。
        unsafe {
            blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                &tex,
                0,
                src.mip_level as usize,
                MTLOrigin {
                    x: src.origin.x as usize,
                    y: src.origin.y as usize,
                    z: src.origin.z as usize,
                },
                MTLSize {
                    width: extent.width as usize,
                    height: extent.height as usize,
                    depth: extent.depth_or_array_layers as usize,
                },
                &buf,
                tr.start,
                tr.bytes_per_row,
                dst_bpi,
            );
        }
        blit.endEncoding();
    }

    fn copy_texture_region(
        &mut self,
        src: TextureCopyOrigin,
        dst: TextureCopyOrigin,
        extent: Extent3d,
    ) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::None) {
            self.latch_invalid("copy_texture_region cannot run inside an active pass");
            return;
        }
        let (Some((s_tex, s_meta)), Some((d_tex, d_meta)), Some(cb)) = (
            self.device.get_texture_meta(src.texture),
            self.device.get_texture_meta(dst.texture),
            self.cmd_buf.as_ref(),
        ) else {
            self.latch_invalid("copy_texture_region unknown texture");
            return;
        };
        let is_noop = match validate_copy_texture_region(&s_meta, &d_meta, src, dst, extent) {
            Ok(n) => n,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        if is_noop {
            return;
        }
        let Some(blit) = cb.blitCommandEncoder() else {
            self.latch_invalid("blitCommandEncoder returned nil");
            return;
        };
        // SAFETY: `validate_copy_texture_region` 已验证双侧用途、格式/维度一致、非重叠与边界合法。
        unsafe {
            blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                &s_tex,
                0,
                src.mip_level as usize,
                MTLOrigin {
                    x: src.origin.x as usize,
                    y: src.origin.y as usize,
                    z: src.origin.z as usize,
                },
                MTLSize {
                    width: extent.width as usize,
                    height: extent.height as usize,
                    depth: extent.depth_or_array_layers as usize,
                },
                &d_tex,
                0,
                dst.mip_level as usize,
                MTLOrigin {
                    x: dst.origin.x as usize,
                    y: dst.origin.y as usize,
                    z: dst.origin.z as usize,
                },
            );
        }
        blit.endEncoding();
    }

    fn clear_resource(&mut self, view: TextureViewId, color: ClearColor) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::None) {
            self.latch_invalid("clear_resource cannot run inside an active pass");
            return;
        }
        let Some((_, _, meta, _, mip_count)) = self.device.get_texture_view_meta(view) else {
            self.latch_invalid(format!("clear_resource unknown view {}", view.raw()));
            return;
        };
        if mip_count != 1 {
            self.latch_invalid("clear_resource view must target exactly 1 mip level");
            return;
        }
        if meta.dimension != TextureDimension::D2
            || !meta.usage.contains(TextureUsages::RENDER_ATTACHMENT)
        {
            self.latch_invalid("clear_resource target must be 2D texture with RENDER_ATTACHMENT");
            return;
        }
        if meta.format.is_depth() {
            let d = color.r as f32;
            if !d.is_finite() || !(0.0..=1.0).contains(&d) {
                self.latch_invalid("clear_resource depth value must be finite in [0.0, 1.0]");
                return;
            }
            self.begin_render_pass(&RenderPassDescriptor {
                label: Some("clear_depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(DepthStencilAttachment {
                    view,
                    depth_load_op: LoadOp::Clear(d),
                    depth_store_op: StoreOp::Store,
                }),
                opacity_class: TargetOpacityClass::OpaqueScanout,
            });
        } else {
            self.begin_render_pass(&RenderPassDescriptor {
                label: Some("clear_resource"),
                color_attachments: &[ColorAttachment {
                    view,
                    load_op: LoadOp::Clear(color),
                    store_op: StoreOp::Store,
                }],
                depth_stencil_attachment: None,
                opacity_class: TargetOpacityClass::AlphaBearing,
            });
        }
        if matches!(self.active_pass, ActiveMetalPass::Render(_)) {
            self.end_render_pass();
        }
    }

    fn resource_barrier(&mut self, barriers: &[ResourceBarrier]) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::None) {
            self.latch_invalid("resource_barrier cannot run inside an active pass");
            return;
        }
        for b in barriers {
            match b.resource {
                BarrierResource::Texture(tex_id) => {
                    if self.device.get_texture_meta(tex_id).is_none() {
                        self.latch_invalid(format!(
                            "resource_barrier unknown Metal texture {}",
                            tex_id.raw()
                        ));
                        return;
                    }
                }
                BarrierResource::Buffer(buf_id) => {
                    if self.device.get_buffer_meta(buf_id).is_none() {
                        self.latch_invalid(format!(
                            "resource_barrier unknown Metal buffer {}",
                            buf_id.raw()
                        ));
                        return;
                    }
                }
            }
        }
    }

    fn aliasing_barrier(&mut self, barriers: &[AliasingBarrier]) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveMetalPass::None) {
            self.latch_invalid("aliasing_barrier cannot run inside an active pass");
            return;
        }
        for b in barriers {
            if let Some(before_id) = b.before
                && self.device.get_texture_meta(before_id).is_none()
            {
                self.latch_invalid(format!(
                    "aliasing_barrier unknown before Metal texture {}",
                    before_id.raw()
                ));
                return;
            }
            if self.device.get_texture_meta(b.after).is_none() {
                self.latch_invalid(format!(
                    "aliasing_barrier unknown Metal texture {}",
                    b.after.raw()
                ));
                return;
            }
        }
        for b in barriers {
            self.pending_aliasing_init.insert(b.after.raw());
        }
    }
}

pub(crate) fn copy_bytes_to_shared_buffer(
    buf: &ProtocolObject<dyn MTLBuffer>,
    offset: u64,
    data: &[u8],
) -> Result<(), GpuError> {
    if data.is_empty() {
        return Ok(());
    }
    let off = usize::try_from(offset).map_err(|_| GpuError::InvalidDescriptor {
        message: String::from("Metal buffer write offset exceeds usize"),
    })?;
    let end = off
        .checked_add(data.len())
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("Metal buffer write overflow"),
        })?;
    if end > buf.length() {
        return Err(GpuError::InvalidDescriptor {
            message: format!("Metal buffer write {off}..{end} exceeds {}", buf.length()),
        });
    }
    let dst: NonNull<u8> = buf.contents().cast();
    // SAFETY: `buf` 为共享可写内存且 `off..end <= buf.length()`。
    unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), dst.as_ptr().add(off), data.len());
    }
    Ok(())
}
