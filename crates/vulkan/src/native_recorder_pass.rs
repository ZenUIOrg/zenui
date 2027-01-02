//! Linux Vulkan 1.3 动态渲染通道延迟刷出与管线屏障辅助（`#[cfg(target_os = "linux")]`）。
//!
//! 关键不变量：
//! - Vulkan 禁止在 `vkCmdBeginRendering` 与 `vkCmdEndRendering` 之间执行图像布局转换；
//! - 本模块在 `end_render_pass()` 统一完成全部采样纹理前置布局转换、附件布局转换、默认视口/剪裁设置
//!   以及已校验渲染命令的顺序重放；通道内所有引用的句柄均已通过 `Arc` 钉扎在录制器中。

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use ash::vk;
use zenui_gpu::{
    AliasingBarrier, BarrierResource, ClearColor, IndexFormat, LoadOp, RectU32, ResourceBarrier,
    ResourceState, StoreOp, TargetOpacityClass, TextureDimension, TextureFormat, TextureId,
    TextureUsages, TextureViewId, ViewportRect,
};

use crate::dynamic_rendering::{plan_aliasing_first_use, plan_state_barrier};
use crate::native_conv::{
    to_vk_access_mask2, to_vk_image_aspect, to_vk_image_layout, to_vk_index_type, to_vk_load_op,
    to_vk_stage_mask2, to_vk_store_op,
};
use crate::native_recorder::{ActiveVulkanPass, VulkanCommandRecorder};
use crate::native_resources::{
    VkBindGroupObj, VkImageObj, VkImageViewObj, VkPinnedResource, VkPipelineObj,
};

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
    pub(crate) view_obj: Arc<VkImageViewObj>,
    pub(crate) load_op: LoadOp<ClearColor>,
    pub(crate) store_op: StoreOp,
}

pub(crate) struct DeferredDepthAtt {
    pub(crate) tex_id: TextureId,
    pub(crate) view_obj: Arc<VkImageViewObj>,
    pub(crate) load_op: LoadOp<f32>,
    pub(crate) store_op: StoreOp,
}

pub(crate) enum RecordedRenderCmd {
    SetPipeline(Arc<VkPipelineObj>),
    SetBindSlots {
        group: u32,
        entry: Arc<VkBindGroupObj>,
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
    pub(crate) color_formats: Vec<TextureFormat>,
    pub(crate) depth_format: Option<TextureFormat>,
    pub(crate) attachment_tex_ids: HashSet<TextureId>,
    pub(crate) opacity_class: TargetOpacityClass,
    pub(crate) render_extent: vk::Extent2D,
    pub(crate) bound_pipeline: Option<Arc<VkPipelineObj>>,
    pub(crate) bound_vb_mask: u16,
    pub(crate) bound_index: Option<(IndexFormat, u64)>,
    pub(crate) cmds: Vec<RecordedRenderCmd>,
}

type SampledTexList = Vec<(TextureId, Arc<VkImageObj>)>;

fn clear_color_value_for_format(color: ClearColor, format: TextureFormat) -> vk::ClearColorValue {
    match format {
        TextureFormat::Rg16Uint | TextureFormat::R32Uint => vk::ClearColorValue {
            uint32: [
                color.r.max(0.0) as u32,
                color.g.max(0.0) as u32,
                color.b.max(0.0) as u32,
                color.a.max(0.0) as u32,
            ],
        },
        _ => vk::ClearColorValue {
            float32: [
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32,
            ],
        },
    }
}

pub(crate) fn bind_sets_now(
    dev: &ash::Device,
    cb: vk::CommandBuffer,
    bind_point: vk::PipelineBindPoint,
    layout: vk::PipelineLayout,
    sets: &[Option<(vk::DescriptorSet, Vec<u32>)>; 8],
    set_layout_count: usize,
) {
    for (group, slot) in sets.iter().enumerate().take(set_layout_count) {
        let Some((set, dyn_offs)) = slot else {
            continue;
        };
        // SAFETY: 命令缓冲处于录制态，管线布局与描述符集均有效且 `group < set_layout_count`、动态偏移数量与边界已校验。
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
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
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
        // SAFETY: 命令缓冲录制中且位于渲染通道外部，图像句柄经 `Arc` 钉扎存活。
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

        // 1) 收集当前通道全部实际绘制命令消费的采样纹理（RTV+SRV 冲突已在 draw/draw_indexed 实时拦截）
        let mut sim_groups: [Option<SampledTexList>; 8] = std::array::from_fn(|_| None);
        let mut sim_set_count: usize = 0;
        let mut sampled_textures: SampledTexList = Vec::new();
        for cmd in &rp.cmds {
            match cmd {
                RecordedRenderCmd::SetPipeline(pipe) => {
                    sim_set_count = pipe.group_layout_fingerprints.len();
                }
                RecordedRenderCmd::SetBindSlots { group, entry, .. } => {
                    sim_groups[*group as usize] = Some(entry.sampled_textures.clone());
                }
                RecordedRenderCmd::Draw { .. } | RecordedRenderCmd::DrawIndexed { .. } => {
                    for slot in sim_groups.iter().take(sim_set_count).flatten() {
                        sampled_textures.extend(slot.iter().cloned());
                    }
                }
                _ => {}
            }
        }

        // 2) 在 `cmd_begin_rendering` 前批量完成所有采样纹理至 `SHADER_READ_ONLY_OPTIMAL` 的布局转换
        let mut transitioned = HashSet::with_capacity(sampled_textures.len());
        for (tex_id, img_obj) in sampled_textures {
            if !transitioned.insert(tex_id) {
                continue;
            }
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
                        dst_stage: vk::PipelineStageFlags2::ALL_GRAPHICS,
                        dst_access: vk::AccessFlags2::SHADER_READ,
                    },
                );
                self.set_local_layout(tex_id, img_obj, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            }
        }

