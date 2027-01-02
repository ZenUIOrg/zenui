//! Linux Vulkan 1.3 Dynamic Rendering 与 `synchronization2` 原生命令录制器（`#[cfg(target_os = "linux")]`）。
//!
//! 关键不变量：
//! - 全程使用 Vulkan 1.3 `vkCmdBeginRendering` / `vkCmdEndRendering`，零 `VkRenderPass`/`VkFramebuffer`；
//! - 所有触及到的缓冲、图像、视图、绑定组与管线均经 `Arc` 钉扎至 `kept_alive`，随提交与时间线围栏完成自动释放；
//! - 渲染通道内命令先校验再延迟刷出，杜绝通道内插入图像屏障、RTV+SRV 别名、跨布局绑定、未绑定/越界索引绘制与反转绘制区间；
//! - 全部图像布局变更保持录制器本地事务态，仅在 `VulkanDevice::submit()` 成功后写回 `VkImageObj`。

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use ash::vk;
use zenui_gpu::{
    AliasingBarrier, BindGroupId, BufferCopyValidation, BufferId, ClearColor, CommandRecorder,
    ComputePassDescriptor, ComputePipelineId, Extent3d, GpuError, IndexFormat, RectU32,
    RenderPassDescriptor, RenderPipelineId, ResourceBarrier, TargetOpacityClass, TextureCopyOrigin,
    TextureDataLayout, TextureDimension, TextureId, TextureUsages, TextureViewId, ViewportRect,
    mip_extent, validate_copy_buffer_to_buffer, validate_copy_texture_region,
    validate_copy_texture_to_buffer, validate_draw_indexed_bounds, validate_draw_ranges,
    validate_dynamic_offsets, validate_index_buffer_binding, validate_root_constants_write,
    validate_scissor_rect, validate_vertex_buffer_binding, validate_viewport,
};

use crate::dynamic_rendering::plan_dynamic_attachment;
use crate::native::VulkanDevice;
use crate::native_conv::to_vk_image_aspect;
use crate::native_recorder_pass::{
    ActiveVkRenderPass, DeferredColorAtt, DeferredDepthAtt, ImageTransitionParams,
    RecordedRenderCmd, bind_sets_now,
};
use crate::native_resources::{
    VkBindGroupObj, VkImageObj, VkPinnedResource, VkPipelineObj, VkSubmissionPayload,
};

pub(crate) enum ActiveVulkanPass {
    None,
    Render(Box<ActiveVkRenderPass>),
    Compute {
        pipeline: Option<Arc<VkPipelineObj>>,
    },
}

/// 录制单帧命令的原生 Vulkan 1.3 命令录制器。
pub struct VulkanCommandRecorder {
    pub(crate) device: VulkanDevice,
    pub(crate) cmd_buf: Option<vk::CommandBuffer>,
    pub(crate) error: Option<GpuError>,
    pub(crate) active_pass: ActiveVulkanPass,
    bound_groups: [Option<(Arc<VkBindGroupObj>, Vec<u32>)>; 8],
    initial_layouts: HashMap<u64, (Arc<VkImageObj>, vk::ImageLayout)>,
    local_layouts: HashMap<u64, (Arc<VkImageObj>, vk::ImageLayout)>,
    pub(crate) kept_alive: Vec<VkPinnedResource>,
    pub(crate) pending_aliasing_init: HashSet<u64>,
}

impl Drop for VulkanCommandRecorder {
    fn drop(&mut self) {
        if let Some(cb) = self.cmd_buf.take() {
            self.device.free_unused_command_buffer(cb);
        }
    }
}

/// 已完成录制等待提交的 Vulkan 1.3 命令缓冲。
pub struct VulkanCommandBuffer {
    device: VulkanDevice,
    cmd_buf: Option<vk::CommandBuffer>,
    error: Option<GpuError>,
    initial_layouts: Vec<(Arc<VkImageObj>, vk::ImageLayout)>,
    final_layouts: Vec<(Arc<VkImageObj>, vk::ImageLayout)>,
    kept_alive: Vec<VkPinnedResource>,
}

