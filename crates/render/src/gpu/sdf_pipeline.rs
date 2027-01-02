//! 原生 GPU 实例化 SDF 渲染管线（`#![forbid(unsafe_code)]`）。
//!
//! 按需懒编译十二条独立极简实例化管线（零动态数组、零循环展开爆炸）：
//! - `quad_pipeline`：闭式四角独立圆角矩形、实线边框环与 2-stop sRGB 线性渐变；
//! - `affine_quad_pipeline`：仿射旋转/斜切/镜像圆角与超椭圆卡片（边框、渐变与共享 `ClipChain`）；
//! - `quad_dashed_pipeline`：虚线边框特化管线（仅当帧内存在虚线边框时按需编译，零启动编译开销）；
//! - `shadow_ring_pipeline`：闭式单调包含锐利内外阴影（Tailwind `ring-*` / 同心 spread / 矩形平移）；
//! - `shadow_blur_pipeline`：Spandrel 卷积分解四角圆角模糊外/内阴影（`96×96×32 R16Float` 3D LUT + 八分象限交换 `GL10` 及自动纯 `GL10` 回退）；
//! - `shadow_sharp_offset_pipeline`：偏移圆角锐利外/内阴影（自适应轴无数组求积，仅极罕见场景按需编译）；
//! - `sprite_pipeline`：多页格式分离 `MaskR8` / `ColorRgba8` 字形与仿射旋转图标精灵管线（最近邻/双线性双采样）；
//! - `lcd_text_pipeline`：双源混合 `LcdRgba8` 亚像素文本管线（静态门控仅在支持 `dual_source_blending` 且不透明主目标启用）；
//! - `slug_text_pipeline`：公有领域 `Slug` GPU 二次贝塞尔直接矢量文本管线（大字、旋转/斜切与动态可变字体）；
//! - `image_pipeline`：原生 2D 图像与外部 [`zenui_gpu::SurfaceLease`] 纹理管线（`object-fit` + 四角精确解析圆角裁剪）；
//! - `clear_pipeline`：全屏三角形无混合裁剪清屏管线，支撑零 `scratch` 纯 SDF 局部提交；
//! - `layer_blit_pipeline`：纯 SDF 隔离不透明度组离屏图层贴回管线。
//!
//! 所有实例顶点属性均通过 `to_le_bytes()` 显式打包，零 `unsafe`、零 `bytemuck`；
//! 单帧内 Pre-Vello、Post-Vello 与离屏不透明度阶段共享同一组可自动扩容的 GPU 实例缓冲，
//! 每帧最多一次 `queue.write_buffer` 上传，杜绝多阶段写入覆盖竞态。

use std::collections::HashMap;
use std::ops::Range;

use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BufferDescriptor, BufferId, BufferUsages, ClearColor, ColorAttachment,
    CommandRecorder, LoadOp, RectU32, RenderDevice, RenderPassDescriptor, RenderPipelineId,
    ShaderStageFlags, StaticBindLayoutDescriptor, StaticBindSlotEntry, StoreOp, TargetOpacityClass,
    TextureFormat, TextureViewId,
};

#[path = "sdf_pipeline_builders.rs"]
mod builders;

#[cfg(feature = "infinite-canvas")]
pub(super) use self::builders::create_quad_pipeline_with_depth;
use self::builders::{
    LAYER_BLIT_STRIDE, SHADOW_STRIDE, pack_layer_blit, pack_quad, pack_shadow,
    upload_instance_buffer,
};
pub(super) use self::builders::{
    QUAD_STRIDE, SPRITE_ATTRS, SPRITE_STRIDE, SdfPipelineBuildCtx, SdfPipelineKind,
    build_sdf_pipelines_batch, collect_missing_sdf_pipelines, create_clear_pipeline,
    linearize_srgb_rgb_in_place, pack_sprite, premul_clear_color_for_format, rgba_to_target_f32,
};

use super::PlatformDevice;
use super::atlas_pool::AtlasPageKind;
use super::clip_chain::CLIP_CHAIN_NODE_STRIDE;
use super::clip_mask::{
    DummyWhiteMask, VIEWPORT_UNIFORM_SIZE, create_viewport_bgl, pack_viewport_uniform_full,
};
use super::sdf_atlas::SdfMaskAtlas;
use super::sdf_image::{
    IMAGE_STRIDE, ImageInstance, create_image_bind_group_layout, create_image_pipeline,
    create_lcd_text_pipeline, create_sprite_pipeline, pack_image,
};
use super::sdf_quad_affine::{AFFINE_QUAD_STRIDE, AffineQuadInstance, pack_affine_quad};
use super::slug_text::{
    SLUG_STRIDE, SlugGlyphInstance, create_slug_bind_group_layout, pack_slug_instance,
};
#[cfg(feature = "shadows")]
use super::spandrel_lut::{SPANDREL_LUT_UV_DIM, SpandrelLutGpu};

/// 圆角矩形渲染管线分流类别（未出现虚线边框时永不编译虚线特化 PSO）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum QuadKind {
    /// 纯色、实线边框或 2-stop 线性渐变（`mode <= 2.5`）。
    Basic,
    /// 闭合环精确解析虚线边框（`mode > 2.5`）。
    Dashed,
}

/// 阴影渲染管线分流类别（覆盖外阴影与 `inset` 内阴影；同类型连续实例自动合批，未用到的类别永不编译 PSO）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShadowKind {
    /// 闭式单调包含锐利环（`C ⊆ S` / `S ⊆ C`）或无圆角矩形平移锐利阴影。
    Ring,
    /// Spandrel 卷积分解高斯模糊外/内阴影（`sigma > 1e-4`）。
    Blur,
    /// 偏移圆角锐利外/内阴影（非单调包含且存在圆角）。
    SharpOffset,
}

/// 单个实例化 SDF 椭圆/凸超椭圆圆角矩形 / 边框 / 线性渐变图元（144 B）。
#[derive(Clone, Copy, Debug)]
pub(super) struct QuadInstance {
    pub(super) bounds: [f32; 4],
    pub(super) clip_rect: [f32; 4],
    pub(super) radii: [f32; 4],
    pub(super) border_widths: [f32; 4],
    pub(super) bg_color: [f32; 4],
    pub(super) border_or_bg2: [f32; 4],
    pub(super) extra: [f32; 4],
    pub(super) radii_y: [f32; 4],
    /// `[clip_chain_start, clip_chain_count, pack_p(tl, tr), pack_p(br, bl)]`
    pub(super) shape_clip: [u32; 4],
}

