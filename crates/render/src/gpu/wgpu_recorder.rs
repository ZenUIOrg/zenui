//! 过渡 `wgpu` 后端的命令录制器（[`WgpuCommandRecorder`]、[`WgpuBorrowedRecorder`] 与 [`WgpuCommandBuffer`]）。
//!
//! 两者共享同一份无 `unsafe` 扁平通道暂存缓冲 [`PassBuffer`]：在录制期即急切解析并克隆底层
//! `Arc` 计数 `wgpu` 句柄（保证录制后即便宿主销毁句柄表槽位也不会触发悬空或跨锁持有），并在
//! `end_render_pass` / `end_compute_pass` 或桥接 `vello_gpu` 前一次性回放至 `wgpu::CommandEncoder`；
//! 任意无效句柄、对齐/越界缓冲切片、拷贝范围或根常量错误立即锁存 [`GpuError::InvalidDescriptor`]，
//! 在 `submit` 或 `finish_borrowed` 时诚实返回。

use std::ops::Range;

use zenui_gpu::{
    AliasingBarrier, BindGroupId, BufferId, ClearColor, ColorAttachment, CommandRecorder,
    ComputePassDescriptor, ComputePipelineId, Extent3d, GpuError, IndexFormat, LoadOp, RectU32,
    RenderDevice, RenderPassDescriptor, RenderPipelineId, ResourceBarrier, StoreOp,
    TargetOpacityClass, TextureCopyOrigin, TextureDataLayout, TextureViewId, ViewportRect,
};

use super::wgpu_backend::WgpuDevice;
use super::wgpu_conv::to_wgpu_origin;

/// [`zenui_gpu::RenderDevice::finish_recorder`] 产出的已结束命令缓冲（可携带录制期锁存的无效句柄错误）。
pub struct WgpuCommandBuffer(pub(super) Result<wgpu::CommandBuffer, GpuError>);

/// 过渡期内部桥接：`wgpu` 命令录制器在刷空已缓存通道后可借出底层 `wgpu::CommandEncoder` 供 `vello_gpu` 录制。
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
    pub(super) fn flush_open_pass(&mut self) {
        self.pass_buf.flush_if_open(&mut self.encoder);
    }

    pub(super) fn finish(mut self) -> WgpuCommandBuffer {
        self.flush_open_pass();
        if let Some(error) = self.pass_buf.take_error() {
            return WgpuCommandBuffer(Err(error));
        }
        WgpuCommandBuffer(Ok(self.encoder.finish()))
    }
}

impl WgpuVelloBridge for WgpuCommandRecorder {
    fn raw_encoder_mut(&mut self) -> &mut wgpu::CommandEncoder {
        self.flush_open_pass();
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
    /// 刷空剩余开放通道并取出录制期间锁存的首个无效句柄/越界错误，供借用录制入口诚实上报。
    pub(crate) fn finish_borrowed(mut self) -> Result<(), GpuError> {
        self.pass_buf.flush_if_open(self.encoder);
        if let Some(error) = self.pass_buf.take_error() {
            return Err(error);
        }
        Ok(())
    }
}

impl WgpuVelloBridge for WgpuBorrowedRecorder<'_> {
    fn raw_encoder_mut(&mut self) -> &mut wgpu::CommandEncoder {
        self.pass_buf.flush_if_open(self.encoder);
        self.encoder
    }
}

