//! 过渡 `wgpu` 后端的命令录制器（[`WgpuCommandRecorder`]、[`WgpuBorrowedRecorder`] 与 [`WgpuCommandBuffer`]）。
//!
//! 两者共享同一份无 `unsafe` 扁平通道暂存缓冲 [`PassBuffer`]：在录制期即急切解析并克隆底层
//! `Arc` 计数 `wgpu` 句柄（保证录制后即便宿主销毁句柄表槽位也不会触发悬空或跨锁持有），并在
//! `end_render_pass` / `end_compute_pass` 时一次性回放至 `wgpu::CommandEncoder`（桥接 `vello_gpu` 前须确保无未闭合通道）。
//! 除防御 `wgpu` 客户端侧 Rust panic（空/越界缓冲切片、倒序绘制区间、`NaN` 视口、跨维度纹理拷贝、
//! 根常量对齐/上限与零上限管线空写入）与严格通道作用域纪律外，全部 WebGPU 规则统一交由 `wgpu-core`
//! 通过线程局部错误作用域（`with_error_scope`）单源校验并锁存为 [`GpuError`]：自有录制器在
//! `finish` -> `submit` 阶段捕获并诚实返回全部录制期与 `wgpu-core` 延迟通道/拷贝校验错误；
//! 借用录制器在 `finish_borrowed` 返回录制期与即时错误，延迟通道/拷贝校验由外部调用方经
//! [`WgpuDevice::finish_raw_encoder`] / [`WgpuDevice::finish_and_submit_encoder`] 捕获。

use std::ops::Range;

use zenui_gpu::{
    AliasingBarrier, BindGroupId, BufferId, ClearColor, ColorAttachment, CommandRecorder,
    ComputePassDescriptor, ComputePipelineId, Extent3d, GpuError, IndexFormat, LoadOp, RectU32,
    RenderPassDescriptor, RenderPipelineId, ResourceBarrier, StoreOp, TargetOpacityClass,
    TextureCopyOrigin, TextureDataLayout, TextureViewId, ViewportRect,
};

use super::wgpu_backend::WgpuDevice;
use super::wgpu_conv::to_wgpu_origin;

/// [`zenui_gpu::RenderDevice::finish_recorder`] 产出的已结束命令缓冲（可携带录制期或 `finish` 校验锁存的错误）。
pub struct WgpuCommandBuffer(pub(super) Result<wgpu::CommandBuffer, GpuError>);

/// 过渡期内部桥接：`wgpu` 命令录制器在无未闭合通道的前提下可借出底层 `wgpu::CommandEncoder` 供 `vello_gpu` 录制。
pub(crate) trait WgpuVelloBridge: CommandRecorder {
    fn raw_encoder_mut(&mut self) -> &mut wgpu::CommandEncoder;
}

/// 持有自有 `wgpu::CommandEncoder` 的 [`CommandRecorder`] 实现。
pub struct WgpuCommandRecorder {
    pub(super) device: WgpuDevice,
    pub(super) encoder: wgpu::CommandEncoder,
    pub(super) pass_buf: PassBuffer,
}

impl WgpuCommandRecorder {
    pub(super) fn finish(mut self) -> WgpuCommandBuffer {
        let _ = self.pass_buf.require_no_active_pass("finish_recorder");
        if let Some(error) = self.pass_buf.take_error() {
            return WgpuCommandBuffer(Err(error));
        }
        WgpuCommandBuffer(self.device.with_error_scope(|| self.encoder.finish()))
    }
}

impl WgpuVelloBridge for WgpuCommandRecorder {
    fn raw_encoder_mut(&mut self) -> &mut wgpu::CommandEncoder {
        let _ = self.pass_buf.require_no_active_pass("raw_encoder_mut");
        &mut self.encoder
    }
}

/// 借用外部 `&mut wgpu::CommandEncoder` 的 [`CommandRecorder`] 实现（承接现有公开 API）。
pub(crate) struct WgpuBorrowedRecorder<'a> {
    pub(super) device: WgpuDevice,
    pub(super) encoder: &'a mut wgpu::CommandEncoder,
    pub(super) pass_buf: PassBuffer,
}