/// 单个实例化 SDF 阴影图元（128 B 顶点数据 + 管线分流类别与内外阴影标识）。
#[derive(Clone, Copy, Debug)]
pub(super) struct ShadowInstance {
    pub(super) kind: ShadowKind,
    pub(super) is_inset: bool,
    pub(super) shadow_bounds: [f32; 4],
    pub(super) clip_rect: [f32; 4],
    pub(super) cutout_bounds: [f32; 4],
    pub(super) cutout_radii: [f32; 4],
    pub(super) color: [f32; 4],
    /// `[sigma, pad_px, flags, 0.0]`（Ring: `flags > 0.5` 为无圆角矩形差；Blur: `flags > 0.5` 为 `inset` 内阴影）。
    pub(super) params: [f32; 4],
    /// 四角独立圆形阴影半径 `[tl, tr, br, bl]`。
    pub(super) shadow_radii: [f32; 4],
    /// `[clip_chain_start, clip_chain_count, 0, 0]`
    pub(super) clip_chain: [u32; 4],
}

/// 单个实例化多页图集字形或仿射旋转图标精灵图元（96 B 顶点数据 + 所属图集页索引）。
#[derive(Clone, Copy, Debug)]
pub(super) struct SpriteInstance {
    /// 所属图集池格式分类（`MaskR8` / `ColorRgba8`）。
    pub(super) page_kind: AtlasPageKind,
    /// 所属多页图集页索引。
    pub(super) page: u16,
    /// `[origin_x, origin_y, axis_x.x, axis_x.y]`（物理像素）。
    pub(super) origin_axis_x: [f32; 4],
    /// `[axis_y.x, axis_y.y, use_linear (> 0.5 双线性), mode (R8=0 / ColorRgba8=1 / LcdRgba8: 3-bit mode_bits: bit 0=BGR, bit 1=FP16, bit 2=contrast)]`。
    pub(super) axis_y_flags: [f32; 4],
    /// `[u0, v0, u1, v1]`（1024×1024 图集归一化 UV）。
    pub(super) uv_rect: [f32; 4],
    /// 物理像素裁剪盒 `[x0, y0, x1, y1]`。
    pub(super) clip_rect: [f32; 4],
    /// 直通 RGBA 颜色 `[0..1]`（`ColorRgba8` 模式仅用 `.a` 作不透明度因子）。
    pub(super) color: [f32; 4],
    /// `[clip_chain_start, clip_chain_count, 0, 0]`
    pub(super) clip_chain: [u32; 4],
}

/// 单个纯 SDF 隔离不透明度组离屏贴回图元（64 B）。
#[derive(Clone, Copy, Debug)]
pub(super) struct LayerBlitInstance {
    pub(super) dst_rect: [f32; 4],
    pub(super) uv_rect: [f32; 4],
    pub(super) clip_rect: [f32; 4],
    pub(super) params: [f32; 4],
}

/// 单个 SDF 阶段内的保序合批绘制段（保持阴影、矩形、图像、精灵与不透明度贴回之间的精确 Z-order）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SdfDrawRun {
    Quads {
        kind: QuadKind,
        range: Range<u32>,
    },
    AffineQuads(Range<u32>),
    Shadows {
        kind: ShadowKind,
        range: Range<u32>,
    },
    Sprites {
        page_kind: AtlasPageKind,
        page: u16,
        range: Range<u32>,
    },
    Images {
        texture_id: u64,
        range: Range<u32>,
    },
    SlugTexts(Range<u32>),
    LayerBlits(Range<u32>),
}

/// 指示实例推送目标阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SdfPassTarget {
    Pre,
    Post,
    Opacity,
}

/// 一帧内 Pre-Vello、Post-Vello 与离屏不透明度三个阶段共用的实例字节暂存缓冲与绘制段清单。
#[derive(Default)]
pub(super) struct SdfBatchBuffers {
    quad_bytes: Vec<u8>,
    pub(super) quad_instances: Vec<QuadInstance>,
    affine_quad_bytes: Vec<u8>,
    shadow_bytes: Vec<u8>,
    sprite_bytes: Vec<u8>,
    image_bytes: Vec<u8>,
    slug_bytes: Vec<u8>,
    layer_blit_bytes: Vec<u8>,
    pub(super) clip_chain_bytes: Vec<u8>,
    quad_count: u32,
    affine_quad_count: u32,
    shadow_count: u32,
    sprite_count: u32,
    image_count: u32,
    slug_count: u32,
    layer_blit_count: u32,
    pub(super) pre_runs: Vec<SdfDrawRun>,
    pub(super) post_runs: Vec<SdfDrawRun>,
    pub(super) opacity_runs: Vec<SdfDrawRun>,
}

impl SdfBatchBuffers {
    pub(super) fn clear(&mut self) {
        self.quad_bytes.clear();
        self.quad_instances.clear();
        self.affine_quad_bytes.clear();
        self.shadow_bytes.clear();
        self.sprite_bytes.clear();
        self.image_bytes.clear();
        self.slug_bytes.clear();
        self.layer_blit_bytes.clear();
        self.clip_chain_bytes.clear();
        self.quad_count = 0;
        self.affine_quad_count = 0;
        self.shadow_count = 0;
        self.sprite_count = 0;
        self.image_count = 0;
        self.slug_count = 0;
        self.layer_blit_count = 0;
        self.pre_runs.clear();
        self.post_runs.clear();
        self.opacity_runs.clear();
    }

    pub(super) fn has_pre(&self) -> bool {
        !self.pre_runs.is_empty()
    }

    pub(super) fn has_post(&self) -> bool {
        !self.post_runs.is_empty()
    }

    pub(super) fn has_opacity(&self) -> bool {
        !self.opacity_runs.is_empty()
    }

    fn runs_mut(&mut self, target: SdfPassTarget) -> &mut Vec<SdfDrawRun> {
        match target {
            SdfPassTarget::Pre => &mut self.pre_runs,
            SdfPassTarget::Post => &mut self.post_runs,
            SdfPassTarget::Opacity => &mut self.opacity_runs,
        }
    }

