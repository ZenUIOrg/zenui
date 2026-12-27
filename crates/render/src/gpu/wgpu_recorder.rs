//! 过渡 `wgpu` 后端的命令录制器（[`WgpuCommandRecorder`] 与 [`WgpuBorrowedRecorder`]）。
//!
//! 两者共享同一份无 `unsafe` 扁平通道暂存缓冲 [`PassBuffer`]，在 `end_render_pass` /
//! `end_compute_pass` 或桥接 `vello_gpu` 前一次性回放至底层 `wgpu::CommandEncoder`，
//! 保证零生命周期自引用且命令时序与录制顺序严格一致。

use std::ops::Range;

use zenui_gpu::{
    AliasingBarrier, BindGroupId, BufferId, ClearColor, ColorAttachment, CommandRecorder,
    ComputePassDescriptor, ComputePipelineId, DepthStencilAttachment, Extent3d, IndexFormat,
    LoadOp, RectU32, RenderPassDescriptor, RenderPipelineId, ResourceBarrier, StoreOp,
    TargetOpacityClass, TextureCopyOrigin, TextureDataLayout, TextureViewId, ViewportRect,
};

use super::wgpu_backend::WgpuDevice;
use super::wgpu_conv::to_wgpu_origin;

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
        self.pass_buf.flush_if_open(&self.device, &mut self.encoder);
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

impl WgpuVelloBridge for WgpuBorrowedRecorder<'_> {
    fn raw_encoder_mut(&mut self) -> &mut wgpu::CommandEncoder {
        self.pass_buf.flush_if_open(&self.device, self.encoder);
        self.encoder
    }
}

impl Drop for WgpuBorrowedRecorder<'_> {
    fn drop(&mut self) {
        self.pass_buf.flush_if_open(&self.device, self.encoder);
    }
}

#[derive(Default)]
pub(super) struct PassBuffer {
    active: Option<ActivePass>,
    ops: Vec<PassOp>,
    dynamic_offsets: Vec<u32>,
    root_constant_bytes: Vec<u8>,
}

enum ActivePass {
    Render {
        label: Option<String>,
        color_attachments: Vec<ColorAttachment>,
        depth_stencil: Option<DepthStencilAttachment>,
    },
    Compute {
        label: Option<String>,
    },
}