impl WgpuBorrowedRecorder<'_> {
    /// 校验已无未闭合通道并取出录制期/即时错误，供借用录制入口诚实上报；
    /// `wgpu-core` 延迟至 `encoder.finish()` 的通道/拷贝校验由调用方通过
    /// [`WgpuDevice::finish_raw_encoder`] / [`WgpuDevice::finish_and_submit_encoder`] 捕获。
    pub(crate) fn finish_borrowed(mut self) -> Result<(), GpuError> {
        let _ = self.pass_buf.require_no_active_pass("finish_borrowed");
        if let Some(error) = self.pass_buf.take_error() {
            return Err(error);
        }
        Ok(())
    }
}

impl WgpuVelloBridge for WgpuBorrowedRecorder<'_> {
    fn raw_encoder_mut(&mut self) -> &mut wgpu::CommandEncoder {
        let _ = self.pass_buf.require_no_active_pass("raw_encoder_mut");
        self.encoder
    }
}

impl Drop for WgpuBorrowedRecorder<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            debug_assert!(
                self.pass_buf.active.is_none(),
                "borrowed GPU command recording dropped with an unclosed pass"
            );
            debug_assert!(
                self.pass_buf.error.is_none(),
                "borrowed GPU command recording encountered error: {:?}",
                self.pass_buf.error
            );
        }
    }
}

#[derive(Default)]
pub(super) struct PassBuffer {
    active: Option<ActivePass>,
    ops: Vec<PassOp>,
    dynamic_offsets: Vec<u32>,
    root_constant_bytes: Vec<u8>,
    error: Option<GpuError>,
}

struct RecordedColorAttachment {
    view: wgpu::TextureView,
    load_op: LoadOp<ClearColor>,
    store_op: StoreOp,
}

struct RecordedDepthAttachment {
    view: wgpu::TextureView,
    depth_load_op: LoadOp<f32>,
    depth_store_op: StoreOp,
}

enum ActivePass {
    Render {
        label: Option<String>,
        /// 与输入附件数组严格等长；缺失视图保留 `None` 占位以绝不偏移后续 MRT `@location(n)` 槽位。
        color_attachments: Vec<Option<RecordedColorAttachment>>,
        depth_stencil: Option<RecordedDepthAttachment>,
        bound_root_constants_bytes: Option<u32>,
        invalid: bool,
    },
    Compute {
        label: Option<String>,
        bound_root_constants_bytes: Option<u32>,
        invalid: bool,
    },
}

enum PassOp {
    SetPipeline(wgpu::RenderPipeline),
    SetComputePipeline(wgpu::ComputePipeline),
    SetBindSlots {
        group: u32,
        bind_group: wgpu::BindGroup,
        offsets_range: Range<usize>,
    },
    SetVertexBuffer {
        slot: u32,
        buffer: wgpu::Buffer,
        range: Range<u64>,
    },
    SetIndexBuffer {
        buffer: wgpu::Buffer,
        format: IndexFormat,
        range: Range<u64>,
    },
    SetRootConstants {
        offset_bytes: u32,
        bytes_range: Range<usize>,
    },
    SetScissorRect(RectU32),
    SetViewport(ViewportRect),
    Draw {
        vertices: Range<u32>,
        instances: Range<u32>,
    },
    DrawIndexed {
        indices: Range<u32>,
        base_vertex: i32,
        instances: Range<u32>,
    },
    Dispatch(u32, u32, u32),
}

impl PassBuffer {
    pub(super) fn with_error(error: Option<GpuError>) -> Self {
        Self {
            error,
            ..Self::default()
        }
    }

    fn has_error(&self) -> bool {
        self.error.is_some()
    }

    fn clear_scratch(&mut self) {
        self.ops.clear();
        self.dynamic_offsets.clear();
        self.root_constant_bytes.clear();
    }

    fn latch_error(&mut self, error: GpuError) {
        if self.error.is_none() {
            self.error = Some(error);
        }
        if let Some(active) = self.active.as_mut() {
            match active {
                ActivePass::Render { invalid, .. } | ActivePass::Compute { invalid, .. } => {
                    *invalid = true;
                }
            }
        }
    }

    fn latch_invalid(&mut self, message: impl Into<String>) {
        self.latch_error(GpuError::InvalidDescriptor {
            message: message.into(),
        });
    }

    fn take_error(&mut self) -> Option<GpuError> {
        self.error.take()
    }

    fn require_no_active_pass(&mut self, op: &str) -> bool {
        if self.active.is_some() {
            self.latch_invalid(format!(
                "{op} cannot be called while a pass is still active"
            ));
            self.active = None;
            self.clear_scratch();
            return false;
        }
        !self.has_error()
    }