    pub(super) fn push_quad_to(&mut self, target: SdfPassTarget, inst: QuadInstance) {
        let idx = self.quad_count;
        self.quad_count += 1;
        self.quad_instances.push(inst);
        pack_quad(&mut self.quad_bytes, inst);
        let kind = if inst.extra[0] > 2.5 {
            QuadKind::Dashed
        } else {
            QuadKind::Basic
        };
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::Quads {
            kind: last_kind,
            range,
        }) = runs.last_mut()
            && *last_kind == kind
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Quads {
                kind,
                range: idx..(idx + 1),
            });
        }
    }

    pub(super) fn push_affine_quad_to(&mut self, target: SdfPassTarget, inst: AffineQuadInstance) {
        let idx = self.affine_quad_count;
        self.affine_quad_count += 1;
        pack_affine_quad(&mut self.affine_quad_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::AffineQuads(range)) = runs.last_mut()
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::AffineQuads(idx..(idx + 1)));
        }
    }

    pub(super) fn push_shadow_to(&mut self, target: SdfPassTarget, inst: ShadowInstance) {
        let idx = self.shadow_count;
        self.shadow_count += 1;
        pack_shadow(&mut self.shadow_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::Shadows { kind, range }) = runs.last_mut()
            && *kind == inst.kind
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Shadows {
                kind: inst.kind,
                range: idx..(idx + 1),
            });
        }
    }

    pub(super) fn push_sprite_to(&mut self, target: SdfPassTarget, inst: SpriteInstance) {
        let idx = self.sprite_count;
        self.sprite_count += 1;
        pack_sprite(&mut self.sprite_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::Sprites {
            page_kind,
            page,
            range,
        }) = runs.last_mut()
            && *page_kind == inst.page_kind
            && *page == inst.page
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Sprites {
                page_kind: inst.page_kind,
                page: inst.page,
                range: idx..(idx + 1),
            });
        }
    }

    pub(super) fn push_image_to(&mut self, target: SdfPassTarget, inst: ImageInstance) {
        let idx = self.image_count;
        self.image_count += 1;
        pack_image(&mut self.image_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::Images { texture_id, range }) = runs.last_mut()
            && *texture_id == inst.texture_id
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::Images {
                texture_id: inst.texture_id,
                range: idx..(idx + 1),
            });
        }
    }

    pub(super) fn push_slug_to(&mut self, target: SdfPassTarget, inst: SlugGlyphInstance) {
        let idx = self.slug_count;
        self.slug_count += 1;
        pack_slug_instance(&mut self.slug_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::SlugTexts(range)) = runs.last_mut()
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::SlugTexts(idx..(idx + 1)));
        }
    }

    pub(super) fn push_layer_blit_to(&mut self, target: SdfPassTarget, inst: LayerBlitInstance) {
        let idx = self.layer_blit_count;
        self.layer_blit_count += 1;
        pack_layer_blit(&mut self.layer_blit_bytes, inst);
        let runs = self.runs_mut(target);
        if let Some(SdfDrawRun::LayerBlits(range)) = runs.last_mut()
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            runs.push(SdfDrawRun::LayerBlits(idx..(idx + 1)));
        }
    }

    pub(super) const fn total_quads(&self) -> u32 {
        self.quad_count + self.affine_quad_count
    }

    pub(super) const fn total_shadows(&self) -> u32 {
        self.shadow_count
    }

    pub(super) const fn total_sprites(&self) -> u32 {
        self.sprite_count
    }

    pub(super) const fn total_images(&self) -> u32 {
        self.image_count
    }

    pub(super) const fn total_slugs(&self) -> u32 {
        self.slug_count
    }

    pub(super) const fn total_layer_blits(&self) -> u32 {
        self.layer_blit_count
    }

    pub(super) fn draw_run_count(&self) -> u32 {
        (self.pre_runs.len() + self.post_runs.len() + self.opacity_runs.len()) as u32
    }
}

/// 挂在 [`super::GpuRenderer`] 内的按需懒编译原生 GPU SDF 管线与持久化实例缓冲。
#[derive(Clone, Copy, Debug)]
pub(super) struct SdfInstanceBuffers {
    pub(super) quad: Option<BufferId>,
    pub(super) affine_quad: Option<BufferId>,
    pub(super) shadow: Option<BufferId>,
    pub(super) sprite: Option<BufferId>,
    pub(super) image: Option<BufferId>,
    pub(super) slug: Option<BufferId>,
    pub(super) layer_blit: Option<BufferId>,
}

pub(super) struct SdfPipelines {
    device: PlatformDevice,
    format: TextureFormat,
    vp_bgl: BindSlotLayoutId,
    atlas_bgl: BindSlotLayoutId,
    image_bgl: BindSlotLayoutId,
    slug_bgl: BindSlotLayoutId,
    layer_bgl: BindSlotLayoutId,
    #[cfg(feature = "shadows")]
    use_spandrel_lut: bool,
    #[cfg(feature = "shadows")]
    spandrel_bgl: Option<BindSlotLayoutId>,
    #[cfg(feature = "shadows")]
    spandrel_lut: Option<SpandrelLutGpu>,
    quad_pipeline: Option<RenderPipelineId>,
    quad_dashed_pipeline: Option<RenderPipelineId>,
    affine_quad_pipeline: Option<RenderPipelineId>,
    shadow_ring_pipeline: Option<RenderPipelineId>,
    shadow_blur_pipeline: Option<RenderPipelineId>,
    shadow_sharp_offset_pipeline: Option<RenderPipelineId>,
    sprite_pipeline: Option<RenderPipelineId>,
    lcd_text_pipeline: Option<RenderPipelineId>,
    lcd_text_failed: bool,
    slug_pipeline: Option<RenderPipelineId>,
    image_pipeline: Option<RenderPipelineId>,
    clear_pipeline: Option<RenderPipelineId>,
    layer_blit_pipeline: Option<RenderPipelineId>,
    viewport_buffer: BufferId,
    clip_chain_buffer: BufferId,
    clip_chain_capacity: u64,
    viewport_bg: BindGroupId,
    opacity_vp_offset: u32,
    last_vp_key: (u32, u32, [u8; 4]),
    last_opacity_size: (u32, u32),
    /// 持有 `viewport_bg` 绑定的 1×1 白色哑 `R8Unorm` 掩码，在 `SdfPipelines::drop` 销毁上述绑定组后自动释放。
    _dummy_clip_mask: DummyWhiteMask,
    quad_buffer: Option<BufferId>,
    quad_capacity: u64,
    affine_quad_buffer: Option<BufferId>,
    affine_quad_capacity: u64,
    shadow_buffer: Option<BufferId>,
    shadow_capacity: u64,
    sprite_buffer: Option<BufferId>,
    sprite_capacity: u64,
    image_buffer: Option<BufferId>,
    image_capacity: u64,
    slug_buffer: Option<BufferId>,
    slug_capacity: u64,
    layer_blit_buffer: Option<BufferId>,
    layer_blit_capacity: u64,
}

