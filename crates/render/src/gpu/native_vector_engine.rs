//! 原生 Tier-1 `SparseStrips`、嵌套 `R8Unorm` 裁剪栈与隔离混合层的 GPU 执行引擎与 `GpuRenderer` 调度入口。
//!
//! 职责边界：
//! - [`NativeVectorEngine`] 持有 `SparseStripPipelines`、`ClipMaskPool`、`IsolationLayerEngine` 与录制前定容单调
//!   `ViewportUniform` 动态缓冲，按两种模式消费 [`NativePaintPlan`]：
//!   1. 无隔离层帧：直接内联录制进与 Tier-0 SDF 共享的同一有序 `RenderPass`；
//!   2. 含隔离/混合/模糊层帧：在单命令录制器内按任意嵌套深度执行，并在根层需要读取父目标像素时自动启用可拷贝离屏根层，
//!      最终通过 `Replace` 原样写回目标视图（严禁回读交换链附件，也不二次叠加半透明清屏色）。
//! - 本模块同时承载 [`GpuRenderer`] 的 Stage 3B-2C 零 Vello 调度逻辑，保持 `gpu/mod.rs` 精简清晰。

use std::collections::HashMap;

use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BufferDescriptor, BufferId, BufferUsages, ClearColor, ColorAttachment, CommandRecorder, LoadOp,
    RectU32, RenderDevice, RenderPassDescriptor, RenderPipelineId, StoreOp, TargetOpacityClass,
    TextureFormat, TextureId, TextureViewId,
};

use super::clip_mask::{
    ClipMaskPool, ClipMaskSlot, VIEWPORT_UNIFORM_SIZE, ViewportClipParams,
    pack_viewport_uniform_full,
};
use super::isolation_layer::{
    IsolationLayerEngine, LayerCompositeDesc, compose_is_destructive_for_format,
};
use super::native_paint_sink::{NativeCmd, NativeGpuPaintSink, NativePaintPlan};
use super::sdf_atlas::SdfMaskAtlas;
use super::sdf_image::ImageTextureCache;
use super::sdf_pipeline::{self, SPRITE_STRIDE};
use super::sparse_strips::{SparseStripPipelines, UploadedSparseStrips};
use super::wgpu_backend::WgpuDevice;
use super::wgpu_recorder::WgpuVelloBridge;
use super::{GpuRenderer, RenderError, RenderPalette};
use crate::paint::PaintFrame;
#[cfg(test)]
use crate::paint::PaintSink;

/// 单遍内联路径预上传完成的 GPU 绑定句柄包。
pub(super) struct PreparedInlineNative {
    uploaded: Option<UploadedSparseStrips>,
    sprite_vb: Option<BufferId>,
    base_vp_bg: BindGroupId,
    page_vp_bgs: Vec<BindGroupId>,
    base_vp_off: u32,
    image_bgs: HashMap<u64, BindGroupId>,
}

/// 挂在 [`GpuRenderer`] 内的 Stage 3B-2C 原生矢量、裁剪掩码与隔离混合层引擎（严格子先父后析构）。
pub(super) struct NativeVectorEngine {
    device: WgpuDevice,
    format: TextureFormat,
    vp_bgl: BindSlotLayoutId,
    // 字段顺序严格子先父后：`iso`（其临时绑定组可引用 `clips.pages`）先于 `clips`
    // （其临时绑定组引用 `strips.alphas_sb`），`clips` 先于 `strips`。
    iso: IsolationLayerEngine,
    clips: ClipMaskPool,
    strips: SparseStripPipelines,
    // 录制前定容单调动态 `ViewportUniform` 缓冲与每帧临时绑定组/精灵实例缓冲。
    ubo_align: u64,
    vp_ubo_buffer: Option<BufferId>,
    vp_ubo_cap: u64,
    vp_ubo_staging: Vec<u8>,
    ephemeral_vp_bgs: Vec<BindGroupId>,
    sprite_vb: Option<BufferId>,
    sprite_vb_cap: u64,
    pub(super) plan: NativePaintPlan,
}

impl Drop for NativeVectorEngine {
    fn drop(&mut self) {
        self.clear_frame_ephemeral_bgs();
        if let Some(b) = self.vp_ubo_buffer.take() {
            self.device.destroy_buffer(b);
        }
        if let Some(b) = self.sprite_vb.take() {
            self.device.destroy_buffer(b);
        }
        // 字段按声明顺序析构：`iso` -> `clips` -> `strips`，各自先释子管线/绑定组再释父资源。
    }
}

impl NativeVectorEngine {
    pub(super) fn new(
        device: &WgpuDevice,
        format: TextureFormat,
        vp_bgl: BindSlotLayoutId,
        atlas_bgl: BindSlotLayoutId,
    ) -> Self {
        let ubo_align = u64::from(
            device
                .capabilities()
                .min_uniform_buffer_offset_alignment
                .max(256),
        );
        Self {
            device: device.clone(),
            format,
            vp_bgl,
            iso: IsolationLayerEngine::new(device, format),
            clips: ClipMaskPool::new(device),
            strips: SparseStripPipelines::new(device, format, vp_bgl, atlas_bgl),
            ubo_align,
            vp_ubo_buffer: None,
            vp_ubo_cap: 0,
            vp_ubo_staging: Vec::with_capacity(1024),
            ephemeral_vp_bgs: Vec::new(),
            sprite_vb: None,
            sprite_vb_cap: 0,
            plan: NativePaintPlan::default(),
        }
    }

    pub(super) const fn format(&self) -> TextureFormat {
        self.format
    }