    fn require_render_pass(&mut self, op: &str) -> bool {
        match self.active {
            Some(ActivePass::Render { invalid, .. }) => !invalid && self.error.is_none(),
            _ => {
                self.latch_invalid(format!("{op} requires an active render pass"));
                false
            }
        }
    }

    fn require_compute_pass(&mut self, op: &str) -> bool {
        match self.active {
            Some(ActivePass::Compute { invalid, .. }) => !invalid && self.error.is_none(),
            _ => {
                self.latch_invalid(format!("{op} requires an active compute pass"));
                false
            }
        }
    }

    fn require_any_pass(&mut self, op: &str) -> bool {
        match self.active {
            Some(ActivePass::Render { invalid, .. } | ActivePass::Compute { invalid, .. }) => {
                !invalid && self.error.is_none()
            }
            None => {
                self.latch_invalid(format!("{op} requires an active render or compute pass"));
                false
            }
        }
    }

    fn set_bound_root_constants_bytes(&mut self, bytes: u32) {
        if let Some(active) = self.active.as_mut() {
            match active {
                ActivePass::Render {
                    bound_root_constants_bytes,
                    ..
                }
                | ActivePass::Compute {
                    bound_root_constants_bytes,
                    ..
                } => {
                    *bound_root_constants_bytes = Some(bytes);
                }
            }
        }
    }

    fn bound_root_constants_bytes(&self) -> Option<u32> {
        match self.active.as_ref()? {
            ActivePass::Render {
                bound_root_constants_bytes,
                ..
            }
            | ActivePass::Compute {
                bound_root_constants_bytes,
                ..
            } => *bound_root_constants_bytes,
        }
    }

    fn begin_render_pass(&mut self, device: &WgpuDevice, desc: &RenderPassDescriptor<'_>) {
        if !self.require_no_active_pass("begin_render_pass") {
            return;
        }
        self.clear_scratch();
        let mut color_attachments = Vec::with_capacity(desc.color_attachments.len());
        let mut missing_msg: Option<String> = None;
        let depth_stencil = device.with_tables_read(|tables| {
            for att in desc.color_attachments {
                if let Some(view) = tables.texture_views.get(&att.view.raw()) {
                    color_attachments.push(Some(RecordedColorAttachment {
                        view: view.clone(),
                        load_op: att.load_op,
                        store_op: att.store_op,
                    }));
                } else {
                    color_attachments.push(None);
                    if missing_msg.is_none() {
                        missing_msg = Some(format!(
                            "render pass referenced unknown color texture view id {}",
                            att.view.raw()
                        ));
                    }
                }
            }
            desc.depth_stencil_attachment.and_then(|ds| {
                if let Some(view) = tables.texture_views.get(&ds.view.raw()) {
                    Some(RecordedDepthAttachment {
                        view: view.clone(),
                        depth_load_op: ds.depth_load_op,
                        depth_store_op: ds.depth_store_op,
                    })
                } else {
                    if missing_msg.is_none() {
                        missing_msg = Some(format!(
                            "render pass referenced unknown depth texture view id {}",
                            ds.view.raw()
                        ));
                    }
                    None
                }
            })
        });
        let has_valid_target =
            color_attachments.iter().any(Option::is_some) || depth_stencil.is_some();
        let invalid = missing_msg.is_some() || !has_valid_target;
        self.active = Some(ActivePass::Render {
            label: desc.label.map(str::to_owned),
            color_attachments,
            depth_stencil,
            bound_root_constants_bytes: None,
            invalid,
        });
        if let Some(msg) = missing_msg {
            self.latch_invalid(msg);
        } else if !has_valid_target {
            self.latch_invalid("render pass has neither color nor depth attachments");
        }
    }

    fn end_render_pass(&mut self, device: &WgpuDevice, encoder: &mut wgpu::CommandEncoder) {
        if !matches!(self.active, Some(ActivePass::Render { .. })) {
            self.latch_invalid("end_render_pass called without an active render pass");
            self.active = None;
            self.clear_scratch();
            return;
        }
        self.flush_if_open(device, encoder);
    }

    fn begin_compute_pass(&mut self, desc: &ComputePassDescriptor<'_>) {
        if !self.require_no_active_pass("begin_compute_pass") {
            return;
        }
        self.clear_scratch();
        self.active = Some(ActivePass::Compute {
            label: desc.label.map(str::to_owned),
            bound_root_constants_bytes: None,
            invalid: false,
        });
    }

