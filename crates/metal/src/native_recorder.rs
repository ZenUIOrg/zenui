//! Apple Metal 3/4 原生命令录制器与命令缓冲实现（`#[cfg(target_os = "macos")]`）。
//!
//! 关键不变量：
//! - 严守通道锁闭：未结束渲染/计算通道时执行拷贝或提交均锁定 `InvalidDescriptor`；
//! - 为含动态存储数组的管线在 `buffer(30)` 自动绑定设备期 `>= 64 B` 零值 `_mslBufferSizes` 哑缓冲；
//! - 顶点/实例缓冲统一按 `RESERVED_MSL_VERTEX_BUFFER_BASE + slot`（`20..30`）绑定，零槽位冲突。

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
    AliasingBarrier, BindGroupId, BindSlotResource, BufferId, BufferUsages, ClearColor,
    CommandRecorder, ComputePassDescriptor, ComputePipelineId, Extent3d, GpuError, IndexFormat,
    LoadOp, RESERVED_MSL_SIZES_BUFFER_SLOT, RenderPassDescriptor, RenderPipelineId,
    ResourceBarrier, StoreOp, TextureCopyOrigin, TextureDataLayout, ViewportRect,
};

use crate::abi::map_vertex_buffer_slot;
use crate::native::{MetalBindGroup, MetalComputePipeline, MetalDevice, MetalRenderPipeline};
use crate::native_conv::{
    to_mtl_index_type, to_mtl_load_action, to_mtl_primitive, to_mtl_store_action,
    validate_metal_texture_region_copy, validate_metal_texture_to_buffer_copy,
};

enum ActiveMetalPass {
    None,
    Render {
        encoder: Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>,
        pipeline: Option<MetalRenderPipeline>,
        index_buffer: Option<(Retained<ProtocolObject<dyn MTLBuffer>>, u64, IndexFormat)>,
    },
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
    root_constants_len: usize,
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
            ActiveMetalPass::Render { encoder, .. } => encoder.endEncoding(),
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
            root_constants_len: 0,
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