    /// 统一销毁本引擎及其子模块上帧留存的全部临时绑定组，确保父视图/父缓冲重建或销毁前无悬空引用。
    pub(super) fn clear_frame_ephemeral_bgs(&mut self) {
        self.clear_ephemeral_vp_bgs();
        self.iso.clear_ephemeral_bgs();
        self.clips.clear_ephemeral_bgs();
    }

    pub(super) fn note_idle_frame(&mut self) {
        self.clear_frame_ephemeral_bgs();
        self.iso.note_idle_frame();
        self.clips.note_idle_frame();
    }

    fn clear_ephemeral_vp_bgs(&mut self) {
        for bg in self.ephemeral_vp_bgs.drain(..) {
            self.device.destroy_bind_group(bg);
        }
    }

    fn prepare_vp_ubo_capacity(&mut self, max_vp_ops: usize) {
        self.clear_ephemeral_vp_bgs();
        self.vp_ubo_staging.clear();
        let need = ((max_vp_ops.max(1) as u64) * self.ubo_align).max(self.ubo_align);
        if need > self.vp_ubo_cap || self.vp_ubo_buffer.is_none() {
            let new_cap = need.next_power_of_two();
            if let Some(old) = self.vp_ubo_buffer.take() {
                self.device.destroy_buffer(old);
            }
            let buf = self
                .device
                .create_buffer(&BufferDescriptor {
                    label: Some("zenui native vector vp dynamic ubo"),
                    size: new_cap,
                    usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                })
                .expect("native vector vp ubo");
            self.vp_ubo_buffer = Some(buf);
            self.vp_ubo_cap = new_cap;
        }
    }

    fn push_vp_entry(
        &mut self,
        target_size: (u32, u32),
        clear_rgba: [u8; 4],
        lut_width_bits: u32,
        clip: Option<ViewportClipParams>,
    ) -> u32 {
        let cur = self.vp_ubo_staging.len() as u64;
        let aligned = cur.next_multiple_of(self.ubo_align);
        self.vp_ubo_staging.resize(aligned as usize, 0);
        let bytes = pack_viewport_uniform_full(
            target_size.0,
            target_size.1,
            clear_rgba,
            [0.0, 0.0],
            lut_width_bits,
            clip,
        );
        self.vp_ubo_staging.extend_from_slice(&bytes);
        aligned as u32
    }

