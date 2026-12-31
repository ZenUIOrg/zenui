//! Linux Vulkan 1.3 Dynamic Rendering 与 `synchronization2` 原生命令录制器（`#[cfg(target_os = "linux")]`）。
//!
//! 关键不变量：
//! - 全程使用 Vulkan 1.3 `vkCmdBeginRendering` / `vkCmdEndRendering`，零 `VkRenderPass`/`VkFramebuffer`；
//! - 渲染通道内命令先暂存并在 `end_render_pass()` 统一前置插入全部采样纹理 `SHADER_READ_ONLY_OPTIMAL`
//!   与附件布局转换屏障，杜绝在动态渲染通道内部非法插入图像布局屏障及 RTV+SRV 同通道别名冲突；
//! - 全部图像布局变更保持录制器本地事务态，仅在 `VulkanDevice::submit()` 成功后才写回设备状态；
//! - `Drop` 守卫自动归还未提交或中途丢弃的 `vk::CommandBuffer`，保证零命令缓冲泄漏。

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use ash::vk;
use zenui_gpu::{
    AliasingBarrier, BarrierResource, BindGroupId, BufferId, BufferUsages, ClearColor,
    CommandRecorder, ComputePassDescriptor, ComputePipelineId, Extent3d, GpuError, IndexFormat,
    RectU32, RenderDevice, RenderPassDescriptor, RenderPipelineId, ResourceBarrier, ResourceState,
    TextureCopyOrigin, TextureDataLayout, TextureDimension, TextureId, TextureUsages,
    TextureViewId, ViewportRect,
};

use crate::dynamic_rendering::{
    plan_aliasing_first_use, plan_dynamic_attachment, plan_state_barrier,
};
use crate::native::{VkBindGroupEntry, VulkanDevice};
use crate::native_conv::{
    to_vk_access_mask2, to_vk_image_aspect, to_vk_image_layout, to_vk_stage_mask2,
};
use crate::native_recorder_pass::{
    ActiveVkRenderPass, DeferredColorAtt, DeferredDepthAtt, ImageTransitionParams,
    PendingPushConstants, RecordedRenderCmd, bind_sets_now,
};

enum ActiveVulkanPass {
    None,
    Render(Box<ActiveVkRenderPass>),
    Compute {
        pipeline_layout: Option<(vk::PipelineLayout, u32, usize)>,
        pending_push: PendingPushConstants,
    },
}

/// 录制单帧命令的原生 Vulkan 1.3 命令录制器。
pub struct VulkanCommandRecorder {
    pub(crate) device: VulkanDevice,
    pub(crate) cmd_buf: Option<vk::CommandBuffer>,
    pub(crate) error: Option<GpuError>,
    holds_unsubmitted_token: bool,
    active_pass: ActiveVulkanPass,
    bound_groups: [Option<(VkBindGroupEntry, Vec<u32>)>; 8],
    local_layouts: HashMap<u64, vk::ImageLayout>,
    pub(crate) pending_aliasing_init: HashSet<u64>,
}

impl Drop for VulkanCommandRecorder {
    fn drop(&mut self) {
        if let Some(cb) = self.cmd_buf.take() {
            self.device.free_unused_command_buffer(cb);
        }
        if self.holds_unsubmitted_token {
            self.holds_unsubmitted_token = false;
            self.device.release_unsubmitted_recorder();
        }
    }
}

/// 已完成录制等待提交的 Vulkan 1.3 命令缓冲。
pub struct VulkanCommandBuffer {
    device: VulkanDevice,
    cmd_buf: Option<vk::CommandBuffer>,
    error: Option<GpuError>,
    final_layouts: HashMap<u64, vk::ImageLayout>,
    holds_unsubmitted_token: bool,
}

impl VulkanCommandBuffer {
    pub(crate) fn take_submission(
        &mut self,
    ) -> Result<(vk::CommandBuffer, HashMap<u64, vk::ImageLayout>, bool), GpuError> {
        if let Some(err) = self.error.take() {
            if let Some(cb) = self.cmd_buf.take() {
                self.device.free_unused_command_buffer(cb);
            }
            if self.holds_unsubmitted_token {
                self.holds_unsubmitted_token = false;
                self.device.release_unsubmitted_recorder();
            }
            return Err(err);
        }
        let Some(cb) = self.cmd_buf.take() else {
            if self.holds_unsubmitted_token {
                self.holds_unsubmitted_token = false;
                self.device.release_unsubmitted_recorder();
            }
            return Err(GpuError::Validation {
                message: String::from("Vulkan command buffer already consumed"),
            });
        };
        let held = std::mem::replace(&mut self.holds_unsubmitted_token, false);
        Ok((cb, std::mem::take(&mut self.final_layouts), held))
    }
}