impl Drop for WgpuBorrowedRecorder<'_> {
    fn drop(&mut self) {
        self.pass_buf.flush_if_open(self.encoder);
        if !std::thread::panicking() {
            debug_assert!(
                self.pass_buf.error.is_none(),
                "borrowed GPU command recording encountered invalid handle: {:?}",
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
        invalid: bool,
    },
    Compute {
        label: Option<String>,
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
        offset: u64,
        size: Option<u64>,
    },
    SetIndexBuffer {
        buffer: wgpu::Buffer,
        format: IndexFormat,
        offset: u64,
        size: Option<u64>,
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
    fn clear_scratch(&mut self) {
        self.ops.clear();
        self.dynamic_offsets.clear();
        self.root_constant_bytes.clear();
    }

    fn latch_invalid(&mut self, message: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(GpuError::InvalidDescriptor {
                message: message.into(),
            });
        }
        if let Some(active) = self.active.as_mut() {
            match active {
                ActivePass::Render { invalid, .. } | ActivePass::Compute { invalid, .. } => {
                    *invalid = true;
                }
            }
        }
    }

    fn take_error(&mut self) -> Option<GpuError> {
        self.error.take()
    }

    fn begin_render_pass(
        &mut self,
        device: &WgpuDevice,
        encoder: &mut wgpu::CommandEncoder,
        desc: &RenderPassDescriptor<'_>,
    ) {
        self.flush_if_open(encoder);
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
            invalid,
        });
        if let Some(msg) = missing_msg {
            self.latch_invalid(msg);
        } else if !has_valid_target {
            self.latch_invalid("render pass has neither color nor depth attachments");
        }
    }

    fn begin_compute_pass(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        desc: &ComputePassDescriptor<'_>,
    ) {
        self.flush_if_open(encoder);
        self.clear_scratch();
        self.active = Some(ActivePass::Compute {
            label: desc.label.map(str::to_owned),
            invalid: false,
        });
    }

    fn flush_if_open(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some(active) = self.active.take() else {
            return;
        };
        match active {
            ActivePass::Render {
                label,
                color_attachments,
                depth_stencil,
                invalid,
            } => {
                if invalid {
                    self.clear_scratch();
                    return;
                }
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
                                LoadOp::DontCare => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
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
                for op in &self.ops {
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
                                &self.dynamic_offsets[offsets_range.clone()],
                            );
                        }
                        PassOp::SetVertexBuffer {
                            slot,
                            buffer,
                            offset,
                            size,
                        } => {
                            let slice = match size {
                                Some(len) => buffer.slice(*offset..offset + *len),
                                None => buffer.slice(*offset..),
                            };
                            rp.set_vertex_buffer(*slot, slice);
                        }
                        PassOp::SetIndexBuffer {
                            buffer,
                            format,
                            offset,
                            size,
                        } => {
                            let slice = match size {
                                Some(len) => buffer.slice(*offset..offset + *len),
                                None => buffer.slice(*offset..),
                            };
                            let fmt = match format {
                                IndexFormat::Uint16 => wgpu::IndexFormat::Uint16,
                                IndexFormat::Uint32 => wgpu::IndexFormat::Uint32,
                            };
                            rp.set_index_buffer(slice, fmt);
                        }
                        PassOp::SetRootConstants {
                            offset_bytes,
                            bytes_range,
                        } => {
                            rp.set_immediates(
                                *offset_bytes,
                                &self.root_constant_bytes[bytes_range.clone()],
                            );
                        }
                        PassOp::SetScissorRect(r) => {
                            rp.set_scissor_rect(r.x, r.y, r.width, r.height);
                        }
                        PassOp::SetViewport(v) => {
                            rp.set_viewport(v.x, v.y, v.width, v.height, v.min_depth, v.max_depth);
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
            }
            ActivePass::Compute { label, invalid } => {
                if invalid {
                    self.clear_scratch();
                    return;
                }
                let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: label.as_deref(),
                    timestamp_writes: None,
                });
                for op in &self.ops {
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
                                &self.dynamic_offsets[offsets_range.clone()],
                            );
                        }
                        PassOp::SetRootConstants {
                            offset_bytes,
                            bytes_range,
                        } => {
                            cp.set_immediates(
                                *offset_bytes,
                                &self.root_constant_bytes[bytes_range.clone()],
                            );
                        }
                        PassOp::Dispatch(x, y, z) => {
                            cp.dispatch_workgroups(*x, *y, *z);
                        }
                        _ => {}
                    }
                }
            }
        }
        self.clear_scratch();
    }
}

fn validate_buffer_slice(buf: &wgpu::Buffer, offset: u64, size: Option<u64>) -> Result<(), String> {
    let total = buf.size();
    let end = match size {
        Some(len) => offset
            .checked_add(len)
            .ok_or_else(|| String::from("buffer slice offset + size overflow"))?,
        None => offset,
    };
    if end > total {
        return Err(format!(
            "buffer slice {offset}..{end} exceeds buffer size {total}"
        ));
    }
    Ok(())
}

