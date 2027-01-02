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

use super::PlatformDevice;
use super::clip_chain::DummyClipChainBuffer;
use super::clip_mask::{
    ClipMaskPool, ClipMaskSlot, VIEWPORT_UNIFORM_SIZE, ViewportClipParams,
    pack_viewport_uniform_full,
};
use super::isolation_layer::{
    IsolationLayerEngine, LayerCompositeDesc, compose_is_destructive_for_format,
};
use super::native_paint_sink::{NativeCmd, NativePaintPlan};
use super::sdf_atlas::SdfMaskAtlas;
use super::sdf_image::ImageTextureCache;
use super::sdf_pipeline::SPRITE_STRIDE;
use super::sparse_strips::{SparseStripPipelines, UploadedSparseStrips};
#[cfg(test)]
use crate::paint::PaintSink;
use crate::scene::EffectId;

/// 单遍内联路径预上传完成的 GPU 绑定句柄包（支持零 `scratch` 多裁剪矩形无状态重放）。
pub(super) struct PreparedInlineNative {
    uploaded: Option<UploadedSparseStrips>,
    sprite_vb: Option<(BufferId, u64)>,
    base_vp_bg: BindGroupId,
    base_vp_off: u32,
    sprite_vp_entries: Vec<(BindGroupId, u32)>,
    image_bgs: HashMap<u64, BindGroupId>,
}