impl Drop for VulkanCommandBuffer {
    fn drop(&mut self) {
        if let Some(cb) = self.cmd_buf.take() {
            self.device.free_unused_command_buffer(cb);
        }
        if self.holds_unsubmitted_token {
            self.holds_unsubmitted_token = false;
            self.device.release_unsubmitted_recorder();
        }
    }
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
            holds_unsubmitted_token: true,
            active_pass: ActiveVulkanPass::None,
            bound_groups: std::array::from_fn(|_| None),
            local_layouts: HashMap::new(),
            pending_aliasing_init: HashSet::new(),
        }
    }

    pub(crate) fn finish(mut self) -> VulkanCommandBuffer {
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("finish_recorder called while a Vulkan pass is still active");
        }
        if let Some(err) = self.error.take() {
            if let Some(cb) = self.cmd_buf.take() {
                self.device.free_unused_command_buffer(cb);
            }
            if self.holds_unsubmitted_token {
                self.holds_unsubmitted_token = false;
                self.device.release_unsubmitted_recorder();
            }
            return VulkanCommandBuffer {
                device: self.device.clone(),
                cmd_buf: None,
                error: Some(err),
                final_layouts: HashMap::new(),
                holds_unsubmitted_token: false,
            };
        }
        let Some(cb) = self.cmd_buf.take() else {
            if self.holds_unsubmitted_token {
                self.holds_unsubmitted_token = false;
                self.device.release_unsubmitted_recorder();
            }
            return VulkanCommandBuffer {
                device: self.device.clone(),
                cmd_buf: None,
                error: Some(GpuError::Validation {
                    message: String::from("Vulkan command buffer missing"),
                }),
                final_layouts: HashMap::new(),
                holds_unsubmitted_token: false,
            };
        };
        // SAFETY: 命令缓冲处于录制态且全部动态渲染通道已关闭。
        let res = unsafe { self.device.raw_device().end_command_buffer(cb) };
        match res {
            Ok(()) => {
                let held = std::mem::replace(&mut self.holds_unsubmitted_token, false);
                VulkanCommandBuffer {
                    device: self.device.clone(),
                    cmd_buf: Some(cb),
                    error: None,
                    final_layouts: std::mem::take(&mut self.local_layouts),
                    holds_unsubmitted_token: held,
                }
            }
            Err(e) => {
                self.device.free_unused_command_buffer(cb);
                if self.holds_unsubmitted_token {
                    self.holds_unsubmitted_token = false;
                    self.device.release_unsubmitted_recorder();
                }
                VulkanCommandBuffer {
                    device: self.device.clone(),
                    cmd_buf: None,
                    error: Some(GpuError::Validation {
                        message: format!("vkEndCommandBuffer failed: {e}"),
                    }),
                    final_layouts: HashMap::new(),
                    holds_unsubmitted_token: false,
                }
            }
        }
    }

    pub(crate) fn latch_invalid(&mut self, msg: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(GpuError::InvalidDescriptor {
                message: msg.into(),
            });
        }
    }

    pub(crate) fn current_layout(
        &mut self,
        tex_id: TextureId,
        device_layout: vk::ImageLayout,
    ) -> vk::ImageLayout {
        *self
            .local_layouts
            .entry(tex_id.raw())
            .or_insert(device_layout)
    }

    pub(crate) fn set_local_layout(&mut self, tex_id: TextureId, layout: vk::ImageLayout) {
        self.local_layouts.insert(tex_id.raw(), layout);
    }
}

impl CommandRecorder for VulkanCommandRecorder {
    fn begin_render_pass(&mut self, desc: &RenderPassDescriptor<'_>) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("begin_render_pass called while another pass is active");
            return;
        }
        if desc.color_attachments.len() > 8 {
            self.latch_invalid("Vulkan render pass exceeds 8 color attachments");
            return;
        }

        let mut color_atts = Vec::with_capacity(desc.color_attachments.len());
        let mut render_extent: Option<vk::Extent2D> = None;

        for att in desc.color_attachments {
            let Some((view, tex_id, image, meta, _)) =
                self.device.get_image_view_full_details(att.view)
            else {
                self.latch_invalid(format!("unknown Vulkan color view {}", att.view.raw()));
                return;
            };
            if meta.format.is_depth() || !meta.usage.contains(TextureUsages::RENDER_ATTACHMENT) {
                self.latch_invalid(format!(
                    "Vulkan color attachment {} invalid format or missing RENDER_ATTACHMENT",
                    att.view.raw()
                ));
                return;
            }
            let requires_alias_init = self.pending_aliasing_init.contains(&tex_id.raw());
            if let Err(err) =
                plan_dynamic_attachment(att.load_op, att.store_op, false, requires_alias_init)
            {
                self.error = Some(err);
                return;
            }
            render_extent = Some(match render_extent {
                None => vk::Extent2D {
                    width: meta.size.width,
                    height: meta.size.height,
                },
                Some(cur) => vk::Extent2D {
                    width: cur.width.min(meta.size.width),
                    height: cur.height.min(meta.size.height),
                },
            });
            color_atts.push(DeferredColorAtt {
                tex_id,
                image,
                view,
                format: meta.format,
                load_op: att.load_op,
                store_op: att.store_op,
            });
        }