        // 3) 转换全部颜色与深度附件布局并构造 Dynamic Rendering 附件描述
        let mut vk_color_atts = Vec::with_capacity(rp.color_atts.len());
        for att in &rp.color_atts {
            let img_obj = &att.view_obj.image;
            self.pending_aliasing_init.remove(&att.tex_id.raw());
            // 多 mip 纹理的渲染视图仅覆盖 mip 0；别名屏障本身已完成首用 `UNDEFINED` 转换并更新 `local_layouts`，
            // 因此只要 `mip_levels > 1` 均须走保留路径以防丢弃 mip 1..N。
            let old_layout = if matches!(att.load_op, LoadOp::Load) || img_obj.meta.mip_levels > 1 {
                self.layout_for_preserve(
                    att.tex_id,
                    img_obj,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                )
            } else {
                vk::ImageLayout::UNDEFINED
            };
            self.transition_image(
                cb,
                &ImageTransitionParams {
                    image: img_obj.image,
                    aspect: to_vk_image_aspect(img_obj.meta.format),
                    old_layout,
                    new_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    src_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                    src_access: vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
                    dst_stage: vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                    dst_access: vk::AccessFlags2::COLOR_ATTACHMENT_READ
                        | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                },
            );
            self.set_local_layout(
                att.tex_id,
                img_obj.clone(),
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            );
            let clear = match att.load_op {
                LoadOp::Clear(c) => vk::ClearValue {
                    color: clear_color_value_for_format(c, img_obj.meta.format),
                },
                _ => vk::ClearValue::default(),
            };
            vk_color_atts.push(
                vk::RenderingAttachmentInfo::default()
                    .image_view(att.view_obj.view)
                    .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .load_op(to_vk_load_op(att.load_op))
                    .store_op(to_vk_store_op(att.store_op))
                    .clear_value(clear),
            );
        }