impl Drop for SdfPipelines {
    fn drop(&mut self) {
        for p in [
            self.quad_pipeline,
            self.quad_dashed_pipeline,
            self.affine_quad_pipeline,
            self.shadow_ring_pipeline,
            self.shadow_blur_pipeline,
            self.shadow_sharp_offset_pipeline,
            self.sprite_pipeline,
            self.lcd_text_pipeline,
            self.slug_pipeline,
            self.image_pipeline,
            self.clear_pipeline,
            self.layer_blit_pipeline,
        ]
        .into_iter()
        .flatten()
        {
            self.device.destroy_render_pipeline(p);
        }
        // 子资源（3D LUT 绑定组/采样器/视图/纹理）必须在父 `spandrel_bgl` 之前销毁。
        #[cfg(feature = "shadows")]
        {
            self.spandrel_lut = None;
        }
        self.device.destroy_bind_group(self.viewport_bg);
        self.device.destroy_buffer(self.viewport_buffer);
        self.device.destroy_buffer(self.clip_chain_buffer);
        for b in [
            self.quad_buffer,
            self.affine_quad_buffer,
            self.shadow_buffer,
            self.sprite_buffer,
            self.image_buffer,
            self.slug_buffer,
            self.layer_blit_buffer,
        ]
        .into_iter()
        .flatten()
        {
            self.device.destroy_buffer(b);
        }
        self.device.destroy_bind_slot_layout(self.vp_bgl);
        self.device.destroy_bind_slot_layout(self.atlas_bgl);
        self.device.destroy_bind_slot_layout(self.image_bgl);
        self.device.destroy_bind_slot_layout(self.slug_bgl);
        self.device.destroy_bind_slot_layout(self.layer_bgl);
        #[cfg(feature = "shadows")]
        if let Some(bgl) = self.spandrel_bgl {
            self.device.destroy_bind_slot_layout(bgl);
        }
    }
}

impl SdfPipelines {
    pub(super) fn new(device: &PlatformDevice, format: TextureFormat) -> Self {
        #[cfg(feature = "shadows")]
        let use_spandrel_lut = {
            let caps = device.capabilities();
            let supported = caps.r16_float_linear_filtering
                && caps.max_texture_dimension_3d >= SPANDREL_LUT_UV_DIM;
            #[cfg(all(target_os = "windows", not(feature = "shadow-blur-gl10")))]
            assert!(
                supported,
                "Windows D3D12 Tier-2 must support R16Float 3D linear filtering for Spandrel LUT; enable `shadow-blur-gl10` for pure GL10 fallback"
            );
            supported
        };
        #[cfg(not(feature = "shadows"))]
        let use_spandrel_lut = false;
        Self::new_with_spandrel_mode(device, format, use_spandrel_lut)
    }