        let depth_att = if let Some(ds) = desc.depth_stencil_attachment {
            let Some((view, tex_id, image, meta, _)) =
                self.device.get_image_view_full_details(ds.view)
            else {
                self.latch_invalid(format!("unknown Vulkan depth view {}", ds.view.raw()));
                return;
            };
            if !meta.format.is_depth() || !meta.usage.contains(TextureUsages::RENDER_ATTACHMENT) {
                self.latch_invalid(format!(
                    "Vulkan depth attachment {} must be depth with RENDER_ATTACHMENT",
                    ds.view.raw()
                ));
                return;
            }
            let requires_alias_init = self.pending_aliasing_init.contains(&tex_id.raw());
            if let Err(err) = plan_dynamic_attachment(
                ds.depth_load_op,
                ds.depth_store_op,
                true,
                requires_alias_init,
            ) {
                self.error = Some(err);
                return;
            }
            render_extent = Some(match render_extent {
                None => vk::Extent2D {
                    width: meta.size.width,
                    height: meta.size.height,
                },
                Some(cur) => vk::Extent2D {
                    width: cur.width.min(meta.size.width),
                    height: cur.height.min(meta.size.height),
                },
            });
            Some(DeferredDepthAtt {
                tex_id,
                image,
                view,
                format: meta.format,
                load_op: ds.depth_load_op,
                store_op: ds.depth_store_op,
            })
        } else {
            None
        };