    fn bind_render_resources(&mut self) {
        let ActiveMetalPass::Render {
            ref encoder,
            pipeline: Some(ref pipe),
            ..
        } = self.active_pass
        else {
            return;
        };
        // 若管线含动态存储数组，绑定设备期 `>= 64 B` 零值 `_mslBufferSizes` 哑缓冲至 `buffer(30)`。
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
        if let Some(rc_slot) = pipe.root_constants_slot
            && self.root_constants_len > 0
        {
            let rc_len = self
                .root_constants_len
                .max(pipe.root_constants_bytes as usize);
            let rc_len = rc_len.min(self.root_constants.len());
            let ptr = NonNull::new(self.root_constants.as_ptr() as *mut std::ffi::c_void)
                .expect("root constants ptr non-null");
            // SAFETY: `self.root_constants[..rc_len]` 有效，槽位经槽位规划确认 `< 20`。
            unsafe {
                encoder.setVertexBytes_length_atIndex(ptr, rc_len, rc_slot as usize);
                encoder.setFragmentBytes_length_atIndex(ptr, rc_len, rc_slot as usize);
            }
        }
        let mut missing_err: Option<String> = None;
        for (group_idx, bg_opt) in self.bound_groups.iter().enumerate() {
            let Some(bg) = bg_opt else {
                continue;
            };
            let dyn_offs = &self.bound_dyn_offsets[group_idx];
            let mut dyn_cursor = 0usize;
            for entry in &bg.entries {
                let key = (group_idx as u32, entry.binding);
                match &entry.resource {
                    BindSlotResource::Buffer { buffer, offset, .. } => {
                        let extra = if entry.is_dynamic_uniform {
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
                        let Some(mtl_buf) = self.device.get_buffer(*buffer) else {
                            missing_err =
                                Some(format!("destroyed buffer {} bound in draw", buffer.raw()));
                            break;
                        };
                        let Some(total_off_u64) = offset.checked_add(extra) else {
                            missing_err =
                                Some(String::from("Metal buffer dynamic offset overflow"));
                            break;
                        };
                        if total_off_u64 as usize >= mtl_buf.length() {
                            missing_err = Some(format!(
                                "Metal buffer offset {total_off_u64} >= length {}",
                                mtl_buf.length()
                            ));
                            break;
                        }
                        // SAFETY: 缓冲在命令编码期间有效，偏移 `< mtl_buf.length()` 且槽位 `< 20`。
                        unsafe {
                            encoder.setVertexBuffer_offset_atIndex(
                                Some(&mtl_buf),
                                total_off_u64 as usize,
                                slot as usize,
                            );
                            encoder.setFragmentBuffer_offset_atIndex(
                                Some(&mtl_buf),
                                total_off_u64 as usize,
                                slot as usize,
                            );
                        }
                    }
                    BindSlotResource::TextureView(view_id) => {
                        let Some(slot) = pipe
                            .slot_plan
                            .texture_slots
                            .iter()
                            .find_map(|&(k, s)| (k == key).then_some(s))
                        else {
                            continue;
                        };
                        let Some(tex) = self.device.get_texture_for_view(*view_id) else {
                            missing_err = Some(format!(
                                "destroyed texture view {} bound in draw",
                                view_id.raw()
                            ));
                            break;
                        };
                        // SAFETY: 纹理句柄存活，槽位无冲突。
                        unsafe {
                            encoder.setVertexTexture_atIndex(Some(&tex), slot as usize);
                            encoder.setFragmentTexture_atIndex(Some(&tex), slot as usize);
                        }
                    }
                    BindSlotResource::Sampler(samp_id) => {
                        let Some(slot) = pipe
                            .slot_plan
                            .sampler_slots
                            .iter()
                            .find_map(|&(k, s)| (k == key).then_some(s))
                        else {
                            continue;
                        };
                        let Some(samp) = self.device.get_sampler(*samp_id) else {
                            missing_err =
                                Some(format!("destroyed sampler {} bound in draw", samp_id.raw()));
                            break;
                        };
                        // SAFETY: 采样器句柄存活，槽位无冲突。
                        unsafe {
                            encoder.setVertexSamplerState_atIndex(Some(&samp), slot as usize);
                            encoder.setFragmentSamplerState_atIndex(Some(&samp), slot as usize);
                        }
                    }
                }
            }
            if missing_err.is_some() {
                break;
            }
        }
        if let Some(msg) = missing_err {
            self.latch_invalid(msg);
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
        if let Some(rc_slot) = pipe.root_constants_slot
            && self.root_constants_len > 0
        {
            let rc_len = self
                .root_constants_len
                .max(pipe.root_constants_bytes as usize)
                .min(self.root_constants.len());
            let ptr = NonNull::new(self.root_constants.as_ptr() as *mut std::ffi::c_void)
                .expect("root constants ptr non-null");
            // SAFETY: `self.root_constants[..rc_len]` 有效，槽位 `< 20`。
            unsafe {
                encoder.setBytes_length_atIndex(ptr, rc_len, rc_slot as usize);
            }
        }
        let mut missing_err: Option<String> = None;
        for (group_idx, bg_opt) in self.bound_groups.iter().enumerate() {
            let Some(bg) = bg_opt else {
                continue;
            };
            let dyn_offs = &self.bound_dyn_offsets[group_idx];
            let mut dyn_cursor = 0usize;
            for entry in &bg.entries {
                let key = (group_idx as u32, entry.binding);
                match &entry.resource {
                    BindSlotResource::Buffer { buffer, offset, .. } => {
                        let extra = if entry.is_dynamic_uniform {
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
                        let Some(mtl_buf) = self.device.get_buffer(*buffer) else {
                            missing_err = Some(format!(
                                "destroyed buffer {} bound in dispatch",
                                buffer.raw()
                            ));
                            break;
                        };
                        let Some(total_off_u64) = offset.checked_add(extra) else {
                            missing_err = Some(String::from("Metal compute offset overflow"));
                            break;
                        };
                        if total_off_u64 as usize >= mtl_buf.length() {
                            missing_err = Some(format!(
                                "Metal compute buffer offset {total_off_u64} >= length {}",
                                mtl_buf.length()
                            ));
                            break;
                        }
                        // SAFETY: 缓冲存活且偏移在界内，槽位 `< 20`。
                        unsafe {
                            encoder.setBuffer_offset_atIndex(
                                Some(&mtl_buf),
                                total_off_u64 as usize,
                                slot as usize,
                            );
                        }
                    }
                    BindSlotResource::TextureView(view_id) => {
                        let Some(slot) = pipe
                            .slot_plan
                            .texture_slots
                            .iter()
                            .find_map(|&(k, s)| (k == key).then_some(s))
                        else {
                            continue;
                        };
                        let Some(tex) = self.device.get_texture_for_view(*view_id) else {
                            missing_err = Some(format!(
                                "destroyed texture view {} bound in dispatch",
                                view_id.raw()
                            ));
                            break;
                        };
                        // SAFETY: 纹理存活。
                        unsafe {
                            encoder.setTexture_atIndex(Some(&tex), slot as usize);
                        }
                    }
                    BindSlotResource::Sampler(samp_id) => {
                        let Some(slot) = pipe
                            .slot_plan
                            .sampler_slots
                            .iter()
                            .find_map(|&(k, s)| (k == key).then_some(s))
                        else {
                            continue;
                        };
                        let Some(samp) = self.device.get_sampler(*samp_id) else {
                            missing_err = Some(format!(
                                "destroyed sampler {} bound in dispatch",
                                samp_id.raw()
                            ));
                            break;
                        };
                        // SAFETY: 采样器存活。
                        unsafe {
                            encoder.setSamplerState_atIndex(Some(&samp), slot as usize);
                        }
                    }
                }
            }
            if missing_err.is_some() {
                break;
            }
        }
        if let Some(msg) = missing_err {
            self.latch_invalid(msg);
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
        let Some(ref cb) = self.cmd_buf else {
            return;
        };
        if desc.color_attachments.len() > 8 {
            self.latch_invalid(format!(
                "Metal render pass color attachment count {} > 8",
                desc.color_attachments.len()
            ));
            return;
        }
        let rp = MTLRenderPassDescriptor::new();
        for (i, att) in desc.color_attachments.iter().enumerate() {
            let Some(tex) = self.device.get_texture_for_view(att.view) else {
                self.latch_invalid(format!("unknown color attachment view {}", att.view.raw()));
                return;
            };
            // SAFETY: 索引 `i < color_attachments.len()` 在 Metal 颜色附件数组合法范围内。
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
        if let Some(ds) = desc.depth_stencil_attachment {
            let Some(tex) = self.device.get_texture_for_view(ds.view) else {
                self.latch_invalid(format!("unknown depth attachment view {}", ds.view.raw()));
                return;
            };
            let da = rp.depthAttachment();
            da.setTexture(Some(&tex));
            da.setLoadAction(to_mtl_load_action(ds.depth_load_op));
            da.setStoreAction(to_mtl_store_action(ds.depth_store_op));
            if let LoadOp::Clear(depth) = ds.depth_load_op {
                da.setClearDepth(f64::from(depth));
            }
        }
        let Some(encoder) = cb.renderCommandEncoderWithDescriptor(&rp) else {
            self.latch_invalid("MTLCommandBuffer::renderCommandEncoderWithDescriptor returned nil");
            return;
        };
        self.root_constants = [0u8; 128];
        self.root_constants_len = 0;
        self.bound_groups = std::array::from_fn(|_| None);
        for v in &mut self.bound_dyn_offsets {
            v.clear();
        }
        self.active_pass = ActiveMetalPass::Render {
            encoder,
            pipeline: None,
            index_buffer: None,
        };
    }

    fn end_render_pass(&mut self) {
        if let ActiveMetalPass::Render { encoder, .. } =
            std::mem::replace(&mut self.active_pass, ActiveMetalPass::None)
        {
            encoder.endEncoding();
        } else {
            self.latch_invalid("end_render_pass called without active render pass");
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
        self.root_constants_len = 0;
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
        if let ActiveMetalPass::Compute { encoder, .. } =
            std::mem::replace(&mut self.active_pass, ActiveMetalPass::None)
        {
            encoder.endEncoding();
        } else {
            self.latch_invalid("end_compute_pass called without active compute pass");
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
        if let ActiveMetalPass::Render {
            ref encoder,
            pipeline: ref mut slot,
            ..
        } = self.active_pass
        {
            encoder.setRenderPipelineState(&pipe.pso);
            if let Some(ref ds) = pipe.depth_stencil {
                encoder.setDepthStencilState(Some(ds));
            } else if let Some(def_ds) = self.device.default_depth_stencil() {
                encoder.setDepthStencilState(Some(def_ds));
            }
            *slot = Some(pipe);
        } else {
            self.latch_invalid("set_render_pipeline requires active render pass");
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
        if dynamic_offsets.len() != bg.dynamic_offset_count {
            self.latch_invalid(format!(
                "Metal dynamic offset count {} != expected {}",
                dynamic_offsets.len(),
                bg.dynamic_offset_count
            ));
            return;
        }
        self.bound_groups[group as usize] = Some(bg);
        self.bound_dyn_offsets[group as usize].clear();
        self.bound_dyn_offsets[group as usize].extend_from_slice(dynamic_offsets);
    }

    fn set_root_constants(&mut self, offset_bytes: u32, data: &[u8]) {
        if self.error.is_some() || data.is_empty() {
            return;
        }
        if matches!(self.active_pass, ActiveMetalPass::None) {
            self.latch_invalid("set_root_constants requires active render or compute pass");
            return;
        }
        if !offset_bytes.is_multiple_of(4) || !data.len().is_multiple_of(4) {
            self.latch_invalid("Metal root constants offset and length must be 4-byte aligned");
            return;
        }
        let start = offset_bytes as usize;
        let Some(end) = start.checked_add(data.len()) else {
            self.latch_invalid("root constants offset overflow");
            return;
        };
        if end > self.root_constants.len() {
            self.latch_invalid("root constants exceed 128 B ceiling");
            return;
        }
        self.root_constants[start..end].copy_from_slice(data);
        self.root_constants_len = self.root_constants_len.max(end);
    }

    fn set_vertex_buffer(&mut self, slot: u32, buffer: BufferId, offset: u64, size: Option<u64>) {
        let mtl_slot = match map_vertex_buffer_slot(slot) {
            Ok(s) => s,
            Err(err) => {
                if self.error.is_none() {
                    self.error = Some(err);
                }
                return;
            }
        };
        let Some((buf, buf_size, buf_usage)) = self.device.get_buffer_meta(buffer) else {
            self.latch_invalid(format!("unknown vertex buffer {}", buffer.raw()));
            return;
        };
        if !buf_usage.contains(BufferUsages::VERTEX)
            || offset >= buf_size
            || size.is_some_and(|s| s == 0 || offset.checked_add(s).is_none_or(|e| e > buf_size))
        {
            self.latch_invalid(format!(
                "invalid Metal vertex buffer {} binding at offset {offset}",
                buffer.raw()
            ));
            return;
        }
        if let ActiveMetalPass::Render { ref encoder, .. } = self.active_pass {
            // SAFETY: 顶点缓冲存活，`mtl_slot` 已由 `map_vertex_buffer_slot` 限制在 `20..30`，偏移 `< buf_size`。
            unsafe {
                encoder.setVertexBuffer_offset_atIndex(
                    Some(&buf),
                    offset as usize,
                    mtl_slot as usize,
                );
            }
        } else {
            self.latch_invalid("set_vertex_buffer requires active render pass");
        }
    }

    fn set_index_buffer(
        &mut self,
        buffer: BufferId,
        format: IndexFormat,
        offset: u64,
        size: Option<u64>,
    ) {
        let Some((buf, buf_size, buf_usage)) = self.device.get_buffer_meta(buffer) else {
            self.latch_invalid(format!("unknown index buffer {}", buffer.raw()));
            return;
        };
        if !buf_usage.contains(BufferUsages::INDEX)
            || offset >= buf_size
            || size.is_some_and(|s| s == 0 || offset.checked_add(s).is_none_or(|e| e > buf_size))
        {
            self.latch_invalid(format!(
                "invalid Metal index buffer {} binding at offset {offset}",
                buffer.raw()
            ));
            return;
        }
        if let ActiveMetalPass::Render {
            ref mut index_buffer,
            ..
        } = self.active_pass
        {
            *index_buffer = Some((buf, offset, format));
        } else {
            self.latch_invalid("set_index_buffer requires active render pass");
        }
    }

    fn set_viewport(&mut self, viewport: ViewportRect) {
        if let ActiveMetalPass::Render { ref encoder, .. } = self.active_pass {
            encoder.setViewport(MTLViewport {
                originX: f64::from(viewport.x),
                originY: f64::from(viewport.y),
                width: f64::from(viewport.width),
                height: f64::from(viewport.height),
                znear: f64::from(viewport.min_depth),
                zfar: f64::from(viewport.max_depth),
            });
        } else {
            self.latch_invalid("set_viewport requires active render pass");
        }
    }

    fn set_scissor_rect(&mut self, rect: zenui_gpu::RectU32) {
        if let ActiveMetalPass::Render { ref encoder, .. } = self.active_pass {
            encoder.setScissorRect(MTLScissorRect {
                x: rect.x as usize,
                y: rect.y as usize,
                width: rect.width as usize,
                height: rect.height as usize,
            });
        } else {
            self.latch_invalid("set_scissor_rect requires active render pass");
        }
    }

    fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        if self.error.is_some() || vertices.is_empty() || instances.is_empty() {
            return;
        }
        self.bind_render_resources();
        if self.error.is_some() {
            return;
        }
        if let ActiveMetalPass::Render {
            ref encoder,
            pipeline: Some(ref pipe),
            ..
        } = self.active_pass
        {
            let prim = to_mtl_primitive(pipe.topology);
            // SAFETY: 管线与绑定资源均已完成设置，绘制区间非空。
            unsafe {
                encoder.drawPrimitives_vertexStart_vertexCount_instanceCount_baseInstance(
                    prim,
                    vertices.start as usize,
                    (vertices.end - vertices.start) as usize,
                    (instances.end - instances.start) as usize,
                    instances.start as usize,
                );
            }
        } else {
            self.latch_invalid("draw requires active render pass and pipeline");
        }
    }

    fn draw_indexed(&mut self, indices: Range<u32>, base_vertex: i32, instances: Range<u32>) {
        if self.error.is_some() || indices.is_empty() || instances.is_empty() {
            return;
        }
        self.bind_render_resources();
        if self.error.is_some() {
            return;
        }
        let mut draw_err: Option<String> = None;
        if let ActiveMetalPass::Render {
            ref encoder,
            pipeline: Some(ref pipe),
            index_buffer: Some((ref ib, ib_off, fmt)),
        } = self.active_pass
        {
            let elem_bytes = match fmt {
                IndexFormat::Uint16 => 2u64,
                IndexFormat::Uint32 => 4u64,
            };
            let count = u64::from(indices.end - indices.start);
            let byte_off = u64::from(indices.start)
                .checked_mul(elem_bytes)
                .and_then(|v| ib_off.checked_add(v));
            let byte_end = byte_off.and_then(|o| {
                count
                    .checked_mul(elem_bytes)
                    .and_then(|len| o.checked_add(len))
            });
            match (byte_off, byte_end) {
                (Some(off), Some(end)) if end as usize <= ib.length() => {
                    // SAFETY: 索引缓冲与当前渲染管线有效，且 `off..end <= ib.length()` 已校验。
                    unsafe {
                        encoder.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset_instanceCount_baseVertex_baseInstance(
                            to_mtl_primitive(pipe.topology),
                            count as usize,
                            to_mtl_index_type(fmt),
                            ib,
                            off as usize,
                            (instances.end - instances.start) as usize,
                            base_vertex as isize,
                            instances.start as usize,
                        );
                    }
                }
                _ => {
                    draw_err = Some(String::from(
                        "Metal draw_indexed index range exceeds index buffer length",
                    ));
                }
            }
        } else {
            draw_err = Some(String::from(
                "draw_indexed requires active render pass, pipeline, and index buffer",
            ));
        }
        if let Some(msg) = draw_err {
            self.latch_invalid(msg);
        }
    }

    fn dispatch(&mut self, workgroups_x: u32, workgroups_y: u32, workgroups_z: u32) {
        if self.error.is_some() || workgroups_x == 0 || workgroups_y == 0 || workgroups_z == 0 {
            return;
        }
        self.bind_compute_resources();
        if self.error.is_some() {
            return;
        }
        if let ActiveMetalPass::Compute {
            ref encoder,
            pipeline: Some(ref pipe),
        } = self.active_pass
        {
            let tg_w = pipe.workgroup_size[0].max(1) as usize;
            let tg_h = pipe.workgroup_size[1].max(1) as usize;
            let tg_d = pipe.workgroup_size[2].max(1) as usize;
            encoder.dispatchThreadgroups_threadsPerThreadgroup(
                MTLSize {
                    width: workgroups_x as usize,
                    height: workgroups_y as usize,
                    depth: workgroups_z as usize,
                },
                MTLSize {
                    width: tg_w,
                    height: tg_h,
                    depth: tg_d,
                },
            );
        } else {
            self.latch_invalid("dispatch requires active compute pass and compute pipeline");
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
        if self.error.is_some() || size == 0 {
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
        if !s_usage.contains(BufferUsages::COPY_SRC)
            || !d_usage.contains(BufferUsages::COPY_DST)
            || src_offset.checked_add(size).is_none_or(|e| e > s_size)
            || dst_offset.checked_add(size).is_none_or(|e| e > d_size)
        {
            self.latch_invalid("copy_buffer_to_buffer usage or range invalid");
            return;
        }
        let Some(blit) = cb.blitCommandEncoder() else {
            self.latch_invalid("blitCommandEncoder returned nil");
            return;
        };
        // SAFETY: 源/目标缓冲有效且由设备表保活至命令提交完成。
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
        let (bpr, bpi, dst_off) = match validate_metal_texture_to_buffer_copy(
            &meta, buf_usage, buf_size, src, layout, extent,
        ) {
            Ok(v) => v,
            Err(err) => {
                if self.error.is_none() {
                    self.error = Some(err);
                }
                return;
            }
        };
        let Some(blit) = cb.blitCommandEncoder() else {
            self.latch_invalid("blitCommandEncoder returned nil");
            return;
        };
        // SAFETY: `validate_metal_texture_to_buffer_copy` 已验证源纹理、目标缓冲用途、非深度、mip、区域与总字节界限。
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
                dst_off,
                bpr,
                bpi,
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
        if let Err(err) = validate_metal_texture_region_copy(&s_meta, &d_meta, src, dst, extent) {
            if self.error.is_none() {
                self.error = Some(err);
            }
            return;
        }
        let Some(blit) = cb.blitCommandEncoder() else {
            self.latch_invalid("blitCommandEncoder returned nil");
            return;
        };
        // SAFETY: `validate_metal_texture_region_copy` 已验证双侧用途、格式一致、mip 与区域不越界。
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

    fn clear_resource(&mut self, view: zenui_gpu::TextureViewId, color: ClearColor) {
        if self.error.is_some() {
            return;
        }
        self.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui metal clear"),
            color_attachments: &[zenui_gpu::ColorAttachment {
                view,
                load_op: LoadOp::Clear(color),
                store_op: StoreOp::Store,
            }],
            depth_stencil_attachment: None,
            opacity_class: zenui_gpu::TargetOpacityClass::AlphaBearing,
        });
        if matches!(self.active_pass, ActiveMetalPass::Render { .. }) {
            self.end_render_pass();
        }
    }

    fn resource_barrier(&mut self, _barriers: &[ResourceBarrier]) {
        // Metal 托管资源追踪与编码器级自动同步；保留显式契约空操作。
    }

    fn aliasing_barrier(&mut self, _barriers: &[AliasingBarrier]) {
        // Metal 堆别名由设备瞬态池与首次使用 Clear/Discard 契约护航。
    }
}

pub(crate) fn copy_bytes_to_shared_buffer(
    buf: &ProtocolObject<dyn MTLBuffer>,
    offset: u64,
    data: &[u8],
) -> Result<(), GpuError> {
    let end = offset
        .checked_add(data.len() as u64)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("Metal buffer write offset overflow"),
        })?;
    if end as usize > buf.length() {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "Metal buffer write {offset}..{end} exceeds {}",
                buf.length()
            ),
        });
    }
    if data.is_empty() {
        return Ok(());
    }
    let base: NonNull<u8> = buf.contents().cast();
    // SAFETY: `buf` 为 `StorageModeShared`，`offset..end` 已校验在 `buf.length()` 内。
    unsafe {
        std::ptr::copy_nonoverlapping(
            data.as_ptr(),
            base.as_ptr().add(offset as usize),
            data.len(),
        );
    }
    Ok(())
}