pub(super) fn validate_texture_copy_bounds(
    tex: &wgpu::Texture,
    mip_level: u32,
    origin: zenui_gpu::Origin3d,
    extent: Extent3d,
) -> Result<(), String> {
    if mip_level >= tex.mip_level_count() {
        return Err(format!(
            "texture copy mip_level {mip_level} >= mip_level_count {}",
            tex.mip_level_count()
        ));
    }
    let mip_w = (tex.width() >> mip_level).max(1);
    let mip_h = (tex.height() >> mip_level).max(1);
    let mip_d = if tex.dimension() == wgpu::TextureDimension::D3 {
        (tex.depth_or_array_layers() >> mip_level).max(1)
    } else {
        tex.depth_or_array_layers()
    };
    let (block_w, block_h) = tex.format().block_dimensions();
    if !origin.x.is_multiple_of(block_w)
        || !origin.y.is_multiple_of(block_h)
        || !extent.width.is_multiple_of(block_w)
        || !extent.height.is_multiple_of(block_h)
    {
        return Err(format!(
            "texture copy origin ({}, {}) or extent ({}, {}) is not aligned to block ({block_w}, {block_h})",
            origin.x, origin.y, extent.width, extent.height
        ));
    }
    if (tex.format().is_depth_stencil_format() || tex.sample_count() > 1)
        && (origin.x != 0 || extent.width != mip_w || origin.y != 0 || extent.height != mip_h)
    {
        return Err(format!(
            "depth-stencil or multisampled texture copy requires full mip X/Y extent ({mip_w}x{mip_h}), got origin ({}, {}) extent ({}, {})",
            origin.x, origin.y, extent.width, extent.height
        ));
    }
    let end_x = origin
        .x
        .checked_add(extent.width)
        .ok_or_else(|| String::from("texture copy x + width overflow"))?;
    let end_y = origin
        .y
        .checked_add(extent.height)
        .ok_or_else(|| String::from("texture copy y + height overflow"))?;
    let end_z = origin
        .z
        .checked_add(extent.depth_or_array_layers)
        .ok_or_else(|| String::from("texture copy z + depth overflow"))?;
    if end_x > mip_w || end_y > mip_h || end_z > mip_d {
        return Err(format!(
            "texture copy region ({end_x}, {end_y}, {end_z}) exceeds mip {mip_level} extent ({mip_w}, {mip_h}, {mip_d})"
        ));
    }
    Ok(())
}