    fn end_compute_pass(&mut self, device: &WgpuDevice, encoder: &mut wgpu::CommandEncoder) {
        if !matches!(self.active, Some(ActivePass::Compute { .. })) {
            self.latch_invalid("end_compute_pass called without an active compute pass");
            self.active = None;
            self.clear_scratch();
            return;
        }
        self.flush_if_open(device, encoder);
    }

    fn flush_if_open(&mut self, device: &WgpuDevice, encoder: &mut wgpu::CommandEncoder) {
        let Some(active) = self.active.take() else {
            return;
        };
        match active {
            ActivePass::Render {
                label,
                color_attachments,
                depth_stencil,
                invalid,
                ..
            } => {
                if invalid || self.error.is_some() {
                    self.clear_scratch();
                    return;
                }
                let ops = &self.ops;
                let dynamic_offsets = &self.dynamic_offsets;
                let root_constant_bytes = &self.root_constant_bytes;
                let res = device.with_error_scope(|| {
                    let mut wgpu_colors = Vec::with_capacity(color_attachments.len());
                    for slot in &color_attachments {
                        match slot {
                            Some(att) => {
                                let load = match att.load_op {
                                    LoadOp::Load => wgpu::LoadOp::Load,
                                    LoadOp::Clear(c) => wgpu::LoadOp::Clear(wgpu::Color {
                                        r: c.r,
                                        g: c.g,
                                        b: c.b,
                                        a: c.a,
                                    }),
                                    // `wgpu` 30 的 `LoadOp::DontCare` 需要 `unsafe` 构造；在 `#![forbid(unsafe_code)]` 下以透明清屏替代。
                                    LoadOp::DontCare => {
                                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                                    }
                                };
                                let store = match att.store_op {
                                    StoreOp::Store => wgpu::StoreOp::Store,
                                    StoreOp::Discard => wgpu::StoreOp::Discard,
                                };
                                wgpu_colors.push(Some(wgpu::RenderPassColorAttachment {
                                    view: &att.view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations { load, store },
                                }));
                            }
                            None => wgpu_colors.push(None),
                        }
                    }
                    let wgpu_depth = depth_stencil.as_ref().map(|ds| {
                        let load = match ds.depth_load_op {
                            LoadOp::Load => wgpu::LoadOp::Load,
                            LoadOp::Clear(v) => wgpu::LoadOp::Clear(v),
                            // 在 `#![forbid(unsafe_code)]` 下以默认远平面清屏替代 `DontCare`。
                            LoadOp::DontCare => wgpu::LoadOp::Clear(1.0),
                        };
                        let store = match ds.depth_store_op {
                            StoreOp::Store => wgpu::StoreOp::Store,
                            StoreOp::Discard => wgpu::StoreOp::Discard,
                        };
                        wgpu::RenderPassDepthStencilAttachment {
                            view: &ds.view,
                            depth_ops: Some(wgpu::Operations { load, store }),
                            stencil_ops: None,
                        }
                    });
                    let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: label.as_deref(),
                        color_attachments: &wgpu_colors,
                        depth_stencil_attachment: wgpu_depth,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    for op in ops {
                        match op {
                            PassOp::SetPipeline(p) => rp.set_pipeline(p),
                            PassOp::SetBindSlots {
                                group,
                                bind_group,
                                offsets_range,
                            } => {
                                rp.set_bind_group(
                                    *group,
                                    bind_group,
                                    &dynamic_offsets[offsets_range.clone()],
                                );
                            }
                            PassOp::SetVertexBuffer {
                                slot,
                                buffer,
                                range,
                            } => {
                                rp.set_vertex_buffer(*slot, buffer.slice(range.clone()));
                            }
                            PassOp::SetIndexBuffer {
                                buffer,
                                format,
                                range,
                            } => {
                                let fmt = match format {
                                    IndexFormat::Uint16 => wgpu::IndexFormat::Uint16,
                                    IndexFormat::Uint32 => wgpu::IndexFormat::Uint32,
                                };
                                rp.set_index_buffer(buffer.slice(range.clone()), fmt);
                            }
                            PassOp::SetRootConstants {
                                offset_bytes,
                                bytes_range,
                            } => {
                                rp.set_immediates(
                                    *offset_bytes,
                                    &root_constant_bytes[bytes_range.clone()],
                                );
                            }
                            PassOp::SetScissorRect(r) => {
                                rp.set_scissor_rect(r.x, r.y, r.width, r.height);
                            }
                            PassOp::SetViewport(v) => {
                                rp.set_viewport(
                                    v.x,
                                    v.y,
                                    v.width,
                                    v.height,
                                    v.min_depth,
                                    v.max_depth,
                                );
                            }
                            PassOp::Draw {
                                vertices,
                                instances,
                            } => {
                                rp.draw(vertices.clone(), instances.clone());
                            }
                            PassOp::DrawIndexed {
                                indices,
                                base_vertex,
                                instances,
                            } => {
                                rp.draw_indexed(indices.clone(), *base_vertex, instances.clone());
                            }
                            PassOp::SetComputePipeline(_) | PassOp::Dispatch(_, _, _) => {}
                        }
                    }
                });
                if let Err(err) = res {
                    self.latch_error(err);
                }
            }
            ActivePass::Compute { label, invalid, .. } => {
                if invalid || self.error.is_some() {
                    self.clear_scratch();
                    return;
                }
                let ops = &self.ops;
                let dynamic_offsets = &self.dynamic_offsets;
                let root_constant_bytes = &self.root_constant_bytes;
                let res = device.with_error_scope(|| {
                    let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: label.as_deref(),
                        timestamp_writes: None,
                    });
                    for op in ops {
                        match op {
                            PassOp::SetComputePipeline(p) => cp.set_pipeline(p),
                            PassOp::SetBindSlots {
                                group,
                                bind_group,
                                offsets_range,
                            } => {
                                cp.set_bind_group(
                                    *group,
                                    bind_group,
                                    &dynamic_offsets[offsets_range.clone()],
                                );
                            }
                            PassOp::SetRootConstants {
                                offset_bytes,
                                bytes_range,
                            } => {
                                cp.set_immediates(
                                    *offset_bytes,
                                    &root_constant_bytes[bytes_range.clone()],
                                );
                            }
                            PassOp::Dispatch(x, y, z) => {
                                cp.dispatch_workgroups(*x, *y, *z);
                            }
                            _ => {}
                        }
                    }
                });
                if let Err(err) = res {
                    self.latch_error(err);
                }
            }
        }
        self.clear_scratch();
    }
}