        let vk_depth_att = rp.depth_att.as_ref().map(|da| {
            let img_obj = &da.view_obj.image;
            self.pending_aliasing_init.remove(&da.tex_id.raw());
            let old_layout = if matches!(da.load_op, LoadOp::Load) || img_obj.meta.mip_levels > 1 {
                self.layout_for_preserve(
                    da.tex_id,
                    img_obj,
                    vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                )
            } else {
                vk::ImageLayout::UNDEFINED
            };
            self.transition_image(
                cb,
                &ImageTransitionParams {
                    image: img_obj.image,
                    aspect: to_vk_image_aspect(img_obj.meta.format),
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
            self.set_local_layout(
                da.tex_id,
                img_obj.clone(),
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            );
            let clear = match da.load_op {
                LoadOp::Clear(d) => vk::ClearValue {
                    depth_stencil: vk::ClearDepthStencilValue {
                        depth: d.clamp(0.0, 1.0),
                        stencil: 0,
                    },
                },
                _ => vk::ClearValue::default(),
            };
            vk::RenderingAttachmentInfo::default()
                .image_view(da.view_obj.view)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .load_op(to_vk_load_op(da.load_op))
                .store_op(to_vk_store_op(da.store_op))
                .clear_value(clear)
        });

        let extent = rp.render_extent;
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

        // 4) 重放通道内全部已校验命令
        let mut cur_pipeline: Option<(vk::PipelineLayout, usize)> = None;
        let mut pending_sets: [Option<(vk::DescriptorSet, Vec<u32>)>; 8] =
            std::array::from_fn(|_| None);
        let mut sets_dirty = true;

        for cmd in rp.cmds {
            match cmd {
                RecordedRenderCmd::SetPipeline(pipe) => {
                    // SAFETY: 位于动态渲染通道内，管线经 `Arc` 钉扎存活。
                    unsafe {
                        dev.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipe.pipeline);
                    }
                    cur_pipeline = Some((pipe.layout, pipe.group_layout_fingerprints.len()));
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
                    // SAFETY: 顶点缓冲经 `Arc` 钉扎存活，槽位、4 字节对齐与范围均已校验。
                    unsafe {
                        dev.cmd_bind_vertex_buffers(cb, slot, &[buffer], &[offset]);
                    }
                }
                RecordedRenderCmd::SetIndexBuffer {
                    buffer,
                    format,
                    offset,
                } => {
                    // SAFETY: 索引缓冲经 `Arc` 钉扎存活，元素对齐与范围均已校验。
                    unsafe {
                        dev.cmd_bind_index_buffer(cb, buffer, offset, to_vk_index_type(format));
                    }
                }
                RecordedRenderCmd::SetRootConstants { offset_bytes, data } => {
                    if let Some((layout, _)) = cur_pipeline {
                        // SAFETY: 已在录制期校验当前已绑定管线且区间在推常量上限内并 4 字节对齐。
                        unsafe {
                            dev.cmd_push_constants(
                                cb,
                                layout,
                                vk::ShaderStageFlags::ALL_GRAPHICS,
                                offset_bytes,
                                &data,
                            );
                        }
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
                    // SAFETY: 剪裁矩形已校验落在渲染区域内。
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
                    // SAFETY: 视口参数已通过有限性、正尺寸与深度区间校验。
                    unsafe {
                        dev.cmd_set_viewport(cb, 0, &[vp]);
                    }
                }
                RecordedRenderCmd::Draw {
                    vertices,
                    instances,
                } => {
                    if let Some((layout, set_layout_count)) = cur_pipeline {
                        if sets_dirty {
                            bind_sets_now(
                                dev,
                                cb,
                                vk::PipelineBindPoint::GRAPHICS,
                                layout,
                                &pending_sets,
                                set_layout_count,
                            );
                            sets_dirty = false;
                        }
                        // SAFETY: 图形管线、顶点缓冲与兼容描述符集均已校验绑定。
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
                    if let Some((layout, set_layout_count)) = cur_pipeline {
                        if sets_dirty {
                            bind_sets_now(
                                dev,
                                cb,
                                vk::PipelineBindPoint::GRAPHICS,
                                layout,
                                &pending_sets,
                                set_layout_count,
                            );
                            sets_dirty = false;
                        }
                        // SAFETY: 图形管线、顶点/索引缓冲、索引越界与兼容描述符集均已校验通过。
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

    pub(crate) fn clear_resource_impl(&mut self, view: TextureViewId, color: ClearColor) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("clear_resource cannot run inside an active pass");
            return;
        }
        let (Some(view_obj), Some(cb)) = (self.device.get_image_view(view), self.cmd_buf) else {
            self.latch_invalid("clear_resource unknown view");
            return;
        };
        if self.device.get_image(view_obj.texture_id).is_none() {
            self.latch_invalid("clear_resource view references destroyed texture");
            return;
        }
        let img_obj = view_obj.image.clone();
        if view_obj.mip_level_count != 1 {
            self.latch_invalid("clear_resource view must target exactly 1 mip level");
            return;
        }
        if img_obj.meta.dimension != TextureDimension::D2
            || !img_obj
                .meta
                .usage
                .contains(TextureUsages::RENDER_ATTACHMENT)
        {
            self.latch_invalid("clear_resource target must be 2D texture with RENDER_ATTACHMENT");
            return;
        }
        if img_obj.meta.format.is_depth() {
            let d = color.r as f32;
            if !d.is_finite() || !(0.0..=1.0).contains(&d) {
                self.latch_invalid("clear_resource depth value must be finite in [0.0, 1.0]");
                return;
            }
        }
        let tex_id = view_obj.texture_id;
        self.pending_aliasing_init.remove(&tex_id.raw());
        let prev_lay = if img_obj.meta.mip_levels == 1 {
            vk::ImageLayout::UNDEFINED
        } else {
            self.layout_for_preserve(tex_id, &img_obj, vk::ImageLayout::TRANSFER_DST_OPTIMAL)
        };
        let aspect = to_vk_image_aspect(img_obj.meta.format);
        self.transition_image(
            cb,
            &ImageTransitionParams {
                image: img_obj.image,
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
            base_mip_level: view_obj.base_mip_level,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        if img_obj.meta.format.is_depth() {
            let depth_val = vk::ClearDepthStencilValue {
                depth: color.r as f32,
                stencil: 0,
            };
            // SAFETY: 深度图像经 `Arc` 钉扎存活，已转至 `TRANSFER_DST_OPTIMAL` 且深度值在 `[0, 1]`。
            unsafe {
                self.device.raw_device().cmd_clear_depth_stencil_image(
                    cb,
                    img_obj.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &depth_val,
                    &[range],
                );
            }
        } else {
            let clear = clear_color_value_for_format(color, img_obj.meta.format);
            // SAFETY: 颜色图像经 `Arc` 钉扎存活，已转至 `TRANSFER_DST_OPTIMAL` 且位于通道外部。
            unsafe {
                self.device.raw_device().cmd_clear_color_image(
                    cb,
                    img_obj.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &clear,
                    &[range],
                );
            }
        }
        // 清除命令位于 `ALL_TRANSFER`/`TRANSFER_WRITE`，写后立即同步并归位附件布局，避免后续渲染目标屏障产生读写竞争。
        let post_lay = if img_obj.meta.format.is_depth() {
            vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL
        } else {
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL
        };
        self.transition_image(
            cb,
            &ImageTransitionParams {
                image: img_obj.image,
                aspect,
                old_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                new_layout: post_lay,
                src_stage: vk::PipelineStageFlags2::ALL_TRANSFER,
                src_access: vk::AccessFlags2::TRANSFER_WRITE,
                dst_stage: vk::PipelineStageFlags2::ALL_COMMANDS,
                dst_access: vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
            },
        );
        self.set_local_layout(tex_id, img_obj, post_lay);
        self.kept_alive.push(VkPinnedResource::ImageView(view_obj));
    }

    pub(crate) fn resource_barrier_impl(&mut self, barriers: &[ResourceBarrier]) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("resource_barrier cannot run inside an active pass");
            return;
        }
        if barriers.is_empty() {
            return;
        }
        let Some(cb) = self.cmd_buf else {
            return;
        };
        let mut resolved = Vec::with_capacity(barriers.len());
        for b in barriers {
            let plan = plan_state_barrier(b.before, b.after);
            let src_stage = to_vk_stage_mask2(plan.src_stage);
            let src_access = to_vk_access_mask2(plan.src_access);
            let dst_stage = to_vk_stage_mask2(plan.dst_stage);
            let dst_access = to_vk_access_mask2(plan.dst_access);
            match b.resource {
                BarrierResource::Texture(tex_id) => {
                    let Some(img_obj) = self.device.get_image(tex_id) else {
                        self.latch_invalid(format!(
                            "resource_barrier unknown Vulkan texture {}",
                            tex_id.raw()
                        ));
                        return;
                    };
                    let mut new_lay = to_vk_image_layout(plan.new_layout);
                    // 无头设备未启用 `VK_KHR_swapchain`，绝不下发 `PRESENT_SRC_KHR` 布局。
                    if new_lay == vk::ImageLayout::PRESENT_SRC_KHR {
                        new_lay = vk::ImageLayout::GENERAL;
                    }
                    let usage = img_obj.meta.usage;
                    let layout_ok = match new_lay {
                        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL => {
                            !img_obj.meta.format.is_depth()
                                && usage.contains(TextureUsages::RENDER_ATTACHMENT)
                        }
                        vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL => {
                            img_obj.meta.format.is_depth()
                                && usage.contains(TextureUsages::RENDER_ATTACHMENT)
                        }
                        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL => {
                            usage.contains(TextureUsages::TEXTURE_BINDING)
                        }
                        _ => true,
                    };
                    if !layout_ok {
                        self.latch_invalid(format!(
                            "resource_barrier target state {:?} incompatible with texture {} usage",
                            b.after,
                            tex_id.raw()
                        ));
                        return;
                    }
                    resolved.push((
                        src_stage,
                        src_access,
                        dst_stage,
                        dst_access,
                        Some((tex_id, img_obj, new_lay)),
                        None,
                    ));
                }
                BarrierResource::Buffer(buf_id) => {
                    let Some(buf_obj) = self.device.get_buffer(buf_id) else {
                        self.latch_invalid(format!(
                            "resource_barrier unknown Vulkan buffer {}",
                            buf_id.raw()
                        ));
                        return;
                    };
                    resolved.push((
                        src_stage,
                        src_access,
                        dst_stage,
                        dst_access,
                        None,
                        Some(buf_obj),
                    ));
                }
            }
        }
        let mut img_barriers = Vec::new();
        let mut buf_barriers = Vec::new();
        let mut seen_tex = HashSet::new();
        for (src_stage, src_access, dst_stage, dst_access, tex_opt, buf_opt) in resolved {
            if let Some((tex_id, img_obj, new_lay)) = tex_opt {
                // 同一 `vkCmdPipelineBarrier2` 内的图像屏障不互相串行依赖，重复图像必须先刷出前批。
                if !seen_tex.insert(tex_id.raw()) {
                    let dep = vk::DependencyInfo::default()
                        .image_memory_barriers(&img_barriers)
                        .buffer_memory_barriers(&buf_barriers);
                    // SAFETY: 前批所有句柄经 `Arc` 钉扎存活且位于通道外部。
                    unsafe {
                        self.device.raw_device().cmd_pipeline_barrier2(cb, &dep);
                    }
                    img_barriers.clear();
                    buf_barriers.clear();
                    seen_tex.clear();
                    seen_tex.insert(tex_id.raw());
                }
                let cur_lay = self.layout_for_preserve(tex_id, &img_obj, new_lay);
                img_barriers.push(
                    vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(src_stage)
                        .src_access_mask(src_access)
                        .dst_stage_mask(dst_stage)
                        .dst_access_mask(dst_access)
                        .old_layout(cur_lay)
                        .new_layout(new_lay)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .image(img_obj.image)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: to_vk_image_aspect(img_obj.meta.format),
                            base_mip_level: 0,
                            level_count: vk::REMAINING_MIP_LEVELS,
                            base_array_layer: 0,
                            layer_count: vk::REMAINING_ARRAY_LAYERS,
                        }),
                );
                self.set_local_layout(tex_id, img_obj.clone(), new_lay);
                self.kept_alive.push(VkPinnedResource::Image(img_obj));
            }
            if let Some(buf_obj) = buf_opt {
                buf_barriers.push(
                    vk::BufferMemoryBarrier2::default()
                        .src_stage_mask(src_stage)
                        .src_access_mask(src_access)
                        .dst_stage_mask(dst_stage)
                        .dst_access_mask(dst_access)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .buffer(buf_obj.buffer)
                        .offset(0)
                        .size(vk::WHOLE_SIZE),
                );
                self.kept_alive.push(VkPinnedResource::Buffer(buf_obj));
            }
        }
        if !img_barriers.is_empty() || !buf_barriers.is_empty() {
            let dep = vk::DependencyInfo::default()
                .image_memory_barriers(&img_barriers)
                .buffer_memory_barriers(&buf_barriers);
            // SAFETY: 所有句柄经 `Arc` 钉扎存活，目标布局已校验合法，命令缓冲处于通道外部。
            unsafe {
                self.device.raw_device().cmd_pipeline_barrier2(cb, &dep);
            }
        }
    }

    pub(crate) fn aliasing_barrier_impl(&mut self, barriers: &[AliasingBarrier]) {
        if self.error.is_some() {
            return;
        }
        if !matches!(self.active_pass, ActiveVulkanPass::None) {
            self.latch_invalid("aliasing_barrier cannot run inside an active pass");
            return;
        }
        if barriers.is_empty() {
            return;
        }
        let Some(cb) = self.cmd_buf else {
            return;
        };
        let mut pending = Vec::with_capacity(barriers.len());
        for b in barriers {
            if let Some(before_id) = b.before
                && self.device.get_image(before_id).is_none()
            {
                self.latch_invalid(format!(
                    "aliasing_barrier unknown before Vulkan texture {}",
                    before_id.raw()
                ));
                return;
            }
            let Some(img_obj) = self.device.get_image(b.after) else {
                self.latch_invalid(format!(
                    "aliasing_barrier unknown Vulkan texture {}",
                    b.after.raw()
                ));
                return;
            };
            let dst_state = if !img_obj
                .meta
                .usage
                .contains(TextureUsages::RENDER_ATTACHMENT)
            {
                ResourceState::Common
            } else if img_obj.meta.format.is_depth() {
                ResourceState::DepthWrite
            } else {
                ResourceState::RenderTarget
            };
            let plan = match plan_aliasing_first_use(b.first_use, dst_state) {
                Ok(p) => p,
                Err(err) => {
                    self.latch_err(err);
                    return;
                }
            };
            let new_lay = to_vk_image_layout(plan.new_layout);
            let bar = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(to_vk_stage_mask2(plan.src_stage))
                .src_access_mask(to_vk_access_mask2(plan.src_access))
                .dst_stage_mask(to_vk_stage_mask2(plan.dst_stage))
                .dst_access_mask(to_vk_access_mask2(plan.dst_access))
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(new_lay)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(img_obj.image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: to_vk_image_aspect(img_obj.meta.format),
                    base_mip_level: 0,
                    level_count: vk::REMAINING_MIP_LEVELS,
                    base_array_layer: 0,
                    layer_count: vk::REMAINING_ARRAY_LAYERS,
                });
            pending.push((b.after, img_obj, new_lay, bar));
        }
        let mut img_barriers = Vec::with_capacity(pending.len());
        let mut seen_tex = HashSet::new();
        for (tex_id, img_obj, new_lay, bar) in pending {
            if !seen_tex.insert(tex_id.raw()) {
                let dep = vk::DependencyInfo::default().image_memory_barriers(&img_barriers);
                // SAFETY: 前批别名目标图像经 `Arc` 钉扎存活且位于通道外。
                unsafe {
                    self.device.raw_device().cmd_pipeline_barrier2(cb, &dep);
                }
                img_barriers.clear();
                seen_tex.clear();
                seen_tex.insert(tex_id.raw());
            }
            self.set_local_layout(tex_id, img_obj.clone(), new_lay);
            self.pending_aliasing_init.insert(tex_id.raw());
            self.kept_alive.push(VkPinnedResource::Image(img_obj));
            img_barriers.push(bar);
        }
        if !img_barriers.is_empty() {
            let dep = vk::DependencyInfo::default().image_memory_barriers(&img_barriers);
            // SAFETY: 别名目标图像经 `Arc` 钉扎存活，强制从 `UNDEFINED` 丢弃旧元数据且位于通道外。
            unsafe {
                self.device.raw_device().cmd_pipeline_barrier2(cb, &dep);
            }
        }
    }
}