        self.bound_groups = std::array::from_fn(|_| None);
        self.active_pass = ActiveVulkanPass::Render(Box::new(ActiveVkRenderPass {
            color_atts,
            depth_att,
            render_extent: render_extent.unwrap_or(vk::Extent2D {
                width: 1,
                height: 1,
            }),
            cmds: Vec::new(),
            has_pipeline: false,
        }));
    }

    fn end_render_pass(&mut self) {
        let prev = std::mem::replace(&mut self.active_pass, ActiveVulkanPass::None);
        match prev {
            ActiveVulkanPass::Render(rp) => self.flush_deferred_render_pass(*rp),
            other => {
                self.active_pass = other;
                self.latch_invalid("end_render_pass called without active render pass");
            }
        }
    }

    fn begin_compute_pass(&mut self, _desc: &ComputePassDescriptor<'_>) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("begin_compute_pass called while another pass is active");
            return;
        }
        self.bound_groups = std::array::from_fn(|_| None);
        self.active_pass = ActiveVulkanPass::Compute {
            pipeline_layout: None,
            pending_push: PendingPushConstants::new(),
        };
    }

    fn end_compute_pass(&mut self) {
        if matches!(self.active_pass, ActiveVulkanPass::Compute { .. }) {
            self.active_pass = ActiveVulkanPass::None;
        } else {
            self.latch_invalid("end_compute_pass called without active compute pass");
        }
    }

    fn set_pipeline(&mut self, pipeline: RenderPipelineId) {
        if self.error.is_some() {
            return;
        }
        let Some((vk_pipe, vk_layout, root_constants_bytes, set_layout_count)) =
            self.device.get_render_pipeline(pipeline)
        else {
            self.latch_invalid(format!("unknown Vulkan render pipeline {}", pipeline.raw()));
            return;
        };
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.has_pipeline = true;
            rp.cmds.push(RecordedRenderCmd::SetPipeline {
                pipeline: vk_pipe,
                layout: vk_layout,
                root_constants_bytes,
                set_layout_count,
            });
        } else {
            self.latch_invalid("set_pipeline requires active render pass");
        }
    }

    fn set_compute_pipeline(&mut self, pipeline: ComputePipelineId) {
        if self.error.is_some() {
            return;
        }
        let Some((vk_pipe, vk_layout, root_constants_bytes, set_layout_count)) =
            self.device.get_compute_pipeline(pipeline)
        else {
            self.latch_invalid(format!(
                "unknown Vulkan compute pipeline {}",
                pipeline.raw()
            ));
            return;
        };
        let Some(cb) = self.cmd_buf else {
            return;
        };
        let mut push_err: Option<String> = None;
        if let ActiveVulkanPass::Compute {
            ref mut pipeline_layout,
            ref mut pending_push,
        } = self.active_pass
        {
            if pending_push.len() > 0 {
                if pending_push.len() as u32 > root_constants_bytes {
                    push_err = Some(format!(
                        "Vulkan compute push constants 0..{} exceed pipeline range {root_constants_bytes}",
                        pending_push.len()
                    ));
                } else {
                    // SAFETY: 命令缓冲录制中，计算管线与管线布局有效，推常量区间已校验。
                    unsafe {
                        let dev = self.device.raw_device();
                        dev.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, vk_pipe);
                        dev.cmd_push_constants(
                            cb,
                            vk_layout,
                            vk::ShaderStageFlags::COMPUTE,
                            0,
                            pending_push.as_slice(),
                        );
                    }
                    pending_push.clear();
                    *pipeline_layout = Some((vk_layout, root_constants_bytes, set_layout_count));
                }
            } else {
                // SAFETY: 命令缓冲录制中，计算管线有效。
                unsafe {
                    self.device.raw_device().cmd_bind_pipeline(
                        cb,
                        vk::PipelineBindPoint::COMPUTE,
                        vk_pipe,
                    );
                }
                *pipeline_layout = Some((vk_layout, root_constants_bytes, set_layout_count));
            }
        } else {
            push_err = Some(String::from(
                "set_compute_pipeline requires active compute pass",
            ));
        }
        if let Some(msg) = push_err {
            self.latch_invalid(msg);
        }
    }

    fn set_bind_slots(&mut self, group: u32, bind_group: BindGroupId, dynamic_offsets: &[u32]) {
        if self.error.is_some() {
            return;
        }
        if matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("set_bind_slots requires active render or compute pass");
            return;
        }
        if group as usize >= self.bound_groups.len() {
            self.latch_invalid(format!("Vulkan descriptor set index {group} out of range"));
            return;
        }
        let Some(entry) = self.device.get_bind_group_entry(bind_group) else {
            self.latch_invalid(format!("unknown Vulkan bind group {}", bind_group.raw()));
            return;
        };
        if dynamic_offsets.len() != entry.dynamic_offset_count {
            self.latch_invalid(format!(
                "Vulkan dynamic offset count {} != expected {}",
                dynamic_offsets.len(),
                entry.dynamic_offset_count
            ));
            return;
        }
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.cmds.push(RecordedRenderCmd::SetBindSlots {
                group,
                entry: entry.clone(),
                dyn_offsets: dynamic_offsets.to_vec(),
            });
        }
        self.bound_groups[group as usize] = Some((entry, dynamic_offsets.to_vec()));
    }

    fn set_vertex_buffer(&mut self, slot: u32, buffer: BufferId, offset: u64, size: Option<u64>) {
        if self.error.is_some() {
            return;
        }
        let Some((vk_buf, buf_size, buf_usage)) = self.device.get_buffer_details(buffer) else {
            self.latch_invalid(format!("unknown Vulkan vertex buffer {}", buffer.raw()));
            return;
        };
        if !buf_usage.contains(BufferUsages::VERTEX)
            || offset >= buf_size
            || size.is_some_and(|s| s == 0 || offset.checked_add(s).is_none_or(|e| e > buf_size))
        {
            self.latch_invalid(format!(
                "invalid Vulkan vertex buffer binding {} at offset {offset}",
                buffer.raw()
            ));
            return;
        }
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.cmds.push(RecordedRenderCmd::SetVertexBuffer {
                slot,
                buffer: vk_buf,
                offset,
            });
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
        if self.error.is_some() {
            return;
        }
        let Some((vk_buf, buf_size, buf_usage)) = self.device.get_buffer_details(buffer) else {
            self.latch_invalid(format!("unknown Vulkan index buffer {}", buffer.raw()));
            return;
        };
        if !buf_usage.contains(BufferUsages::INDEX)
            || offset >= buf_size
            || size.is_some_and(|s| s == 0 || offset.checked_add(s).is_none_or(|e| e > buf_size))
        {
            self.latch_invalid(format!(
                "invalid Vulkan index buffer binding {} at offset {offset}",
                buffer.raw()
            ));
            return;
        }
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.cmds.push(RecordedRenderCmd::SetIndexBuffer {
                buffer: vk_buf,
                format,
                offset,
            });
        } else {
            self.latch_invalid("set_index_buffer requires active render pass");
        }
    }

    fn set_root_constants(&mut self, offset_bytes: u32, data: &[u8]) {
        if self.error.is_some() || data.is_empty() {
            return;
        }
        let max_bytes = self.device.capabilities().max_root_constants_bytes;
        let len_u32 = u32::try_from(data.len()).unwrap_or(u32::MAX);
        if !offset_bytes.is_multiple_of(4)
            || !data.len().is_multiple_of(4)
            || offset_bytes
                .checked_add(len_u32)
                .is_none_or(|end| end > max_bytes)
        {
            self.latch_invalid(format!(
                "invalid Vulkan push constants range {offset_bytes}..+{} (max {max_bytes})",
                data.len()
            ));
            return;
        }
        let mut err_msg: Option<String> = None;
        match self.active_pass {
            ActiveVulkanPass::Render(ref mut rp) => {
                rp.cmds.push(RecordedRenderCmd::SetRootConstants {
                    offset_bytes,
                    data: data.to_vec(),
                });
            }
            ActiveVulkanPass::Compute {
                pipeline_layout,
                ref mut pending_push,
            } => {
                if let (Some(cb), Some((layout, max_pc, _))) = (self.cmd_buf, pipeline_layout) {
                    if offset_bytes
                        .checked_add(len_u32)
                        .is_none_or(|end| end > max_pc)
                    {
                        err_msg = Some(format!(
                            "Vulkan compute push constants {offset_bytes}..+{len_u32} exceed pipeline range {max_pc}"
                        ));
                    } else {
                        // SAFETY: 偏移与长度均 4 字节对齐且在当前管线推常量上限内。
                        unsafe {
                            self.device.raw_device().cmd_push_constants(
                                cb,
                                layout,
                                vk::ShaderStageFlags::COMPUTE,
                                offset_bytes,
                                data,
                            );
                        }
                    }
                } else {
                    pending_push.write(offset_bytes, data);
                }
            }
            ActiveVulkanPass::None => {
                err_msg = Some(String::from(
                    "set_root_constants requires active render or compute pass",
                ));
            }
        }
        if let Some(msg) = err_msg {
            self.latch_invalid(msg);
        }
    }

    fn set_scissor_rect(&mut self, rect: RectU32) {
        if self.error.is_some() {
            return;
        }
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.cmds.push(RecordedRenderCmd::SetScissor(rect));
        } else {
            self.latch_invalid("set_scissor_rect requires active render pass");
        }
    }

    fn set_viewport(&mut self, viewport: ViewportRect) {
        if self.error.is_some() {
            return;
        }
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.cmds.push(RecordedRenderCmd::SetViewport(viewport));
        } else {
            self.latch_invalid("set_viewport requires active render pass");
        }
    }

    fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        if self.error.is_some() || vertices.is_empty() || instances.is_empty() {
            return;
        }
        let ok = if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            if rp.has_pipeline {
                rp.cmds.push(RecordedRenderCmd::Draw {
                    vertices,
                    instances,
                });
                true
            } else {
                false
            }
        } else {
            false
        };
        if !ok {
            self.latch_invalid("draw requires active render pass and pipeline");
        }
    }

    fn draw_indexed(&mut self, indices: Range<u32>, base_vertex: i32, instances: Range<u32>) {
        if self.error.is_some() || indices.is_empty() || instances.is_empty() {
            return;
        }
        let ok = if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            if rp.has_pipeline {
                rp.cmds.push(RecordedRenderCmd::DrawIndexed {
                    indices,
                    base_vertex,
                    instances,
                });
                true
            } else {
                false
            }
        } else {
            false
        };
        if !ok {
            self.latch_invalid("draw_indexed requires active render pass and pipeline");
        }
    }

    fn dispatch(&mut self, workgroups_x: u32, workgroups_y: u32, workgroups_z: u32) {
        if self.error.is_some() || workgroups_x == 0 || workgroups_y == 0 || workgroups_z == 0 {
            return;
        }
        let ActiveVulkanPass::Compute {
            pipeline_layout: Some((layout, _, set_layout_count)),
            ..
        } = self.active_pass
        else {
            self.latch_invalid("dispatch requires active compute pass and compute pipeline");
            return;
        };
        let Some(cb) = self.cmd_buf else {
            return;
        };

        // 校验同一存储缓冲不得在当前管线布局范围内同时绑定为只读与读写槽位，并转换已绑定采样纹理布局。
        let mut ro_bufs = HashSet::new();
        let mut rw_bufs = HashSet::new();
        let mut sampled_tex = Vec::new();
        for slot in self.bound_groups.iter().take(set_layout_count) {
            if let Some((entry, _)) = slot {
                ro_bufs.extend(entry.ro_storage_buffers.iter().copied());
                rw_bufs.extend(entry.rw_storage_buffers.iter().copied());
                sampled_tex.extend_from_slice(&entry.sampled_textures);
            }
        }
        for b in &rw_bufs {
            if ro_bufs.contains(b) {
                self.latch_invalid(format!(
                    "Vulkan compute dispatch binds buffer {} as both read-only and read-write storage",
                    b.raw()
                ));
                return;
            }
        }
        for tex_id in sampled_tex {
            if let Some((image, meta, dev_lay)) = self.device.get_image_full_details(tex_id) {
                let cur_lay = self.current_layout(tex_id, dev_lay);
                if cur_lay != vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL {
                    self.transition_image(
                        cb,
                        &ImageTransitionParams {
                            image,
                            aspect: to_vk_image_aspect(meta.format),
                            old_layout: cur_lay,
                            new_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                            src_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                            src_access: vk::AccessFlags2::MEMORY_WRITE,
                            dst_stage: vk::PipelineStageFlags2::COMPUTE_SHADER,
                            dst_access: vk::AccessFlags2::SHADER_READ,
                        },
                    );
                    self.set_local_layout(tex_id, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                }
            }
        }

        let sets_snapshot: [Option<(vk::DescriptorSet, Vec<u32>)>; 8] = std::array::from_fn(|i| {
            self.bound_groups[i]
                .as_ref()
                .map(|(entry, offs)| (entry.set, offs.clone()))
        });
        bind_sets_now(
            self.device.raw_device(),
            cb,
            vk::PipelineBindPoint::COMPUTE,
            layout,
            &sets_snapshot,
            set_layout_count,
        );
        // 计算前后均加全局存储屏障，确保跨派发及计算→顶点/着色器消费零竞态。
        self.emit_memory_barrier(
            cb,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE,
        );
        // SAFETY: 计算管线与描述符集已绑定。
        unsafe {
            self.device
                .raw_device()
                .cmd_dispatch(cb, workgroups_x, workgroups_y, workgroups_z);
        }
        self.emit_memory_barrier(
            cb,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
        );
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
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("copy_buffer_to_buffer cannot run inside an active pass");
            return;
        }
        let (Some((s, s_size, s_usage)), Some((d, d_size, d_usage)), Some(cb)) = (
            self.device.get_buffer_details(src),
            self.device.get_buffer_details(dst),
            self.cmd_buf,
        ) else {
            self.latch_invalid("copy_buffer_to_buffer unknown buffer");
            return;
        };
        if !s_usage.contains(BufferUsages::COPY_SRC)
            || !d_usage.contains(BufferUsages::COPY_DST)
            || src_offset.checked_add(size).is_none_or(|e| e > s_size)
            || dst_offset.checked_add(size).is_none_or(|e| e > d_size)
        {
            self.latch_invalid("copy_buffer_to_buffer usage or bounds invalid");
            return;
        }
        let region = vk::BufferCopy {
            src_offset,
            dst_offset,
            size,
        };
        self.emit_memory_barrier(
            cb,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_WRITE,
            vk::PipelineStageFlags2::ALL_TRANSFER,
            vk::AccessFlags2::TRANSFER_READ | vk::AccessFlags2::TRANSFER_WRITE,
        );
        // SAFETY: 源与目标缓冲有效且位于通道外，前置屏障保证前序写入可见。
        unsafe {
            self.device
                .raw_device()
                .cmd_copy_buffer(cb, s, d, &[region]);
        }
        self.emit_memory_barrier(
            cb,
            vk::PipelineStageFlags2::ALL_TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
        );
    }

    fn copy_texture_region(
        &mut self,
        src: TextureCopyOrigin,
        dst: TextureCopyOrigin,
        extent: Extent3d,
    ) {
        if self.error.is_some()
            || extent.width == 0
            || extent.height == 0
            || extent.depth_or_array_layers == 0
        {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("copy_texture_region cannot run inside an active pass");
            return;
        }
        let (Some((s_img, s_meta, s_dev_lay)), Some((d_img, d_meta, d_dev_lay)), Some(cb)) = (
            self.device.get_image_full_details(src.texture),
            self.device.get_image_full_details(dst.texture),
            self.cmd_buf,
        ) else {
            self.latch_invalid("copy_texture_region unknown image");
            return;
        };
        if !s_meta.usage.contains(TextureUsages::COPY_SRC)
            || !d_meta.usage.contains(TextureUsages::COPY_DST)
            || s_meta.format != d_meta.format
            || src.mip_level >= s_meta.mip_levels
            || dst.mip_level >= d_meta.mip_levels
        {
            self.latch_invalid("copy_texture_region invalid usage, format mismatch, or mip level");
            return;
        }
        let s_mip_w = (s_meta.size.width >> src.mip_level).max(1);
        let s_mip_h = (s_meta.size.height >> src.mip_level).max(1);
        let s_mip_d = if s_meta.dimension == TextureDimension::D3 {
            (s_meta.size.depth_or_array_layers >> src.mip_level).max(1)
        } else {
            s_meta.size.depth_or_array_layers.max(1)
        };
        let d_mip_w = (d_meta.size.width >> dst.mip_level).max(1);
        let d_mip_h = (d_meta.size.height >> dst.mip_level).max(1);
        let d_mip_d = if d_meta.dimension == TextureDimension::D3 {
            (d_meta.size.depth_or_array_layers >> dst.mip_level).max(1)
        } else {
            d_meta.size.depth_or_array_layers.max(1)
        };
        let depth = extent.depth_or_array_layers.max(1);
        if src
            .origin
            .x
            .checked_add(extent.width)
            .is_none_or(|e| e > s_mip_w)
            || src
                .origin
                .y
                .checked_add(extent.height)
                .is_none_or(|e| e > s_mip_h)
            || src.origin.z.checked_add(depth).is_none_or(|e| e > s_mip_d)
            || dst
                .origin
                .x
                .checked_add(extent.width)
                .is_none_or(|e| e > d_mip_w)
            || dst
                .origin
                .y
                .checked_add(extent.height)
                .is_none_or(|e| e > d_mip_h)
            || dst.origin.z.checked_add(depth).is_none_or(|e| e > d_mip_d)
        {
            self.latch_invalid("copy_texture_region source or destination bounds out of range");
            return;
        }
        let s_lay = self.current_layout(src.texture, s_dev_lay);
        let s_aspect = to_vk_image_aspect(s_meta.format);
        let d_aspect = to_vk_image_aspect(d_meta.format);
        let (src_copy_lay, dst_copy_lay) = if src.texture == dst.texture {
            self.transition_image(
                cb,
                &ImageTransitionParams {
                    image: s_img,
                    aspect: s_aspect,
                    old_layout: s_lay,
                    new_layout: vk::ImageLayout::GENERAL,
                    src_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                    src_access: vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
                    dst_stage: vk::PipelineStageFlags2::ALL_TRANSFER,
                    dst_access: vk::AccessFlags2::TRANSFER_READ | vk::AccessFlags2::TRANSFER_WRITE,
                },
            );
            (vk::ImageLayout::GENERAL, vk::ImageLayout::GENERAL)
        } else {
            let d_lay = self.current_layout(dst.texture, d_dev_lay);
            self.transition_image(
                cb,
                &ImageTransitionParams {
                    image: s_img,
                    aspect: s_aspect,
                    old_layout: s_lay,
                    new_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    src_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                    src_access: vk::AccessFlags2::MEMORY_WRITE,
                    dst_stage: vk::PipelineStageFlags2::ALL_TRANSFER,
                    dst_access: vk::AccessFlags2::TRANSFER_READ,
                },
            );
            self.transition_image(
                cb,
                &ImageTransitionParams {
                    image: d_img,
                    aspect: d_aspect,
                    old_layout: d_lay,
                    new_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    src_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                    src_access: vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
                    dst_stage: vk::PipelineStageFlags2::ALL_TRANSFER,
                    dst_access: vk::AccessFlags2::TRANSFER_WRITE,
                },
            );
            (
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            )
        };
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
        // SAFETY: 两图像（或同图像自拷贝）已切换至对应传输布局。
        unsafe {
            self.device.raw_device().cmd_copy_image(
                cb,
                s_img,
                src_copy_lay,
                d_img,
                dst_copy_lay,
                &[region],
            );
        }
        self.set_local_layout(src.texture, src_copy_lay);
        self.set_local_layout(dst.texture, dst_copy_lay);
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
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("copy_texture_to_buffer cannot run inside an active pass");
            return;
        }
        if extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0 {
            self.latch_invalid("copy_texture_to_buffer extent dimensions must be > 0");
            return;
        }
        let (Some((s_img, s_meta, s_dev_lay)), Some((d_buf, d_size, d_usage)), Some(cb)) = (
            self.device.get_image_full_details(src.texture),
            self.device.get_buffer_details(dst),
            self.cmd_buf,
        ) else {
            self.latch_invalid("copy_texture_to_buffer unknown handle");
            return;
        };
        let bpp = s_meta.format.bytes_per_pixel();
        if !s_meta.usage.contains(TextureUsages::COPY_SRC)
            || !d_usage.contains(BufferUsages::COPY_DST)
            || s_meta.format.is_depth()
            || src.mip_level >= s_meta.mip_levels
            || bpp == 0
        {
            self.latch_invalid("copy_texture_to_buffer invalid usage, depth format, or mip");
            return;
        }
        let mip_w = (s_meta.size.width >> src.mip_level).max(1);
        let mip_h = (s_meta.size.height >> src.mip_level).max(1);
        let mip_d = if s_meta.dimension == TextureDimension::D3 {
            (s_meta.size.depth_or_array_layers >> src.mip_level).max(1)
        } else {
            s_meta.size.depth_or_array_layers.max(1)
        };
        let row_bytes = u64::from(extent.width).saturating_mul(u64::from(bpp));
        let bpr = u64::from(layout.bytes_per_row);
        let rows_per_img = layout.rows_per_image.unwrap_or(extent.height);
        let req_bytes = u64::from(extent.depth_or_array_layers - 1)
            .checked_mul(bpr.saturating_mul(u64::from(rows_per_img)))
            .and_then(|d| {
                d.checked_add(u64::from(extent.height - 1).saturating_mul(bpr))
                    .and_then(|v| v.checked_add(row_bytes))
            });
        if src
            .origin
            .x
            .checked_add(extent.width)
            .is_none_or(|e| e > mip_w)
            || src
                .origin
                .y
                .checked_add(extent.height)
                .is_none_or(|e| e > mip_h)
            || src
                .origin
                .z
                .checked_add(extent.depth_or_array_layers)
                .is_none_or(|e| e > mip_d)
            || bpr < row_bytes
            || !bpr.is_multiple_of(u64::from(bpp))
            || !layout.offset.is_multiple_of(u64::from(bpp))
            || rows_per_img < extent.height
            || req_bytes
                .and_then(|r| layout.offset.checked_add(r))
                .is_none_or(|end| end > d_size)
        {
            self.latch_invalid("copy_texture_to_buffer region or destination buffer out of bounds");
            return;
        }
        let s_lay = self.current_layout(src.texture, s_dev_lay);
        let aspect = to_vk_image_aspect(s_meta.format);
        self.transition_image(
            cb,
            &ImageTransitionParams {
                image: s_img,
                aspect,
                old_layout: s_lay,
                new_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                src_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                src_access: vk::AccessFlags2::MEMORY_WRITE,
                dst_stage: vk::PipelineStageFlags2::ALL_TRANSFER,
                dst_access: vk::AccessFlags2::TRANSFER_READ,
            },
        );
        let region = vk::BufferImageCopy {
            buffer_offset: layout.offset,
            buffer_row_length: layout.bytes_per_row / bpp,
            buffer_image_height: rows_per_img,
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
                depth: extent.depth_or_array_layers,
            },
        };
        // SAFETY: 源图像处于 `TRANSFER_SRC_OPTIMAL`，目标缓冲有效且边界与对齐已校验。
        unsafe {
            self.device.raw_device().cmd_copy_image_to_buffer(
                cb,
                s_img,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                d_buf,
                &[region],
            );
        }
        self.emit_memory_barrier(
            cb,
            vk::PipelineStageFlags2::ALL_TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
        );
        self.set_local_layout(src.texture, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
    }

    fn clear_resource(&mut self, view: TextureViewId, color: ClearColor) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("clear_resource cannot run inside an active pass");
            return;
        }
        let (Some((_, tex_id, image, meta, dev_lay)), Some(cb)) =
            (self.device.get_image_view_full_details(view), self.cmd_buf)
        else {
            self.latch_invalid("clear_resource unknown view");
            return;
        };
        let prev_lay = self.current_layout(tex_id, dev_lay);
        let aspect = to_vk_image_aspect(meta.format);
        self.transition_image(
            cb,
            &ImageTransitionParams {
                image,
                aspect,
                old_layout: prev_lay,
                new_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                src_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                src_access: vk::AccessFlags2::MEMORY_WRITE,
                dst_stage: vk::PipelineStageFlags2::ALL_TRANSFER,
                dst_access: vk::AccessFlags2::TRANSFER_WRITE,
            },
        );
        let range = vk::ImageSubresourceRange {
            aspect_mask: aspect,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        if meta.format.is_depth() {
            let depth_val = vk::ClearDepthStencilValue {
                depth: color.r as f32,
                stencil: 0,
            };
            // SAFETY: 深度图像已转至 `TRANSFER_DST_OPTIMAL` 且位于通道外部。
            unsafe {
                self.device.raw_device().cmd_clear_depth_stencil_image(
                    cb,
                    image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &depth_val,
                    &[range],
                );
            }
        } else {
            let clear = vk::ClearColorValue {
                float32: [
                    color.r as f32,
                    color.g as f32,
                    color.b as f32,
                    color.a as f32,
                ],
            };
            // SAFETY: 颜色图像已转至 `TRANSFER_DST_OPTIMAL` 且位于通道外部。
            unsafe {
                self.device.raw_device().cmd_clear_color_image(
                    cb,
                    image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &clear,
                    &[range],
                );
            }
        }
        self.pending_aliasing_init.remove(&tex_id.raw());
        self.set_local_layout(tex_id, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
    }

    fn resource_barrier(&mut self, barriers: &[ResourceBarrier]) {
        if self.error.is_some() || barriers.is_empty() {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("resource_barrier cannot run inside an active pass");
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
                    if let Some((img, meta, dev_lay)) = self.device.get_image_full_details(tex_id) {
                        let cur_lay = self.current_layout(tex_id, dev_lay);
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
                                    aspect_mask: to_vk_image_aspect(meta.format),
                                    base_mip_level: 0,
                                    level_count: vk::REMAINING_MIP_LEVELS,
                                    base_array_layer: 0,
                                    layer_count: vk::REMAINING_ARRAY_LAYERS,
                                }),
                        );
                        self.set_local_layout(tex_id, new_lay);
                    }
                }
                BarrierResource::Buffer(buf_id) => {
                    if let Some((buf, _, _)) = self.device.get_buffer_details(buf_id) {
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
        if self.error.is_some() || barriers.is_empty() {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("aliasing_barrier cannot run inside an active pass");
            return;
        }
        let Some(cb) = self.cmd_buf else {
            return;
        };
        let mut img_barriers = Vec::with_capacity(barriers.len());
        for b in barriers {
            let Some((img, meta, _)) = self.device.get_image_full_details(b.after) else {
                continue;
            };
            let dst_state = if meta.format.is_depth() {
                ResourceState::DepthWrite
            } else {
                ResourceState::RenderTarget
            };
            let Ok(plan) = plan_aliasing_first_use(b.first_use, dst_state) else {
                continue;
            };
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
                        aspect_mask: to_vk_image_aspect(meta.format),
                        base_mip_level: 0,
                        level_count: vk::REMAINING_MIP_LEVELS,
                        base_array_layer: 0,
                        layer_count: vk::REMAINING_ARRAY_LAYERS,
                    }),
            );
            self.set_local_layout(b.after, new_lay);
            self.pending_aliasing_init.insert(b.after.raw());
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