/// 守卫 `wgpu::Buffer::slice` 越界与 `size_expect_nonzero` 空切片两处客户端侧 panic。
fn resolve_nonempty_buffer_slice(
    buf: &wgpu::Buffer,
    offset: u64,
    size: Option<u64>,
) -> Result<Range<u64>, String> {
    let total = buf.size();
    let end = match size {
        Some(0) => {
            return Err(String::from(
                "vertex/index buffer slice size must be non-zero",
            ));
        }
        Some(len) => offset
            .checked_add(len)
            .ok_or_else(|| String::from("buffer slice offset + size overflow"))?,
        None => {
            if offset >= total {
                return Err(format!(
                    "buffer slice offset {offset} leaves empty slice for buffer size {total}"
                ));
            }
            total
        }
    };
    if end > total {
        return Err(format!(
            "buffer slice {offset}..{end} exceeds buffer size {total}"
        ));
    }
    Ok(offset..end)
}

macro_rules! impl_wgpu_command_recorder {
    ($ty:ty) => {
        impl CommandRecorder for $ty {
            fn begin_render_pass(&mut self, desc: &RenderPassDescriptor<'_>) {
                self.pass_buf.begin_render_pass(&self.device, desc);
            }

            fn end_render_pass(&mut self) {
                self.pass_buf
                    .end_render_pass(&self.device, &mut self.encoder);
            }

            fn begin_compute_pass(&mut self, desc: &ComputePassDescriptor<'_>) {
                self.pass_buf.begin_compute_pass(desc);
            }

            fn end_compute_pass(&mut self) {
                self.pass_buf
                    .end_compute_pass(&self.device, &mut self.encoder);
            }

            fn set_pipeline(&mut self, pipeline: RenderPipelineId) {
                if !self.pass_buf.require_render_pass("set_pipeline") {
                    return;
                }
                let resolved = self
                    .device
                    .with_tables_read(|t| t.render_pipelines.get(&pipeline.raw()).cloned());
                match resolved {
                    Some((p, rc_bytes)) => {
                        self.pass_buf.set_bound_root_constants_bytes(rc_bytes);
                        self.pass_buf.ops.push(PassOp::SetPipeline(p));
                    }
                    None => self
                        .pass_buf
                        .latch_invalid(format!("unknown render pipeline id {}", pipeline.raw())),
                }
            }

            fn set_compute_pipeline(&mut self, pipeline: ComputePipelineId) {
                if !self.pass_buf.require_compute_pass("set_compute_pipeline") {
                    return;
                }
                let resolved = self
                    .device
                    .with_tables_read(|t| t.compute_pipelines.get(&pipeline.raw()).cloned());
                match resolved {
                    Some((p, rc_bytes)) => {
                        self.pass_buf.set_bound_root_constants_bytes(rc_bytes);
                        self.pass_buf.ops.push(PassOp::SetComputePipeline(p));
                    }
                    None => self
                        .pass_buf
                        .latch_invalid(format!("unknown compute pipeline id {}", pipeline.raw())),
                }
            }

            fn set_bind_slots(
                &mut self,
                group: u32,
                bind_group: BindGroupId,
                dynamic_offsets: &[u32],
            ) {
                if !self.pass_buf.require_any_pass("set_bind_slots") {
                    return;
                }
                let resolved = self
                    .device
                    .with_tables_read(|t| t.bind_groups.get(&bind_group.raw()).cloned());
                match resolved {
                    Some(bg) => {
                        let start = self.pass_buf.dynamic_offsets.len();
                        self.pass_buf
                            .dynamic_offsets
                            .extend_from_slice(dynamic_offsets);
                        let end = self.pass_buf.dynamic_offsets.len();
                        self.pass_buf.ops.push(PassOp::SetBindSlots {
                            group,
                            bind_group: bg,
                            offsets_range: start..end,
                        });
                    }
                    None => self
                        .pass_buf
                        .latch_invalid(format!("unknown bind group id {}", bind_group.raw())),
                }
            }

            fn set_vertex_buffer(
                &mut self,
                slot: u32,
                buffer: BufferId,
                offset: u64,
                size: Option<u64>,
            ) {
                if !self.pass_buf.require_render_pass("set_vertex_buffer") {
                    return;
                }
                let resolved = self
                    .device
                    .with_tables_read(|t| t.buffers.get(&buffer.raw()).cloned());
                match resolved {
                    Some(buf) => match resolve_nonempty_buffer_slice(&buf, offset, size) {
                        Ok(range) => self.pass_buf.ops.push(PassOp::SetVertexBuffer {
                            slot,
                            buffer: buf,
                            range,
                        }),
                        Err(msg) => self.pass_buf.latch_invalid(msg),
                    },
                    None => self
                        .pass_buf
                        .latch_invalid(format!("unknown vertex buffer id {}", buffer.raw())),
                }
            }

            fn set_index_buffer(
                &mut self,
                buffer: BufferId,
                format: IndexFormat,
                offset: u64,
                size: Option<u64>,
            ) {
                if !self.pass_buf.require_render_pass("set_index_buffer") {
                    return;
                }
                let resolved = self
                    .device
                    .with_tables_read(|t| t.buffers.get(&buffer.raw()).cloned());
                match resolved {
                    Some(buf) => match resolve_nonempty_buffer_slice(&buf, offset, size) {
                        Ok(range) => self.pass_buf.ops.push(PassOp::SetIndexBuffer {
                            buffer: buf,
                            format,
                            range,
                        }),
                        Err(msg) => self.pass_buf.latch_invalid(msg),
                    },
                    None => self
                        .pass_buf
                        .latch_invalid(format!("unknown index buffer id {}", buffer.raw())),
                }
            }

            fn set_root_constants(&mut self, offset_bytes: u32, data: &[u8]) {
                if !self.pass_buf.require_any_pass("set_root_constants") {
                    return;
                }
                let Some(pipeline_limit) = self.pass_buf.bound_root_constants_bytes() else {
                    self.pass_buf
                        .latch_invalid("set_root_constants requires a bound pipeline");
                    return;
                };
                let align = wgpu::COPY_BUFFER_ALIGNMENT as u32;
                let data_len = u32::try_from(data.len()).ok();
                let end = data_len.and_then(|n| offset_bytes.checked_add(n));
                if !offset_bytes.is_multiple_of(align)
                    || !data.len().is_multiple_of(align as usize)
                    || end.is_none_or(|e| e > pipeline_limit)
                {
                    self.pass_buf.latch_invalid(format!(
                        "set_root_constants offset={offset_bytes} len={} violates 4-byte alignment or pipeline root_constants_bytes={pipeline_limit}",
                        data.len()
                    ));
                    return;
                }
                // `wgpu-hal` DX12 在管线 `immediate_size == 0` 时收到空切片会解包 `immediates_info.unwrap()`；
                // 对齐与偏移合法的空写入直接作为空操作返回。
                if data.is_empty() {
                    return;
                }
                let start = self.pass_buf.root_constant_bytes.len();
                self.pass_buf.root_constant_bytes.extend_from_slice(data);
                let end = self.pass_buf.root_constant_bytes.len();
                self.pass_buf.ops.push(PassOp::SetRootConstants {
                    offset_bytes,
                    bytes_range: start..end,
                });
            }

            fn set_scissor_rect(&mut self, rect: RectU32) {
                if !self.pass_buf.require_render_pass("set_scissor_rect") {
                    return;
                }
                self.pass_buf.ops.push(PassOp::SetScissorRect(rect));
            }

            fn set_viewport(&mut self, viewport: ViewportRect) {
                if !self.pass_buf.require_render_pass("set_viewport") {
                    return;
                }
                if ![
                    viewport.x,
                    viewport.y,
                    viewport.width,
                    viewport.height,
                    viewport.min_depth,
                    viewport.max_depth,
                ]
                .iter()
                .all(|c| c.is_finite())
                {
                    self.pass_buf
                        .latch_invalid("set_viewport coordinates and depth range must be finite");
                    return;
                }
                self.pass_buf.ops.push(PassOp::SetViewport(viewport));
            }

            fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
                if !self.pass_buf.require_render_pass("draw") {
                    return;
                }
                if vertices.start > vertices.end || instances.start > instances.end {
                    self.pass_buf.latch_invalid(format!(
                        "draw ranges vertices={vertices:?} instances={instances:?} must satisfy start <= end"
                    ));
                    return;
                }
                self.pass_buf.ops.push(PassOp::Draw {
                    vertices,
                    instances,
                });
            }

            fn draw_indexed(
                &mut self,
                indices: Range<u32>,
                base_vertex: i32,
                instances: Range<u32>,
            ) {
                if !self.pass_buf.require_render_pass("draw_indexed") {
                    return;
                }
                if indices.start > indices.end || instances.start > instances.end {
                    self.pass_buf.latch_invalid(format!(
                        "draw_indexed ranges indices={indices:?} instances={instances:?} must satisfy start <= end"
                    ));
                    return;
                }
                self.pass_buf.ops.push(PassOp::DrawIndexed {
                    indices,
                    base_vertex,
                    instances,
                });
            }

            fn dispatch(&mut self, workgroups_x: u32, workgroups_y: u32, workgroups_z: u32) {
                if !self.pass_buf.require_compute_pass("dispatch") {
                    return;
                }
                self.pass_buf
                    .ops
                    .push(PassOp::Dispatch(workgroups_x, workgroups_y, workgroups_z));
            }

            fn copy_buffer_to_buffer(
                &mut self,
                src: BufferId,
                src_offset: u64,
                dst: BufferId,
                dst_offset: u64,
                size: u64,
            ) {
                if !self.pass_buf.require_no_active_pass("copy_buffer_to_buffer") {
                    return;
                }
                let resolved = self.device.with_tables_read(|tables| {
                    (
                        tables.buffers.get(&src.raw()).cloned(),
                        tables.buffers.get(&dst.raw()).cloned(),
                    )
                });
                match resolved {
                    (Some(s), Some(d)) => {
                        // 仅捕获编码器状态即时错误；拷贝参数合法性由 `wgpu-core` 在 `encoder.finish()` 统一校验。
                        if let Err(err) = self.device.with_error_scope(|| {
                            self.encoder
                                .copy_buffer_to_buffer(&s, src_offset, &d, dst_offset, size);
                        }) {
                            self.pass_buf.latch_error(err);
                        }
                    }
                    _ => self.pass_buf.latch_invalid(format!(
                        "copy_buffer_to_buffer referenced unknown buffer src={} or dst={}",
                        src.raw(),
                        dst.raw()
                    )),
                }
            }

            fn copy_texture_region(
                &mut self,
                src: TextureCopyOrigin,
                dst: TextureCopyOrigin,
                extent: Extent3d,
            ) {
                if !self.pass_buf.require_no_active_pass("copy_texture_region") {
                    return;
                }
                let resolved = self.device.with_tables_read(|tables| {
                    (
                        tables.textures.get(&src.texture.raw()).cloned(),
                        tables.textures.get(&dst.texture.raw()).cloned(),
                    )
                });
                match resolved {
                    (Some(s), Some(d)) => {
                        if s.dimension() != d.dimension() {
                            self.pass_buf.latch_invalid(format!(
                                "copy_texture_region dimension mismatch {:?} -> {:?}",
                                s.dimension(),
                                d.dimension()
                            ));
                            return;
                        }
                        if let Err(err) = self.device.with_error_scope(|| {
                            self.encoder.copy_texture_to_texture(
                                wgpu::TexelCopyTextureInfo {
                                    texture: &s,
                                    mip_level: src.mip_level,
                                    origin: to_wgpu_origin(src.origin),
                                    aspect: wgpu::TextureAspect::All,
                                },
                                wgpu::TexelCopyTextureInfo {
                                    texture: &d,
                                    mip_level: dst.mip_level,
                                    origin: to_wgpu_origin(dst.origin),
                                    aspect: wgpu::TextureAspect::All,
                                },
                                wgpu::Extent3d {
                                    width: extent.width,
                                    height: extent.height,
                                    depth_or_array_layers: extent.depth_or_array_layers,
                                },
                            );
                        }) {
                            self.pass_buf.latch_error(err);
                        }
                    }
                    _ => self.pass_buf.latch_invalid(format!(
                        "copy_texture_region referenced unknown texture src={} or dst={}",
                        src.texture.raw(),
                        dst.texture.raw()
                    )),
                }
            }

            fn copy_texture_to_buffer(
                &mut self,
                src: TextureCopyOrigin,
                dst: BufferId,
                layout: TextureDataLayout,
                extent: Extent3d,
            ) {
                if !self
                    .pass_buf
                    .require_no_active_pass("copy_texture_to_buffer")
                {
                    return;
                }
                let resolved = self.device.with_tables_read(|tables| {
                    (
                        tables.textures.get(&src.texture.raw()).cloned(),
                        tables.buffers.get(&dst.raw()).cloned(),
                    )
                });
                match resolved {
                    (Some(s), Some(d)) => {
                        if let Err(err) = self.device.with_error_scope(|| {
                            self.encoder.copy_texture_to_buffer(
                                wgpu::TexelCopyTextureInfo {
                                    texture: &s,
                                    mip_level: src.mip_level,
                                    origin: to_wgpu_origin(src.origin),
                                    aspect: wgpu::TextureAspect::All,
                                },
                                wgpu::TexelCopyBufferInfo {
                                    buffer: &d,
                                    layout: wgpu::TexelCopyBufferLayout {
                                        offset: layout.offset,
                                        bytes_per_row: Some(layout.bytes_per_row),
                                        rows_per_image: layout.rows_per_image,
                                    },
                                },
                                wgpu::Extent3d {
                                    width: extent.width,
                                    height: extent.height,
                                    depth_or_array_layers: extent.depth_or_array_layers,
                                },
                            );
                        }) {
                            self.pass_buf.latch_error(err);
                        }
                    }
                    _ => self.pass_buf.latch_invalid(format!(
                        "copy_texture_to_buffer referenced unknown texture={} or buffer={}",
                        src.texture.raw(),
                        dst.raw()
                    )),
                }
            }

            fn clear_resource(&mut self, view: TextureViewId, color: ClearColor) {
                if !self.pass_buf.require_no_active_pass("clear_resource") {
                    return;
                }
                let att = ColorAttachment {
                    view,
                    load_op: LoadOp::Clear(color),
                    store_op: StoreOp::Store,
                };
                let desc = RenderPassDescriptor {
                    label: Some("zenui gpu clear resource"),
                    color_attachments: &[att],
                    depth_stencil_attachment: None,
                    opacity_class: TargetOpacityClass::AlphaBearing,
                };
                self.begin_render_pass(&desc);
                self.end_render_pass();
            }

            fn resource_barrier(&mut self, _barriers: &[ResourceBarrier]) {
                // `wgpu` 在提交期自动推导资源状态转换屏障。
            }

            fn aliasing_barrier(&mut self, barriers: &[AliasingBarrier]) {
                self.device.note_aliasing_barriers(barriers.len() as u64);
            }
        }
    };
}

impl_wgpu_command_recorder!(WgpuCommandRecorder);
impl_wgpu_command_recorder!(WgpuBorrowedRecorder<'_>);