impl VulkanCommandBuffer {
    pub(crate) fn take_submission(&mut self) -> Result<VkSubmissionPayload, GpuError> {
        if let Some(err) = self.error.take() {
            if let Some(cb) = self.cmd_buf.take() {
                self.device.free_unused_command_buffer(cb);
            }
            self.kept_alive.clear();
            self.initial_layouts.clear();
            self.final_layouts.clear();
            return Err(err);
        }
        let Some(cb) = self.cmd_buf.take() else {
            return Err(GpuError::Validation {
                message: String::from("Vulkan command buffer already consumed"),
            });
        };
        Ok(VkSubmissionPayload {
            cb,
            initial_layouts: std::mem::take(&mut self.initial_layouts),
            final_layouts: std::mem::take(&mut self.final_layouts),
            kept_alive: std::mem::take(&mut self.kept_alive),
        })
    }
}

impl Drop for VulkanCommandBuffer {
    fn drop(&mut self) {
        if let Some(cb) = self.cmd_buf.take() {
            self.device.free_unused_command_buffer(cb);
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
            active_pass: ActiveVulkanPass::None,
            bound_groups: std::array::from_fn(|_| None),
            initial_layouts: HashMap::new(),
            local_layouts: HashMap::new(),
            kept_alive: Vec::new(),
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
            return VulkanCommandBuffer {
                device: self.device.clone(),
                cmd_buf: None,
                error: Some(err),
                initial_layouts: Vec::new(),
                final_layouts: Vec::new(),
                kept_alive: Vec::new(),
            };
        }
        let Some(cb) = self.cmd_buf.take() else {
            return VulkanCommandBuffer {
                device: self.device.clone(),
                cmd_buf: None,
                error: Some(GpuError::Validation {
                    message: String::from("Vulkan command buffer missing"),
                }),
                initial_layouts: Vec::new(),
                final_layouts: Vec::new(),
                kept_alive: Vec::new(),
            };
        };
        // SAFETY: 命令缓冲处于录制态且全部动态渲染通道已关闭。
        let res = unsafe { self.device.raw_device().end_command_buffer(cb) };
        match res {
            Ok(()) => VulkanCommandBuffer {
                device: self.device.clone(),
                cmd_buf: Some(cb),
                error: None,
                initial_layouts: std::mem::take(&mut self.initial_layouts)
                    .into_values()
                    .collect(),
                final_layouts: std::mem::take(&mut self.local_layouts)
                    .into_values()
                    .collect(),
                kept_alive: std::mem::take(&mut self.kept_alive),
            },
            Err(e) => {
                self.device.free_unused_command_buffer(cb);
                VulkanCommandBuffer {
                    device: self.device.clone(),
                    cmd_buf: None,
                    error: Some(GpuError::Validation {
                        message: format!("vkEndCommandBuffer failed: {e}"),
                    }),
                    initial_layouts: Vec::new(),
                    final_layouts: Vec::new(),
                    kept_alive: Vec::new(),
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

    pub(crate) fn latch_err(&mut self, err: GpuError) {
        if self.error.is_none() {
            self.error = Some(err);
        }
    }

    /// 返回 `tex_id` 在本录制器中的当前布局；若为本录制器首次以“保留内容”语义触及该图像，
    /// 则登记 `initial_layouts` 期望入口布局为 `preserve_layout`（绝不写入 `UNDEFINED`），
    /// 由 `submit()` 在 `queue_submit_lock` 内按实态补发前置转换缓冲。
    pub(crate) fn layout_for_preserve(
        &mut self,
        tex_id: TextureId,
        img_obj: &Arc<VkImageObj>,
        preserve_layout: vk::ImageLayout,
    ) -> vk::ImageLayout {
        if let Some((_, lay)) = self.local_layouts.get(&tex_id.raw()) {
            return *lay;
        }
        self.initial_layouts
            .entry(tex_id.raw())
            .or_insert_with(|| (img_obj.clone(), preserve_layout));
        self.local_layouts
            .insert(tex_id.raw(), (img_obj.clone(), preserve_layout));
        preserve_layout
    }

    pub(crate) fn set_local_layout(
        &mut self,
        tex_id: TextureId,
        img_obj: Arc<VkImageObj>,
        layout: vk::ImageLayout,
    ) {
        self.local_layouts.insert(tex_id.raw(), (img_obj, layout));
    }

    fn validate_draw_state(
        &self,
        rp: &ActiveVkRenderPass,
        require_index: Option<&Range<u32>>,
    ) -> Result<(), GpuError> {
        let Some(ref pipe) = rp.bound_pipeline else {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("draw requires a bound Vulkan render pipeline"),
            });
        };
        if pipe.color_formats != rp.color_formats || pipe.depth_format != rp.depth_format {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("Vulkan render pipeline attachment formats mismatch pass"),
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
                    message: format!("Vulkan draw missing bound vertex buffer at slot {slot}"),
                });
            }
        }
        for (g, expected_fp) in pipe.group_layout_fingerprints.iter().enumerate() {
            let Some((ref bg, _)) = self.bound_groups[g] else {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("Vulkan draw missing bind group at slot {g}"),
                });
            };
            if bg.layout_fingerprint != *expected_fp {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "Vulkan bind group layout mismatch at slot {g} for active pipeline"
                    ),
                });
            }
            for (tex_id, _) in &bg.sampled_textures {
                if rp.attachment_tex_ids.contains(tex_id) {
                    return Err(GpuError::InvalidDescriptor {
                        message: format!(
                            "Vulkan render pass samples and writes texture {} simultaneously",
                            tex_id.raw()
                        ),
                    });
                }
            }
        }
        if let Some(indices) = require_index {
            let Some((fmt, bound_bytes)) = rp.bound_index else {
                return Err(GpuError::InvalidDescriptor {
                    message: String::from("Vulkan draw_indexed requires a bound index buffer"),
                });
            };
            let _ = validate_draw_indexed_bounds(indices, fmt, bound_bytes)?;
        }
        Ok(())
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
        if desc.color_attachments.len() > self.device.max_color_attachments() {
            self.latch_invalid(format!(
                "Vulkan render pass color attachments {} exceed max {}",
                desc.color_attachments.len(),
                self.device.max_color_attachments()
            ));
            return;
        }
        if desc.color_attachments.is_empty() && desc.depth_stencil_attachment.is_none() {
            self.latch_invalid(
                "Vulkan render pass requires at least one color or depth attachment",
            );
            return;
        }

        let mut color_atts = Vec::with_capacity(desc.color_attachments.len());
        let mut color_formats = Vec::with_capacity(desc.color_attachments.len());
        let mut attachment_tex_ids = HashSet::with_capacity(desc.color_attachments.len() + 1);
        let mut render_extent: Option<vk::Extent2D> = None;

        for att in desc.color_attachments {
            let Some(view_obj) = self.device.get_image_view(att.view) else {
                self.latch_invalid(format!("unknown Vulkan color view {}", att.view.raw()));
                return;
            };
            if self.device.get_image(view_obj.texture_id).is_none() {
                self.latch_invalid(format!(
                    "Vulkan color view {} references destroyed texture",
                    att.view.raw()
                ));
                return;
            }
            let meta = view_obj.image.meta;
            if view_obj.mip_level_count != 1 {
                self.latch_invalid(format!(
                    "Vulkan color attachment {} must target exactly 1 mip level",
                    att.view.raw()
                ));
                return;
            }
            if meta.dimension != TextureDimension::D2
                || meta.format.is_depth()
                || !meta.usage.contains(TextureUsages::RENDER_ATTACHMENT)
            {
                self.latch_invalid(format!(
                    "Vulkan color attachment {} must be 2D color texture with RENDER_ATTACHMENT",
                    att.view.raw()
                ));
                return;
            }
            if !attachment_tex_ids.insert(view_obj.texture_id) {
                self.latch_invalid(format!(
                    "duplicate Vulkan color attachment texture {}",
                    view_obj.texture_id.raw()
                ));
                return;
            }
            let requires_alias_init = self
                .pending_aliasing_init
                .contains(&view_obj.texture_id.raw());
            if let Err(err) =
                plan_dynamic_attachment(att.load_op, att.store_op, false, requires_alias_init)
            {
                self.latch_err(err);
                return;
            }
            let mip_size = mip_extent(&meta, view_obj.base_mip_level);
            let att_ext = vk::Extent2D {
                width: mip_size.width,
                height: mip_size.height,
            };
            match render_extent {
                None => render_extent = Some(att_ext),
                Some(prev) if prev != att_ext => {
                    self.latch_invalid("Vulkan render pass attachment dimensions mismatch");
                    return;
                }
                Some(_) => {}
            }
            let tex_id = view_obj.texture_id;
            self.kept_alive
                .push(VkPinnedResource::ImageView(view_obj.clone()));
            color_formats.push(meta.format);
            color_atts.push(DeferredColorAtt {
                tex_id,
                view_obj,
                load_op: att.load_op,
                store_op: att.store_op,
            });
        }

        let mut depth_format = None;
        let depth_att = if let Some(ds) = desc.depth_stencil_attachment {
            let Some(view_obj) = self.device.get_image_view(ds.view) else {
                self.latch_invalid(format!("unknown Vulkan depth view {}", ds.view.raw()));
                return;
            };
            if self.device.get_image(view_obj.texture_id).is_none() {
                self.latch_invalid(format!(
                    "Vulkan depth view {} references destroyed texture",
                    ds.view.raw()
                ));
                return;
            }
            let meta = view_obj.image.meta;
            if view_obj.mip_level_count != 1 {
                self.latch_invalid(format!(
                    "Vulkan depth attachment {} must target exactly 1 mip level",
                    ds.view.raw()
                ));
                return;
            }
            if meta.dimension != TextureDimension::D2
                || !meta.format.is_depth()
                || !meta.usage.contains(TextureUsages::RENDER_ATTACHMENT)
            {
                self.latch_invalid(format!(
                    "Vulkan depth attachment {} must be 2D depth with RENDER_ATTACHMENT",
                    ds.view.raw()
                ));
                return;
            }
            let requires_alias_init = self
                .pending_aliasing_init
                .contains(&view_obj.texture_id.raw());
            if let Err(err) = plan_dynamic_attachment(
                ds.depth_load_op,
                ds.depth_store_op,
                true,
                requires_alias_init,
            ) {
                self.latch_err(err);
                return;
            }
            let mip_size = mip_extent(&meta, view_obj.base_mip_level);
            let att_ext = vk::Extent2D {
                width: mip_size.width,
                height: mip_size.height,
            };
            match render_extent {
                None => render_extent = Some(att_ext),
                Some(prev) if prev != att_ext => {
                    self.latch_invalid("Vulkan render pass depth attachment dimensions mismatch");
                    return;
                }
                Some(_) => {}
            }
            let tex_id = view_obj.texture_id;
            attachment_tex_ids.insert(tex_id);
            depth_format = Some(meta.format);
            self.kept_alive
                .push(VkPinnedResource::ImageView(view_obj.clone()));
            Some(DeferredDepthAtt {
                tex_id,
                view_obj,
                load_op: ds.depth_load_op,
                store_op: ds.depth_store_op,
            })
        } else {
            None
        };

        let render_extent = render_extent.expect("non-empty pass has extent");
        let max_vp = self.device.max_viewport_dimensions();
        let max_fb = self.device.max_framebuffer_dimensions();
        let max_w = max_vp[0].min(max_fb[0]);
        let max_h = max_vp[1].min(max_fb[1]);
        if render_extent.width > max_w || render_extent.height > max_h {
            self.latch_invalid(format!(
                "Vulkan render pass extent {}x{} exceeds viewport/framebuffer limit {max_w}x{max_h}",
                render_extent.width, render_extent.height
            ));
            return;
        }
        self.bound_groups = std::array::from_fn(|_| None);
        self.active_pass = ActiveVulkanPass::Render(Box::new(ActiveVkRenderPass {
            color_atts,
            depth_att,
            color_formats,
            depth_format,
            attachment_tex_ids,
            opacity_class: desc.opacity_class,
            render_extent,
            bound_pipeline: None,
            bound_vb_mask: 0,
            bound_index: None,
            cmds: Vec::new(),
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
        self.active_pass = ActiveVulkanPass::Compute { pipeline: None };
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
        let Some(pipe_obj) = self.device.get_render_pipeline(pipeline) else {
            self.latch_invalid(format!("unknown Vulkan render pipeline {}", pipeline.raw()));
            return;
        };
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            if pipe_obj.color_formats != rp.color_formats
                || pipe_obj.depth_format != rp.depth_format
            {
                self.latch_invalid("Vulkan render pipeline attachment formats mismatch pass");
                return;
            }
            if pipe_obj.uses_dual_source_lcd && rp.opacity_class == TargetOpacityClass::AlphaBearing
            {
                self.latch_invalid("DualSourceLcd blending is forbidden on AlphaBearing target");
                return;
            }
            self.kept_alive
                .push(VkPinnedResource::Pipeline(pipe_obj.clone()));
            rp.bound_pipeline = Some(pipe_obj.clone());
            rp.cmds.push(RecordedRenderCmd::SetPipeline(pipe_obj));
        } else {
            self.latch_invalid("set_pipeline requires active render pass");
        }
    }

    fn set_compute_pipeline(&mut self, pipeline: ComputePipelineId) {
        if self.error.is_some() {
            return;
        }
        let Some(pipe_obj) = self.device.get_compute_pipeline(pipeline) else {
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
            pipeline: ref mut slot,
        } = self.active_pass
        {
            // SAFETY: 命令缓冲录制中，计算管线经 `Arc` 钉扎存活。
            unsafe {
                self.device.raw_device().cmd_bind_pipeline(
                    cb,
                    vk::PipelineBindPoint::COMPUTE,
                    pipe_obj.pipeline,
                );
            }
            self.kept_alive
                .push(VkPinnedResource::Pipeline(pipe_obj.clone()));
            *slot = Some(pipe_obj);
        } else {
            self.latch_invalid("set_compute_pipeline requires active compute pass");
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
        if group as usize >= self.device.max_bound_descriptor_sets() {
            self.latch_invalid(format!("Vulkan descriptor set index {group} out of range"));
            return;
        }
        let Some(entry) = self.device.get_bind_group(bind_group) else {
            self.latch_invalid(format!("unknown Vulkan bind group {}", bind_group.raw()));
            return;
        };
        if let Err(err) = validate_dynamic_offsets(
            &entry.dynamic_ubos,
            dynamic_offsets,
            self.device.min_ubo_align(),
        ) {
            self.latch_err(err);
            return;
        }
        self.kept_alive
            .push(VkPinnedResource::BindGroup(entry.clone()));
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
        if !matches!(self.active_pass, ActiveVulkanPass::Render(_)) {
            self.latch_invalid("set_vertex_buffer requires active render pass");
            return;
        }
        let Some(buf_obj) = self.device.get_buffer(buffer) else {
            self.latch_invalid(format!("unknown Vulkan vertex buffer {}", buffer.raw()));
            return;
        };
        if let Err(err) = validate_vertex_buffer_binding(
            slot,
            self.device.max_vertex_input_bindings(),
            buf_obj.size,
            buf_obj.usage,
            offset,
            size,
        ) {
            self.latch_err(err);
            return;
        }
        let vk_buf = buf_obj.buffer;
        self.kept_alive.push(VkPinnedResource::Buffer(buf_obj));
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.bound_vb_mask |= 1u16 << slot;
            rp.cmds.push(RecordedRenderCmd::SetVertexBuffer {
                slot,
                buffer: vk_buf,
                offset,
            });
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
        if !matches!(self.active_pass, ActiveVulkanPass::Render(_)) {
            self.latch_invalid("set_index_buffer requires active render pass");
            return;
        }
        let Some(buf_obj) = self.device.get_buffer(buffer) else {
            self.latch_invalid(format!("unknown Vulkan index buffer {}", buffer.raw()));
            return;
        };
        let bound_bytes = match validate_index_buffer_binding(
            format,
            buf_obj.size,
            buf_obj.usage,
            offset,
            size,
        ) {
            Ok(b) => b,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        let vk_buf = buf_obj.buffer;
        self.kept_alive.push(VkPinnedResource::Buffer(buf_obj));
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.bound_index = Some((format, bound_bytes));
            rp.cmds.push(RecordedRenderCmd::SetIndexBuffer {
                buffer: vk_buf,
                format,
                offset,
            });
        }
    }

    fn set_root_constants(&mut self, offset_bytes: u32, data: &[u8]) {
        if self.error.is_some() {
            return;
        }
        let res = match self.active_pass {
            ActiveVulkanPass::Render(ref mut rp) => {
                let Some(ref pipe) = rp.bound_pipeline else {
                    self.latch_invalid("set_root_constants requires a bound render pipeline");
                    return;
                };
                match validate_root_constants_write(
                    offset_bytes,
                    data.len(),
                    pipe.root_constants_bytes,
                ) {
                    Ok(true) => Ok(()),
                    Ok(false) => {
                        rp.cmds.push(RecordedRenderCmd::SetRootConstants {
                            offset_bytes,
                            data: data.to_vec(),
                        });
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            ActiveVulkanPass::Compute { ref pipeline } => {
                let Some(ref pipe) = *pipeline else {
                    self.latch_invalid("set_root_constants requires a bound compute pipeline");
                    return;
                };
                match validate_root_constants_write(
                    offset_bytes,
                    data.len(),
                    pipe.root_constants_bytes,
                ) {
                    Ok(true) => Ok(()),
                    Ok(false) => {
                        if let Some(cb) = self.cmd_buf {
                            // SAFETY: 偏移与长度均 4 字节对齐且在当前计算管线推常量上限内。
                            unsafe {
                                self.device.raw_device().cmd_push_constants(
                                    cb,
                                    pipe.layout,
                                    vk::ShaderStageFlags::COMPUTE,
                                    offset_bytes,
                                    data,
                                );
                            }
                        }
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            ActiveVulkanPass::None => Err(GpuError::InvalidDescriptor {
                message: String::from("set_root_constants requires active render or compute pass"),
            }),
        };
        if let Err(err) = res {
            self.latch_err(err);
        }
    }

    fn set_scissor_rect(&mut self, rect: RectU32) {
        if self.error.is_some() {
            return;
        }
        let ext = match self.active_pass {
            ActiveVulkanPass::Render(ref rp) => rp.render_extent,
            _ => {
                self.latch_invalid("set_scissor_rect requires active render pass");
                return;
            }
        };
        if let Err(err) = validate_scissor_rect(rect, ext.width, ext.height) {
            self.latch_err(err);
            return;
        }
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.cmds.push(RecordedRenderCmd::SetScissor(rect));
        }
    }

    fn set_viewport(&mut self, viewport: ViewportRect) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::Render(_)) {
            self.latch_invalid("set_viewport requires active render pass");
            return;
        }
        if let Err(err) = validate_viewport(viewport) {
            self.latch_err(err);
            return;
        }
        let max_vp = self.device.max_viewport_dimensions();
        let vp_bounds = self.device.viewport_bounds_range();
        let x_end = viewport.x + viewport.width;
        let y_end = viewport.y + viewport.height;
        if viewport.width > max_vp[0] as f32
            || viewport.height > max_vp[1] as f32
            || !x_end.is_finite()
            || !y_end.is_finite()
            || viewport.x < vp_bounds[0]
            || viewport.y < vp_bounds[0]
            || x_end > vp_bounds[1]
            || y_end > vp_bounds[1]
        {
            self.latch_invalid(format!(
                "Vulkan viewport {viewport:?} exceeds device limits {max_vp:?} / {vp_bounds:?}"
            ));
            return;
        }
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.cmds.push(RecordedRenderCmd::SetViewport(viewport));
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
            ActiveVulkanPass::Render(ref rp) => self.validate_draw_state(rp, None),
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
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.cmds.push(RecordedRenderCmd::Draw {
                vertices,
                instances,
            });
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
        let state_res = match self.active_pass {
            ActiveVulkanPass::Render(ref rp) => self.validate_draw_state(rp, Some(&indices)),
            _ => Err(GpuError::InvalidDescriptor {
                message: String::from("draw_indexed requires active render pass"),
            }),
        };
        if let Err(err) = state_res {
            self.latch_err(err);
            return;
        }
        if is_empty {
            return;
        }
        if let ActiveVulkanPass::Render(ref mut rp) = self.active_pass {
            rp.cmds.push(RecordedRenderCmd::DrawIndexed {
                indices,
                base_vertex,
                instances,
            });
        }
    }

    fn dispatch(&mut self, workgroups_x: u32, workgroups_y: u32, workgroups_z: u32) {
        if self.error.is_some() {
            return;
        }
        let pipe = match self.active_pass {
            ActiveVulkanPass::Compute {
                pipeline: Some(ref p),
            } => p.clone(),
            _ => {
                self.latch_invalid("dispatch requires active compute pass and compute pipeline");
                return;
            }
        };
        let set_layout_count = pipe.group_layout_fingerprints.len();
        let mut ro_bufs = HashSet::new();
        let mut rw_bufs = HashSet::new();
        let mut sampled_tex: Vec<(TextureId, Arc<VkImageObj>)> = Vec::new();
        for (g, expected_fp) in pipe.group_layout_fingerprints.iter().enumerate() {
            let Some((ref entry, _)) = self.bound_groups[g] else {
                self.latch_invalid(format!("Vulkan dispatch missing bind group at slot {g}"));
                return;
            };
            if entry.layout_fingerprint != *expected_fp {
                self.latch_invalid(format!(
                    "Vulkan compute bind group layout mismatch at slot {g}"
                ));
                return;
            }
            ro_bufs.extend(entry.ro_storage_buffers.iter().copied());
            rw_bufs.extend(entry.rw_storage_buffers.iter().copied());
            sampled_tex.extend(entry.sampled_textures.iter().cloned());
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
        let max_wg = self.device.max_compute_workgroup_count();
        if workgroups_x > max_wg[0] || workgroups_y > max_wg[1] || workgroups_z > max_wg[2] {
            self.latch_invalid(format!(
                "Vulkan dispatch ({workgroups_x}, {workgroups_y}, {workgroups_z}) exceeds max {max_wg:?}"
            ));
            return;
        }
        if workgroups_x == 0 || workgroups_y == 0 || workgroups_z == 0 {
            return;
        }
        let Some(cb) = self.cmd_buf else {
            return;
        };

        for (tex_id, img_obj) in sampled_tex {
            let cur_lay = self.layout_for_preserve(
                tex_id,
                &img_obj,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            );
            if cur_lay != vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL {
                self.transition_image(
                    cb,
                    &ImageTransitionParams {
                        image: img_obj.image,
                        aspect: to_vk_image_aspect(img_obj.meta.format),
                        old_layout: cur_lay,
                        new_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                        src_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                        src_access: vk::AccessFlags2::MEMORY_WRITE,
                        dst_stage: vk::PipelineStageFlags2::COMPUTE_SHADER,
                        dst_access: vk::AccessFlags2::SHADER_READ,
                    },
                );
                self.set_local_layout(tex_id, img_obj, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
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
            pipe.layout,
            &sets_snapshot,
            set_layout_count,
        );
        self.emit_memory_barrier(
            cb,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE,
        );
        // SAFETY: 计算管线、兼容描述符集与工作组上限均已校验通过。
        unsafe {
            self.device
                .raw_device()
                .cmd_dispatch(cb, workgroups_x, workgroups_y, workgroups_z);
        }
        self.emit_memory_barrier(
            cb,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::ALL_COMMANDS | vk::PipelineStageFlags2::HOST,
            vk::AccessFlags2::MEMORY_READ
                | vk::AccessFlags2::MEMORY_WRITE
                | vk::AccessFlags2::HOST_READ,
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
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("copy_buffer_to_buffer cannot run inside an active pass");
            return;
        }
        let (Some(s_obj), Some(d_obj), Some(cb)) = (
            self.device.get_buffer(src),
            self.device.get_buffer(dst),
            self.cmd_buf,
        ) else {
            self.latch_invalid("copy_buffer_to_buffer unknown buffer");
            return;
        };
        let is_noop = match validate_copy_buffer_to_buffer(&BufferCopyValidation {
            src,
            src_size: s_obj.size,
            src_usage: s_obj.usage,
            src_offset,
            dst,
            dst_size: d_obj.size,
            dst_usage: d_obj.usage,
            dst_offset,
            size,
        }) {
            Ok(noop) => noop,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        if is_noop {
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
        // SAFETY: 源与目标缓冲经 `Arc` 钉扎存活，位于通道外且非同缓冲、4 字节对齐、边界在界内。
        unsafe {
            self.device
                .raw_device()
                .cmd_copy_buffer(cb, s_obj.buffer, d_obj.buffer, &[region]);
        }
        self.emit_memory_barrier(
            cb,
            vk::PipelineStageFlags2::ALL_TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
            vk::PipelineStageFlags2::ALL_COMMANDS | vk::PipelineStageFlags2::HOST,
            vk::AccessFlags2::MEMORY_READ
                | vk::AccessFlags2::MEMORY_WRITE
                | vk::AccessFlags2::HOST_READ,
        );
        self.kept_alive.push(VkPinnedResource::Buffer(s_obj));
        self.kept_alive.push(VkPinnedResource::Buffer(d_obj));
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
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("copy_texture_region cannot run inside an active pass");
            return;
        }
        let (Some(s_obj), Some(d_obj), Some(cb)) = (
            self.device.get_image(src.texture),
            self.device.get_image(dst.texture),
            self.cmd_buf,
        ) else {
            self.latch_invalid("copy_texture_region unknown image");
            return;
        };
        let is_noop = match validate_copy_texture_region(&s_obj.meta, &d_obj.meta, src, dst, extent)
        {
            Ok(noop) => noop,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        if is_noop {
            return;
        }
        let s_aspect = to_vk_image_aspect(s_obj.meta.format);
        let d_aspect = to_vk_image_aspect(d_obj.meta.format);
        let (src_copy_lay, dst_copy_lay) = if src.texture == dst.texture {
            let s_lay = self.layout_for_preserve(src.texture, &s_obj, vk::ImageLayout::GENERAL);
            self.transition_image(
                cb,
                &ImageTransitionParams {
                    image: s_obj.image,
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
            let s_lay = self.layout_for_preserve(
                src.texture,
                &s_obj,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            );
            let d_lay = self.layout_for_preserve(
                dst.texture,
                &d_obj,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            );
            self.transition_image(
                cb,
                &ImageTransitionParams {
                    image: s_obj.image,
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
                    image: d_obj.image,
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
                depth: extent.depth_or_array_layers,
            },
        };
        // SAFETY: 两图像经 `Arc` 钉扎存活，已通过不重叠、同维度/同格式与边界校验并转至对应传输布局。
        unsafe {
            self.device.raw_device().cmd_copy_image(
                cb,
                s_obj.image,
                src_copy_lay,
                d_obj.image,
                dst_copy_lay,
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
        self.set_local_layout(src.texture, s_obj.clone(), src_copy_lay);
        self.set_local_layout(dst.texture, d_obj.clone(), dst_copy_lay);
        self.kept_alive.push(VkPinnedResource::Image(s_obj));
        self.kept_alive.push(VkPinnedResource::Image(d_obj));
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
        let (Some(s_obj), Some(d_obj), Some(cb)) = (
            self.device.get_image(src.texture),
            self.device.get_buffer(dst),
            self.cmd_buf,
        ) else {
            self.latch_invalid("copy_texture_to_buffer unknown handle");
            return;
        };
        let tr = match validate_copy_texture_to_buffer(
            &s_obj.meta,
            d_obj.usage,
            d_obj.size,
            src,
            layout,
            extent,
        ) {
            Ok(Some(v)) => v,
            Ok(None) => return,
            Err(err) => {
                self.latch_err(err);
                return;
            }
        };
        let s_lay =
            self.layout_for_preserve(src.texture, &s_obj, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
        let aspect = to_vk_image_aspect(s_obj.meta.format);
        self.transition_image(
            cb,
            &ImageTransitionParams {
                image: s_obj.image,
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
            buffer_row_length: tr.row_texels,
            buffer_image_height: if extent.depth_or_array_layers > 1 {
                tr.rows_per_image
            } else {
                0
            },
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
        // SAFETY: 源图像与目标缓冲经 `Arc` 钉扎存活，256 字节行对齐、`offset % bpp` 与边界已校验。
        unsafe {
            self.device.raw_device().cmd_copy_image_to_buffer(
                cb,
                s_obj.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                d_obj.buffer,
                &[region],
            );
        }
        self.emit_memory_barrier(
            cb,
            vk::PipelineStageFlags2::ALL_TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
            vk::PipelineStageFlags2::ALL_COMMANDS | vk::PipelineStageFlags2::HOST,
            vk::AccessFlags2::MEMORY_READ
                | vk::AccessFlags2::MEMORY_WRITE
                | vk::AccessFlags2::HOST_READ,
        );
        self.set_local_layout(
            src.texture,
            s_obj.clone(),
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        );
        self.kept_alive.push(VkPinnedResource::Image(s_obj));
        self.kept_alive.push(VkPinnedResource::Buffer(d_obj));
    }

    fn clear_resource(&mut self, view: TextureViewId, color: ClearColor) {
        self.clear_resource_impl(view, color);
    }

    fn resource_barrier(&mut self, barriers: &[ResourceBarrier]) {
        self.resource_barrier_impl(barriers);
    }

    fn aliasing_barrier(&mut self, barriers: &[AliasingBarrier]) {
        self.aliasing_barrier_impl(barriers);
    }
}