    fn create_vp_bg(&mut self, clip_mask_view: TextureViewId) -> BindGroupId {
        let bg = self
            .device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui native vector vp bg"),
                layout: self.vp_bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer: self.vp_ubo_buffer.expect("vp ubo ready"),
                            offset: 0,
                            size: Some(VIEWPORT_UNIFORM_SIZE),
                        },
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::TextureView(clip_mask_view),
                    },
                ],
            })
            .expect("native vector vp bg");
        self.ephemeral_vp_bgs.push(bg);
        bg
    }

    fn flush_vp_ubo(&self) {
        if !self.vp_ubo_staging.is_empty()
            && let Some(buf) = self.vp_ubo_buffer
        {
            debug_assert!((self.vp_ubo_staging.len() as u64) <= self.vp_ubo_cap);
            self.device
                .write_buffer(buf, 0, &self.vp_ubo_staging)
                .expect("native vector vp ubo upload");
        }
    }

    fn upload_sprites(&mut self) -> Option<BufferId> {
        if self.plan.sprite_bytes.is_empty() {
            return None;
        }
        let needed = self.plan.sprite_bytes.len() as u64;
        if needed > self.sprite_vb_cap || self.sprite_vb.is_none() {
            let new_cap = needed.next_power_of_two().max(SPRITE_STRIDE * 32);
            if let Some(old) = self.sprite_vb.take() {
                self.device.destroy_buffer(old);
            }
            self.sprite_vb = Some(
                self.device
                    .create_buffer(&BufferDescriptor {
                        label: Some("zenui native vector sprite vb"),
                        size: new_cap,
                        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                    })
                    .expect("native vector sprite vb"),
            );
            self.sprite_vb_cap = new_cap;
        }
        let vb = self.sprite_vb.expect("sprite vb ready");
        self.device
            .write_buffer(vb, 0, &self.plan.sprite_bytes)
            .expect("native vector sprite upload");
        Some(vb)
    }

    /// 准备本帧图像画刷绑定组与裁剪槽存储数据、上传 `SparseStrips` 与 `R8Unorm` 裁剪图集，
    /// 并返回单遍内联路径所需的 GPU 句柄。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_and_encode_inline_prepass(
        &mut self,
        recorder: &mut impl CommandRecorder,
        atlas: &mut SdfMaskAtlas,
        images: &mut ImageTextureCache,
        external_textures: &HashMap<u64, (TextureViewId, (u32, u32))>,
        atlas_bgl: BindSlotLayoutId,
        target_tex_size: (u32, u32),
        clear_rgba: [u8; 4],
        max_tex_dim: u32,
    ) -> Option<PreparedInlineNative> {
        if self.plan.is_empty() {
            self.note_idle_frame();
            return None;
        }
        let (vp_ops, _, _) = self.plan.estimate_budgets();
        // 先清全部子模块上帧临时绑定组（含 `clips.ephemeral_bgs` 对 `strips.alphas_sb` 的引用），
        // 再执行 `iso` 空闲回收、`vp_ubo` 扩容与 `strips.upload_batch`，严格维持子先父后生命周期顺序。
        self.clear_frame_ephemeral_bgs();
        self.iso.note_idle_frame();
        self.prepare_vp_ubo_capacity(vp_ops);

        if !self.plan.clip_planner.is_empty() {
            let slots: Vec<ClipMaskSlot> = self.plan.clip_planner.slots().to_vec();
            self.plan.strips.set_clip_slots(&slots);
        }
        let uploaded = self.strips.upload_batch(&self.plan.strips);
        let sprite_vb = self.upload_sprites();
        if !self.plan.sprites.is_empty() {
            atlas.flush_to_gpu(&self.device, atlas_bgl);
        }

        let mut image_bgs = HashMap::new();
        if !self.plan.referenced_images.is_empty() {
            let samplers = atlas.ensure_shared_samplers(&self.device);
            for &tex_id in &self.plan.referenced_images {
                if let Some(bg) =
                    images.prepare_single_bind_group(&self.device, atlas_bgl, samplers, tex_id)
                {
                    image_bgs.insert(tex_id, bg);
                } else if let Some(&(view_id, _)) = external_textures.get(&tex_id) {
                    let bg = self
                        .device
                        .create_bind_group(&BindGroupDescriptor {
                            label: Some("zenui native external filter image bg"),
                            layout: atlas_bgl,
                            entries: &[
                                BindSlotEntry {
                                    binding: 0,
                                    resource: BindSlotResource::TextureView(view_id),
                                },
                                BindSlotEntry {
                                    binding: 1,
                                    resource: BindSlotResource::Sampler(samplers.nearest),
                                },
                                BindSlotEntry {
                                    binding: 2,
                                    resource: BindSlotResource::Sampler(samplers.linear),
                                },
                            ],
                        })
                        .expect("native external filter image bg");
                    self.ephemeral_vp_bgs.push(bg);
                    image_bgs.insert(tex_id, bg);
                }
            }
        }

        let clip_page_views = if !self.plan.clip_draws.is_empty()
            && let Some(up) = uploaded
        {
            let page_sizes = self.plan.clip_planner.page_atlas_sizes(max_tex_dim);
            self.clips.encode_atlas_pages(
                recorder,
                &page_sizes,
                up.strip_vb,
                up.alphas_sb,
                &self.plan.clip_draws,
            )
        } else {
            self.clips.note_idle_frame();
            Vec::new()
        };

        let lut_bits = uploaded.map_or(self.strips.lut_width_bits(), |u| u.lut_width_bits);
        let base_vp_off = self.push_vp_entry(target_tex_size, clear_rgba, lut_bits, None);
        let base_vp_bg = self.create_vp_bg(self.clips.dummy_white_view());
        let page_vp_bgs = clip_page_views
            .iter()
            .map(|&v| self.create_vp_bg(v))
            .collect();

        Some(PreparedInlineNative {
            uploaded,
            sprite_vb,
            base_vp_bg,
            page_vp_bgs,
            base_vp_off,
            image_bgs,
        })
    }

    /// 在与 Tier-0 SDF 共享的已开启主 `RenderPass` 中内联录制无隔离层帧的全部 `SparseStrips` 与彩色精灵。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_inline_in_open_pass(
        &mut self,
        recorder: &mut impl CommandRecorder,
        prepared: &PreparedInlineNative,
        sprite_pipeline: RenderPipelineId,
        target_tex_size: (u32, u32),
        clear_rgba: [u8; 4],
        atlas: &SdfMaskAtlas,
    ) {
        let uploaded = prepared.uploaded;
        let sprite_vb = prepared.sprite_vb;
        let base_vp_bg = prepared.base_vp_bg;
        let page_vp_bgs = &prepared.page_vp_bgs;
        let base_vp_off = prepared.base_vp_off;
        let image_bgs = &prepared.image_bgs;
        let lut_bits = uploaded.map_or(self.strips.lut_width_bits(), |u| u.lut_width_bits);
        let commands = std::mem::take(&mut self.plan.commands);
        for cmd in &commands {
            match cmd {
                NativeCmd::DrawStrips { range, image_tex } => {
                    if let Some(up) = uploaded {
                        let img_bg = image_tex.and_then(|id| image_bgs.get(&id).copied());
                        if image_tex.is_some() && img_bg.is_none() {
                            continue;
                        }
                        self.strips.record_run_in_open_pass(
                            recorder,
                            up,
                            base_vp_bg,
                            base_vp_off,
                            range.clone(),
                            img_bg,
                        );
                    }
                }
                NativeCmd::DrawSprites {
                    page_kind,
                    page,
                    range,
                    clip_slot,
                } => {
                    if let Some(svb) = sprite_vb
                        && let Some(page_bg) = atlas.page_bind_group(*page_kind, *page)
                    {
                        let (vp_bg, vp_off) = match clip_slot {
                            Some(slot) => (
                                page_vp_bgs
                                    .get(usize::from(slot.page))
                                    .copied()
                                    .unwrap_or(base_vp_bg),
                                self.push_vp_entry(
                                    target_tex_size,
                                    clear_rgba,
                                    lut_bits,
                                    Some(slot.to_viewport_clip_params([0.0, 0.0])),
                                ),
                            ),
                            None => (base_vp_bg, base_vp_off),
                        };
                        recorder.set_pipeline(sprite_pipeline);
                        recorder.set_bind_slots(0, vp_bg, &[vp_off]);
                        recorder.set_bind_slots(1, page_bg, &[]);
                        recorder.set_vertex_buffer(0, svb, 0, None);
                        recorder.draw(0..4, range.clone());
                    }
                }
                NativeCmd::PushLayer(_) | NativeCmd::PopLayer(_) => {
                    debug_assert!(false, "inline path must not contain layers");
                }
            }
        }
        self.plan.commands = commands;
        self.flush_vp_ubo();
    }

    /// 执行含任意嵌套深度隔离/混合/模糊层的完整 [`NativePaintPlan`]（单命令录制器、零 `vello_gpu` 唤醒）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_layered_plan<R: CommandRecorder>(
        &mut self,
        recorder: &mut R,
        target_view_id: TextureViewId,
        target_tex_size: (u32, u32),
        target_opacity_class: TargetOpacityClass,
        clear_target: Option<ClearColor>,
        clear_rgba: [u8; 4],
        max_tex_dim: u32,
        sprite_pipeline: RenderPipelineId,
        atlas: &mut SdfMaskAtlas,
        images: &mut ImageTextureCache,
        external_textures: &HashMap<u64, (TextureViewId, (u32, u32))>,
        atlas_bgl: BindSlotLayoutId,
    ) {
        let (vp_ops, blend_ops, blur_passes) = self.plan.estimate_budgets();
        // 先销毁全部子模块上帧临时绑定组，再扩容 `vp_ubo`、`iso` 缓冲与 `strips` 存储缓冲。
        self.clear_frame_ephemeral_bgs();
        self.prepare_vp_ubo_capacity(vp_ops + 4);
        self.iso.begin_frame_with_budget(blend_ops + 2, blur_passes);

        if !self.plan.clip_planner.is_empty() {
            let slots: Vec<ClipMaskSlot> = self.plan.clip_planner.slots().to_vec();
            self.plan.strips.set_clip_slots(&slots);
        }
        let uploaded = self.strips.upload_batch(&self.plan.strips);
        let sprite_vb = self.upload_sprites();
        if !self.plan.sprites.is_empty() {
            atlas.flush_to_gpu(&self.device, atlas_bgl);
        }
        let mut image_bgs = HashMap::new();
        if !self.plan.referenced_images.is_empty() {
            let samplers = atlas.ensure_shared_samplers(&self.device);
            for &tex_id in &self.plan.referenced_images {
                if let Some(bg) =
                    images.prepare_single_bind_group(&self.device, atlas_bgl, samplers, tex_id)
                {
                    image_bgs.insert(tex_id, bg);
                } else if let Some(&(view_id, _)) = external_textures.get(&tex_id) {
                    let bg = self
                        .device
                        .create_bind_group(&BindGroupDescriptor {
                            label: Some("zenui native external filter image bg"),
                            layout: atlas_bgl,
                            entries: &[
                                BindSlotEntry {
                                    binding: 0,
                                    resource: BindSlotResource::TextureView(view_id),
                                },
                                BindSlotEntry {
                                    binding: 1,
                                    resource: BindSlotResource::Sampler(samplers.nearest),
                                },
                                BindSlotEntry {
                                    binding: 2,
                                    resource: BindSlotResource::Sampler(samplers.linear),
                                },
                            ],
                        })
                        .expect("native external filter image bg");
                    self.ephemeral_vp_bgs.push(bg);
                    image_bgs.insert(tex_id, bg);
                }
            }
        }

        let clip_page_views = if !self.plan.clip_draws.is_empty()
            && let Some(up) = uploaded
        {
            let page_sizes = self.plan.clip_planner.page_atlas_sizes(max_tex_dim);
            self.clips.encode_atlas_pages(
                recorder,
                &page_sizes,
                up.strip_vb,
                up.alphas_sb,
                &self.plan.clip_draws,
            )
        } else {
            self.clips.note_idle_frame();
            Vec::new()
        };

        let base_vp_bg = self.create_vp_bg(self.clips.dummy_white_view());
        let page_vp_bgs: Vec<BindGroupId> = clip_page_views
            .iter()
            .map(|&v| self.create_vp_bg(v))
            .collect();
        let lut_bits = uploaded.map_or(self.strips.lut_width_bits(), |u| u.lut_width_bits);

        let needs_root_offscreen = self.plan.needs_root_backdrop_readback(self.format);

        #[derive(Clone, Copy)]
        struct ActiveTarget {
            texture: Option<TextureId>,
            view: TextureViewId,
            tex_size: (u32, u32),
            content_size: (u32, u32),
            opacity_class: TargetOpacityClass,
            pending_clear: Option<ClearColor>,
            scissor: Option<RectU32>,
            layer_id: Option<usize>,
        }

        let root_target = if needs_root_offscreen {
            let rw = u32::from(self.plan.root_width);
            let rh = u32::from(self.plan.root_height);
            let (tex, view, sz) = self.iso.ensure_layer_slot(0, rw, rh);
            ActiveTarget {
                texture: Some(tex),
                view,
                tex_size: sz,
                content_size: (rw, rh),
                opacity_class: TargetOpacityClass::AlphaBearing,
                pending_clear: Some(clear_target.unwrap_or(ClearColor::TRANSPARENT)),
                scissor: None,
                layer_id: None,
            }
        } else {
            ActiveTarget {
                texture: None,
                view: target_view_id,
                tex_size: target_tex_size,
                content_size: (
                    u32::from(self.plan.root_width),
                    u32::from(self.plan.root_height),
                ),
                opacity_class: target_opacity_class,
                pending_clear: clear_target,
                scissor: None,
                layer_id: None,
            }
        };

        let mut stack = vec![root_target];
        let mut pass_open = false;

        let close_pass = |recorder: &mut R, open: &mut bool| {
            if *open {
                recorder.end_render_pass();
                *open = false;
            }
        };

        let commands = std::mem::take(&mut self.plan.commands);
        let mut cur_vp_off = 0_u32;

        for cmd in &commands {
            match cmd {
                NativeCmd::DrawStrips { range, image_tex } => {
                    let Some(up) = uploaded else {
                        continue;
                    };
                    let img_bg = image_tex.and_then(|id| image_bgs.get(&id).copied());
                    if image_tex.is_some() && img_bg.is_none() {
                        continue;
                    }
                    if !pass_open {
                        let top = stack.last_mut().expect("active layer");
                        let load_op = match top.pending_clear.take() {
                            Some(c) => LoadOp::Clear(c),
                            None => LoadOp::Load,
                        };
                        let att = ColorAttachment {
                            view: top.view,
                            load_op,
                            store_op: StoreOp::Store,
                        };
                        recorder.begin_render_pass(&RenderPassDescriptor {
                            label: Some("zenui native vector layer pass"),
                            color_attachments: &[att],
                            depth_stencil_attachment: None,
                            opacity_class: top.opacity_class,
                        });
                        if let Some(sc) = top.scissor {
                            recorder.set_scissor_rect(sc);
                        }
                        cur_vp_off = self.push_vp_entry(top.tex_size, clear_rgba, lut_bits, None);
                        pass_open = true;
                    }
                    self.strips.record_run_in_open_pass(
                        recorder,
                        up,
                        base_vp_bg,
                        cur_vp_off,
                        range.clone(),
                        img_bg,
                    );
                }
                NativeCmd::DrawSprites {
                    page_kind,
                    page,
                    range,
                    clip_slot,
                } => {
                    let Some(svb) = sprite_vb else {
                        continue;
                    };
                    let Some(page_bg) = atlas.page_bind_group(*page_kind, *page) else {
                        continue;
                    };
                    if !pass_open {
                        let top = stack.last_mut().expect("active layer");
                        let load_op = match top.pending_clear.take() {
                            Some(c) => LoadOp::Clear(c),
                            None => LoadOp::Load,
                        };
                        let att = ColorAttachment {
                            view: top.view,
                            load_op,
                            store_op: StoreOp::Store,
                        };
                        recorder.begin_render_pass(&RenderPassDescriptor {
                            label: Some("zenui native vector sprite pass"),
                            color_attachments: &[att],
                            depth_stencil_attachment: None,
                            opacity_class: top.opacity_class,
                        });
                        if let Some(sc) = top.scissor {
                            recorder.set_scissor_rect(sc);
                        }
                        cur_vp_off = self.push_vp_entry(top.tex_size, clear_rgba, lut_bits, None);
                        pass_open = true;
                    }
                    let top_tex_size = stack.last().expect("active layer").tex_size;
                    let (vp_bg, vp_off) = match clip_slot {
                        Some(slot) => (
                            page_vp_bgs
                                .get(usize::from(slot.page))
                                .copied()
                                .unwrap_or(base_vp_bg),
                            self.push_vp_entry(
                                top_tex_size,
                                clear_rgba,
                                lut_bits,
                                Some(slot.to_viewport_clip_params([0.0, 0.0])),
                            ),
                        ),
                        None => (base_vp_bg, cur_vp_off),
                    };
                    recorder.set_pipeline(sprite_pipeline);
                    recorder.set_bind_slots(0, vp_bg, &[vp_off]);
                    recorder.set_bind_slots(1, page_bg, &[]);
                    recorder.set_vertex_buffer(0, svb, 0, None);
                    recorder.draw(0..4, range.clone());
                }
                NativeCmd::PushLayer(layer_id) => {
                    close_pass(recorder, &mut pass_open);
                    let layer = &self.plan.layers[*layer_id];
                    let pool_slot_idx = stack.len() - usize::from(!needs_root_offscreen);
                    let (tex, view, tex_size) = self.iso.ensure_layer_slot(
                        pool_slot_idx,
                        layer.layer_size.0,
                        layer.layer_size.1,
                    );
                    let scissor = layer
                        .blur
                        .map(|b| RectU32::new(1, 1, b.content_w, b.content_h));
                    stack.push(ActiveTarget {
                        texture: Some(tex),
                        view,
                        tex_size,
                        content_size: layer.layer_size,
                        opacity_class: TargetOpacityClass::AlphaBearing,
                        pending_clear: Some(ClearColor::TRANSPARENT),
                        scissor,
                        layer_id: Some(*layer_id),
                    });
                }
                NativeCmd::PopLayer(layer_id) => {
                    close_pass(recorder, &mut pass_open);
                    let child = stack.pop().expect("balanced layer stack");
                    debug_assert_eq!(child.layer_id, Some(*layer_id));
                    let layer = &self.plan.layers[*layer_id];
                    if layer.empty_clip {
                        continue;
                    }
                    let destructive = compose_is_destructive_for_format(self.format, layer.blend);
                    if child.pending_clear.is_some() && !destructive {
                        continue;
                    }
                    if let Some(c) = child.pending_clear {
                        let att = ColorAttachment {
                            view: child.view,
                            load_op: LoadOp::Clear(c),
                            store_op: StoreOp::Store,
                        };
                        recorder.begin_render_pass(&RenderPassDescriptor {
                            label: Some("zenui iso empty clear"),
                            color_attachments: &[att],
                            depth_stencil_attachment: None,
                            opacity_class: TargetOpacityClass::AlphaBearing,
                        });
                        recorder.end_render_pass();
                    }

                    let (child_origin, child_content_size, child_has_gutter) =
                        if let Some(b) = layer.blur {
                            self.iso.encode_gaussian_blur_in_place(
                                recorder,
                                child.view,
                                child.tex_size,
                                b.content_w,
                                b.content_h,
                                b.sigma_x,
                                b.sigma_y,
                            );
                            (
                                [-(f32::from(b.pad_x)), -(f32::from(b.pad_y))],
                                (b.content_w, b.content_h),
                                true,
                            )
                        } else {
                            ([0.0, 0.0], child.content_size, false)
                        };

                    let parent = stack.last_mut().expect("parent layer");
                    if let Some(pc) = parent.pending_clear.take() {
                        let att = ColorAttachment {
                            view: parent.view,
                            load_op: LoadOp::Clear(pc),
                            store_op: StoreOp::Store,
                        };
                        recorder.begin_render_pass(&RenderPassDescriptor {
                            label: Some("zenui iso parent clear"),
                            color_attachments: &[att],
                            depth_stencil_attachment: None,
                            opacity_class: parent.opacity_class,
                        });
                        recorder.end_render_pass();
                    }

                    let full_parent = [0_u32, 0, parent.content_size.0, parent.content_size.1];
                    let mut dst_rect = if destructive {
                        full_parent
                    } else if let Some(b) = layer.blur {
                        match layer.dirty_bbox {
                            Some(db) => {
                                let px = u32::from(b.pad_x).saturating_add(1);
                                let py = u32::from(b.pad_y).saturating_add(1);
                                let rx = ((b.sigma_x * 3.0).ceil().clamp(0.0, 65_536.0) as u32)
                                    .saturating_add(2);
                                let ry = ((b.sigma_y * 3.0).ceil().clamp(0.0, 65_536.0) as u32)
                                    .saturating_add(2);
                                [
                                    db[0].saturating_sub(px.saturating_add(rx)),
                                    db[1].saturating_sub(py.saturating_add(ry)),
                                    db[2]
                                        .saturating_add(rx)
                                        .saturating_sub(px)
                                        .min(parent.content_size.0),
                                    db[3]
                                        .saturating_add(ry)
                                        .saturating_sub(py)
                                        .min(parent.content_size.1),
                                ]
                            }
                            None => full_parent,
                        }
                    } else {
                        layer.dirty_bbox.unwrap_or(full_parent)
                    };

                    if let Some(cr) = layer.clip_rect {
                        dst_rect = [
                            dst_rect[0].max(cr[0]),
                            dst_rect[1].max(cr[1]),
                            dst_rect[2].min(cr[2]),
                            dst_rect[3].min(cr[3]),
                        ];
                    }
                    let clip_mask = layer.clip_slot.map(|slot| {
                        let sx0 = u32::from(slot.screen_x);
                        let sy0 = u32::from(slot.screen_y);
                        let sx1 = sx0 + u32::from(slot.width);
                        let sy1 = sy0 + u32::from(slot.height);
                        dst_rect = [
                            dst_rect[0].max(sx0),
                            dst_rect[1].max(sy0),
                            dst_rect[2].min(sx1),
                            dst_rect[3].min(sy1),
                        ];
                        let params = slot.to_viewport_clip_params([0.0, 0.0]);
                        let clip_view = clip_page_views
                            .get(usize::from(slot.page))
                            .copied()
                            .unwrap_or_else(|| self.clips.dummy_white_view());
                        (clip_view, params.screen_rect, params.slot_offset)
                    });
                    if let Some(sc) = parent.scissor {
                        dst_rect = [
                            dst_rect[0].max(sc.x),
                            dst_rect[1].max(sc.y),
                            dst_rect[2].min(sc.x.saturating_add(sc.width)),
                            dst_rect[3].min(sc.y.saturating_add(sc.height)),
                        ];
                    }

                    let comp = LayerCompositeDesc {
                        parent_texture: parent.texture,
                        parent_view: parent.view,
                        parent_size: parent.tex_size,
                        parent_opacity_class: parent.opacity_class,
                        dst_rect,
                        child_view: child.view,
                        child_origin,
                        child_content_size,
                        child_has_1px_gutter: child_has_gutter,
                        clip_mask,
                        opacity: layer.opacity,
                        blend: layer.blend,
                    };
                    let _ = self.iso.encode_composite(recorder, &comp);
                }
            }
        }
        close_pass(recorder, &mut pass_open);
        self.plan.commands = commands;

        let root = stack.pop().expect("root target");
        if let Some(pending) = root.pending_clear {
            let att = ColorAttachment {
                view: root.view,
                load_op: LoadOp::Clear(pending),
                store_op: StoreOp::Store,
            };
            recorder.begin_render_pass(&RenderPassDescriptor {
                label: Some("zenui native vector empty clear"),
                color_attachments: &[att],
                depth_stencil_attachment: None,
                opacity_class: root.opacity_class,
            });
            recorder.end_render_pass();
        }
        if needs_root_offscreen {
            // 使用 `Replace`（`Compose::Copy`）将离屏根层一次性覆写到最终目标视图，
            // 既覆盖 256px 桶对齐持久目标的外围清屏，又避免半透明背景在 `SrcOver` 下被二次叠加。
            self.iso.encode_replace_blit(
                recorder,
                target_view_id,
                target_tex_size,
                [
                    0,
                    0,
                    u32::from(self.plan.root_width).min(target_tex_size.0),
                    u32::from(self.plan.root_height).min(target_tex_size.1),
                ],
                target_opacity_class,
                clear_target,
                root.view,
                root.content_size,
            );
        }

        self.flush_vp_ubo();
        self.iso.flush_staged_uniforms();
    }
}