enum PassOp {
    SetPipeline(RenderPipelineId),
    SetComputePipeline(ComputePipelineId),
    SetBindSlots {
        group: u32,
        bind_group: BindGroupId,
        offsets_range: Range<usize>,
    },
    SetVertexBuffer {
        slot: u32,
        buffer: BufferId,
        offset: u64,
        size: Option<u64>,
    },
    SetIndexBuffer {
        buffer: BufferId,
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

    fn begin_render_pass(
        &mut self,
        device: &WgpuDevice,
        encoder: &mut wgpu::CommandEncoder,
        desc: &RenderPassDescriptor<'_>,
    ) {
        self.flush_if_open(device, encoder);
        self.clear_scratch();
        self.active = Some(ActivePass::Render {
            label: desc.label.map(str::to_owned),
            color_attachments: desc.color_attachments.to_vec(),
            depth_stencil: desc.depth_stencil_attachment,
        });
    }

    fn begin_compute_pass(
        &mut self,
        device: &WgpuDevice,
        encoder: &mut wgpu::CommandEncoder,
        desc: &ComputePassDescriptor<'_>,
    ) {
        self.flush_if_open(device, encoder);
        self.clear_scratch();
        self.active = Some(ActivePass::Compute {
            label: desc.label.map(str::to_owned),
        });
    }

    fn flush_if_open(&mut self, device: &WgpuDevice, encoder: &mut wgpu::CommandEncoder) {
        let Some(active) = self.active.take() else {
            return;
        };
        device.with_tables_read(|tables| match active {
            ActivePass::Render {
                label,
                color_attachments,
                depth_stencil,
            } => {
                let mut wgpu_colors = Vec::with_capacity(color_attachments.len());
                for att in &color_attachments {
                    let Some(view) = tables.texture_views.get(&att.view.raw()) else {
                        continue;
                    };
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
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load, store },
                    }));
                }
                let wgpu_depth = depth_stencil.and_then(|ds| {
                    let view = tables.texture_views.get(&ds.view.raw())?;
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
                    Some(wgpu::RenderPassDepthStencilAttachment {
                        view,
                        depth_ops: Some(wgpu::Operations { load, store }),
                        stencil_ops: None,
                    })
                });
                if wgpu_colors.is_empty() && wgpu_depth.is_none() {
                    debug_assert!(
                        color_attachments.is_empty() && depth_stencil.is_none(),
                        "render pass referenced destroyed or unknown texture view"
                    );
                    return;
                }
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
                        PassOp::SetPipeline(id) => {
                            if let Some(p) = tables.render_pipelines.get(&id.raw()) {
                                rp.set_pipeline(p);
                            }
                        }
                        PassOp::SetBindSlots {
                            group,
                            bind_group,
                            offsets_range,
                        } => {
                            if let Some(bg) = tables.bind_groups.get(&bind_group.raw()) {
                                rp.set_bind_group(
                                    *group,
                                    bg,
                                    &self.dynamic_offsets[offsets_range.clone()],
                                );
                            }
                        }
                        PassOp::SetVertexBuffer {
                            slot,
                            buffer,
                            offset,
                            size,
                        } => {
                            if let Some(buf) = tables.buffers.get(&buffer.raw()) {
                                let slice = match size {
                                    Some(len) => buf.slice(*offset..offset.saturating_add(*len)),
                                    None => buf.slice(*offset..),
                                };
                                rp.set_vertex_buffer(*slot, slice);
                            }
                        }
                        PassOp::SetIndexBuffer {
                            buffer,
                            format,
                            offset,
                            size,
                        } => {
                            if let Some(buf) = tables.buffers.get(&buffer.raw()) {
                                let slice = match size {
                                    Some(len) => buf.slice(*offset..offset.saturating_add(*len)),
                                    None => buf.slice(*offset..),
                                };
                                let fmt = match format {
                                    IndexFormat::Uint16 => wgpu::IndexFormat::Uint16,
                                    IndexFormat::Uint32 => wgpu::IndexFormat::Uint32,
                                };
                                rp.set_index_buffer(slice, fmt);
                            }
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
            ActivePass::Compute { label } => {
                let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: label.as_deref(),
                    timestamp_writes: None,
                });
                for op in &self.ops {
                    match op {
                        PassOp::SetComputePipeline(id) => {
                            if let Some(p) = tables.compute_pipelines.get(&id.raw()) {
                                cp.set_pipeline(p);
                            }
                        }
                        PassOp::SetBindSlots {
                            group,
                            bind_group,
                            offsets_range,
                        } => {
                            if let Some(bg) = tables.bind_groups.get(&bind_group.raw()) {
                                cp.set_bind_group(
                                    *group,
                                    bg,
                                    &self.dynamic_offsets[offsets_range.clone()],
                                );
                            }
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
        });
        self.clear_scratch();
    }
}

macro_rules! impl_wgpu_command_recorder {
    ($ty:ty) => {
        impl CommandRecorder for $ty {
            fn begin_render_pass(&mut self, desc: &RenderPassDescriptor<'_>) {
                self.pass_buf
                    .begin_render_pass(&self.device, &mut self.encoder, desc);
            }

            fn end_render_pass(&mut self) {
                self.pass_buf.flush_if_open(&self.device, &mut self.encoder);
            }

            fn begin_compute_pass(&mut self, desc: &ComputePassDescriptor<'_>) {
                self.pass_buf
                    .begin_compute_pass(&self.device, &mut self.encoder, desc);
            }

            fn end_compute_pass(&mut self) {
                self.pass_buf.flush_if_open(&self.device, &mut self.encoder);
            }

            fn set_pipeline(&mut self, pipeline: RenderPipelineId) {
                self.pass_buf.ops.push(PassOp::SetPipeline(pipeline));
            }

            fn set_compute_pipeline(&mut self, pipeline: ComputePipelineId) {
                self.pass_buf.ops.push(PassOp::SetComputePipeline(pipeline));
            }

            fn set_bind_slots(
                &mut self,
                group: u32,
                bind_group: BindGroupId,
                dynamic_offsets: &[u32],
            ) {
                let start = self.pass_buf.dynamic_offsets.len();
                self.pass_buf
                    .dynamic_offsets
                    .extend_from_slice(dynamic_offsets);
                let end = self.pass_buf.dynamic_offsets.len();
                self.pass_buf.ops.push(PassOp::SetBindSlots {
                    group,
                    bind_group,
                    offsets_range: start..end,
                });
            }

            fn set_vertex_buffer(
                &mut self,
                slot: u32,
                buffer: BufferId,
                offset: u64,
                size: Option<u64>,
            ) {
                self.pass_buf.ops.push(PassOp::SetVertexBuffer {
                    slot,
                    buffer,
                    offset,
                    size,
                });
            }

            fn set_index_buffer(
                &mut self,
                buffer: BufferId,
                format: IndexFormat,
                offset: u64,
                size: Option<u64>,
            ) {
                self.pass_buf.ops.push(PassOp::SetIndexBuffer {
                    buffer,
                    format,
                    offset,
                    size,
                });
            }

            fn set_root_constants(&mut self, offset_bytes: u32, data: &[u8]) {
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
                self.pass_buf.flush_if_open(&self.device, &mut self.encoder);
                self.device.with_tables_read(|tables| {
                    if let (Some(s), Some(d)) = (
                        tables.buffers.get(&src.raw()),
                        tables.buffers.get(&dst.raw()),
                    ) {
                        self.encoder
                            .copy_buffer_to_buffer(s, src_offset, d, dst_offset, size);
                    }
                });
            }

            fn copy_texture_region(
                &mut self,
                src: TextureCopyOrigin,
                dst: TextureCopyOrigin,
                extent: Extent3d,
            ) {
                self.pass_buf.flush_if_open(&self.device, &mut self.encoder);
                self.device.with_tables_read(|tables| {
                    if let (Some(s), Some(d)) = (
                        tables.textures.get(&src.texture.raw()),
                        tables.textures.get(&dst.texture.raw()),
                    ) {
                        self.encoder.copy_texture_to_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: s,
                                mip_level: src.mip_level,
                                origin: to_wgpu_origin(src.origin),
                                aspect: wgpu::TextureAspect::All,
                            },
                            wgpu::TexelCopyTextureInfo {
                                texture: d,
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
                });
            }

            fn copy_texture_to_buffer(
                &mut self,
                src: TextureCopyOrigin,
                dst: BufferId,
                layout: TextureDataLayout,
                extent: Extent3d,
            ) {
                self.pass_buf.flush_if_open(&self.device, &mut self.encoder);
                self.device.with_tables_read(|tables| {
                    if let (Some(s), Some(d)) = (
                        tables.textures.get(&src.texture.raw()),
                        tables.buffers.get(&dst.raw()),
                    ) {
                        self.encoder.copy_texture_to_buffer(
                            wgpu::TexelCopyTextureInfo {
                                texture: s,
                                mip_level: src.mip_level,
                                origin: to_wgpu_origin(src.origin),
                                aspect: wgpu::TextureAspect::All,
                            },
                            wgpu::TexelCopyBufferInfo {
                                buffer: d,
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
                });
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
