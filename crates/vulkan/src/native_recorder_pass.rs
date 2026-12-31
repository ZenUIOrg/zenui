//! Linux Vulkan 1.3 动态渲染通道延迟刷出与管线屏障辅助（`#[cfg(target_os = "linux")]`）。
//!
//! 关键不变量：
//! - Vulkan 禁止在 `vkCmdBeginRendering` 与 `vkCmdEndRendering` 之间执行图像布局转换；
//! - 本模块在 `end_render_pass()` 统一完成 RTV+SRV 并发冲突检查、推常量边界检查、全部采样纹理与
//!   附件前置布局转换、默认视口/剪裁初始化以及命令重放。

use std::collections::HashSet;
use std::ops::Range;

use ash::vk;
use zenui_gpu::{
    ClearColor, IndexFormat, LoadOp, RectU32, StoreOp, TextureFormat, TextureId, ViewportRect,
};

use crate::native::VkBindGroupEntry;
use crate::native_conv::{to_vk_image_aspect, to_vk_index_type, to_vk_load_op, to_vk_store_op};
use crate::native_recorder::VulkanCommandRecorder;

pub(crate) struct ImageTransitionParams {
    pub(crate) image: vk::Image,
    pub(crate) aspect: vk::ImageAspectFlags,
    pub(crate) old_layout: vk::ImageLayout,
    pub(crate) new_layout: vk::ImageLayout,
    pub(crate) src_stage: vk::PipelineStageFlags2,
    pub(crate) src_access: vk::AccessFlags2,
    pub(crate) dst_stage: vk::PipelineStageFlags2,
    pub(crate) dst_access: vk::AccessFlags2,
}

pub(crate) struct DeferredColorAtt {
    pub(crate) tex_id: TextureId,
    pub(crate) image: vk::Image,
    pub(crate) view: vk::ImageView,
    pub(crate) format: TextureFormat,
    pub(crate) load_op: LoadOp<ClearColor>,
    pub(crate) store_op: StoreOp,
}

pub(crate) struct DeferredDepthAtt {
    pub(crate) tex_id: TextureId,
    pub(crate) image: vk::Image,
    pub(crate) view: vk::ImageView,
    pub(crate) format: TextureFormat,
    pub(crate) load_op: LoadOp<f32>,
    pub(crate) store_op: StoreOp,
}

pub(crate) enum RecordedRenderCmd {
    SetPipeline {
        pipeline: vk::Pipeline,
        layout: vk::PipelineLayout,
        root_constants_bytes: u32,
    },
    SetBindSlots {
        group: u32,
        entry: VkBindGroupEntry,
        dyn_offsets: Vec<u32>,
    },
    SetVertexBuffer {
        slot: u32,
        buffer: vk::Buffer,
        offset: u64,
    },
    SetIndexBuffer {
        buffer: vk::Buffer,
        format: IndexFormat,
        offset: u64,
    },
    SetRootConstants {
        offset_bytes: u32,
        data: Vec<u8>,
    },
    SetScissor(RectU32),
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
}

pub(crate) struct ActiveVkRenderPass {
    pub(crate) color_atts: Vec<DeferredColorAtt>,
    pub(crate) depth_att: Option<DeferredDepthAtt>,
    pub(crate) render_extent: vk::Extent2D,
    pub(crate) initial_groups: [Option<(VkBindGroupEntry, Vec<u32>)>; 8],
    pub(crate) cmds: Vec<RecordedRenderCmd>,
    pub(crate) has_pipeline: bool,
}

pub(crate) fn bind_sets_now(
    dev: &ash::Device,
    cb: vk::CommandBuffer,
    bind_point: vk::PipelineBindPoint,
    layout: vk::PipelineLayout,
    sets: &[Option<(vk::DescriptorSet, Vec<u32>)>; 8],
) {
    for (group, slot) in sets.iter().enumerate() {
        let Some((set, dyn_offs)) = slot else {
            continue;
        };
        // SAFETY: 命令缓冲处于录制态，管线布局与描述符集均有效且动态偏移数量已校验。
        unsafe {
            dev.cmd_bind_descriptor_sets(cb, bind_point, layout, group as u32, &[*set], dyn_offs);
        }
    }
}