impl GpuRenderer {
    pub(super) fn ensure_native_vector_engine(
        &mut self,
        gpu_fmt: TextureFormat,
    ) -> (RenderPipelineId, BindSlotLayoutId) {
        let (vp_bgl, atlas_bgl, sprite_pipe) = {
            let sdf = self
                .sdf_pipelines
                .get_or_insert_with(|| sdf_pipeline::SdfPipelines::new(&self.backend, gpu_fmt));
            (
                sdf.viewport_bg_layout(),
                sdf.atlas_bgl(),
                sdf.ensure_sprite_pipeline(),
            )
        };
        let needs_new = self
            .native_vector
            .as_ref()
            .is_none_or(|n| n.format() != gpu_fmt);
        if needs_new {
            self.native_vector = Some(NativeVectorEngine::new(
                &self.backend,
                gpu_fmt,
                vp_bgl,
                atlas_bgl,
            ));
        }
        (sprite_pipe, atlas_bgl)
    }

    /// 整帧原生 Stage 3B-2C 矢量/裁剪/隔离层路径（无 SDF 分流，用于纯非 SDF 场景或根层需要读取父背景时）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_native_vector_full<R: WgpuVelloBridge>(
        &mut self,
        frame: &PaintFrame,
        scale: f32,
        palette: RenderPalette,
        device_max: u32,
        max_filter_dims: (u32, u32),
        resolved_filters: &HashMap<u32, crate::paint::ResolvedFilterSlot>,
        partial: Option<&crate::paint::PartialEncodePlan>,
        begin_atlas_frame: bool,
        target_view_id: TextureViewId,
        target_tex_size: (u32, u32),
        opacity_class: TargetOpacityClass,
        recorder: &mut R,
        glyph_fallbacks: &mut u64,
        tile_budget: &mut usize,
    ) -> Result<u64, RenderError> {
        let empty_backdrops = HashMap::new();
        let external_textures = collect_external_filter_textures(resolved_filters);
        let gpu_fmt = self.config.gpu_format();
        let (sprite_pipe, atlas_bgl) = self.ensure_native_vector_engine(gpu_fmt);
        if begin_atlas_frame {
            self.sdf_atlas.begin_frame();
        }
        let encoded = {
            let native = self.native_vector.as_mut().expect("native vector ready");
            let mut sink = NativeGpuPaintSink::new(
                &mut native.plan,
                &mut self.sdf_atlas,
                &self.images,
                &external_textures,
                self.config.width,
                self.config.height,
                device_max,
            );
            match partial {
                Some(p) => crate::paint::encode_partial(
                    frame,
                    p,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    &empty_backdrops,
                    None,
                    tile_budget,
                    &mut sink,
                )?,
                None => crate::paint::encode(
                    frame,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    &empty_backdrops,
                    None,
                    tile_budget,
                    &mut sink,
                )?,
            }
        };
        *glyph_fallbacks += encoded.glyph_fallbacks;
        let bg_clear = sdf_pipeline::premul_clear_color(palette.background);
        let native = self.native_vector.as_mut().expect("native vector ready");
        self.last_sparse_strips = native.plan.strip_count();
        self.last_isolation_layers = native.plan.layer_count();
        self.last_clip_mask_slots = native.plan.clip_slot_count();

        if native.plan.has_layers() {
            native.execute_layered_plan(
                recorder,
                target_view_id,
                target_tex_size,
                opacity_class,
                Some(bg_clear),
                palette.background,
                device_max,
                sprite_pipe,
                &mut self.sdf_atlas,
                &mut self.images,
                &external_textures,
                atlas_bgl,
            );
        } else {
            let prepass = native.prepare_and_encode_inline_prepass(
                recorder,
                &mut self.sdf_atlas,
                &mut self.images,
                &external_textures,
                atlas_bgl,
                target_tex_size,
                palette.background,
                device_max,
            );
            let att = ColorAttachment {
                view: target_view_id,
                load_op: LoadOp::Clear(bg_clear),
                store_op: StoreOp::Store,
            };
            recorder.begin_render_pass(&RenderPassDescriptor {
                label: Some("zenui native vector inline pass"),
                color_attachments: &[att],
                depth_stencil_attachment: None,
                opacity_class,
            });
            if let Some(prepared) = prepass.as_ref() {
                native.record_inline_in_open_pass(
                    recorder,
                    prepared,
                    sprite_pipe,
                    target_tex_size,
                    palette.background,
                    &self.sdf_atlas,
                );
            }
            recorder.end_render_pass();
        }
        Ok(encoded.ops_encoded)
    }

    /// 混合 Tier-0 SDF + 原生 Tier-1 `SparseStrips`/隔离层执行入口（零 `vello_gpu` 初始化）。
    ///
    /// - 无隔离层时：Pre-SDF + Tier-1 `SparseStrips`/彩色精灵 + Post-SDF 共享同一有序 `RenderPass`；
    /// - 含隔离层但根层无需回读 `Pre-SDF` 时：按 `Pre-SDF -> IsolationLayerEngine -> Post-SDF` 顺序录制；
    /// - 根层需要回读 `Pre-SDF` 背景（如顶层 `mix-blend-mode`）时：回退到单离屏根层整帧原生执行，
    ///   并恢复 `glyph_fallbacks` 与 `tile_budget` 避免重复计数。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_native_hybrid_frame<R: WgpuVelloBridge>(
        &mut self,
        frame: &PaintFrame,
        scale: f32,
        palette: RenderPalette,
        device_max: u32,
        max_filter_dims: (u32, u32),
        resolved_filters: &HashMap<u32, crate::paint::ResolvedFilterSlot>,
        partial: Option<&crate::paint::PartialEncodePlan>,
        plan: &super::sdf_planner::HybridPlan,
        target_view_id: TextureViewId,
        target_tex_size: (u32, u32),
        opacity_class: TargetOpacityClass,
        recorder: &mut R,
        glyph_fallbacks: &mut u64,
        tile_budget: &mut usize,
    ) -> Result<u64, RenderError> {
        let empty_backdrops = HashMap::new();
        let external_textures = collect_external_filter_textures(resolved_filters);
        let gpu_fmt = self.config.gpu_format();
        let saved_glyph_fallbacks = *glyph_fallbacks;
        let saved_tile_budget = *tile_budget;
        let (sprite_pipe, atlas_bgl) = self.ensure_native_vector_engine(gpu_fmt);

        let encoded = {
            let native = self.native_vector.as_mut().expect("native vector ready");
            let mut sink = NativeGpuPaintSink::new(
                &mut native.plan,
                &mut self.sdf_atlas,
                &self.images,
                &external_textures,
                self.config.width,
                self.config.height,
                device_max,
            );
            match partial {
                Some(p) => crate::paint::encode_partial(
                    frame,
                    p,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    &empty_backdrops,
                    Some(&self.sdf_scratch.vello_actions),
                    tile_budget,
                    &mut sink,
                )?,
                None => crate::paint::encode(
                    frame,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    &empty_backdrops,
                    Some(&self.sdf_scratch.vello_actions),
                    tile_budget,
                    &mut sink,
                )?,
            }
        };

        let (has_layers, needs_root_rb) = {
            let native = self.native_vector.as_ref().expect("native vector ready");
            self.last_sparse_strips = native.plan.strip_count();
            self.last_isolation_layers = native.plan.layer_count();
            self.last_clip_mask_slots = native.plan.clip_slot_count();
            (
                native.plan.has_layers(),
                native.plan.needs_root_backdrop_readback(gpu_fmt),
            )
        };
        let has_pre = self.sdf_batches.has_pre();
        let has_post = self.sdf_batches.has_post();

        if needs_root_rb && has_pre {
            // 恢复未累加前的回退计数与平铺预算，避免整帧原生重编码二次扣减。
            *glyph_fallbacks = saved_glyph_fallbacks;
            *tile_budget = saved_tile_budget;
            self.reset_last_sdf_stats();
            return self.render_native_vector_full(
                frame,
                scale,
                palette,
                device_max,
                max_filter_dims,
                resolved_filters,
                partial,
                false,
                target_view_id,
                target_tex_size,
                opacity_class,
                recorder,
                glyph_fallbacks,
                tile_budget,
            );
        }

        *glyph_fallbacks += plan.pure_sdf_glyph_fallbacks + encoded.glyph_fallbacks;

        let (image_bgs, opacity_gpu) = self.prepare_sdf_gpu_resources(
            gpu_fmt,
            plan.opacity_tex_size,
            target_tex_size,
            palette.background,
            false,
        );
        let layer_bg = opacity_gpu.map(|(_, bg, _)| bg);
        let bg_clear = sdf_pipeline::premul_clear_color(palette.background);
        if let Some((op_view, _, _)) = opacity_gpu {
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            sdf.encode_opacity_pass(
                recorder,
                op_view,
                &self.sdf_batches.opacity_runs,
                &self.sdf_atlas,
                &image_bgs,
            );
        }

        if !has_layers {
            let native = self.native_vector.as_mut().expect("native vector ready");
            let prepass = native.prepare_and_encode_inline_prepass(
                recorder,
                &mut self.sdf_atlas,
                &mut self.images,
                &external_textures,
                atlas_bgl,
                target_tex_size,
                palette.background,
                device_max,
            );
            let att = ColorAttachment {
                view: target_view_id,
                load_op: LoadOp::Clear(bg_clear),
                store_op: StoreOp::Store,
            };
            recorder.begin_render_pass(&RenderPassDescriptor {
                label: Some("zenui unified tier0+tier1 pass"),
                color_attachments: &[att],
                depth_stencil_attachment: None,
                opacity_class,
            });
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            if has_pre {
                sdf.record_runs_into_pass(
                    recorder,
                    sdf.viewport_bg(),
                    &self.sdf_batches.pre_runs,
                    &self.sdf_atlas,
                    &image_bgs,
                    layer_bg,
                );
            }
            if let Some(prepared) = prepass.as_ref() {
                native.record_inline_in_open_pass(
                    recorder,
                    prepared,
                    sprite_pipe,
                    target_tex_size,
                    palette.background,
                    &self.sdf_atlas,
                );
            }
            if has_post {
                sdf.record_runs_into_pass(
                    recorder,
                    sdf.viewport_bg(),
                    &self.sdf_batches.post_runs,
                    &self.sdf_atlas,
                    &image_bgs,
                    layer_bg,
                );
            }
            recorder.end_render_pass();
            return Ok(encoded.ops_encoded);
        }

        if has_pre {
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            sdf.encode_runs(
                recorder,
                target_view_id,
                opacity_class,
                Some(bg_clear),
                &self.sdf_batches.pre_runs,
                &self.sdf_atlas,
                &image_bgs,
                layer_bg,
            );
        }
        let native = self.native_vector.as_mut().expect("native vector ready");
        native.execute_layered_plan(
            recorder,
            target_view_id,
            target_tex_size,
            opacity_class,
            (!has_pre).then_some(bg_clear),
            palette.background,
            device_max,
            sprite_pipe,
            &mut self.sdf_atlas,
            &mut self.images,
            &external_textures,
            atlas_bgl,
        );
        if has_post {
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            sdf.encode_runs(
                recorder,
                target_view_id,
                opacity_class,
                None,
                &self.sdf_batches.post_runs,
                &self.sdf_atlas,
                &image_bgs,
                layer_bg,
            );
        }
        Ok(encoded.ops_encoded)
    }
}

fn collect_external_filter_textures(
    resolved_filters: &HashMap<u32, crate::paint::ResolvedFilterSlot>,
) -> HashMap<u64, (TextureViewId, (u32, u32))> {
    let mut map = HashMap::with_capacity(resolved_filters.len());
    for slot in resolved_filters.values() {
        map.entry(slot.texture_id)
            .or_insert((slot.view_id, slot.atlas_size));
    }
    map
}

#[cfg(test)]
#[path = "native_paint_sink_tests.rs"]
mod tests;