    pub(super) fn new_with_spandrel_mode(
        device: &PlatformDevice,
        format: TextureFormat,
        #[allow(unused_variables)] use_spandrel_lut: bool,
    ) -> Self {
        let vp_bgl = create_viewport_bgl(device);
        let dummy_clip_mask = DummyWhiteMask::new(device);
        let atlas_bgl = SdfMaskAtlas::create_bind_group_layout(device);
        let image_bgl = create_image_bind_group_layout(device);
        let slug_bgl = create_slug_bind_group_layout(device);
        let layer_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui sdf layer blit bgl"),
                entries: &[
                    StaticBindSlotEntry {
                        binding: 0,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture2d { filterable: true },
                    },
                    StaticBindSlotEntry {
                        binding: 1,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Sampler,
                    },
                ],
            })
            .expect("sdf layer blit bgl");
        let dummy_mask_view = dummy_clip_mask.view();
        let ubo_align = u64::from(
            device
                .capabilities()
                .min_uniform_buffer_offset_alignment
                .max(256),
        );
        let opacity_vp_offset = ubo_align as u32;
        let viewport_buffer = device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui sdf viewport dynamic ubo"),
                size: ubo_align.saturating_mul(2),
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("sdf viewport buffer");
        let clip_chain_capacity = CLIP_CHAIN_NODE_STRIDE * 64;
        let clip_chain_buffer = device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui sdf clip chain storage"),
                size: clip_chain_capacity,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            })
            .expect("sdf clip chain buffer");
        device
            .write_buffer(
                clip_chain_buffer,
                0,
                &[0_u8; CLIP_CHAIN_NODE_STRIDE as usize],
            )
            .expect("sdf clip chain init");
        let viewport_bg = Self::build_viewport_bg(
            device,
            vp_bgl,
            viewport_buffer,
            dummy_mask_view,
            clip_chain_buffer,
        );

        Self {
            device: device.clone(),
            format,
            vp_bgl,
            atlas_bgl,
            image_bgl,
            slug_bgl,
            layer_bgl,
            #[cfg(feature = "shadows")]
            use_spandrel_lut,
            #[cfg(feature = "shadows")]
            spandrel_bgl: None,
            #[cfg(feature = "shadows")]
            spandrel_lut: None,
            quad_pipeline: None,
            quad_dashed_pipeline: None,
            affine_quad_pipeline: None,
            shadow_ring_pipeline: None,
            shadow_blur_pipeline: None,
            shadow_sharp_offset_pipeline: None,
            sprite_pipeline: None,
            lcd_text_pipeline: None,
            lcd_text_failed: false,
            slug_pipeline: None,
            image_pipeline: None,
            clear_pipeline: None,
            layer_blit_pipeline: None,
            viewport_buffer,
            clip_chain_buffer,
            clip_chain_capacity,
            viewport_bg,
            opacity_vp_offset,
            last_vp_key: (0, 0, [0; 4]),
            last_opacity_size: (0, 0),
            _dummy_clip_mask: dummy_clip_mask,
            quad_buffer: None,
            quad_capacity: 0,
            affine_quad_buffer: None,
            affine_quad_capacity: 0,
            shadow_buffer: None,
            shadow_capacity: 0,
            sprite_buffer: None,
            sprite_capacity: 0,
            image_buffer: None,
            image_capacity: 0,
            slug_buffer: None,
            slug_capacity: 0,
            layer_blit_buffer: None,
            layer_blit_capacity: 0,
        }
    }

    fn build_viewport_bg(
        device: &impl RenderDevice,
        vp_bgl: BindSlotLayoutId,
        viewport_buffer: BufferId,
        dummy_mask_view: TextureViewId,
        clip_chain_buffer: BufferId,
    ) -> BindGroupId {
        device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui sdf viewport bg"),
                layout: vp_bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer: viewport_buffer,
                            offset: 0,
                            size: Some(VIEWPORT_UNIFORM_SIZE),
                        },
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::TextureView(dummy_mask_view),
                    },
                    BindSlotEntry {
                        binding: 2,
                        resource: BindSlotResource::Buffer {
                            buffer: clip_chain_buffer,
                            offset: 0,
                            size: None,
                        },
                    },
                ],
            })
            .expect("sdf viewport bg")
    }

    pub(super) const fn format(&self) -> TextureFormat {
        self.format
    }

    pub(super) const fn viewport_bg(&self) -> BindGroupId {
        self.viewport_bg
    }

    pub(super) const fn viewport_bg_layout(&self) -> BindSlotLayoutId {
        self.vp_bgl
    }

    pub(super) fn ensure_sprite_pipeline(&mut self) -> RenderPipelineId {
        *self.sprite_pipeline.get_or_insert_with(|| {
            create_sprite_pipeline(
                &self.device,
                self.vp_bgl,
                self.atlas_bgl,
                self.format,
                &SPRITE_ATTRS,
                SPRITE_STRIDE,
            )
        })
    }

    pub(super) const fn atlas_bgl(&self) -> BindSlotLayoutId {
        self.atlas_bgl
    }

    pub(super) const fn image_bgl(&self) -> BindSlotLayoutId {
        self.image_bgl
    }

    pub(super) const fn slug_bgl(&self) -> BindSlotLayoutId {
        self.slug_bgl
    }

    pub(super) const fn layer_bgl(&self) -> BindSlotLayoutId {
        self.layer_bgl
    }

    #[cfg(feature = "shadows")]
    pub(super) fn ensure_spandrel_lut(&mut self) -> Option<BindSlotLayoutId> {
        let bgl = self.use_spandrel_lut.then(|| {
            *self
                .spandrel_bgl
                .get_or_insert_with(|| SpandrelLutGpu::create_bind_group_layout(&self.device))
        })?;
        self.spandrel_lut
            .get_or_insert_with(|| SpandrelLutGpu::new(&self.device, bgl));
        Some(bgl)
    }

    #[cfg(not(feature = "shadows"))]
    pub(super) fn ensure_spandrel_lut(&mut self) -> Option<BindSlotLayoutId> {
        None
    }

    #[cfg(feature = "shadows")]
    pub(super) fn spandrel_lut_bg(&self) -> Option<BindGroupId> {
        self.spandrel_lut.as_ref().map(|lut| lut.bind_group())
    }

    #[cfg(not(feature = "shadows"))]
    pub(super) fn spandrel_lut_bg(&self) -> Option<BindGroupId> {
        None
    }

    #[cfg(all(test, windows, feature = "shadows", not(feature = "shadow-blur-gl10")))]
    pub(super) const fn use_spandrel_lut(&self) -> bool {
        self.use_spandrel_lut
    }

    pub(super) const fn clip_chain_buffer(&self) -> BufferId {
        self.clip_chain_buffer
    }

    pub(super) const fn dummy_clip_mask_view(&self) -> TextureViewId {
        self._dummy_clip_mask.view()
    }

    pub(super) const fn instance_buffers(&self) -> SdfInstanceBuffers {
        SdfInstanceBuffers {
            quad: self.quad_buffer,
            affine_quad: self.affine_quad_buffer,
            shadow: self.shadow_buffer,
            sprite: self.sprite_buffer,
            image: self.image_buffer,
            slug: self.slug_buffer,
            layer_blit: self.layer_blit_buffer,
        }
    }

    pub(super) fn ensure_image_pipeline(&mut self) -> RenderPipelineId {
        *self.image_pipeline.get_or_insert_with(|| {
            create_image_pipeline(&self.device, self.vp_bgl, self.image_bgl, self.format)
        })
    }

    pub(super) fn upload_viewport_for_size(
        &mut self,
        target_tex_size: (u32, u32),
        clear_rgba: [u8; 4],
    ) {
        let tw = target_tex_size.0.max(1);
        let th = target_tex_size.1.max(1);
        let vp_key = (tw, th, clear_rgba);
        if self.last_vp_key != vp_key {
            let vp_bytes =
                pack_viewport_uniform_full(tw, th, clear_rgba, [0.0, 0.0], 0, None, self.format);
            self.device
                .write_buffer(self.viewport_buffer, 0, &vp_bytes)
                .expect("sdf viewport upload");
            self.last_vp_key = vp_key;
        }
    }

    /// 为外部 `SurfaceLease` 合成上传视口 Uniform：`Bgra8UnormSrgb` 目标按线性输出标记，
    /// 避免硬件 sRGB 渲染目标与 `sdf_image.wgsl` 叠加二次伽马编码。
    pub(super) fn upload_viewport_for_external_surface(&mut self, target_tex_size: (u32, u32)) {
        if self.format.is_srgb() {
            let tw = target_tex_size.0.max(1);
            let th = target_tex_size.1.max(1);
            let vp_bytes = pack_viewport_uniform_full(
                tw,
                th,
                [0, 0, 0, 0],
                [0.0, 0.0],
                0,
                None,
                TextureFormat::Rgba16Float,
            );
            self.device
                .write_buffer(self.viewport_buffer, 0, &vp_bytes)
                .expect("sdf ext viewport upload");
            self.last_vp_key = (0, 0, [0; 4]);
        } else {
            self.upload_viewport_for_size(target_tex_size, [0, 0, 0, 0]);
        }
    }

    fn ensure_pipelines_for_runs<'a>(&mut self, runs: impl IntoIterator<Item = &'a SdfDrawRun>) {
        let (missing, need_spandrel_lut, _) =
            collect_missing_sdf_pipelines(runs, |kind| match kind {
                SdfPipelineKind::QuadBasic => self.quad_pipeline.is_some(),
                SdfPipelineKind::QuadDashed => self.quad_dashed_pipeline.is_some(),
                SdfPipelineKind::AffineQuad => self.affine_quad_pipeline.is_some(),
                SdfPipelineKind::ShadowRing => self.shadow_ring_pipeline.is_some(),
                SdfPipelineKind::ShadowBlur => self.shadow_blur_pipeline.is_some(),
                SdfPipelineKind::ShadowSharpOffset => self.shadow_sharp_offset_pipeline.is_some(),
                SdfPipelineKind::Sprite => self.sprite_pipeline.is_some(),
                SdfPipelineKind::LcdText => {
                    self.lcd_text_pipeline.is_some() || self.lcd_text_failed
                }
                SdfPipelineKind::Image => self.image_pipeline.is_some(),
                SdfPipelineKind::Slug => self.slug_pipeline.is_some(),
                SdfPipelineKind::LayerBlit => self.layer_blit_pipeline.is_some(),
            });
        let spandrel_bgl = need_spandrel_lut
            .then(|| self.ensure_spandrel_lut())
            .flatten();
        if missing.is_empty() {
            return;
        }
        let ctx = SdfPipelineBuildCtx {
            vp_bgl: self.vp_bgl,
            atlas_bgl: self.atlas_bgl,
            image_bgl: self.image_bgl,
            slug_bgl: self.slug_bgl,
            layer_bgl: self.layer_bgl,
            spandrel_bgl,
            format: self.format,
            depth_stencil: None,
        };
        for (kind, pipeline) in build_sdf_pipelines_batch(&self.device, &ctx, &missing) {
            match kind {
                SdfPipelineKind::QuadBasic => self.quad_pipeline = pipeline,
                SdfPipelineKind::QuadDashed => self.quad_dashed_pipeline = pipeline,
                SdfPipelineKind::AffineQuad => self.affine_quad_pipeline = pipeline,
                SdfPipelineKind::ShadowRing => self.shadow_ring_pipeline = pipeline,
                SdfPipelineKind::ShadowBlur => self.shadow_blur_pipeline = pipeline,
                SdfPipelineKind::ShadowSharpOffset => self.shadow_sharp_offset_pipeline = pipeline,
                SdfPipelineKind::Sprite => self.sprite_pipeline = pipeline,
                SdfPipelineKind::LcdText => match pipeline {
                    Some(p) => self.lcd_text_pipeline = Some(p),
                    None => self.lcd_text_failed = true,
                },
                SdfPipelineKind::Image => self.image_pipeline = pipeline,
                SdfPipelineKind::Slug => self.slug_pipeline = pipeline,
                SdfPipelineKind::LayerBlit => self.layer_blit_pipeline = pipeline,
            }
        }
    }

    /// 惰性探测并缓存双源混合 LCD 文本管线是否可用；创建失败时永久记录并回退 `MaskR8`，避免每帧重编或静默丢字。
    pub(super) fn probe_lcd_text_pipeline(&mut self) -> bool {
        if self.lcd_text_pipeline.is_some() {
            return true;
        }
        if self.lcd_text_failed {
            return false;
        }
        match create_lcd_text_pipeline(
            &self.device,
            self.vp_bgl,
            self.atlas_bgl,
            self.format,
            &builders::SPRITE_ATTRS,
            builders::SPRITE_STRIDE,
        ) {
            Some(p) => {
                self.lcd_text_pipeline = Some(p);
                true
            }
            None => {
                self.lcd_text_failed = true;
                false
            }
        }
    }

    pub(super) fn ensure_clear_pipeline(&mut self) {
        if self.clear_pipeline.is_none() {
            self.clear_pipeline = Some(create_clear_pipeline(
                &self.device,
                self.vp_bgl,
                self.format,
            ));
        }
    }

    /// 按需编译本帧实际命中的管线并一次性上传全部 Pre/Post/Opacity 实例与视口 Uniform（稳态零缓冲重建）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn upload_frame(
        &mut self,
        target_tex_size: (u32, u32),
        clear_rgba: [u8; 4],
        opacity_tex_size: Option<(u32, u32)>,
        need_scissor_clear: bool,
        batches: &SdfBatchBuffers,
    ) {
        // 跨 Pre/Post/Opacity 三阶段合并去重缺失管线，使首帧仅触发一次并发 `std::thread::scope` 批量编译。
        self.ensure_pipelines_for_runs(
            batches
                .pre_runs
                .iter()
                .chain(&batches.post_runs)
                .chain(&batches.opacity_runs),
        );
        if need_scissor_clear {
            self.ensure_clear_pipeline();
        }

        self.upload_viewport_for_size(target_tex_size, clear_rgba);

        if let Some((ow, oh)) = opacity_tex_size {
            let ow = ow.max(1);
            let oh = oh.max(1);
            if self.last_opacity_size != (ow, oh) {
                let vp_bytes = pack_viewport_uniform_full(
                    ow,
                    oh,
                    [0, 0, 0, 0],
                    [0.0, 0.0],
                    0,
                    None,
                    self.format,
                );
                self.device
                    .write_buffer(
                        self.viewport_buffer,
                        u64::from(self.opacity_vp_offset),
                        &vp_bytes,
                    )
                    .expect("sdf opacity viewport upload");
                self.last_opacity_size = (ow, oh);
            }
        }

        if !batches.clip_chain_bytes.is_empty() {
            let needed = batches.clip_chain_bytes.len() as u64;
            if needed > self.clip_chain_capacity {
                let new_cap = needed.next_power_of_two().max(CLIP_CHAIN_NODE_STRIDE * 64);
                self.device.destroy_bind_group(self.viewport_bg);
                self.device.destroy_buffer(self.clip_chain_buffer);
                self.clip_chain_buffer = self
                    .device
                    .create_buffer(&BufferDescriptor {
                        label: Some("zenui sdf clip chain storage"),
                        size: new_cap,
                        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    })
                    .expect("sdf clip chain buffer");
                self.clip_chain_capacity = new_cap;
                self.viewport_bg = Self::build_viewport_bg(
                    &self.device,
                    self.vp_bgl,
                    self.viewport_buffer,
                    self._dummy_clip_mask.view(),
                    self.clip_chain_buffer,
                );
            }
            self.device
                .write_buffer(self.clip_chain_buffer, 0, &batches.clip_chain_bytes)
                .expect("sdf clip chain upload");
        }

        upload_instance_buffer(
            &self.device,
            &mut self.quad_buffer,
            &mut self.quad_capacity,
            &batches.quad_bytes,
            QUAD_STRIDE * 64,
            "zenui sdf quad instances",
        );
        upload_instance_buffer(
            &self.device,
            &mut self.affine_quad_buffer,
            &mut self.affine_quad_capacity,
            &batches.affine_quad_bytes,
            AFFINE_QUAD_STRIDE * 16,
            "zenui sdf affine quad instances",
        );
        upload_instance_buffer(
            &self.device,
            &mut self.shadow_buffer,
            &mut self.shadow_capacity,
            &batches.shadow_bytes,
            SHADOW_STRIDE * 32,
            "zenui sdf shadow instances",
        );
        upload_instance_buffer(
            &self.device,
            &mut self.sprite_buffer,
            &mut self.sprite_capacity,
            &batches.sprite_bytes,
            SPRITE_STRIDE * 128,
            "zenui sdf sprite instances",
        );
        upload_instance_buffer(
            &self.device,
            &mut self.image_buffer,
            &mut self.image_capacity,
            &batches.image_bytes,
            IMAGE_STRIDE * 16,
            "zenui sdf image instances",
        );
        upload_instance_buffer(
            &self.device,
            &mut self.slug_buffer,
            &mut self.slug_capacity,
            &batches.slug_bytes,
            SLUG_STRIDE * 32,
            "zenui sdf slug instances",
        );
        upload_instance_buffer(
            &self.device,
            &mut self.layer_blit_buffer,
            &mut self.layer_blit_capacity,
            &batches.layer_blit_bytes,
            LAYER_BLIT_STRIDE * 16,
            "zenui sdf layer blit instances",
        );
    }

    /// 录制纯 SDF 隔离不透明度组的离屏预渲染阶段（单次透明清屏 `RenderPass`）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_opacity_pass(
        &self,
        recorder: &mut impl CommandRecorder,
        opacity_view: TextureViewId,
        runs: &[SdfDrawRun],
        atlas: &SdfMaskAtlas,
        image_bgs: &HashMap<u64, BindGroupId>,
        slug_bg: Option<BindGroupId>,
    ) {
        if runs.is_empty() {
            return;
        }
        let att = ColorAttachment {
            view: opacity_view,
            load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui sdf opacity pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::AlphaBearing,
        });
        self.record_runs_into_pass(
            recorder,
            self.viewport_bg,
            self.opacity_vp_offset,
            runs,
            atlas,
            image_bgs,
            slug_bg,
            None,
        );
        recorder.end_render_pass();
    }

    /// 录制单阶段（Pre 或 Post）全部 SDF 绘制段进单个 `RenderPass`。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_runs(
        &self,
        recorder: &mut impl CommandRecorder,
        target_view: TextureViewId,
        opacity_class: TargetOpacityClass,
        clear_color: Option<ClearColor>,
        runs: &[SdfDrawRun],
        atlas: &SdfMaskAtlas,
        image_bgs: &HashMap<u64, BindGroupId>,
        slug_bg: Option<BindGroupId>,
        layer_bg: Option<BindGroupId>,
    ) {
        if runs.is_empty() && clear_color.is_none() {
            return;
        }
        let load_op = match clear_color {
            Some(c) => LoadOp::Clear(c),
            None => LoadOp::Load,
        };
        let att = ColorAttachment {
            view: target_view,
            load_op,
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui sdf pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class,
        });
        if !runs.is_empty() {
            self.record_runs_into_pass(
                recorder,
                self.viewport_bg,
                0,
                runs,
                atlas,
                image_bgs,
                slug_bg,
                layer_bg,
            );
        }
        recorder.end_render_pass();
    }

    /// 在已开启的裁剪 `RenderPass` 内无混合清屏当前硬件裁剪矩形（零 `scratch` 局部提交用）。
    pub(super) fn record_clear_in_open_pass(&self, recorder: &mut impl CommandRecorder) {
        let clear_pipe = self.clear_pipeline.expect("sdf clear pipeline ready");
        recorder.set_pipeline(clear_pipe);
        recorder.set_bind_slots(0, self.viewport_bg, &[0]);
        recorder.draw(0..3, 0..1);
    }

    /// 零 `scratch` 局部提交路径：在 `persistent` 纹理上通过单次 `LoadOp::Load` `RenderPass`
    /// 逐个不相交脏矩形执行硬件裁剪清屏 + SDF 重放，杜绝脏区外像素误写或二次混合。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_runs_scissored(
        &self,
        recorder: &mut impl CommandRecorder,
        target_view: TextureViewId,
        opacity_class: TargetOpacityClass,
        clear_rects: &[[u32; 4]],
        pre_runs: &[SdfDrawRun],
        post_runs: &[SdfDrawRun],
        atlas: &SdfMaskAtlas,
        image_bgs: &HashMap<u64, BindGroupId>,
        slug_bg: Option<BindGroupId>,
        layer_bg: Option<BindGroupId>,
    ) {
        if clear_rects.is_empty() {
            return;
        }
        let att = ColorAttachment {
            view: target_view,
            load_op: LoadOp::Load,
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui sdf scissored partial pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class,
        });
        for &[x, y, w, h] in clear_rects {
            if w == 0 || h == 0 {
                continue;
            }
            recorder.set_scissor_rect(RectU32::new(x, y, w, h));
            self.record_clear_in_open_pass(recorder);
            if !pre_runs.is_empty() {
                self.record_runs_into_pass(
                    recorder,
                    self.viewport_bg,
                    0,
                    pre_runs,
                    atlas,
                    image_bgs,
                    slug_bg,
                    layer_bg,
                );
            }
            if !post_runs.is_empty() {
                self.record_runs_into_pass(
                    recorder,
                    self.viewport_bg,
                    0,
                    post_runs,
                    atlas,
                    image_bgs,
                    slug_bg,
                    layer_bg,
                );
            }
        }
        recorder.end_render_pass();
    }

    /// 在不重新清屏的前提下对每个不相交脏矩形重放一段 SDF 绘制段（供含隔离层局部路径的 `Post-SDF` 阶段复用）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_runs_scissored_no_clear(
        &self,
        recorder: &mut impl CommandRecorder,
        target_view: TextureViewId,
        opacity_class: TargetOpacityClass,
        clear_rects: &[[u32; 4]],
        runs: &[SdfDrawRun],
        atlas: &SdfMaskAtlas,
        image_bgs: &HashMap<u64, BindGroupId>,
        slug_bg: Option<BindGroupId>,
        layer_bg: Option<BindGroupId>,
    ) {
        if clear_rects.is_empty() || runs.is_empty() {
            return;
        }
        let att = ColorAttachment {
            view: target_view,
            load_op: LoadOp::Load,
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui sdf scissored post pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class,
        });
        for &[x, y, w, h] in clear_rects {
            if w == 0 || h == 0 {
                continue;
            }
            recorder.set_scissor_rect(RectU32::new(x, y, w, h));
            self.record_runs_into_pass(
                recorder,
                self.viewport_bg,
                0,
                runs,
                atlas,
                image_bgs,
                slug_bg,
                layer_bg,
            );
        }
        recorder.end_render_pass();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_runs_into_pass(
        &self,
        recorder: &mut impl CommandRecorder,
        vp_bg: BindGroupId,
        vp_offset: u32,
        runs: &[SdfDrawRun],
        atlas: &SdfMaskAtlas,
        image_bgs: &HashMap<u64, BindGroupId>,
        slug_bg: Option<BindGroupId>,
        layer_bg: Option<BindGroupId>,
    ) {
        recorder.set_bind_slots(0, vp_bg, &[vp_offset]);
        // `0 = None, 1 = QuadBasic, 2 = Ring, 3 = Blur, 4 = SharpOffset, 5 = Sprite, 6 = LayerBlit, 7 = QuadDashed, 8 = Image, 9 = LcdText, 10 = SlugText, 11 = AffineQuad`
        let mut active_pipe = 0_u8;
        let mut active_vb = 0_u8;
        let mut active_bg1: Option<BindGroupId> = None;
        for run in runs {
            match run {
                SdfDrawRun::Quads { kind, range } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let (pipe_id, pipe) = match kind {
                        QuadKind::Basic => (1_u8, self.quad_pipeline.expect("quad pipeline ready")),
                        QuadKind::Dashed => (
                            7_u8,
                            self.quad_dashed_pipeline
                                .expect("quad dashed pipeline ready"),
                        ),
                    };
                    if active_pipe != pipe_id {
                        recorder.set_pipeline(pipe);
                        active_pipe = pipe_id;
                    }
                    if active_vb != 1 {
                        recorder.set_vertex_buffer(
                            0,
                            self.quad_buffer.expect("quad buffer ready"),
                            0,
                            None,
                        );
                        active_vb = 1;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::AffineQuads(range) => {
                    if range.start >= range.end {
                        continue;
                    }
                    if active_pipe != 11 {
                        recorder.set_pipeline(
                            self.affine_quad_pipeline
                                .expect("affine quad pipeline ready"),
                        );
                        active_pipe = 11;
                    }
                    if active_vb != 7 {
                        recorder.set_vertex_buffer(
                            0,
                            self.affine_quad_buffer.expect("affine quad buffer ready"),
                            0,
                            None,
                        );
                        active_vb = 7;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::Shadows { kind, range } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let (pipe_id, pipe) = match kind {
                        ShadowKind::Ring => (
                            2_u8,
                            self.shadow_ring_pipeline
                                .expect("shadow ring pipeline ready"),
                        ),
                        ShadowKind::Blur => (
                            3_u8,
                            self.shadow_blur_pipeline
                                .expect("shadow blur pipeline ready"),
                        ),
                        ShadowKind::SharpOffset => (
                            4_u8,
                            self.shadow_sharp_offset_pipeline
                                .expect("shadow sharp offset pipeline ready"),
                        ),
                    };
                    if active_pipe != pipe_id {
                        recorder.set_pipeline(pipe);
                        active_pipe = pipe_id;
                    }
                    #[cfg(feature = "shadows")]
                    if *kind == ShadowKind::Blur && self.use_spandrel_lut {
                        let bg = self
                            .spandrel_lut
                            .as_ref()
                            .expect("spandrel lut ready")
                            .bind_group();
                        if active_bg1 != Some(bg) {
                            recorder.set_bind_slots(1, bg, &[]);
                            active_bg1 = Some(bg);
                        }
                    }
                    if active_vb != 2 {
                        recorder.set_vertex_buffer(
                            0,
                            self.shadow_buffer.expect("shadow buffer ready"),
                            0,
                            None,
                        );
                        active_vb = 2;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::Sprites {
                    page_kind,
                    page,
                    range,
                } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let Some(bg) = atlas.page_bind_group(*page_kind, *page) else {
                        continue;
                    };
                    let (pipe_id, pipe) = if *page_kind == AtlasPageKind::LcdRgba8 {
                        let Some(p) = self.lcd_text_pipeline else {
                            continue;
                        };
                        (9_u8, p)
                    } else {
                        (5_u8, self.sprite_pipeline.expect("sprite pipeline ready"))
                    };
                    if active_pipe != pipe_id {
                        recorder.set_pipeline(pipe);
                        active_pipe = pipe_id;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 3 {
                        recorder.set_vertex_buffer(
                            0,
                            self.sprite_buffer.expect("sprite buffer ready"),
                            0,
                            None,
                        );
                        active_vb = 3;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::Images { texture_id, range } => {
                    if range.start >= range.end {
                        continue;
                    }
                    let Some(&bg) = image_bgs.get(texture_id) else {
                        continue;
                    };
                    if active_pipe != 8 {
                        recorder.set_pipeline(self.image_pipeline.expect("image pipeline ready"));
                        active_pipe = 8;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 5 {
                        recorder.set_vertex_buffer(
                            0,
                            self.image_buffer.expect("image buffer ready"),
                            0,
                            None,
                        );
                        active_vb = 5;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::SlugTexts(range) => {
                    if range.start >= range.end {
                        continue;
                    }
                    let Some(bg) = slug_bg else {
                        continue;
                    };
                    if active_pipe != 10 {
                        recorder.set_pipeline(self.slug_pipeline.expect("slug pipeline ready"));
                        active_pipe = 10;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 6 {
                        recorder.set_vertex_buffer(
                            0,
                            self.slug_buffer.expect("slug buffer ready"),
                            0,
                            None,
                        );
                        active_vb = 6;
                    }
                    recorder.draw(0..4, range.clone());
                }
                SdfDrawRun::LayerBlits(range) => {
                    if range.start >= range.end {
                        continue;
                    }
                    let Some(bg) = layer_bg else {
                        continue;
                    };
                    if active_pipe != 6 {
                        recorder.set_pipeline(
                            self.layer_blit_pipeline.expect("layer blit pipeline ready"),
                        );
                        active_pipe = 6;
                    }
                    if active_bg1 != Some(bg) {
                        recorder.set_bind_slots(1, bg, &[]);
                        active_bg1 = Some(bg);
                    }
                    if active_vb != 4 {
                        recorder.set_vertex_buffer(
                            0,
                            self.layer_blit_buffer.expect("layer blit buffer ready"),
                            0,
                            None,
                        );
                        active_vb = 4;
                    }
                    recorder.draw(0..4, range.clone());
                }
            }
        }
    }
}