/// 统一校验线性内存/缓冲与纹理间传输（`copy_texture_to_buffer`、`write_texture_region`、`readback_texture`）。
///
/// 按 `wgpu-core` 校验顺序在零尺寸早退之前完成格式、对齐、步幅与字节边界检查；
/// 返回 `Ok(true)` 表示需要发射实际拷贝，`Ok(false)` 表示参数合法的零尺寸空操作。
pub(super) fn validate_linear_texture_copy(
    tex: &wgpu::Texture,
    data_len: u64,
    layout: TextureDataLayout,
    extent: Extent3d,
    is_src_texture: bool,
    require_buffer_alignment: bool,
) -> Result<bool, String> {
    if tex.sample_count() != 1 {
        return Err(format!(
            "linear texture transfer requires sample_count == 1, got {}",
            tex.sample_count()
        ));
    }
    let fmt = tex.format();
    if is_src_texture {
        if matches!(fmt, wgpu::TextureFormat::Depth24Plus) {
            return Err(format!("copy from forbidden texture format {fmt:?}"));
        }
    } else if matches!(
        fmt,
        wgpu::TextureFormat::Depth24Plus | wgpu::TextureFormat::Depth32Float
    ) {
        return Err(format!("copy to forbidden texture format {fmt:?}"));
    }
    let block_size_bytes = fmt
        .block_copy_size(Some(wgpu::TextureAspect::All))
        .ok_or_else(|| format!("texture format {fmt:?} does not support linear texel copies"))?;
    if require_buffer_alignment {
        let offset_align = if fmt.is_depth_stencil_format() {
            wgpu::COPY_BUFFER_ALIGNMENT
        } else {
            u64::from(block_size_bytes)
        };
        if !layout.offset.is_multiple_of(offset_align) {
            return Err(format!(
                "linear texture copy offset {} is not a multiple of {offset_align} for {fmt:?}",
                layout.offset
            ));
        }
        let row_align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        if !layout.bytes_per_row.is_multiple_of(row_align) {
            return Err(format!(
                "linear texture copy bytes_per_row {} must be a multiple of {row_align}",
                layout.bytes_per_row
            ));
        }
    }
    let (block_w, block_h) = fmt.block_dimensions();
    if !extent.width.is_multiple_of(block_w) || !extent.height.is_multiple_of(block_h) {
        return Err(format!(
            "linear texture copy extent ({}, {}) is not aligned to block ({block_w}, {block_h})",
            extent.width, extent.height
        ));
    }
    let width_blocks = u64::from(extent.width).div_ceil(u64::from(block_w));
    let height_blocks = u64::from(extent.height).div_ceil(u64::from(block_h));
    let row_bytes_dense = width_blocks
        .checked_mul(u64::from(block_size_bytes))
        .ok_or_else(|| String::from("linear texture copy row bytes overflow"))?;
    let row_stride_bytes = u64::from(layout.bytes_per_row);
    if row_stride_bytes < row_bytes_dense {
        return Err(format!(
            "linear texture copy bytes_per_row {row_stride_bytes} < row bytes {row_bytes_dense}"
        ));
    }
    let image_stride_rows = match layout.rows_per_image {
        Some(rows) if u64::from(rows) >= height_blocks => u64::from(rows),
        Some(rows) => {
            return Err(format!(
                "linear texture copy rows_per_image {rows} < copy height blocks {height_blocks}"
            ));
        }
        None => height_blocks,
    };
    if extent.depth_or_array_layers > 1 && layout.rows_per_image.is_none() {
        return Err(String::from(
            "linear texture copy with depth_or_array_layers > 1 requires rows_per_image",
        ));
    }
    let image_bytes_dense = match height_blocks.checked_sub(1) {
        Some(rows_minus_one) => rows_minus_one
            .checked_mul(row_stride_bytes)
            .and_then(|v| v.checked_add(row_bytes_dense))
            .ok_or_else(|| String::from("linear texture copy image bytes overflow"))?,
        None => 0,
    };
    let image_stride_bytes = row_stride_bytes
        .checked_mul(image_stride_rows)
        .ok_or_else(|| String::from("linear texture copy image stride overflow"))?;
    let bytes_in_copy = if extent.depth_or_array_layers <= 1 {
        u64::from(extent.depth_or_array_layers)
            .checked_mul(image_bytes_dense)
            .ok_or_else(|| String::from("linear texture copy total bytes overflow"))?
    } else {
        u64::from(extent.depth_or_array_layers - 1)
            .checked_mul(image_stride_bytes)
            .and_then(|v| v.checked_add(image_bytes_dense))
            .ok_or_else(|| String::from("linear texture copy array span overflow"))?
    };
    if layout.offset > data_len {
        return Err(format!(
            "linear texture copy offset {} exceeds buffer length {data_len}",
            layout.offset
        ));
    }
    if bytes_in_copy > data_len - layout.offset {
        return Err(format!(
            "linear texture copy requires {bytes_in_copy} bytes at offset {} but buffer length is {data_len}",
            layout.offset
        ));
    }
    if extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0 {
        return Ok(false);
    }
    Ok(true)
}