impl VulkanCommandRecorder {
    pub(crate) fn transition_image(&self, cb: vk::CommandBuffer, p: &ImageTransitionParams) {
        let barrier = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(p.src_stage)
            .src_access_mask(p.src_access)
            .dst_stage_mask(p.dst_stage)
            .dst_access_mask(p.dst_access)
            .old_layout(p.old_layout)
            .new_layout(p.new_layout)
            .image(p.image)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: p.aspect,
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

    pub(crate) fn emit_memory_barrier(
        &self,
        cb: vk::CommandBuffer,
        src_stage: vk::PipelineStageFlags2,
        src_access: vk::AccessFlags2,
        dst_stage: vk::PipelineStageFlags2,
        dst_access: vk::AccessFlags2,
    ) {
        let bar = vk::MemoryBarrier2::default()
            .src_stage_mask(src_stage)
            .src_access_mask(src_access)
            .dst_stage_mask(dst_stage)
            .dst_access_mask(dst_access);
        let bars = [bar];
        let dep = vk::DependencyInfo::default().memory_barriers(&bars);
        // SAFETY: 命令缓冲处于录制态且位于渲染通道外部。
        unsafe {
            self.device.raw_device().cmd_pipeline_barrier2(cb, &dep);
        }
    }

    pub(crate) fn flush_deferred_render_pass(&mut self, rp: ActiveVkRenderPass) {
        if self.error.is_some() {
            return;
        }
        let Some(cb) = self.cmd_buf else {
            return;
        };

        // 1) 精确回放绑定槽位与推常量边界，仅收集真正被 `Draw`/`DrawIndexed` 消费的采样纹理并校验 RTV+SRV 冲突
        let mut sim_groups: [Option<Vec<TextureId>>; 8] = std::array::from_fn(|i| {
            rp.initial_groups[i]
                .as_ref()
                .map(|(entry, _)| entry.sampled_textures.clone())
        });
        let mut sim_pc_max: Option<u32> = None;
        let mut sim_pending_pc: Option<(u32, u32)> = None;
        let mut sampled_textures = Vec::new();
        for cmd in &rp.cmds {
            match cmd {
                RecordedRenderCmd::SetPipeline {
                    root_constants_bytes,
                    ..
                } => {
                    if let Some((off, len)) = sim_pending_pc.take()
                        && off
                            .checked_add(len)
                            .is_none_or(|end| end > *root_constants_bytes)
                    {
                        self.latch_invalid(format!(
                            "Vulkan render push constants {off}..+{len} exceed pipeline range {root_constants_bytes}"
                        ));
                        return;
                    }
                    sim_pc_max = Some(*root_constants_bytes);
                }
                RecordedRenderCmd::SetRootConstants { offset_bytes, data } => {
                    let len = data.len() as u32;
                    if let Some(max_pc) = sim_pc_max {
                        if offset_bytes.checked_add(len).is_none_or(|end| end > max_pc) {
                            self.latch_invalid(format!(
                                "Vulkan render push constants {offset_bytes}..+{len} exceed pipeline range {max_pc}"
                            ));
                            return;
                        }
                    } else {
                        sim_pending_pc = Some((*offset_bytes, len));
                    }
                }
                RecordedRenderCmd::SetBindSlots { group, entry, .. } => {
                    sim_groups[*group as usize] = Some(entry.sampled_textures.clone());
                }
                RecordedRenderCmd::Draw { .. } | RecordedRenderCmd::DrawIndexed { .. } => {
                    for slot in sim_groups.iter().flatten() {
                        sampled_textures.extend_from_slice(slot);
                    }
                }
                _ => {}
            }
        }
        let mut att_tex_ids = HashSet::with_capacity(rp.color_atts.len() + 1);
        for c in &rp.color_atts {
            att_tex_ids.insert(c.tex_id);
        }
        if let Some(ref d) = rp.depth_att {
            att_tex_ids.insert(d.tex_id);
        }
        for &tex_id in &sampled_textures {
            if att_tex_ids.contains(&tex_id) {
                self.latch_invalid(format!(
                    "Vulkan render pass samples and writes texture {} simultaneously",
                    tex_id.raw()
                ));
                return;
            }
        }

        // 2) 在 `cmd_begin_rendering` 前批量完成所有采样纹理至 `SHADER_READ_ONLY_OPTIMAL` 的布局转换
        let mut transitioned = HashSet::with_capacity(sampled_textures.len());
        for tex_id in sampled_textures {
            if !transitioned.insert(tex_id) {
                continue;
            }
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
                            dst_stage: vk::PipelineStageFlags2::ALL_GRAPHICS,
                            dst_access: vk::AccessFlags2::SHADER_READ,
                        },
                    );
                    self.set_local_layout(tex_id, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                }
            }
        }

        // 3) 在通道前转换全部颜色与深度附件布局并构造 Dynamic Rendering 附件描述
        let mut vk_color_atts = Vec::with_capacity(rp.color_atts.len());
        for att in &rp.color_atts {
            let dev_lay = self
                .device
                .get_image_full_details(att.tex_id)
                .map_or(vk::ImageLayout::UNDEFINED, |(_, _, l)| l);
            let cur_lay = self.current_layout(att.tex_id, dev_lay);
            let old_layout = if matches!(att.load_op, LoadOp::Load) {
                cur_lay
            } else {
                self.pending_aliasing_init.remove(&att.tex_id.raw());
                vk::ImageLayout::UNDEFINED
            };
            self.transition_image(
                cb,
                &ImageTransitionParams {
                    image: att.image,
                    aspect: to_vk_image_aspect(att.format),
                    old_layout,
                    new_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    src_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                    src_access: vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
                    dst_stage: vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                    dst_access: vk::AccessFlags2::COLOR_ATTACHMENT_READ
                        | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                },
            );
            self.set_local_layout(att.tex_id, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
            let clear = match att.load_op {
                LoadOp::Clear(c) => vk::ClearValue {
                    color: vk::ClearColorValue {
                        float32: [c.r as f32, c.g as f32, c.b as f32, c.a as f32],
                    },
                },
                _ => vk::ClearValue::default(),
            };
            vk_color_atts.push(
                vk::RenderingAttachmentInfo::default()
                    .image_view(att.view)
                    .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .load_op(to_vk_load_op(att.load_op))
                    .store_op(to_vk_store_op(att.store_op))
                    .clear_value(clear),
            );
        }

        let vk_depth_att = rp.depth_att.as_ref().map(|da| {
            let dev_lay = self
                .device
                .get_image_full_details(da.tex_id)
                .map_or(vk::ImageLayout::UNDEFINED, |(_, _, l)| l);
            let cur_lay = self.current_layout(da.tex_id, dev_lay);
            let old_layout = if matches!(da.load_op, LoadOp::Load) {
                cur_lay
            } else {
                self.pending_aliasing_init.remove(&da.tex_id.raw());
                vk::ImageLayout::UNDEFINED
            };
            self.transition_image(
                cb,
                &ImageTransitionParams {
                    image: da.image,
                    aspect: to_vk_image_aspect(da.format),
                    old_layout,
                    new_layout: vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                    src_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                    src_access: vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
                    dst_stage: vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                        | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
                    dst_access: vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ
                        | vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
                },
            );
            self.set_local_layout(da.tex_id, vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL);
            let clear = match da.load_op {
                LoadOp::Clear(d) => vk::ClearValue {
                    depth_stencil: vk::ClearDepthStencilValue {
                        depth: d,
                        stencil: 0,
                    },
                },
                _ => vk::ClearValue::default(),
            };
            vk::RenderingAttachmentInfo::default()
                .image_view(da.view)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .load_op(to_vk_load_op(da.load_op))
                .store_op(to_vk_store_op(da.store_op))
                .clear_value(clear)
        });

        let extent = vk::Extent2D {
            width: rp.render_extent.width.max(1),
            height: rp.render_extent.height.max(1),
        };
        let mut info = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            })
            .layer_count(1)
            .color_attachments(&vk_color_atts);
        if let Some(ref da) = vk_depth_att {
            info = info.depth_attachment(da);
        }

        let dev = self.device.raw_device();
        // SAFETY: 所有附件与采样图像均已转至合法布局，`dynamic_rendering` 已启用。
        unsafe {
            dev.cmd_begin_rendering(cb, &info);
            let default_vp = vk::Viewport {
                x: 0.0,
                y: 0.0,
                width: extent.width as f32,
                height: extent.height as f32,
                min_depth: 0.0,
                max_depth: 1.0,
            };
            let default_sc = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            };
            dev.cmd_set_viewport(cb, 0, &[default_vp]);
            dev.cmd_set_scissor(cb, 0, &[default_sc]);
        }

        // 4) 从通道起始槽位快照重放全部已校验命令
        let mut cur_pipeline: Option<(vk::PipelineLayout, u32)> = None;
        let mut pending_push: Option<(u32, Vec<u8>)> = None;
        let mut pending_sets: [Option<(vk::DescriptorSet, Vec<u32>)>; 8] =
            std::array::from_fn(|i| {
                rp.initial_groups[i]
                    .as_ref()
                    .map(|(entry, offs)| (entry.set, offs.clone()))
            });
        let mut sets_dirty = true;

        for cmd in rp.cmds {
            match cmd {
                RecordedRenderCmd::SetPipeline {
                    pipeline,
                    layout,
                    root_constants_bytes,
                } => {
                    // SAFETY: 位于动态渲染通道内，管线与管线布局有效。
                    unsafe {
                        dev.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipeline);
                        if let Some((off, ref bytes)) = pending_push.take() {
                            dev.cmd_push_constants(
                                cb,
                                layout,
                                vk::ShaderStageFlags::ALL_GRAPHICS,
                                off,
                                bytes,
                            );
                        }
                    }
                    cur_pipeline = Some((layout, root_constants_bytes));
                    sets_dirty = true;
                }
                RecordedRenderCmd::SetBindSlots {
                    group,
                    entry,
                    dyn_offsets,
                } => {
                    pending_sets[group as usize] = Some((entry.set, dyn_offsets));
                    sets_dirty = true;
                }
                RecordedRenderCmd::SetVertexBuffer {
                    slot,
                    buffer,
                    offset,
                } => {
                    // SAFETY: 顶点缓冲有效且已校验偏移界限。
                    unsafe {
                        dev.cmd_bind_vertex_buffers(cb, slot, &[buffer], &[offset]);
                    }
                }
                RecordedRenderCmd::SetIndexBuffer {
                    buffer,
                    format,
                    offset,
                } => {
                    // SAFETY: 索引缓冲有效且已校验偏移界限。
                    unsafe {
                        dev.cmd_bind_index_buffer(cb, buffer, offset, to_vk_index_type(format));
                    }
                }
                RecordedRenderCmd::SetRootConstants { offset_bytes, data } => {
                    if let Some((layout, _)) = cur_pipeline {
                        // SAFETY: 步骤 1 已校验偏移与长度 4 字节对齐且在当前管线推常量上限内。
                        unsafe {
                            dev.cmd_push_constants(
                                cb,
                                layout,
                                vk::ShaderStageFlags::ALL_GRAPHICS,
                                offset_bytes,
                                &data,
                            );
                        }
                    } else {
                        pending_push = Some((offset_bytes, data));
                    }
                }
                RecordedRenderCmd::SetScissor(rect) => {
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
                    // SAFETY: 图形管线已启用动态剪裁状态。
                    unsafe {
                        dev.cmd_set_scissor(cb, 0, &[scissor]);
                    }
                }
                RecordedRenderCmd::SetViewport(viewport) => {
                    let vp = vk::Viewport {
                        x: viewport.x,
                        y: viewport.y,
                        width: viewport.width,
                        height: viewport.height,
                        min_depth: viewport.min_depth,
                        max_depth: viewport.max_depth,
                    };
                    // SAFETY: 图形管线已启用动态视口状态。
                    unsafe {
                        dev.cmd_set_viewport(cb, 0, &[vp]);
                    }
                }
                RecordedRenderCmd::Draw {
                    vertices,
                    instances,
                } => {
                    if let Some((layout, _)) = cur_pipeline {
                        if sets_dirty {
                            bind_sets_now(
                                dev,
                                cb,
                                vk::PipelineBindPoint::GRAPHICS,
                                layout,
                                &pending_sets,
                            );
                            sets_dirty = false;
                        }
                        // SAFETY: 图形管线与描述符集均已绑定。
                        unsafe {
                            dev.cmd_draw(
                                cb,
                                vertices.end - vertices.start,
                                instances.end - instances.start,
                                vertices.start,
                                instances.start,
                            );
                        }
                    }
                }
                RecordedRenderCmd::DrawIndexed {
                    indices,
                    base_vertex,
                    instances,
                } => {
                    if let Some((layout, _)) = cur_pipeline {
                        if sets_dirty {
                            bind_sets_now(
                                dev,
                                cb,
                                vk::PipelineBindPoint::GRAPHICS,
                                layout,
                                &pending_sets,
                            );
                            sets_dirty = false;
                        }
                        // SAFETY: 图形管线、描述符集与索引缓冲均已绑定。
                        unsafe {
                            dev.cmd_draw_indexed(
                                cb,
                                indices.end - indices.start,
                                instances.end - instances.start,
                                indices.start,
                                base_vertex,
                                instances.start,
                            );
                        }
                    }
                }
            }
        }

        // SAFETY: 与上方 `cmd_begin_rendering` 严格配对。
        unsafe {
            dev.cmd_end_rendering(cb);
        }
    }
}
