//! Linux Vulkan 1.3 Dynamic Rendering 与 `synchronization2` 原生命令录制器（`#[cfg(target_os = "linux")]`）。
//!
//! 关键不变量：
//! - 全程使用 Vulkan 1.3 `vkCmdBeginRendering` / `vkCmdEndRendering`，零 `VkRenderPass`/`VkFramebuffer`；
//! - 所有图像/缓冲状态转换走 `vkCmdPipelineBarrier2`；
//! - 严格通道锁闭：未结束渲染或计算通道时调用拷贝或 `finish` 锁定 `GpuError::InvalidDescriptor`。

use std::ops::Range;

use ash::vk;
use zenui_gpu::{
    AliasingBarrier, BarrierResource, BindGroupId, BufferId, ClearColor, CommandRecorder,
    ComputePassDescriptor, ComputePipelineId, Extent3d, GpuError, IndexFormat, LoadOp, RectU32,
    RenderPassDescriptor, RenderPipelineId, ResourceBarrier, TextureCopyOrigin, TextureDataLayout,
    TextureViewId, ViewportRect,
};

use crate::dynamic_rendering::{plan_aliasing_first_use, plan_state_barrier};
use crate::native::VulkanDevice;
use crate::native_conv::{
    to_vk_access_mask2, to_vk_image_aspect, to_vk_image_layout, to_vk_index_type, to_vk_load_op,
    to_vk_stage_mask2, to_vk_store_op,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveVulkanPass {
    None,
    Render {
        pipeline_layout: Option<vk::PipelineLayout>,
    },
    Compute {
        pipeline_layout: Option<vk::PipelineLayout>,
    },
}

/// 录制单帧命令的原生 Vulkan 1.3 命令录制器。
pub struct VulkanCommandRecorder {
    device: VulkanDevice,
    cmd_buf: Option<vk::CommandBuffer>,
    error: Option<GpuError>,
    active_pass: ActiveVulkanPass,
    bound_sets: [Option<vk::DescriptorSet>; 8],
    bound_dyn_offsets: [Vec<u32>; 8],
}

/// 已完成录制等待提交的 Vulkan 1.3 命令缓冲。
pub struct VulkanCommandBuffer {
    pub(crate) cmd_buf: Result<vk::CommandBuffer, GpuError>,
}

impl VulkanCommandRecorder {
    pub(crate) fn new(device: VulkanDevice, cmd_buf: Result<vk::CommandBuffer, GpuError>) -> Self {
        let (cb, error) = match cmd_buf {
            Ok(cb) => (Some(cb), None),
            Err(err) => (None, Some(err)),
        };
        Self {
            device,
            cmd_buf: cb,
            error,
            active_pass: ActiveVulkanPass::None,
            bound_sets: [None; 8],
            bound_dyn_offsets: std::array::from_fn(|_| Vec::new()),
        }
    }

    pub(crate) fn finish(mut self) -> VulkanCommandBuffer {
        if self.active_pass != ActiveVulkanPass::None {
            self.latch_invalid("finish_recorder called while a Vulkan pass is still active");
        }
        if let Some(err) = self.error.take() {
            if let Some(cb) = self.cmd_buf.take() {
                self.device.free_unused_command_buffer(cb);
            }
            return VulkanCommandBuffer { cmd_buf: Err(err) };
        }
        let Some(cb) = self.cmd_buf.take() else {
            return VulkanCommandBuffer {
                cmd_buf: Err(GpuError::Validation {
                    message: String::from("Vulkan command buffer missing"),
                }),
            };
        };
        // SAFETY: 命令缓冲处于录制态且全部动态渲染通道已关闭。
        let res = unsafe { self.device.raw_device().end_command_buffer(cb) };
        match res {
            Ok(()) => VulkanCommandBuffer { cmd_buf: Ok(cb) },
            Err(e) => {
                self.device.free_unused_command_buffer(cb);
                VulkanCommandBuffer {
                    cmd_buf: Err(GpuError::Validation {
                        message: format!("vkEndCommandBuffer failed: {e}"),
                    }),
                }
            }
        }
    }

    fn latch_invalid(&mut self, msg: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(GpuError::InvalidDescriptor {
                message: msg.into(),
            });
        }
    }

    fn bind_descriptor_sets_for(&mut self, bind_point: vk::PipelineBindPoint) {
        let Some(cb) = self.cmd_buf else {
            return;
        };
        let layout = match self.active_pass {
            ActiveVulkanPass::Render { pipeline_layout }
            | ActiveVulkanPass::Compute { pipeline_layout } => pipeline_layout,
            ActiveVulkanPass::None => None,
        };
        let Some(layout) = layout else {
            return;
        };
        for (group, set_opt) in self.bound_sets.iter().enumerate() {
            let Some(set) = *set_opt else {
                continue;
            };
            let dyn_offs = &self.bound_dyn_offsets[group];
            // SAFETY: 命令缓冲录制中，管线布局与描述符集均由设备表保活。
            unsafe {
                self.device.raw_device().cmd_bind_descriptor_sets(
                    cb,
                    bind_point,
                    layout,
                    group as u32,
                    &[set],
                    dyn_offs,
                );
            }
        }
    }

    fn transition_image(
        &self,
        cb: vk::CommandBuffer,
        image: vk::Image,
        aspect: vk::ImageAspectFlags,
        old_layout: vk::ImageLayout,
        new_layout: vk::ImageLayout,
        src_stage: vk::PipelineStageFlags2,
        src_access: vk::AccessFlags2,
        dst_stage: vk::PipelineStageFlags2,
        dst_access: vk::AccessFlags2,
    ) {
        let barrier = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(src_stage)
            .src_access_mask(src_access)
            .dst_stage_mask(dst_stage)
            .dst_access_mask(dst_access)
            .old_layout(old_layout)
            .new_layout(new_layout)
            .image(image)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: aspect,
                base_mip_level: 0,
                level_count: vk::REMAINING_MIP_LEVELS,
                base_array_layer: 0,
                layer_count: vk::REMAINING_ARRAY_LAYERS,
            });
        let barriers = [barrier];
        let dep = vk::DependencyInfo::default().image_memory_barriers(&barriers);
        // SAFETY: 命令缓冲录制中且位于渲染通道外部，图像句柄有效。
        unsafe {
            self.device.raw_device().cmd_pipeline_barrier2(cb, &dep);
        }
    }
}