/// 挂在 [`GpuRenderer`] 内的原生矢量、裁剪掩码与隔离混合层引擎（严格子先父后析构，单提交多次分派安全）。
pub(super) struct NativeVectorEngine {
    device: PlatformDevice,
    format: TextureFormat,
    vp_bgl: BindSlotLayoutId,
    image_bgl: BindSlotLayoutId,
    // 字段顺序严格子先父后：`iso`（其临时绑定组可引用 `clips.pages`）先于 `clips`
    // （其临时绑定组引用 `strips.alphas_sb`），`clips` 先于 `strips`。
    iso: IsolationLayerEngine,
    clips: ClipMaskPool,
    strips: SparseStripPipelines,
    dummy_clip_chain: DummyClipChainBuffer,
    // 同帧单调增量上传 `ViewportUniform` 与精灵实例缓冲，超容时延迟退役旧块至下帧初再释放。
    ubo_align: u64,
    vp_ubo_buffer: Option<BufferId>,
    vp_ubo_cap: u64,
    vp_ubo_staging: Vec<u8>,
    vp_ubo_uploaded_len: usize,
    ephemeral_vp_bgs: Vec<BindGroupId>,
    retired_buffers: Vec<BufferId>,
    sprite_vb: Option<BufferId>,
    sprite_vb_cap: u64,
    sprite_vb_cursor: u64,
    used_iso_this_frame: bool,
    used_clips_this_frame: bool,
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
        device: &PlatformDevice,
        format: TextureFormat,
        vp_bgl: BindSlotLayoutId,
        image_bgl: BindSlotLayoutId,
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
            image_bgl,
            iso: IsolationLayerEngine::new(device, format),
            clips: ClipMaskPool::new(device),
            strips: SparseStripPipelines::new(device, format, vp_bgl, image_bgl),
            dummy_clip_chain: DummyClipChainBuffer::new(device),
            ubo_align,
            vp_ubo_buffer: None,
            vp_ubo_cap: 0,
            vp_ubo_staging: Vec::with_capacity(1024),
            vp_ubo_uploaded_len: 0,
            ephemeral_vp_bgs: Vec::new(),
            retired_buffers: Vec::new(),
            sprite_vb: None,
            sprite_vb_cap: 0,
            sprite_vb_cursor: 0,
            used_iso_this_frame: false,
            used_clips_this_frame: false,
            plan: NativePaintPlan::default(),
        }
    }

    pub(super) const fn format(&self) -> TextureFormat {
        self.format
    }

    /// 帧初复位全部单调缓冲游标、销毁上帧临时绑定组与退役缓冲，并对上帧未命中的隔离/裁剪池推进空闲回收。
    pub(super) fn begin_frame(&mut self) {
        self.clear_ephemeral_vp_bgs();
        self.vp_ubo_staging.clear();
        self.vp_ubo_uploaded_len = 0;
        self.sprite_vb_cursor = 0;
        if self.used_iso_this_frame {
            self.iso.begin_frame();
        } else {
            self.iso.note_idle_frame();
        }
        if self.used_clips_this_frame {
            self.clips.begin_frame();
        } else {
            self.clips.note_idle_frame();
        }
        self.strips.begin_frame();
        self.used_iso_this_frame = false;
        self.used_clips_this_frame = false;
    }

    /// 统一销毁本引擎及其子模块上帧留存的全部临时绑定组与退役缓冲，确保父视图/父缓冲重建或销毁前无悬空引用。
    pub(super) fn clear_frame_ephemeral_bgs(&mut self) {
        self.clear_ephemeral_vp_bgs();
        self.iso.clear_ephemeral_bgs();
        self.clips.clear_ephemeral_bgs();
    }

    pub(super) fn note_idle_frame(&mut self) {
        self.used_iso_this_frame = false;
        self.used_clips_this_frame = false;
        self.begin_frame();
    }

    fn clear_ephemeral_vp_bgs(&mut self) {
        for bg in self.ephemeral_vp_bgs.drain(..) {
            self.device.destroy_bind_group(bg);
        }
        for buf in self.retired_buffers.drain(..) {
            self.device.destroy_buffer(buf);
        }
    }

    fn reserve_vp_ubo_budget(&mut self, add_vp_ops: usize) {
        let cur = (self.vp_ubo_staging.len() as u64).next_multiple_of(self.ubo_align);
        let add_bytes = ((add_vp_ops.max(1) as u64) * self.ubo_align).max(self.ubo_align);
        if self.vp_ubo_buffer.is_none() || cur.saturating_add(add_bytes) > self.vp_ubo_cap {
            self.flush_vp_ubo_delta();
            if let Some(old) = self.vp_ubo_buffer.take() {
                self.retired_buffers.push(old);
            }
            let new_cap = add_bytes
                .max(self.vp_ubo_cap.saturating_mul(2))
                .next_power_of_two();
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
            self.vp_ubo_staging.clear();
            self.vp_ubo_uploaded_len = 0;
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
            self.format,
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
                    BindSlotEntry {
                        binding: 2,
                        resource: BindSlotResource::Buffer {
                            buffer: self.dummy_clip_chain.buffer(),
                            offset: 0,
                            size: None,
                        },
                    },
                ],
            })
            .expect("native vector vp bg");
        self.ephemeral_vp_bgs.push(bg);
        bg
    }

    fn flush_vp_ubo_delta(&mut self) {
        if self.vp_ubo_uploaded_len < self.vp_ubo_staging.len()
            && let Some(buf) = self.vp_ubo_buffer
        {
            debug_assert!((self.vp_ubo_staging.len() as u64) <= self.vp_ubo_cap);
            let slice = &self.vp_ubo_staging[self.vp_ubo_uploaded_len..];
            self.device
                .write_buffer(buf, self.vp_ubo_uploaded_len as u64, slice)
                .expect("native vector vp ubo upload");
            self.vp_ubo_uploaded_len = self.vp_ubo_staging.len();
        }
    }

    fn upload_sprites(&mut self) -> Option<(BufferId, u64)> {
        if self.plan.sprite_bytes.is_empty() {
            return None;
        }
        let needed = self.plan.sprite_bytes.len() as u64;
        if self.sprite_vb.is_none()
            || self.sprite_vb_cursor.saturating_add(needed) > self.sprite_vb_cap
        {
            if let Some(old) = self.sprite_vb.take() {
                self.retired_buffers.push(old);
            }
            let new_cap = needed
                .max(self.sprite_vb_cap.saturating_mul(2))
                .next_power_of_two()
                .max(SPRITE_STRIDE * 32);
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
            self.sprite_vb_cursor = 0;
        }
        let vb = self.sprite_vb.expect("sprite vb ready");
        let offset = self.sprite_vb_cursor;
        self.device
            .write_buffer(vb, offset, &self.plan.sprite_bytes)
            .expect("native vector sprite upload");
        self.sprite_vb_cursor = self.sprite_vb_cursor.saturating_add(needed);
        Some((vb, offset))
    }

    /// 准备本批次图像画刷绑定组与裁剪槽存储数据、上传 `SparseStrips` 与 `R8Unorm` 裁剪图集，
    /// 预计算所有精灵视口动态偏移并返回可跨多裁剪矩形无状态重放的 GPU 句柄包。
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
            return None;
        }
        let (vp_ops, _, _) = self.plan.estimate_budgets();
        self.reserve_vp_ubo_budget(vp_ops + 2);

        if !self.plan.clip_planner.is_empty() {
            let slots: Vec<ClipMaskSlot> = self.plan.clip_planner.slots().to_vec();
            self.plan.strips.set_clip_slots(&slots);
        }
        let uploaded = self.strips.upload_batch(&self.plan.strips);
        if uploaded.is_some() {
            let _ = self.strips.ensure_main_pipeline();
            if !self.plan.referenced_images.is_empty() {
                let _ = self.strips.ensure_image_pipeline();
            }
        }
        let sprite_vb = self.upload_sprites();
        if !self.plan.sprites.is_empty() {
            atlas.flush_to_gpu(&self.device, atlas_bgl);
        }

        let mut image_bgs = HashMap::new();
        if !self.plan.referenced_images.is_empty() {
            let samplers = atlas.ensure_shared_samplers(&self.device);
            for &tex_id in &self.plan.referenced_images {
                if let Some(bg) =
                    images.prepare_single_bind_group(&self.device, self.image_bgl, samplers, tex_id)
                {
                    image_bgs.insert(tex_id, bg);
                } else if let Some(&(view_id, _)) = external_textures.get(&tex_id) {
                    let bg = self
                        .device
                        .create_bind_group(&BindGroupDescriptor {
                            label: Some("zenui native external filter image bg"),
                            layout: self.image_bgl,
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
                                BindSlotEntry {
                                    binding: 3,
                                    resource: BindSlotResource::Sampler(samplers.trilinear),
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
            self.used_clips_this_frame = true;
            let page_sizes = self.plan.clip_planner.page_atlas_sizes(max_tex_dim);
            self.clips.encode_atlas_pages(
                recorder,
                &page_sizes,
                up.strip_vb,
                up.alphas_sb,
                &self.plan.clip_draws,
            )
        } else {
            Vec::new()
        };

        let lut_bits = uploaded.map_or(self.strips.lut_width_bits(), |u| u.lut_width_bits);
        let base_vp_off = self.push_vp_entry(target_tex_size, clear_rgba, lut_bits, None);
        let base_vp_bg = self.create_vp_bg(self.clips.dummy_white_view());
        let page_vp_bgs: Vec<BindGroupId> = clip_page_views
            .iter()
            .map(|&v| self.create_vp_bg(v))
            .collect();

        // 预先将全部 `DrawSprites` 的视口/裁剪动态偏移打包上传，使 `record_inline_in_open_pass` 无状态且可跨多裁剪矩形重放。
        let mut sprite_vp_entries = Vec::new();
        let commands = std::mem::take(&mut self.plan.commands);
        for cmd in &commands {
            if let NativeCmd::DrawSprites { clip_slot, .. } = cmd {
                let entry = match clip_slot {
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
                sprite_vp_entries.push(entry);
            }
        }
        self.plan.commands = commands;
        self.flush_vp_ubo_delta();

        Some(PreparedInlineNative {
            uploaded,
            sprite_vb,
            base_vp_bg,
            base_vp_off,
            sprite_vp_entries,
            image_bgs,
        })
    }

    /// 在与 Tier-0 SDF 共享的已开启主 `RenderPass` 中内联录制无隔离层帧的全部 `SparseStrips` 与彩色精灵。
    pub(super) fn record_inline_in_open_pass(
        &mut self,
        recorder: &mut impl CommandRecorder,
        prepared: &PreparedInlineNative,
        sprite_pipeline: RenderPipelineId,
        atlas: &SdfMaskAtlas,
    ) {
        let uploaded = prepared.uploaded;
        let sprite_vb = prepared.sprite_vb;
        let base_vp_bg = prepared.base_vp_bg;
        let base_vp_off = prepared.base_vp_off;
        let image_bgs = &prepared.image_bgs;
        let mut sprite_idx = 0usize;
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
                    ..
                } => {
                    let (vp_bg, vp_off) = prepared.sprite_vp_entries[sprite_idx];
                    sprite_idx += 1;
                    if let Some((svb, svb_off)) = sprite_vb
                        && let Some(page_bg) = atlas.page_bind_group(*page_kind, *page)
                    {
                        recorder.set_pipeline(sprite_pipeline);
                        recorder.set_bind_slots(0, vp_bg, &[vp_off]);
                        recorder.set_bind_slots(1, page_bg, &[]);
                        recorder.set_vertex_buffer(0, svb, svb_off, None);
                        recorder.draw(0..4, range.clone());
                    }
                }
                NativeCmd::PushLayer(_) | NativeCmd::PopLayer(_) => {
                    debug_assert!(false, "inline path must not contain layers");
                }
            }
        }
        self.plan.commands = commands;
    }

    /// 单提交离屏/作用域分派统一入口：自动选择空清屏、无层内联单 Pass 或任意深度隔离层路径。
    #[cfg(feature = "effects")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn dispatch_plan_onto_target<R: CommandRecorder>(
        &mut self,
        recorder: &mut R,
        target_texture: Option<TextureId>,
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
        if self.plan.is_empty() {
            if let Some(c) = clear_target {
                let att = ColorAttachment {
                    view: target_view_id,
                    load_op: LoadOp::Clear(c),
                    store_op: StoreOp::Store,
                };
                recorder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("zenui native offscreen clear pass"),
                    color_attachments: &[att],
                    depth_stencil_attachment: None,
                    opacity_class: target_opacity_class,
                });
                recorder.end_render_pass();
            }
            return;
        }
        if self.plan.has_layers() {
            self.execute_layered_plan(
                recorder,
                target_texture,
                target_view_id,
                target_tex_size,
                target_opacity_class,
                clear_target,
                clear_rgba,
                None,
                max_tex_dim,
                sprite_pipeline,
                atlas,
                images,
                external_textures,
                atlas_bgl,
            );
        } else {
            let prepass = self.prepare_and_encode_inline_prepass(
                recorder,
                atlas,
                images,
                external_textures,
                atlas_bgl,
                target_tex_size,
                clear_rgba,
                max_tex_dim,
            );
            let load_op = match clear_target {
                Some(c) => LoadOp::Clear(c),
                None => LoadOp::Load,
            };
            let att = ColorAttachment {
                view: target_view_id,
                load_op,
                store_op: StoreOp::Store,
            };
            recorder.begin_render_pass(&RenderPassDescriptor {
                label: Some("zenui native offscreen inline pass"),
                color_attachments: &[att],
                depth_stencil_attachment: None,
                opacity_class: target_opacity_class,
            });
            if let Some(prepared) = prepass.as_ref() {
                self.record_inline_in_open_pass(recorder, prepared, sprite_pipeline, atlas);
            }
            recorder.end_render_pass();
        }
    }

    /// 执行含任意嵌套深度隔离/混合/模糊层的完整 [`NativePaintPlan`]（单命令录制器、零中帧提交）。
    ///
    /// - 若 `target_texture` 为 `Some(tex_id)`（持久目标或池化离屏表面），根层直接绑定目标纹理本身，
    ///   使根级 `mix-blend-mode` 可在 `LoadOp::Load` 延续段或零 `scratch` 局部帧中原位回读已有像素；
    /// - 若 `root_scissors` 为 `Some(rects)`，根层所有直接绘制与深度-1 `PopLayer` 合成严格限制在
    ///   各不相交脏矩形内，深度 ≥ 2 子层则在独立离屏池中完整光栅化（保留完整模糊输入源）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_layered_plan<R: CommandRecorder>(
        &mut self,
        recorder: &mut R,
        target_texture: Option<TextureId>,
        target_view_id: TextureViewId,
        target_tex_size: (u32, u32),
        target_opacity_class: TargetOpacityClass,
        clear_target: Option<ClearColor>,
        clear_rgba: [u8; 4],
        root_scissors: Option<&[[u32; 4]]>,
        max_tex_dim: u32,
        sprite_pipeline: RenderPipelineId,
        atlas: &mut SdfMaskAtlas,
        images: &mut ImageTextureCache,
        external_textures: &HashMap<u64, (TextureViewId, (u32, u32))>,
        atlas_bgl: BindSlotLayoutId,
    ) {
        let scissor_mult = root_scissors.map_or(1, |s| s.len().max(1));
        let (vp_ops, blend_ops, blur_passes) = self.plan.estimate_budgets();
        self.used_iso_this_frame = true;
        self.reserve_vp_ubo_budget(vp_ops.saturating_mul(scissor_mult) + 4);
        self.iso
            .reserve_budget(blend_ops.saturating_mul(scissor_mult) + 2, blur_passes);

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
                    images.prepare_single_bind_group(&self.device, self.image_bgl, samplers, tex_id)
                {
                    image_bgs.insert(tex_id, bg);
                } else if let Some(&(view_id, _)) = external_textures.get(&tex_id) {
                    let bg = self
                        .device
                        .create_bind_group(&BindGroupDescriptor {
                            label: Some("zenui native external filter image bg"),
                            layout: self.image_bgl,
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
                                BindSlotEntry {
                                    binding: 3,
                                    resource: BindSlotResource::Sampler(samplers.trilinear),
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
            self.used_clips_this_frame = true;
            let page_sizes = self.plan.clip_planner.page_atlas_sizes(max_tex_dim);
            self.clips.encode_atlas_pages(
                recorder,
                &page_sizes,
                up.strip_vb,
                up.alphas_sb,
                &self.plan.clip_draws,
            )
        } else {
            Vec::new()
        };

        let base_vp_bg = self.create_vp_bg(self.clips.dummy_white_view());
        let page_vp_bgs: Vec<BindGroupId> = clip_page_views
            .iter()
            .map(|&v| self.create_vp_bg(v))
            .collect();
        let lut_bits = uploaded.map_or(self.strips.lut_width_bits(), |u| u.lut_width_bits);

        let needs_root_offscreen =
            target_texture.is_none() && self.plan.needs_root_backdrop_readback(self.format);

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

        let single_root_scissor = root_scissors
            .filter(|s| s.len() == 1)
            .map(|s| RectU32::new(s[0][0], s[0][1], s[0][2], s[0][3]));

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
                texture: target_texture,
                view: target_view_id,
                tex_size: target_tex_size,
                content_size: (
                    u32::from(self.plan.root_width),
                    u32::from(self.plan.root_height),
                ),
                opacity_class: target_opacity_class,
                pending_clear: clear_target,
                scissor: single_root_scissor,
                layer_id: None,
            }
        };

        let multi_root_scissors = root_scissors.filter(|s| s.len() > 1 && !needs_root_offscreen);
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
        let mut cmd_idx = 0usize;

        while cmd_idx < commands.len() {
            // 根层多裁剪矩形局部帧：把连续的根层 `DrawStrips`/`DrawSprites` 合并进单次 `LoadOp::Load` Pass 并逐矩形重放。
            if stack.len() == 1
                && let Some(scissors) = multi_root_scissors
                && matches!(
                    commands[cmd_idx],
                    NativeCmd::DrawStrips { .. } | NativeCmd::DrawSprites { .. }
                )
            {
                close_pass(recorder, &mut pass_open);
                let run_start = cmd_idx;
                while cmd_idx < commands.len()
                    && matches!(
                        commands[cmd_idx],
                        NativeCmd::DrawStrips { .. } | NativeCmd::DrawSprites { .. }
                    )
                {
                    cmd_idx += 1;
                }
                let run_slice = &commands[run_start..cmd_idx];
                let top = stack.last_mut().expect("root target");
                let top_tex_size = top.tex_size;
                let root_vp_off = self.push_vp_entry(top_tex_size, clear_rgba, lut_bits, None);
                let mut sprite_vp_run = Vec::new();
                for c in run_slice {
                    if let NativeCmd::DrawSprites { clip_slot, .. } = c {
                        let pair = match clip_slot {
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
                            None => (base_vp_bg, root_vp_off),
                        };
                        sprite_vp_run.push(pair);
                    }
                }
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
                    label: Some("zenui native root scissored pass"),
                    color_attachments: &[att],
                    depth_stencil_attachment: None,
                    opacity_class: top.opacity_class,
                });
                for &[sx, sy, sw, sh] in scissors {
                    if sw == 0 || sh == 0 {
                        continue;
                    }
                    recorder.set_scissor_rect(RectU32::new(sx, sy, sw, sh));
                    let mut si = 0usize;
                    for c in run_slice {
                        match c {
                            NativeCmd::DrawStrips { range, image_tex } => {
                                if let Some(up) = uploaded {
                                    let img_bg =
                                        image_tex.and_then(|id| image_bgs.get(&id).copied());
                                    if image_tex.is_some() && img_bg.is_none() {
                                        continue;
                                    }
                                    self.strips.record_run_in_open_pass(
                                        recorder,
                                        up,
                                        base_vp_bg,
                                        root_vp_off,
                                        range.clone(),
                                        img_bg,
                                    );
                                }
                            }
                            NativeCmd::DrawSprites {
                                page_kind,
                                page,
                                range,
                                ..
                            } => {
                                let (vp_bg, vp_off) = sprite_vp_run[si];
                                si += 1;
                                if let Some((svb, svb_off)) = sprite_vb
                                    && let Some(page_bg) = atlas.page_bind_group(*page_kind, *page)
                                {
                                    recorder.set_pipeline(sprite_pipeline);
                                    recorder.set_bind_slots(0, vp_bg, &[vp_off]);
                                    recorder.set_bind_slots(1, page_bg, &[]);
                                    recorder.set_vertex_buffer(0, svb, svb_off, None);
                                    recorder.draw(0..4, range.clone());
                                }
                            }
                            NativeCmd::PushLayer(_) | NativeCmd::PopLayer(_) => {}
                        }
                    }
                }
                recorder.end_render_pass();
                continue;
            }

            let cmd = &commands[cmd_idx];
            cmd_idx += 1;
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
                    let Some((svb, svb_off)) = sprite_vb else {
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
                    recorder.set_vertex_buffer(0, svb, svb_off, None);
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

                    let parent_is_root = stack.len() == 1;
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

                    if parent_is_root && let Some(scissors) = multi_root_scissors {
                        for &[sx, sy, sw, sh] in scissors {
                            if sw == 0 || sh == 0 {
                                continue;
                            }
                            let r = [
                                dst_rect[0].max(sx),
                                dst_rect[1].max(sy),
                                dst_rect[2].min(sx.saturating_add(sw)),
                                dst_rect[3].min(sy.saturating_add(sh)),
                            ];
                            if r[0] < r[2] && r[1] < r[3] {
                                let comp = LayerCompositeDesc {
                                    parent_texture: parent.texture,
                                    parent_view: parent.view,
                                    parent_size: parent.tex_size,
                                    parent_opacity_class: parent.opacity_class,
                                    dst_rect: r,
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
                    } else {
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
                root_scissors,
                root.view,
                root.content_size,
            );
        }

        self.flush_vp_ubo_delta();
        self.iso.flush_staged_uniforms();
    }
}

pub(super) fn collect_external_textures(
    resolved_filters: &HashMap<u32, crate::paint::ResolvedFilterSlot>,
    resolved_backdrops: &HashMap<EffectId, crate::paint::ResolvedFilterSlot>,
) -> HashMap<u64, (TextureViewId, (u32, u32))> {
    let mut map = HashMap::with_capacity(resolved_filters.len() + resolved_backdrops.len());
    for slot in resolved_filters.values() {
        map.entry(slot.texture_id)
            .or_insert((slot.view_id, slot.atlas_size));
    }
    for slot in resolved_backdrops.values() {
        map.entry(slot.texture_id)
            .or_insert((slot.view_id, slot.atlas_size));
    }
    map
}

#[cfg(test)]
#[path = "native_paint_sink_tests.rs"]
mod tests;