macro_rules! impl_wgpu_command_recorder {
    ($ty:ty) => {
        impl CommandRecorder for $ty {
            fn begin_render_pass(&mut self, desc: &RenderPassDescriptor<'_>) {
                self.pass_buf
                    .begin_render_pass(&self.device, &mut self.encoder, desc);
            }

            fn end_render_pass(&mut self) {
                self.pass_buf.flush_if_open(&mut self.encoder);
            }

            fn begin_compute_pass(&mut self, desc: &ComputePassDescriptor<'_>) {
                self.pass_buf.begin_compute_pass(&mut self.encoder, desc);
            }

            fn end_compute_pass(&mut self) {
                self.pass_buf.flush_if_open(&mut self.encoder);
            }

            fn set_pipeline(&mut self, pipeline: RenderPipelineId) {
                let resolved = self
                    .device
                    .with_tables_read(|t| t.render_pipelines.get(&pipeline.raw()).cloned());
                match resolved {
                    Some(p) => self.pass_buf.ops.push(PassOp::SetPipeline(p)),
                    None => self
                        .pass_buf
                        .latch_invalid(format!("unknown render pipeline id {}", pipeline.raw())),
                }
            }

            fn set_compute_pipeline(&mut self, pipeline: ComputePipelineId) {
                let resolved = self
                    .device
                    .with_tables_read(|t| t.compute_pipelines.get(&pipeline.raw()).cloned());
                match resolved {
                    Some(p) => self.pass_buf.ops.push(PassOp::SetComputePipeline(p)),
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
                let resolved = self
                    .device
                    .with_tables_read(|t| t.buffers.get(&buffer.raw()).cloned());
                match resolved {
                    Some(buf) => match validate_buffer_slice(&buf, offset, size) {
                        Ok(()) => self.pass_buf.ops.push(PassOp::SetVertexBuffer {
                            slot,
                            buffer: buf,
                            offset,
                            size,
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
                let resolved = self
                    .device
                    .with_tables_read(|t| t.buffers.get(&buffer.raw()).cloned());
                match resolved {
                    Some(buf) => match validate_buffer_slice(&buf, offset, size) {
                        Ok(()) => self.pass_buf.ops.push(PassOp::SetIndexBuffer {
                            buffer: buf,
                            format,
                            offset,
                            size,
                        }),
                        Err(msg) => self.pass_buf.latch_invalid(msg),
                    },
                    None => self
                        .pass_buf
                        .latch_invalid(format!("unknown index buffer id {}", buffer.raw())),
                }
            }

            fn set_root_constants(&mut self, offset_bytes: u32, data: &[u8]) {
                let align = wgpu::COPY_BUFFER_ALIGNMENT as u32;
                let max_bytes = self.device.capabilities().max_root_constants_bytes;
                let data_len = u32::try_from(data.len()).ok();
                let end = data_len.and_then(|n| offset_bytes.checked_add(n));
                if !offset_bytes.is_multiple_of(align)
                    || !data.len().is_multiple_of(align as usize)
                    || end.is_none_or(|e| e > max_bytes)
                {
                    self.pass_buf.latch_invalid(format!(
                        "set_root_constants offset={offset_bytes} len={} violates 4-byte alignment or max_root_constants_bytes={max_bytes}",
                        data.len()
                    ));
                    return;
                }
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
                self.pass_buf.ops.push(PassOp::SetScissorRect(rect));
            }

            fn set_viewport(&mut self, viewport: ViewportRect) {
                self.pass_buf.ops.push(PassOp::SetViewport(viewport));
            }

            fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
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
                self.pass_buf.ops.push(PassOp::DrawIndexed {
                    indices,
                    base_vertex,
                    instances,
                });
            }

            fn dispatch(&mut self, workgroups_x: u32, workgroups_y: u32, workgroups_z: u32) {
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
                self.pass_buf.flush_if_open(&mut self.encoder);
                if src == dst {
                    self.pass_buf.latch_invalid(format!(
                        "copy_buffer_to_buffer forbids copying buffer {} onto itself",
                        src.raw()
                    ));
                    return;
                }
                let align = wgpu::COPY_BUFFER_ALIGNMENT;
                if !src_offset.is_multiple_of(align)
                    || !dst_offset.is_multiple_of(align)
                    || !size.is_multiple_of(align)
                {
                    self.pass_buf.latch_invalid(format!(
                        "copy_buffer_to_buffer offsets ({src_offset}, {dst_offset}) and size ({size}) must be multiples of {align}"
                    ));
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
                        if !s.usage().contains(wgpu::BufferUsages::COPY_SRC) {
                            self.pass_buf.latch_invalid(format!(
                                "copy_buffer_to_buffer src buffer {} lacks COPY_SRC usage",
                                src.raw()
                            ));
                            return;
                        }
                        if !d.usage().contains(wgpu::BufferUsages::COPY_DST) {
                            self.pass_buf.latch_invalid(format!(
                                "copy_buffer_to_buffer dst buffer {} lacks COPY_DST usage",
                                dst.raw()
                            ));
                            return;
                        }
                        if let Err(msg) = validate_buffer_slice(&s, src_offset, Some(size))
                            .and_then(|()| validate_buffer_slice(&d, dst_offset, Some(size)))
                        {
                            self.pass_buf.latch_invalid(msg);
                            return;
                        }
                        if size == 0 {
                            return;
                        }
                        self.encoder
                            .copy_buffer_to_buffer(&s, src_offset, &d, dst_offset, size);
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
                self.pass_buf.flush_if_open(&mut self.encoder);
                let resolved = self.device.with_tables_read(|tables| {
                    (
                        tables.textures.get(&src.texture.raw()).cloned(),
                        tables.textures.get(&dst.texture.raw()).cloned(),
                    )
                });
                match resolved {
                    (Some(s), Some(d)) => {
                        if !s.usage().contains(wgpu::TextureUsages::COPY_SRC) {
                            self.pass_buf.latch_invalid(format!(
                                "copy_texture_region src texture {} lacks COPY_SRC usage",
                                src.texture.raw()
                            ));
                            return;
                        }
                        if !d.usage().contains(wgpu::TextureUsages::COPY_DST) {
                            self.pass_buf.latch_invalid(format!(
                                "copy_texture_region dst texture {} lacks COPY_DST usage",
                                dst.texture.raw()
                            ));
                            return;
                        }
                        if s.format().remove_srgb_suffix() != d.format().remove_srgb_suffix() {
                            self.pass_buf.latch_invalid(format!(
                                "copy_texture_region incompatible formats {:?} -> {:?}",
                                s.format(),
                                d.format()
                            ));
                            return;
                        }
                        if s.sample_count() != d.sample_count() {
                            self.pass_buf.latch_invalid(format!(
                                "copy_texture_region sample count mismatch {} != {}",
                                s.sample_count(),
                                d.sample_count()
                            ));
                            return;
                        }
                        if let Err(msg) =
                            validate_texture_copy_bounds(&s, src.mip_level, src.origin, extent)
                                .and_then(|()| {
                                    validate_texture_copy_bounds(
                                        &d,
                                        dst.mip_level,
                                        dst.origin,
                                        extent,
                                    )
                                })
                        {
                            self.pass_buf.latch_invalid(msg);
                            return;
                        }
                        if src.texture == dst.texture && src.mip_level == dst.mip_level {
                            let overlaps = if s.dimension() == wgpu::TextureDimension::D3 {
                                true
                            } else {
                                let layers = extent.depth_or_array_layers;
                                !(src.origin.z >= dst.origin.z.saturating_add(layers)
                                    || dst.origin.z >= src.origin.z.saturating_add(layers))
                            };
                            if overlaps {
                                self.pass_buf.latch_invalid(format!(
                                    "copy_texture_region forbids overlapping copy within texture {} mip {}",
                                    src.texture.raw(),
                                    src.mip_level
                                ));
                                return;
                            }
                        }
                        if extent.width == 0
                            || extent.height == 0
                            || extent.depth_or_array_layers == 0
                        {
                            return;
                        }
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
                self.pass_buf.flush_if_open(&mut self.encoder);
                let resolved = self.device.with_tables_read(|tables| {
                    (
                        tables.textures.get(&src.texture.raw()).cloned(),
                        tables.buffers.get(&dst.raw()).cloned(),
                    )
                });
                match resolved {
                    (Some(s), Some(d)) => {
                        if !s.usage().contains(wgpu::TextureUsages::COPY_SRC) {
                            self.pass_buf.latch_invalid(format!(
                                "copy_texture_to_buffer src texture {} lacks COPY_SRC usage",
                                src.texture.raw()
                            ));
                            return;
                        }
                        if !d.usage().contains(wgpu::BufferUsages::COPY_DST) {
                            self.pass_buf.latch_invalid(format!(
                                "copy_texture_to_buffer dst buffer {} lacks COPY_DST usage",
                                dst.raw()
                            ));
                            return;
                        }
                        let should_emit = match validate_texture_copy_bounds(
                            &s,
                            src.mip_level,
                            src.origin,
                            extent,
                        )
                        .and_then(|()| {
                            validate_linear_texture_copy(&s, d.size(), layout, extent, true, true)
                        }) {
                            Ok(emit) => emit,
                            Err(msg) => {
                                self.pass_buf.latch_invalid(msg);
                                return;
                            }
                        };
                        if !should_emit {
                            return;
                        }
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
                    }
                    _ => self.pass_buf.latch_invalid(format!(
                        "copy_texture_to_buffer referenced unknown texture={} or buffer={}",
                        src.texture.raw(),
                        dst.raw()
                    )),
                }
            }

            fn clear_resource(&mut self, view: TextureViewId, color: ClearColor) {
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