impl CommandRecorder for VulkanCommandRecorder {
    fn begin_render_pass(&mut self, desc: &RenderPassDescriptor<'_>) {
        if self.error.is_some() {
            return;
        }
        if self.active_pass != ActiveVulkanPass::None {
            self.latch_invalid("begin_render_pass called while another pass is active");
            return;
        }
        let Some(cb) = self.cmd_buf else {
            return;
        };

        let mut color_atts = Vec::with_capacity(desc.color_attachments.len());
        let mut render_extent = vk::Extent2D {
            width: 0,
            height: 0,
        };

        for att in desc.color_attachments {
            let Some((view, image, width, height, format, prev_layout)) =
                self.device.get_image_view_details(att.view)
            else {
                self.latch_invalid(format!("unknown Vulkan color view {}", att.view.raw()));
                return;
            };
            render_extent.width = render_extent.width.max(width);
            render_extent.height = render_extent.height.max(height);
            let old_layout = if matches!(att.load_op, LoadOp::Load) {
                prev_layout
            } else {
                vk::ImageLayout::UNDEFINED
            };
            self.transition_image(
                cb,
                image,
                to_vk_image_aspect(format),
                old_layout,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::PipelineStageFlags2::ALL_COMMANDS,
                vk::AccessFlags2::MEMORY_WRITE,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                vk::AccessFlags2::COLOR_ATTACHMENT_READ | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            );
            self.device
                .set_image_layout_for_view(att.view, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);

            let clear = match att.load_op {
                LoadOp::Clear(c) => vk::ClearValue {
                    color: vk::ClearColorValue {
                        float32: [c.r as f32, c.g as f32, c.b as f32, c.a as f32],
                    },
                },
                _ => vk::ClearValue::default(),
            };
            color_atts.push(
                vk::RenderingAttachmentInfo::default()
                    .image_view(view)
                    .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .load_op(to_vk_load_op(att.load_op))
                    .store_op(to_vk_store_op(att.store_op))
                    .clear_value(clear),
            );
        }

        let depth_att = if let Some(ds) = desc.depth_stencil_attachment {
            let Some((view, image, width, height, format, prev_layout)) =
                self.device.get_image_view_details(ds.view)
            else {
                self.latch_invalid(format!("unknown Vulkan depth view {}", ds.view.raw()));
                return;
            };
            render_extent.width = render_extent.width.max(width);
            render_extent.height = render_extent.height.max(height);
            let old_layout = if matches!(ds.depth_load_op, LoadOp::Load) {
                prev_layout
            } else {
                vk::ImageLayout::UNDEFINED
            };
            self.transition_image(
                cb,
                image,
                to_vk_image_aspect(format),
                old_layout,
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                vk::PipelineStageFlags2::ALL_COMMANDS,
                vk::AccessFlags2::MEMORY_WRITE,
                vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                    | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
                vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ
                    | vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
            );
            self.device.set_image_layout_for_view(
                ds.view,
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            );
            let clear = match ds.depth_load_op {
                LoadOp::Clear(d) => vk::ClearValue {
                    depth_stencil: vk::ClearDepthStencilValue {
                        depth: d,
                        stencil: 0,
                    },
                },
                _ => vk::ClearValue::default(),
            };
            Some(
                vk::RenderingAttachmentInfo::default()
                    .image_view(view)
                    .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                    .load_op(to_vk_load_op(ds.depth_load_op))
                    .store_op(to_vk_store_op(ds.depth_store_op))
                    .clear_value(clear),
            )
        } else {
            None
        };

        let mut info = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent: vk::Extent2D {
                    width: render_extent.width.max(1),
                    height: render_extent.height.max(1),
                },
            })
            .layer_count(1)
            .color_attachments(&color_atts);
        if let Some(ref da) = depth_att {
            info = info.depth_attachment(da);
        }
        // SAFETY: 所有附件视图均有效并已转换至附件最优布局，Vulkan 1.3 `dynamic_rendering` 已启用。
        unsafe {
            self.device.raw_device().cmd_begin_rendering(cb, &info);
        }
        self.active_pass = ActiveVulkanPass::Render {
            pipeline_layout: None,
        };
    }

    fn end_render_pass(&mut self) {
        if let ActiveVulkanPass::Render { .. } = self.active_pass {
            if let Some(cb) = self.cmd_buf {
                // SAFETY: 正在活跃动态渲染通道内。
                unsafe {
                    self.device.raw_device().cmd_end_rendering(cb);
                }
            }
            self.active_pass = ActiveVulkanPass::None;
        } else {
            self.latch_invalid("end_render_pass called without active render pass");
        }
    }

    fn begin_compute_pass(&mut self, _desc: &ComputePassDescriptor<'_>) {
        if self.error.is_some() {
            return;
        }
        if self.active_pass != ActiveVulkanPass::None {
            self.latch_invalid("begin_compute_pass called while another pass is active");
            return;
        }
        self.active_pass = ActiveVulkanPass::Compute {
            pipeline_layout: None,
        };
    }

    fn end_compute_pass(&mut self) {
        if let ActiveVulkanPass::Compute { .. } = self.active_pass {
            self.active_pass = ActiveVulkanPass::None;
        } else {
            self.latch_invalid("end_compute_pass called without active compute pass");
        }
    }

    fn set_pipeline(&mut self, pipeline: RenderPipelineId) {
        let Some((vk_pipe, vk_layout)) = self.device.get_render_pipeline(pipeline) else {
            self.latch_invalid(format!("unknown Vulkan render pipeline {}", pipeline.raw()));
            return;
        };
        let Some(cb) = self.cmd_buf else {
            return;
        };
        if let ActiveVulkanPass::Render {
            ref mut pipeline_layout,
        } = self.active_pass
        {
            // SAFETY: 命令缓冲处于动态渲染通道内，管线有效。
            unsafe {
                self.device.raw_device().cmd_bind_pipeline(
                    cb,
                    vk::PipelineBindPoint::GRAPHICS,
                    vk_pipe,
                );
            }
            *pipeline_layout = Some(vk_layout);
        } else {
            self.latch_invalid("set_pipeline requires active render pass");
        }
    }

    fn set_compute_pipeline(&mut self, pipeline: ComputePipelineId) {
        let Some((vk_pipe, vk_layout)) = self.device.get_compute_pipeline(pipeline) else {
            self.latch_invalid(format!(
                "unknown Vulkan compute pipeline {}",
                pipeline.raw()
            ));
            return;
        };
        let Some(cb) = self.cmd_buf else {
            return;
        };
        if let ActiveVulkanPass::Compute {
            ref mut pipeline_layout,
        } = self.active_pass
        {
            // SAFETY: 命令缓冲录制中，计算管线有效。
            unsafe {
                self.device.raw_device().cmd_bind_pipeline(
                    cb,
                    vk::PipelineBindPoint::COMPUTE,
                    vk_pipe,
                );
            }
            *pipeline_layout = Some(vk_layout);
        } else {
            self.latch_invalid("set_compute_pipeline requires active compute pass");
        }
    }

    fn set_bind_slots(&mut self, group: u32, bind_group: BindGroupId, dynamic_offsets: &[u32]) {
        if group as usize >= self.bound_sets.len() {
            self.latch_invalid(format!("Vulkan descriptor set index {group} out of range"));
            return;
        }
        let Some(set) = self.device.get_descriptor_set(bind_group) else {
            self.latch_invalid(format!("unknown Vulkan bind group {}", bind_group.raw()));
            return;
        };
        self.bound_sets[group as usize] = Some(set);
        self.bound_dyn_offsets[group as usize].clear();
        self.bound_dyn_offsets[group as usize].extend_from_slice(dynamic_offsets);
    }

    fn set_vertex_buffer(&mut self, slot: u32, buffer: BufferId, offset: u64, _size: Option<u64>) {
        let Some(vk_buf) = self.device.get_buffer(buffer) else {
            self.latch_invalid(format!("unknown Vulkan vertex buffer {}", buffer.raw()));
            return;
        };
        let Some(cb) = self.cmd_buf else {
            return;
        };
        if matches!(self.active_pass, ActiveVulkanPass::Render { .. }) {
            // SAFETY: 命令缓冲录制中，顶点缓冲有效。
            unsafe {
                self.device
                    .raw_device()
                    .cmd_bind_vertex_buffers(cb, slot, &[vk_buf], &[offset]);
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
        _size: Option<u64>,
    ) {
        let Some(vk_buf) = self.device.get_buffer(buffer) else {
            self.latch_invalid(format!("unknown Vulkan index buffer {}", buffer.raw()));
            return;
        };
        let Some(cb) = self.cmd_buf else {
            return;
        };
        if matches!(self.active_pass, ActiveVulkanPass::Render { .. }) {
            // SAFETY: 命令缓冲录制中，索引缓冲有效。
            unsafe {
                self.device.raw_device().cmd_bind_index_buffer(
                    cb,
                    vk_buf,
                    offset,
                    to_vk_index_type(format),
                );
            }
        } else {
            self.latch_invalid("set_index_buffer requires active render pass");
        }
    }

    fn set_root_constants(&mut self, offset_bytes: u32, data: &[u8]) {
        let Some(cb) = self.cmd_buf else {
            return;
        };
        let (layout, stages) = match self.active_pass {
            ActiveVulkanPass::Render {
                pipeline_layout: Some(l),
            } => (l, vk::ShaderStageFlags::ALL_GRAPHICS),
            ActiveVulkanPass::Compute {
                pipeline_layout: Some(l),
            } => (l, vk::ShaderStageFlags::COMPUTE),
            _ => return,
        };
        if !data.is_empty() && offset_bytes.is_multiple_of(4) && data.len().is_multiple_of(4) {
            // SAFETY: 偏移与长度均为 4 字节对齐且管线布局有效。
            unsafe {
                self.device
                    .raw_device()
                    .cmd_push_constants(cb, layout, stages, offset_bytes, data);
            }
        }
    }

    fn set_scissor_rect(&mut self, rect: RectU32) {
        let Some(cb) = self.cmd_buf else {
            return;
        };
        if matches!(self.active_pass, ActiveVulkanPass::Render { .. }) {
            let scissor = vk::Rect2D {
                offset: vk::Offset2D {
                    x: rect.x as i32,
                    y: rect.y as i32,
                },
                extent: vk::Extent2D {
                    width: rect.width,
                    height: rect.height,
                },
            };
            // SAFETY: 动态剪裁状态已在图形管线启用。
            unsafe {
                self.device.raw_device().cmd_set_scissor(cb, 0, &[scissor]);
            }
        } else {
            self.latch_invalid("set_scissor_rect requires active render pass");
        }
    }

    fn set_viewport(&mut self, viewport: ViewportRect) {
        let Some(cb) = self.cmd_buf else {
            return;
        };
        if matches!(self.active_pass, ActiveVulkanPass::Render { .. }) {
            let vp = vk::Viewport {
                x: viewport.x,
                y: viewport.y,
                width: viewport.width,
                height: viewport.height,
                min_depth: viewport.min_depth,
                max_depth: viewport.max_depth,
            };
            // SAFETY: 动态视口状态已在图形管线启用。
            unsafe {
                self.device.raw_device().cmd_set_viewport(cb, 0, &[vp]);
            }
        } else {
            self.latch_invalid("set_viewport requires active render pass");
        }
    }

    fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        if self.error.is_some() || vertices.is_empty() || instances.is_empty() {
            return;
        }
        self.bind_descriptor_sets_for(vk::PipelineBindPoint::GRAPHICS);
        let Some(cb) = self.cmd_buf else {
            return;
        };
        if matches!(
            self.active_pass,
            ActiveVulkanPass::Render {
                pipeline_layout: Some(_)
            }
        ) {
            // SAFETY: 图形管线与描述符集已绑定。
            unsafe {
                self.device.raw_device().cmd_draw(
                    cb,
                    vertices.end - vertices.start,
                    instances.end - instances.start,
                    vertices.start,
                    instances.start,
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
        self.bind_descriptor_sets_for(vk::PipelineBindPoint::GRAPHICS);
        let Some(cb) = self.cmd_buf else {
            return;
        };
        if matches!(
            self.active_pass,
            ActiveVulkanPass::Render {
                pipeline_layout: Some(_)
            }
        ) {
            // SAFETY: 图形管线、描述符集与索引缓冲已绑定。
            unsafe {
                self.device.raw_device().cmd_draw_indexed(
                    cb,
                    indices.end - indices.start,
                    instances.end - instances.start,
                    indices.start,
                    base_vertex,
                    instances.start,
                );
            }
        } else {
            self.latch_invalid("draw_indexed requires active render pass and pipeline");
        }
    }

    fn dispatch(&mut self, workgroups_x: u32, workgroups_y: u32, workgroups_z: u32) {
        if self.error.is_some() || workgroups_x == 0 || workgroups_y == 0 || workgroups_z == 0 {
            return;
        }
        self.bind_descriptor_sets_for(vk::PipelineBindPoint::COMPUTE);
        let Some(cb) = self.cmd_buf else {
            return;
        };
        if matches!(
            self.active_pass,
            ActiveVulkanPass::Compute {
                pipeline_layout: Some(_)
            }
        ) {
            // SAFETY: 计算管线与描述符集已绑定。
            unsafe {
                self.device
                    .raw_device()
                    .cmd_dispatch(cb, workgroups_x, workgroups_y, workgroups_z);
            }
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
        if self.active_pass != ActiveVulkanPass::None {
            self.latch_invalid("copy_buffer_to_buffer cannot run inside an active pass");
            return;
        }
        let (Some(s), Some(d), Some(cb)) = (
            self.device.get_buffer(src),
            self.device.get_buffer(dst),
            self.cmd_buf,
        ) else {
            self.latch_invalid("copy_buffer_to_buffer unknown buffer");
            return;
        };
        let region = vk::BufferCopy {
            src_offset,
            dst_offset,
            size,
        };
        // SAFETY: 源与目标缓冲有效且位于通道外。
        unsafe {
            self.device
                .raw_device()
                .cmd_copy_buffer(cb, s, d, &[region]);
        }
    }

    fn copy_texture_region(
        &mut self,
        src: TextureCopyOrigin,
        dst: TextureCopyOrigin,
        extent: Extent3d,
    ) {
        if self.error.is_some() || extent.width == 0 || extent.height == 0 {
            return;
        }
        if self.active_pass != ActiveVulkanPass::None {
            self.latch_invalid("copy_texture_region cannot run inside an active pass");
            return;
        }
        let (Some((s_img, s_fmt, s_lay)), Some((d_img, d_fmt, d_lay)), Some(cb)) = (
            self.device.get_image_details(src.texture),
            self.device.get_image_details(dst.texture),
            self.cmd_buf,
        ) else {
            self.latch_invalid("copy_texture_region unknown image");
            return;
        };
        let s_aspect = to_vk_image_aspect(s_fmt);
        let d_aspect = to_vk_image_aspect(d_fmt);
        self.transition_image(
            cb,
            s_img,
            s_aspect,
            s_lay,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_WRITE,
            vk::PipelineStageFlags2::ALL_TRANSFER,
            vk::AccessFlags2::TRANSFER_READ,
        );
        self.transition_image(
            cb,
            d_img,
            d_aspect,
            d_lay,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
            vk::PipelineStageFlags2::ALL_TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
        );
        let region = vk::ImageCopy {
            src_subresource: vk::ImageSubresourceLayers {
                aspect_mask: s_aspect,
                mip_level: src.mip_level,
                base_array_layer: 0,
                layer_count: 1,
            },
            src_offset: vk::Offset3D {
                x: src.origin.x as i32,
                y: src.origin.y as i32,
                z: src.origin.z as i32,
            },
            dst_subresource: vk::ImageSubresourceLayers {
                aspect_mask: d_aspect,
                mip_level: dst.mip_level,
                base_array_layer: 0,
                layer_count: 1,
            },
            dst_offset: vk::Offset3D {
                x: dst.origin.x as i32,
                y: dst.origin.y as i32,
                z: dst.origin.z as i32,
            },
            extent: vk::Extent3D {
                width: extent.width,
                height: extent.height,
                depth: extent.depth_or_array_layers.max(1),
            },
        };
        // SAFETY: 两图像已切换至对应传输布局。
        unsafe {
            self.device.raw_device().cmd_copy_image(
                cb,
                s_img,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                d_img,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[region],
            );
        }
        self.device
            .set_image_layout(src.texture, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
        self.device
            .set_image_layout(dst.texture, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
    }

    fn copy_texture_to_buffer(
        &mut self,
        src: TextureCopyOrigin,
        dst: BufferId,
        layout: TextureDataLayout,
        extent: Extent3d,
    ) {
        if self.error.is_some() || extent.width == 0 || extent.height == 0 {
            return;
        }
        if self.active_pass != ActiveVulkanPass::None {
            self.latch_invalid("copy_texture_to_buffer cannot run inside an active pass");
            return;
        }
        let (Some((s_img, s_fmt, s_lay)), Some(d_buf), Some(cb)) = (
            self.device.get_image_details(src.texture),
            self.device.get_buffer(dst),
            self.cmd_buf,
        ) else {
            self.latch_invalid("copy_texture_to_buffer unknown handle");
            return;
        };
        let aspect = to_vk_image_aspect(s_fmt);
        self.transition_image(
            cb,
            s_img,
            aspect,
            s_lay,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_WRITE,
            vk::PipelineStageFlags2::ALL_TRANSFER,
            vk::AccessFlags2::TRANSFER_READ,
        );
        let bpp = s_fmt.bytes_per_pixel().max(1);
        let row_texels = layout.bytes_per_row / bpp;
        let region = vk::BufferImageCopy {
            buffer_offset: layout.offset,
            buffer_row_length: row_texels,
            buffer_image_height: layout.rows_per_image.unwrap_or(extent.height),
            image_subresource: vk::ImageSubresourceLayers {
                aspect_mask: aspect,
                mip_level: src.mip_level,
                base_array_layer: 0,
                layer_count: 1,
            },
            image_offset: vk::Offset3D {
                x: src.origin.x as i32,
                y: src.origin.y as i32,
                z: src.origin.z as i32,
            },
            image_extent: vk::Extent3D {
                width: extent.width,
                height: extent.height,
                depth: extent.depth_or_array_layers.max(1),
            },
        };
        // SAFETY: 源图像处于 `TRANSFER_SRC_OPTIMAL`，目标缓冲有效。
        unsafe {
            self.device.raw_device().cmd_copy_image_to_buffer(
                cb,
                s_img,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                d_buf,
                &[region],
            );
        }
        self.device
            .set_image_layout(src.texture, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
    }

    fn clear_resource(&mut self, view: TextureViewId, color: ClearColor) {
        if self.error.is_some() {
            return;
        }
        if self.active_pass != ActiveVulkanPass::None {
            self.latch_invalid("clear_resource cannot run inside an active pass");
            return;
        }
        let (Some((_, image, _, _, fmt, prev_lay)), Some(cb)) =
            (self.device.get_image_view_details(view), self.cmd_buf)
        else {
            self.latch_invalid("clear_resource unknown view");
            return;
        };
        let aspect = to_vk_image_aspect(fmt);
        self.transition_image(
            cb,
            image,
            aspect,
            prev_lay,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_WRITE,
            vk::PipelineStageFlags2::ALL_TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
        );
        let clear = vk::ClearColorValue {
            float32: [
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32,
            ],
        };
        let range = vk::ImageSubresourceRange {
            aspect_mask: aspect,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        // SAFETY: 图像已转至 `TRANSFER_DST_OPTIMAL` 且位于通道外部。
        unsafe {
            self.device.raw_device().cmd_clear_color_image(
                cb,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &clear,
                &[range],
            );
        }
        self.device
            .set_image_layout_for_view(view, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
    }

    fn resource_barrier(&mut self, barriers: &[ResourceBarrier]) {
        if self.error.is_some() || barriers.is_empty() || self.active_pass != ActiveVulkanPass::None
        {
            return;
        }
        let Some(cb) = self.cmd_buf else {
            return;
        };
        let mut img_barriers = Vec::new();
        let mut buf_barriers = Vec::new();
        for b in barriers {
            let plan = plan_state_barrier(b.before, b.after);
            let src_stage = to_vk_stage_mask2(plan.src_stage);
            let src_access = to_vk_access_mask2(plan.src_access);
            let dst_stage = to_vk_stage_mask2(plan.dst_stage);
            let dst_access = to_vk_access_mask2(plan.dst_access);
            match b.resource {
                BarrierResource::Texture(tex_id) => {
                    if let Some((img, fmt, cur_lay)) = self.device.get_image_details(tex_id) {
                        let new_lay = to_vk_image_layout(plan.new_layout);
                        img_barriers.push(
                            vk::ImageMemoryBarrier2::default()
                                .src_stage_mask(src_stage)
                                .src_access_mask(src_access)
                                .dst_stage_mask(dst_stage)
                                .dst_access_mask(dst_access)
                                .old_layout(cur_lay)
                                .new_layout(new_lay)
                                .image(img)
                                .subresource_range(vk::ImageSubresourceRange {
                                    aspect_mask: to_vk_image_aspect(fmt),
                                    base_mip_level: 0,
                                    level_count: vk::REMAINING_MIP_LEVELS,
                                    base_array_layer: 0,
                                    layer_count: vk::REMAINING_ARRAY_LAYERS,
                                }),
                        );
                        self.device.set_image_layout(tex_id, new_lay);
                    }
                }
                BarrierResource::Buffer(buf_id) => {
                    if let Some(buf) = self.device.get_buffer(buf_id) {
                        buf_barriers.push(
                            vk::BufferMemoryBarrier2::default()
                                .src_stage_mask(src_stage)
                                .src_access_mask(src_access)
                                .dst_stage_mask(dst_stage)
                                .dst_access_mask(dst_access)
                                .buffer(buf)
                                .offset(0)
                                .size(vk::WHOLE_SIZE),
                        );
                    }
                }
            }
        }
        if !img_barriers.is_empty() || !buf_barriers.is_empty() {
            let dep = vk::DependencyInfo::default()
                .image_memory_barriers(&img_barriers)
                .buffer_memory_barriers(&buf_barriers);
            // SAFETY: 所有句柄存活，命令缓冲处于通道外部。
            unsafe {
                self.device.raw_device().cmd_pipeline_barrier2(cb, &dep);
            }
        }
    }

    fn aliasing_barrier(&mut self, barriers: &[AliasingBarrier]) {
        if self.error.is_some() || barriers.is_empty() || self.active_pass != ActiveVulkanPass::None
        {
            return;
        }
        let Some(cb) = self.cmd_buf else {
            return;
        };
        let mut img_barriers = Vec::with_capacity(barriers.len());
        for b in barriers {
            let Ok(plan) =
                plan_aliasing_first_use(b.first_use, zenui_gpu::ResourceState::RenderTarget)
            else {
                continue;
            };
            if let Some((img, fmt, _)) = self.device.get_image_details(b.after) {
                let new_lay = to_vk_image_layout(plan.new_layout);
                img_barriers.push(
                    vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(to_vk_stage_mask2(plan.src_stage))
                        .src_access_mask(to_vk_access_mask2(plan.src_access))
                        .dst_stage_mask(to_vk_stage_mask2(plan.dst_stage))
                        .dst_access_mask(to_vk_access_mask2(plan.dst_access))
                        .old_layout(vk::ImageLayout::UNDEFINED)
                        .new_layout(new_lay)
                        .image(img)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: to_vk_image_aspect(fmt),
                            base_mip_level: 0,
                            level_count: vk::REMAINING_MIP_LEVELS,
                            base_array_layer: 0,
                            layer_count: vk::REMAINING_ARRAY_LAYERS,
                        }),
                );
                self.device.set_image_layout(b.after, new_lay);
            }
        }
        if !img_barriers.is_empty() {
            let dep = vk::DependencyInfo::default().image_memory_barriers(&img_barriers);
            // SAFETY: 别名目标图像存活且强制从 `UNDEFINED` 丢弃旧元数据，位于通道外。
            unsafe {
                self.device.raw_device().cmd_pipeline_barrier2(cb, &dep);
            }
        }
    }
}
