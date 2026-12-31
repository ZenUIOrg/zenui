//! 公有领域 `Slug` GPU 二次贝塞尔直接矢量文本管线与分带缓存（`#![forbid(unsafe_code)]`）。
//!
//! 依据 Eric Lengyel 于 2026-03-17 经 USPTO Form SB/43 奉献至公有领域的美国专利 US10373352
//! 水平/垂直分带二次贝塞尔解析绕数覆盖率算法洁净室实现：
//! - **字号/旋转/亚像素无关缓存**：曲线与水平/垂直加速分带均按归一化 `em` 坐标缓存一次，
//!   大字号（`> 64 ppem`）、任意角度旋转/斜切文本与连续可变字体动画实现零图集膨胀与零驱逐；
//! - **CFF/CFF2 三次贝塞尔有界自适应细分**：按精确一致误差界 `||p3 - 3*c2 + 3*c1 - p0|| / (12*sqrt(3))`
//!   经 De Casteljau 中点二分将 `.otf` 三次曲线降阶为二次曲线（最大递归深度 6），严控误差 `< 0.0005 em`；
//! - **240Hz 动态流控预算**：对可变字体连续坐标缓存未命中施加每帧字形/曲线硬上限，超限时优雅退化，
//!   并保证帧内永不失效已发射实例的缓冲偏移（超容量时延迟至下一帧 `begin_frame()` 重置并递增 `generation`）。

use std::cmp::Ordering;
use std::collections::HashMap;

use vello_common::kurbo::{BezPath, PathEl};
use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BlendMode, BufferDescriptor, BufferId, BufferUsages, ColorTargetState,
    ColorWrites, PrimitiveTopology, RenderDevice, RenderPipelineDescriptor, RenderPipelineId,
    ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, TextureFormat, VertexAttribute, VertexBufferLayout, VertexFormat,
    VertexStepMode,
};

use super::PlatformDevice;
use super::aot_shaders;
use super::clip_chain::{ClipChainArena, ClipChainNode, build_pruned_clip_chain};
use super::sdf_atlas::{GlyphSmoothingMode, SmallCoords};
use super::sdf_foreground::ForegroundPrim;
use super::sdf_pipeline::rgba_to_target_f32;
use super::sdf_planner::{intersect_rect4, union_rect4};
use super::{RenderPalette, resolve_color};
use crate::ColorGlyphFormat;
use crate::scene::{PaintElement, PaintVisuals, PositionedGlyph, ResolvedStyle, TextRun};
use crate::text::MAX_SYNTHETIC_OBLIQUE_DEG;

/// 轴对齐单色文本进入 `Slug` GPU 直接曲线渲染的物理字号阈值（`<= 64 ppem` 优先走 Path A 亚像素/提示图集）。
pub(super) const SLUG_PPEM_THRESHOLD: f32 = 64.0;
/// 可变字体（非空归一化轴坐标）在轴对齐状态下路由至 `Slug` 的最低物理字号阈值，避免高频动画刷爆图集。
pub(super) const SLUG_VARIABLE_FONT_MIN_PPEM: f32 = 24.0;
/// 单条 `Slug` 实例顶点属性步长（6 × `Float32x4` + 1 × `Uint32x4` = 112 B）。
pub(super) const SLUG_STRIDE: u64 = 112;

/// 轮廓提取内部坐标尺度：以 `1000.0` 单位提取再缩回 `1.0 em`，保证合成加粗扩张公差达 `0.0001 em`。
const SLUG_OUTLINE_UNITS: f32 = 1000.0;
const INV_SLUG_OUTLINE_UNITS: f64 = 1.0 / 1000.0;
/// 三次 -> 二次贝塞尔自适应细分一致误差上限（归一化 `em` 空间，`200 ppem` 下 `< 0.1 px`）。
const CUBIC_TO_QUAD_TOLERANCE_EM: f64 = 0.0005;
/// 单段三次贝塞尔最大二分深度（每段至多产出 64 条二次曲线，严格有界）。
const MAX_CUBIC_SUBDIV_DEPTH: u32 = 6;
/// 每个字形最大水平/垂直加速分带数。
const MAX_BANDS_PER_GLYPH: u32 = 16;
/// 240Hz 动态可变字体单帧新编译字形预算上限。
pub(super) const MAX_DYNAMIC_SLUG_GLYPHS_PER_FRAME: usize = 128;
/// 240Hz 动态可变字体单帧新上传曲线预算上限。
pub(super) const MAX_DYNAMIC_SLUG_CURVES_PER_FRAME: usize = 8_192;
/// 静态字体冷启动单帧新编译字形预算上限。
const MAX_STATIC_SLUG_GLYPHS_PER_FRAME: usize = 512;
/// 静态字体冷启动单帧新上传曲线预算上限。
const MAX_STATIC_SLUG_CURVES_PER_FRAME: usize = 32_768;
/// 跨帧常驻曲线缓冲软上限（约 8 MiB）；超限时在下一帧 `begin_frame()` 安全重置并递增 `generation`。
const MAX_CACHED_SLUG_CURVES: usize = 262_144;
/// 跨帧常驻分带索引字缓冲软上限（约 8 MiB）。
const MAX_CACHED_SLUG_BAND_WORDS: usize = 524_288;

const SLUG_ATTRS: [VertexAttribute; 7] = [
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 0,
        shader_location: 0,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 16,
        shader_location: 1,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 32,
        shader_location: 2,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 48,
        shader_location: 3,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 64,
        shader_location: 4,
    },
    VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 80,
        shader_location: 5,
    },
    VertexAttribute {
        format: VertexFormat::Uint32x4,
        offset: 96,
        shader_location: 6,
    },
];

/// 单条归一化 `em` 坐标（Y 向下）二次贝塞尔曲线。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SlugQuadCurve {
    pub(super) p0: [f32; 2],
    pub(super) p1: [f32; 2],
    pub(super) p2: [f32; 2],
}

/// 单个 `Slug` 字形实例（112 B，支持任意 2D 仿射变换与 1px 抗锯齿外扩四边形）。
#[derive(Clone, Copy, Debug)]
pub(super) struct SlugGlyphInstance {
    /// `[origin_x, origin_y, axis_x.x, axis_x.y]`（物理像素）。
    pub(super) origin_axis_x: [f32; 4],
    /// `[axis_y.x, axis_y.y, 0.0, 0.0]`（物理像素）。
    pub(super) axis_y_pad: [f32; 4],
    /// `[em_x0, em_y0, em_x1, em_y1]`（外扩四边形对应的归一化 `em` 边界）。
    pub(super) em_bounds: [f32; 4],
    /// 物理像素裁剪盒 `[cx0, cy0, cx1, cy1]`。
    pub(super) clip_rect: [f32; 4],
    /// 非预乘前景色 RGBA（支持常规 sRGB 与 FP16 扩展线性色域）。
    pub(super) color: [f32; 4],
    /// `[band_scale_x, band_scale_y, band_bias_x, band_bias_y]`。
    pub(super) band_xform: [f32; 4],
    /// `[band_table_base, band_count, flags, 0]`。
    pub(super) band_meta: [u32; 4],
}

/// 将 [`SlugGlyphInstance`] 以显式小端字节序打包至实例顶点缓冲（零 `unsafe`）。
pub(super) fn pack_slug_instance(out: &mut Vec<u8>, inst: SlugGlyphInstance) {
    for v in [
        inst.origin_axis_x,
        inst.axis_y_pad,
        inst.em_bounds,
        inst.clip_rect,
        inst.color,
        inst.band_xform,
    ] {
        for f in v {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
    for u in inst.band_meta {
        out.extend_from_slice(&u.to_le_bytes());
    }
}

/// 创建 `slug_text.wgsl` 的 `@group(1)` 布局（双只读存储缓冲：曲线 + 分带，零采样器）。
pub(super) fn create_slug_bind_group_layout(device: &impl RenderDevice) -> BindSlotLayoutId {
    device
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("zenui slug text storage bgl"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
                },
            ],
        })
        .expect("slug text bind slot layout")
}

/// 创建离线 AOT `slug_text` GPU 直接曲线渲染管线（与 Tier-0 SDF 共享 `@group(0)`）。
pub(super) fn create_slug_text_pipeline(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    slug_bgl: BindSlotLayoutId,
    format: TextureFormat,
) -> RenderPipelineId {
    create_slug_text_pipeline_with_depth(device, vp_bgl, slug_bgl, format, None)
}

pub(super) fn create_slug_text_pipeline_with_depth(
    device: &impl RenderDevice,
    vp_bgl: BindSlotLayoutId,
    slug_bgl: BindSlotLayoutId,
    format: TextureFormat,
    depth_stencil: Option<zenui_gpu::DepthStencilState>,
) -> RenderPipelineId {
    device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("zenui slug bezier text pipeline"),
            bind_slot_layouts: &[vp_bgl, slug_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("zenui slug bezier text shader"),
                source: ShaderSourcePayload::Aot(aot_shaders::SLUG_TEXT.payload()),
                vertex_entry: Some("vs_slug_text"),
                fragment_entry: Some("fs_slug_text"),
                compute_entry: None,
                sha256: Some(aot_shaders::SLUG_TEXT.artifact_sha256),
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: SLUG_STRIDE,
                step_mode: VertexStepMode::Instance,
                attributes: &SLUG_ATTRS,
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format,
                blend: BlendMode::PremultipliedSrcOver,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil,
        })
        .expect("slug text pipeline")
}

/// 已编译的单个 `Slug` 字形元数据（与字号、旋转角度、亚像素相位完全无关）。
#[derive(Clone, Copy, Debug)]
pub(super) struct SlugGlyphEntry {
    /// 紧致归一化 `em` 包围盒 `[min_x, min_y, max_x, max_y]`（Y 向下）。
    pub(super) em_bbox: [f32; 4],
    /// `[band_scale_x, band_scale_y, band_bias_x, band_bias_y]`。
    pub(super) band_xform: [f32; 4],
    /// 在 `slug_bands` 中的分带头起始 `vec4<u32>` 槽位索引。
    pub(super) band_table_base: u32,
    /// 水平/垂直分带数（`1..=16`）。
    pub(super) band_count: u32,
}

/// `Slug` 字形查找结果。
#[derive(Clone, Copy, Debug)]
pub(super) enum SlugLookup {
    /// 合法空白字符（无可见轮廓，无需发射实例）。
    Empty,
    /// 已就绪的 `Slug` 字形分带条目。
    Ready(SlugGlyphEntry),
    /// 字体缺少该字形轮廓，调用方应按契约补绘豆腐块并递增 `glyph_fallbacks`。
    NoOutline,
    /// 触发单帧动态流控预算上限或缓冲满载，调用方应优雅回退而不丢字。
    BudgetThrottled,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SlugGlyphKey {
    font_id: u64,
    font_index: u32,
    glyph_id: u32,
    skew_tan_bits: u32,
    embolden_em_bits: u32,
    coords: SmallCoords,
}

#[derive(Clone, Copy, Debug)]
enum CachedSlugSlot {
    Empty,
    NoOutline,
    Ready(SlugGlyphEntry),
}

/// 挂在 [`super::GpuRenderer`] 内的字号/旋转无关 `Slug` 二次贝塞尔曲线与分带缓存。
///
/// 析构顺序不变量：在 `GpuRenderer` 中必须声明在 `sdf_pipelines` 之前，确保其持有的
/// `BindGroupId` 严格先于 `SdfPipelines` 销毁 `slug_bgl`。
pub(super) struct SlugGlyphCache {
    device: Option<PlatformDevice>,
    curves_buf: Option<BufferId>,
    curves_cap: u64,
    bands_buf: Option<BufferId>,
    bands_cap: u64,
    bind_group: Option<BindGroupId>,
    /// 每条二次曲线占 2 个 `[f32; 4]`：`[p0.x, p0.y, p1.x, p1.y]` 与 `[p2.x, p2.y, 0.0, 0.0]`。
    curves_words: Vec<[f32; 4]>,
    /// 分带头 + 4-lane 打包降序曲线索引列表。
    bands_words: Vec<[u32; 4]>,
    uploaded_curves_words: usize,
    uploaded_bands_words: usize,
    cache: HashMap<SlugGlyphKey, CachedSlugSlot>,
    outline_scratch: BezPath,
    curves_scratch: Vec<SlugQuadCurve>,
    generation: u64,
    needs_reset_next_frame: bool,
    dynamic_glyphs_this_frame: usize,
    dynamic_curves_this_frame: usize,
    static_glyphs_this_frame: usize,
    static_curves_this_frame: usize,
    budget_throttles_total: u64,
}

impl Drop for SlugGlyphCache {
    fn drop(&mut self) {
        self.destroy_gpu_resources();
    }
}

impl SlugGlyphCache {
    pub(super) fn new() -> Self {
        Self {
            device: None,
            curves_buf: None,
            curves_cap: 0,
            bands_buf: None,
            bands_cap: 0,
            bind_group: None,
            curves_words: Vec::new(),
            bands_words: Vec::new(),
            uploaded_curves_words: 0,
            uploaded_bands_words: 0,
            cache: HashMap::new(),
            outline_scratch: BezPath::new(),
            curves_scratch: Vec::new(),
            generation: 1,
            needs_reset_next_frame: false,
            dynamic_glyphs_this_frame: 0,
            dynamic_curves_this_frame: 0,
            static_glyphs_this_frame: 0,
            static_curves_this_frame: 0,
            budget_throttles_total: 0,
        }
    }

    fn destroy_gpu_resources(&mut self) {
        if let Some(dev) = self.device.as_ref() {
            if let Some(bg) = self.bind_group.take() {
                dev.destroy_bind_group(bg);
            }
            if let Some(b) = self.curves_buf.take() {
                dev.destroy_buffer(b);
            }
            if let Some(b) = self.bands_buf.take() {
                dev.destroy_buffer(b);
            }
        }
        self.curves_cap = 0;
        self.bands_cap = 0;
        self.uploaded_curves_words = 0;
        self.uploaded_bands_words = 0;
    }

    /// 布局或目标格式重建前释放依赖旧 `slug_bgl` 的 GPU 绑定组与缓冲（保留 CPU 缓存，下帧惰性重传）。
    pub(super) fn clear_gpu_for_layout_change(&mut self) {
        self.destroy_gpu_resources();
        self.device = None;
    }

    /// 单帧入口：重置单帧流控计数；若上一帧触及常驻容量软上限，则在无在途实例前安全清空并递增 `generation`。
    pub(super) fn begin_frame(&mut self) {
        self.dynamic_glyphs_this_frame = 0;
        self.dynamic_curves_this_frame = 0;
        self.static_glyphs_this_frame = 0;
        self.static_curves_this_frame = 0;
        let curve_count = self.curves_words.len() / 2;
        if self.needs_reset_next_frame
            || curve_count >= MAX_CACHED_SLUG_CURVES
            || self.bands_words.len() >= MAX_CACHED_SLUG_BAND_WORDS
        {
            self.cache.clear();
            self.curves_words.clear();
            self.bands_words.clear();
            self.uploaded_curves_words = 0;
            self.uploaded_bands_words = 0;
            self.needs_reset_next_frame = false;
            self.generation = self.generation.saturating_add(1);
        }
    }

    /// 缓存代数（安全重置时递增），供增量规划缓存核验 `band_table_base` 有效性。
    #[inline]
    pub(super) const fn generation(&self) -> u64 {
        self.generation
    }

    /// 诊断统计：`(cached_glyphs, cached_curves, budget_throttles_total)`。
    #[inline]
    pub(super) fn stats(&self) -> (usize, usize, u64) {
        (
            self.cache.len(),
            self.curves_words.len() / 2,
            self.budget_throttles_total,
        )
    }

    /// 返回当前已同步到 GPU 的 `@group(1)` 存储缓冲绑定组。
    #[inline]
    pub(super) const fn bind_group(&self) -> Option<BindGroupId> {
        self.bind_group
    }

    /// 查找或按需编译单个单色轮廓字形的 `Slug` 二次贝塞尔曲线与水平/垂直分带结构。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn get_or_compile_glyph(
        &mut self,
        font: &parley::FontData,
        glyph_id: u32,
        skew_tan: f32,
        embolden_em: f32,
        normalized_coords: &[i16],
    ) -> SlugLookup {
        let norm_skew = if skew_tan.is_finite() && skew_tan != 0.0 {
            skew_tan
        } else {
            0.0
        };
        let norm_emb = if embolden_em.is_finite() && embolden_em > 0.0 {
            // 按 1/4096 em 步长量化，使细微字号抖动下仍共享同一份加粗轮廓缓存。
            (embolden_em * 4096.0).round() / 4096.0
        } else {
            0.0
        };
        let coords = SmallCoords::from_bits_slice(normalized_coords);
        let key = SlugGlyphKey {
            font_id: font.data.id(),
            font_index: font.index,
            glyph_id,
            skew_tan_bits: norm_skew.to_bits(),
            embolden_em_bits: norm_emb.to_bits(),
            coords,
        };
        if let Some(&slot) = self.cache.get(&key) {
            return match slot {
                CachedSlugSlot::Empty => SlugLookup::Empty,
                CachedSlugSlot::NoOutline => SlugLookup::NoOutline,
                CachedSlugSlot::Ready(entry) => SlugLookup::Ready(entry),
            };
        }

        let is_dynamic_vf = !normalized_coords.is_empty();
        if is_dynamic_vf {
            if self.dynamic_glyphs_this_frame >= MAX_DYNAMIC_SLUG_GLYPHS_PER_FRAME
                || self.dynamic_curves_this_frame >= MAX_DYNAMIC_SLUG_CURVES_PER_FRAME
            {
                self.budget_throttles_total = self.budget_throttles_total.saturating_add(1);
                return SlugLookup::BudgetThrottled;
            }
        } else if self.static_glyphs_this_frame >= MAX_STATIC_SLUG_GLYPHS_PER_FRAME
            || self.static_curves_this_frame >= MAX_STATIC_SLUG_CURVES_PER_FRAME
        {
            self.budget_throttles_total = self.budget_throttles_total.saturating_add(1);
            return SlugLookup::BudgetThrottled;
        }

        let mut no_hint_cache = Vec::new();
        let extracted = super::color_glyph::extract_monochrome_outline_raw::<()>(
            font,
            glyph_id,
            SLUG_OUTLINE_UNITS,
            None,
            norm_skew,
            norm_emb * SLUG_OUTLINE_UNITS,
            normalized_coords,
            &mut no_hint_cache,
            &mut self.outline_scratch,
        );
        match extracted {
            Err(()) => {
                self.cache.insert(key, CachedSlugSlot::NoOutline);
                return SlugLookup::NoOutline;
            }
            Ok(false) => {
                self.cache.insert(key, CachedSlugSlot::Empty);
                return SlugLookup::Empty;
            }
            Ok(true) => {}
        }

        self.curves_scratch.clear();
        if !bezpath_to_slug_quads(
            &self.outline_scratch,
            INV_SLUG_OUTLINE_UNITS,
            &mut self.curves_scratch,
        ) {
            self.budget_throttles_total = self.budget_throttles_total.saturating_add(1);
            return SlugLookup::BudgetThrottled;
        }
        if self.curves_scratch.is_empty() {
            self.cache.insert(key, CachedSlugSlot::Empty);
            return SlugLookup::Empty;
        }

        let added_curves = self.curves_scratch.len();
        if is_dynamic_vf {
            if self.dynamic_curves_this_frame + added_curves > MAX_DYNAMIC_SLUG_CURVES_PER_FRAME {
                self.budget_throttles_total = self.budget_throttles_total.saturating_add(1);
                return SlugLookup::BudgetThrottled;
            }
        } else if self.static_curves_this_frame + added_curves > MAX_STATIC_SLUG_CURVES_PER_FRAME {
            self.budget_throttles_total = self.budget_throttles_total.saturating_add(1);
            return SlugLookup::BudgetThrottled;
        }

        // 帧内绝不清零已发射字形依赖的数组；按最坏分带字数预检硬安全上限，超限时标定下帧重置并优雅节流。
        let hard_curve_cap = MAX_CACHED_SLUG_CURVES * 2;
        let hard_band_cap = MAX_CACHED_SLUG_BAND_WORDS * 2;
        let est_bc =
            ((added_curves as f32).sqrt().ceil() as usize).clamp(1, MAX_BANDS_PER_GLYPH as usize);
        let worst_band_words = est_bc + 2 * est_bc * added_curves.div_ceil(4);
        if (self.curves_words.len() / 2) + added_curves > hard_curve_cap
            || self.bands_words.len() + worst_band_words > hard_band_cap
        {
            self.needs_reset_next_frame = true;
            self.budget_throttles_total = self.budget_throttles_total.saturating_add(1);
            return SlugLookup::BudgetThrottled;
        }

        let entry = append_curves_and_bands(
            &self.curves_scratch,
            &mut self.curves_words,
            &mut self.bands_words,
        );
        if is_dynamic_vf {
            self.dynamic_glyphs_this_frame += 1;
            self.dynamic_curves_this_frame += added_curves;
        } else {
            self.static_glyphs_this_frame += 1;
            self.static_curves_this_frame += added_curves;
        }
        if (self.curves_words.len() / 2) >= MAX_CACHED_SLUG_CURVES
            || self.bands_words.len() >= MAX_CACHED_SLUG_BAND_WORDS
        {
            self.needs_reset_next_frame = true;
        }
        self.cache.insert(key, CachedSlugSlot::Ready(entry));
        SlugLookup::Ready(entry)
    }

    /// 将本帧新增的曲线与分带切片增量上传至 GPU 存储缓冲（未扩容时仅写尾部字节，零重复上传）。
    pub(super) fn flush_to_gpu(&mut self, device: &PlatformDevice, slug_bgl: BindSlotLayoutId) {
        if self.curves_words.is_empty() || self.bands_words.is_empty() {
            return;
        }
        if self.device.is_none() {
            self.device = Some(device.clone());
        }

        let curves_needed = (self.curves_words.len() * 16) as u64;
        let bands_needed = (self.bands_words.len() * 16) as u64;
        let curves_realloc = curves_needed > self.curves_cap || self.curves_buf.is_none();
        let bands_realloc = bands_needed > self.bands_cap || self.bands_buf.is_none();
        let need_new_bg = curves_realloc || bands_realloc || self.bind_group.is_none();

        if need_new_bg && let Some(old_bg) = self.bind_group.take() {
            device.destroy_bind_group(old_bg);
        }

        if curves_realloc {
            if let Some(old_buf) = self.curves_buf.take() {
                device.destroy_buffer(old_buf);
            }
            let new_cap = curves_needed.next_power_of_two().max(4096);
            let buf = device
                .create_buffer(&BufferDescriptor {
                    label: Some("zenui slug curves storage"),
                    size: new_cap,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                })
                .expect("slug curves storage buffer");
            self.curves_buf = Some(buf);
            self.curves_cap = new_cap;
            self.uploaded_curves_words = 0;
        }

        if bands_realloc {
            if let Some(old_buf) = self.bands_buf.take() {
                device.destroy_buffer(old_buf);
            }
            let new_cap = bands_needed.next_power_of_two().max(4096);
            let buf = device
                .create_buffer(&BufferDescriptor {
                    label: Some("zenui slug bands storage"),
                    size: new_cap,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                })
                .expect("slug bands storage buffer");
            self.bands_buf = Some(buf);
            self.bands_cap = new_cap;
            self.uploaded_bands_words = 0;
        }

        if self.uploaded_curves_words < self.curves_words.len() {
            let start = self.uploaded_curves_words;
            let mut bytes = Vec::with_capacity((self.curves_words.len() - start) * 16);
            for w in &self.curves_words[start..] {
                for f in *w {
                    bytes.extend_from_slice(&f.to_le_bytes());
                }
            }
            device
                .write_buffer(
                    self.curves_buf.expect("slug curves buf"),
                    (start * 16) as u64,
                    &bytes,
                )
                .expect("slug curves upload");
            self.uploaded_curves_words = self.curves_words.len();
        }

        if self.uploaded_bands_words < self.bands_words.len() {
            let start = self.uploaded_bands_words;
            let mut bytes = Vec::with_capacity((self.bands_words.len() - start) * 16);
            for w in &self.bands_words[start..] {
                for u in *w {
                    bytes.extend_from_slice(&u.to_le_bytes());
                }
            }
            device
                .write_buffer(
                    self.bands_buf.expect("slug bands buf"),
                    (start * 16) as u64,
                    &bytes,
                )
                .expect("slug bands upload");
            self.uploaded_bands_words = self.bands_words.len();
        }

        if need_new_bg {
            let bg = device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui slug storage bg"),
                    layout: slug_bgl,
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::Buffer {
                                buffer: self.curves_buf.expect("slug curves buf"),
                                offset: 0,
                                size: None,
                            },
                        },
                        BindSlotEntry {
                            binding: 1,
                            resource: BindSlotResource::Buffer {
                                buffer: self.bands_buf.expect("slug bands buf"),
                                offset: 0,
                                size: None,
                            },
                        },
                    ],
                })
                .expect("slug storage bind group");
            self.bind_group = Some(bg);
        }
    }
}

/// 根据任意 2D 物理仿射矩阵 `world_phys`、字形逻辑基线原点 `(gx, gy)` 与字号 `font_size`
/// 构造外扩 1.25px 抗锯齿余量的 [`SlugGlyphInstance`] 及其物理包围盒 AABB。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_slug_glyph_instance(
    entry: SlugGlyphEntry,
    world_phys: [f32; 6],
    gx: f32,
    gy: f32,
    font_size: f32,
    clip_rect: [f32; 4],
    color: [f32; 4],
) -> Option<(SlugGlyphInstance, [f32; 4])> {
    let [a, b, c, d, tx, ty] = world_phys;
    let base_x = a * gx + c * gy + tx;
    let base_y = b * gx + d * gy + ty;
    let em_ax = [a * font_size, b * font_size];
    let em_ay = [c * font_size, d * font_size];
    let det = (em_ax[0] * em_ay[1] - em_ax[1] * em_ay[0]).abs();
    let len_x = (em_ax[0] * em_ax[0] + em_ax[1] * em_ax[1]).sqrt();
    let len_y = (em_ay[0] * em_ay[0] + em_ay[1] * em_ay[1]).sqrt();
    if !(base_x.is_finite()
        && base_y.is_finite()
        && det.is_finite()
        && len_x.is_finite()
        && len_y.is_finite()
        && det > 1e-6
        && len_x > 1e-4
        && len_y > 1e-4)
    {
        return None;
    }

    // 沿局部 `em` 两轴垂直方向各外扩 1.25 物理像素，保证任意旋转/斜切下 1px AA 过渡带完整落于四边形内。
    let pad_em_x = 1.25 * len_y / det;
    let pad_em_y = 1.25 * len_x / det;
    let ex0 = entry.em_bbox[0] - pad_em_x;
    let ey0 = entry.em_bbox[1] - pad_em_y;
    let ex1 = entry.em_bbox[2] + pad_em_x;
    let ey1 = entry.em_bbox[3] + pad_em_y;
    let dew = ex1 - ex0;
    let deh = ey1 - ey0;
    if !(dew.is_finite() && deh.is_finite() && dew > 0.0 && deh > 0.0) {
        return None;
    }

    let ox = base_x + ex0 * em_ax[0] + ey0 * em_ay[0];
    let oy = base_y + ex0 * em_ax[1] + ey0 * em_ay[1];
    let ax_x = dew * em_ax[0];
    let ax_y = dew * em_ax[1];
    let ay_x = deh * em_ay[0];
    let ay_y = deh * em_ay[1];
    if !(ox.is_finite()
        && oy.is_finite()
        && ax_x.is_finite()
        && ax_y.is_finite()
        && ay_x.is_finite()
        && ay_y.is_finite())
    {
        return None;
    }

    let x0 = ox.min(ox + ax_x).min(ox + ay_x).min(ox + ax_x + ay_x);
    let y0 = oy.min(oy + ax_y).min(oy + ay_y).min(oy + ax_y + ay_y);
    let x1 = ox.max(ox + ax_x).max(ox + ay_x).max(ox + ax_x + ay_x);
    let y1 = oy.max(oy + ax_y).max(oy + ay_y).max(oy + ax_y + ay_y);
    let inst = SlugGlyphInstance {
        origin_axis_x: [ox, oy, ax_x, ax_y],
        axis_y_pad: [ay_x, ay_y, 0.0, 0.0],
        em_bounds: [ex0, ey0, ex1, ey1],
        clip_rect,
        color,
        band_xform: entry.band_xform,
        band_meta: [entry.band_table_base, entry.band_count, 0, 0],
    };
    Some((inst, [x0, y0, x1, y1]))
}

/// 轴对齐单字形 `Slug` 发射结果：供 `sdf_foreground` 在预算节流或无轮廓时无缝回退。
pub(super) enum AxisSlugEmit {
    /// 已发射或合法空白，无需走图集路径。
    Handled,
    /// 字体缺少轮廓，调用方应发射豆腐块并计入 `glyph_fallbacks`。
    NoOutline,
    /// 触发 240Hz 流控预算上限，调用方应退化至 Path A 图集或 Tier-1 矢量。
    BudgetThrottled,
    /// 被祖先圆角裁剪截断或变换奇异，整元素回退 Tier-1。
    FallbackElement,
}

/// 尝试将单个轴对齐单色字形发射进 `slugs` / `prims` 暂存缓冲（自动接入共享 `ClipChain`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn try_emit_axis_aligned_slug_glyph(
    run: &TextRun,
    glyph: PositionedGlyph,
    world_phys: [f32; 6],
    skew_tan: f32,
    embolden_em: f32,
    coords: &[i16],
    text_clip_phys: [f32; 4],
    ancestor_clips: &[ClipChainNode],
    clip_dedup_floor: usize,
    clip_arena: &mut ClipChainArena,
    color_f32: [f32; 4],
    slug_cache: &mut SlugGlyphCache,
    slugs: &mut Vec<SlugGlyphInstance>,
    prims: &mut Vec<ForegroundPrim>,
    text_stage_bounds: &mut [f32; 4],
    overall: &mut [f32; 4],
) -> AxisSlugEmit {
    match slug_cache.get_or_compile_glyph(run.font(), glyph.id, skew_tan, embolden_em, coords) {
        SlugLookup::Empty => AxisSlugEmit::Handled,
        SlugLookup::Ready(entry) => {
            let Some((mut inst, gb)) = build_slug_glyph_instance(
                entry,
                world_phys,
                glyph.x,
                glyph.y,
                run.font_size(),
                text_clip_phys,
                color_f32,
            ) else {
                return AxisSlugEmit::FallbackElement;
            };
            let clipped = intersect_rect4(gb, text_clip_phys);
            if clipped[2] <= clipped[0] || clipped[3] <= clipped[1] {
                return AxisSlugEmit::Handled;
            }
            let Some(cc_ref) = build_pruned_clip_chain(
                ancestor_clips,
                gb,
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                clip_dedup_floor,
                clip_arena,
            ) else {
                return AxisSlugEmit::FallbackElement;
            };
            inst.band_meta[2] = cc_ref.start;
            inst.band_meta[3] = cc_ref.count;
            *text_stage_bounds = union_rect4(*text_stage_bounds, gb);
            *overall = union_rect4(*overall, clipped);
            let sli = slugs.len();
            slugs.push(inst);
            prims.push(ForegroundPrim::SlugText(sli));
            AxisSlugEmit::Handled
        }
        SlugLookup::NoOutline => AxisSlugEmit::NoOutline,
        SlugLookup::BudgetThrottled => AxisSlugEmit::BudgetThrottled,
    }
}

/// 将任意旋转/斜切/镜像纯单色文本元素经 `Slug` GPU 二次贝塞尔曲线内联降级进 Tier-0 SDF。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_rotated_slug_text(
    element: &PaintElement,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    world_phys: [f32; 6],
    target_is_linear_fp16: bool,
    clip_phys: [f32; 4],
    ancestor_clips: &[ClipChainNode],
    clip_dedup_floor: usize,
    clip_arena: &mut ClipChainArena,
    palette: RenderPalette,
    slug_cache: &mut SlugGlyphCache,
    slugs: &mut Vec<SlugGlyphInstance>,
    prims: &mut Vec<ForegroundPrim>,
) -> Option<[f32; 4]> {
    if style.effective_overflow_x().clips() || style.effective_overflow_y().clips() {
        return None;
    }
    let placeholder_override = element
        .is_placeholder_text
        .then(|| visuals.and_then(|v| v.placeholder_visual.as_ref()))
        .flatten();
    if let Some(ph) = placeholder_override
        && ((ph.opacity > 0.0 && ph.opacity < 1.0) || ph.background_color.is_some())
    {
        return None;
    }
    let active_shadows = if let Some(ph) = placeholder_override
        && ph.text_shadows_explicit
    {
        ph.text_shadows.as_deref()
    } else {
        visuals.and_then(|v| v.text_shadows.as_deref())
    };
    if active_shadows.is_some_and(|sh| sh.iter().any(|layer| layer.color.0[3] > 0)) {
        return None;
    }
    if placeholder_override.is_some_and(|ph| ph.opacity <= 0.0) {
        return Some([0.0; 4]);
    }
    let base_text_rgba = style.text_color().map_or(palette.text, resolve_color);
    let text_rgba = placeholder_override
        .and_then(|ph| ph.color)
        .map_or(base_text_rgba, resolve_color);
    if text_rgba[3] == 0 {
        return Some([0.0; 4]);
    }
    let color_f32 = rgba_to_target_f32(text_rgba, target_is_linear_fp16);
    let mut overall = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for run in element.text.iter() {
        if run.font_size() <= 0.0 {
            continue;
        }
        if run.color_glyph_format() != ColorGlyphFormat::Monochrome {
            return None;
        }
        if GlyphSmoothingMode::from_style(run.font_smoothing()) == GlyphSmoothingMode::Aliased {
            return None;
        }
        let raw_skew = run.skew_degrees();
        let skew_tan = if raw_skew.is_finite() && raw_skew != 0.0 {
            let clamped = raw_skew.clamp(-MAX_SYNTHETIC_OBLIQUE_DEG, MAX_SYNTHETIC_OBLIQUE_DEG);
            let tan = f64::from(clamped).to_radians().tan();
            if tan.is_finite() { tan as f32 } else { 0.0 }
        } else {
            0.0
        };
        let embolden_em = if run.embolden() {
            (crate::paint::font_embolden_logical_amount(run.font_size())
                / f64::from(run.font_size())) as f32
        } else {
            0.0
        };
        let coords = run.normalized_coords();
        for &glyph in run.glyphs() {
            match slug_cache.get_or_compile_glyph(
                run.font(),
                glyph.id,
                skew_tan,
                embolden_em,
                coords,
            ) {
                SlugLookup::Empty => continue,
                SlugLookup::Ready(entry) => {
                    let (mut inst, gb) = build_slug_glyph_instance(
                        entry,
                        world_phys,
                        glyph.x,
                        glyph.y,
                        run.font_size(),
                        clip_phys,
                        color_f32,
                    )?;
                    let clipped = intersect_rect4(gb, clip_phys);
                    if clipped[2] <= clipped[0] || clipped[3] <= clipped[1] {
                        continue;
                    }
                    let cc_ref = build_pruned_clip_chain(
                        ancestor_clips,
                        gb,
                        [0.0; 4],
                        [0.0; 4],
                        [0.0; 4],
                        clip_dedup_floor,
                        clip_arena,
                    )?;
                    inst.band_meta[2] = cc_ref.start;
                    inst.band_meta[3] = cc_ref.count;
                    overall = union_rect4(overall, clipped);
                    let sli = slugs.len();
                    slugs.push(inst);
                    prims.push(ForegroundPrim::SlugText(sli));
                }
                SlugLookup::NoOutline | SlugLookup::BudgetThrottled => return None,
            }
        }
    }
    if overall[2] <= overall[0] || overall[3] <= overall[1] {
        overall = [0.0; 4];
    }
    Some(overall)
}

/// 将 `BezPath`（可能含 `LineTo` / `QuadTo` / CFF `CurveTo`）闭合转为归一化 `em` 二次贝塞尔曲线数组。
pub(super) fn bezpath_to_slug_quads(
    path: &BezPath,
    scale: f64,
    out: &mut Vec<SlugQuadCurve>,
) -> bool {
    let mut start: Option<[f64; 2]> = None;
    let mut cur = [0.0_f64; 2];

    let push_line = |a: [f64; 2], b: [f64; 2], out: &mut Vec<SlugQuadCurve>| {
        if (b[0] - a[0]).abs().max((b[1] - a[1]).abs()) <= 1e-9 {
            return;
        }
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        out.push(SlugQuadCurve {
            p0: [a[0] as f32, a[1] as f32],
            p1: [mid[0] as f32, mid[1] as f32],
            p2: [b[0] as f32, b[1] as f32],
        });
    };

    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                if let Some(s) = start {
                    push_line(cur, s, out);
                }
                let q = [p.x * scale, p.y * scale];
                if !(q[0].is_finite() && q[1].is_finite()) {
                    return false;
                }
                start = Some(q);
                cur = q;
            }
            PathEl::LineTo(p) => {
                let q = [p.x * scale, p.y * scale];
                if !(q[0].is_finite() && q[1].is_finite()) {
                    return false;
                }
                push_line(cur, q, out);
                cur = q;
            }
            PathEl::QuadTo(p1, p2) => {
                let q1 = [p1.x * scale, p1.y * scale];
                let q2 = [p2.x * scale, p2.y * scale];
                if !(q1[0].is_finite()
                    && q1[1].is_finite()
                    && q2[0].is_finite()
                    && q2[1].is_finite())
                {
                    return false;
                }
                let span = (q1[0] - cur[0])
                    .abs()
                    .max((q1[1] - cur[1]).abs())
                    .max((q2[0] - cur[0]).abs())
                    .max((q2[1] - cur[1]).abs());
                if span > 1e-9 {
                    out.push(SlugQuadCurve {
                        p0: [cur[0] as f32, cur[1] as f32],
                        p1: [q1[0] as f32, q1[1] as f32],
                        p2: [q2[0] as f32, q2[1] as f32],
                    });
                }
                cur = q2;
            }
            PathEl::CurveTo(c1, c2, p3) => {
                let q1 = [c1.x * scale, c1.y * scale];
                let q2 = [c2.x * scale, c2.y * scale];
                let q3 = [p3.x * scale, p3.y * scale];
                if !(q1[0].is_finite()
                    && q1[1].is_finite()
                    && q2[0].is_finite()
                    && q2[1].is_finite()
                    && q3[0].is_finite()
                    && q3[1].is_finite())
                {
                    return false;
                }
                subdivide_cubic_to_quads(cur, q1, q2, q3, 0, out);
                cur = q3;
            }
            PathEl::ClosePath => {
                if let Some(s) = start {
                    push_line(cur, s, out);
                    cur = s;
                }
            }
        }
    }
    if let Some(s) = start {
        push_line(cur, s, out);
    }
    true
}

/// 按精确一致误差界 `||p3 - 3*c2 + 3*c1 - p0|| / (12*sqrt(3))` 递归二分三次贝塞尔为二次贝塞尔段。
pub(super) fn subdivide_cubic_to_quads(
    p0: [f64; 2],
    c1: [f64; 2],
    c2: [f64; 2],
    p3: [f64; 2],
    depth: u32,
    out: &mut Vec<SlugQuadCurve>,
) {
    let dx = p3[0] - 3.0 * c2[0] + 3.0 * c1[0] - p0[0];
    let dy = p3[1] - 3.0 * c2[1] + 3.0 * c1[1] - p0[1];
    let err = (dx * dx + dy * dy).sqrt() / (12.0 * 3.0_f64.sqrt());
    if err <= CUBIC_TO_QUAD_TOLERANCE_EM || depth >= MAX_CUBIC_SUBDIV_DEPTH {
        let ctrl = [
            0.75 * (c1[0] + c2[0]) - 0.25 * (p0[0] + p3[0]),
            0.75 * (c1[1] + c2[1]) - 0.25 * (p0[1] + p3[1]),
        ];
        let span = (ctrl[0] - p0[0])
            .abs()
            .max((ctrl[1] - p0[1]).abs())
            .max((p3[0] - p0[0]).abs())
            .max((p3[1] - p0[1]).abs());
        if span > 1e-9 {
            out.push(SlugQuadCurve {
                p0: [p0[0] as f32, p0[1] as f32],
                p1: [ctrl[0] as f32, ctrl[1] as f32],
                p2: [p3[0] as f32, p3[1] as f32],
            });
        }
        return;
    }

    let m01 = [0.5 * (p0[0] + c1[0]), 0.5 * (p0[1] + c1[1])];
    let m12 = [0.5 * (c1[0] + c2[0]), 0.5 * (c1[1] + c2[1])];
    let m23 = [0.5 * (c2[0] + p3[0]), 0.5 * (c2[1] + p3[1])];
    let m012 = [0.5 * (m01[0] + m12[0]), 0.5 * (m01[1] + m12[1])];
    let m123 = [0.5 * (m12[0] + m23[0]), 0.5 * (m12[1] + m23[1])];
    let mid = [0.5 * (m012[0] + m123[0]), 0.5 * (m012[1] + m123[1])];

    subdivide_cubic_to_quads(p0, m01, m012, mid, depth + 1, out);
    subdivide_cubic_to_quads(mid, m123, m23, p3, depth + 1, out);
}

/// 将字形二次曲线追加进共享曲线/分带数组并生成按 `max_x` / `max_y` 降序排列的水平/垂直加速分带。
pub(super) fn append_curves_and_bands(
    curves: &[SlugQuadCurve],
    curves_words: &mut Vec<[f32; 4]>,
    bands_words: &mut Vec<[u32; 4]>,
) -> SlugGlyphEntry {
    let curve_base = (curves_words.len() / 2) as u32;
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for c in curves {
        min_x = min_x.min(c.p0[0]).min(c.p1[0]).min(c.p2[0]);
        min_y = min_y.min(c.p0[1]).min(c.p1[1]).min(c.p2[1]);
        max_x = max_x.max(c.p0[0]).max(c.p1[0]).max(c.p2[0]);
        max_y = max_y.max(c.p0[1]).max(c.p1[1]).max(c.p2[1]);
        curves_words.push([c.p0[0], c.p0[1], c.p1[0], c.p1[1]]);
        curves_words.push([c.p2[0], c.p2[1], 0.0, 0.0]);
    }

    let w = (max_x - min_x).max(1e-5);
    let h = (max_y - min_y).max(1e-5);
    let band_count = ((curves.len() as f32).sqrt().ceil() as u32).clamp(1, MAX_BANDS_PER_GLYPH);
    let bc_usize = band_count as usize;
    let band_scale_x = (band_count as f32) / w;
    let band_bias_x = -min_x * band_scale_x;
    let band_scale_y = (band_count as f32) / h;
    let band_bias_y = -min_y * band_scale_y;

    let eps_x = w * 1e-4;
    let eps_y = h * 1e-4;
    let mut h_bands: Vec<Vec<(f32, u32)>> = vec![Vec::new(); bc_usize];
    let mut v_bands: Vec<Vec<(f32, u32)>> = vec![Vec::new(); bc_usize];

    for (local_i, c) in curves.iter().enumerate() {
        let gidx = curve_base + (local_i as u32);
        let c_min_x = c.p0[0].min(c.p1[0]).min(c.p2[0]);
        let c_max_x = c.p0[0].max(c.p1[0]).max(c.p2[0]);
        let c_min_y = c.p0[1].min(c.p1[1]).min(c.p2[1]);
        let c_max_y = c.p0[1].max(c.p1[1]).max(c.p2[1]);

        if c.p0[1] != c.p1[1] || c.p1[1] != c.p2[1] {
            let hb0 = (((c_min_y - eps_y) * band_scale_y + band_bias_y).floor() as i32)
                .clamp(0, (band_count - 1) as i32) as usize;
            let hb1 = (((c_max_y + eps_y) * band_scale_y + band_bias_y).floor() as i32)
                .clamp(0, (band_count - 1) as i32) as usize;
            for band in &mut h_bands[hb0..=hb1] {
                band.push((c_max_x, gidx));
            }
        }
        if c.p0[0] != c.p1[0] || c.p1[0] != c.p2[0] {
            let vb0 = (((c_min_x - eps_x) * band_scale_x + band_bias_x).floor() as i32)
                .clamp(0, (band_count - 1) as i32) as usize;
            let vb1 = (((c_max_x + eps_x) * band_scale_x + band_bias_x).floor() as i32)
                .clamp(0, (band_count - 1) as i32) as usize;
            for band in &mut v_bands[vb0..=vb1] {
                band.push((c_max_y, gidx));
            }
        }
    }

    let cmp_desc = |a: &(f32, u32), b: &(f32, u32)| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then(Ordering::Equal)
    };
    let band_table_base = bands_words.len() as u32;
    bands_words.resize(bands_words.len() + bc_usize, [0; 4]);

    let pack_indices = |list: &[(f32, u32)], out: &mut Vec<[u32; 4]>| -> (u32, u32) {
        let off = (out.len() * 4) as u32;
        let cnt = list.len() as u32;
        for chunk in list.chunks(4) {
            let mut word = [0_u32; 4];
            for (lane, &(_, idx)) in chunk.iter().enumerate() {
                word[lane] = idx;
            }
            out.push(word);
        }
        (off, cnt)
    };

    for b in 0..bc_usize {
        h_bands[b].sort_unstable_by(cmp_desc);
        v_bands[b].sort_unstable_by(cmp_desc);
        let (h_off, h_cnt) = pack_indices(&h_bands[b], bands_words);
        let (v_off, v_cnt) = pack_indices(&v_bands[b], bands_words);
        bands_words[band_table_base as usize + b] = [h_off, h_cnt, v_off, v_cnt];
    }

    SlugGlyphEntry {
        em_bbox: [min_x, min_y, max_x, max_y],
        band_xform: [band_scale_x, band_scale_y, band_bias_x, band_bias_y],
        band_table_base,
        band_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrifa::FontRef;
    use skrifa::charmap::Charmap;
    use vello_common::kurbo::Point;

    #[test]
    fn cubic_to_quad_subdivision_satisfies_error_bound_and_handles_extreme_cusp() {
        // 标准 S 形三次曲线（典型 CFF 字母 'S' 笔画）与极端尖点（cusp）。
        let cases = [
            ([0.0, 0.0], [0.1, 0.9], [0.9, -0.3], [1.0, 0.6]),
            ([0.0, 0.0], [2.0, 2.0], [-1.0, 2.0], [1.0, 0.0]),
        ];
        for (p0, c1, c2, p3) in cases {
            let mut quads = Vec::new();
            subdivide_cubic_to_quads(p0, c1, c2, p3, 0, &mut quads);
            assert!(!quads.is_empty());
            assert!(
                quads.len() <= (1usize << MAX_CUBIC_SUBDIV_DEPTH),
                "subdivision must be strictly bounded"
            );
            // 核验首尾连接连续性。
            assert!((quads[0].p0[0] - p0[0] as f32).abs() < 1e-5);
            assert!((quads[0].p0[1] - p0[1] as f32).abs() < 1e-5);
            let last = quads.last().expect("last quad");
            assert!((last.p2[0] - p3[0] as f32).abs() < 1e-5);
            assert!((last.p2[1] - p3[1] as f32).abs() < 1e-5);
            for w in quads.windows(2) {
                assert_eq!(w[0].p2, w[1].p0, "adjacent subdivided quads must connect");
            }
            // 在每段二次曲线误差多项式 `0.5 * u*(1-u)*(1-2u) * D` 的精确峰值点 `u = 0.5 ± 1/(2*sqrt(3))`
            // 检验三次->二次细分严格满足 `<= 0.0005 em` 一致误差界（中点 `u = 0.5` 误差恒为 0）。
            let n = quads.len();
            let peak_delta = 1.0 / (2.0 * 3.0_f64.sqrt());
            let peak_us = [0.5 - peak_delta, 0.5 + peak_delta];
            for (i, q) in quads.iter().enumerate() {
                for u in peak_us {
                    let t = (i as f64 + u) / (n as f64);
                    let omt = 1.0 - t;
                    let cx = omt * omt * omt * p0[0]
                        + 3.0 * omt * omt * t * c1[0]
                        + 3.0 * omt * t * t * c2[0]
                        + t * t * t * p3[0];
                    let cy = omt * omt * omt * p0[1]
                        + 3.0 * omt * omt * t * c1[1]
                        + 3.0 * omt * t * t * c2[1]
                        + t * t * t * p3[1];
                    let omu = 1.0 - u;
                    let qx = omu * omu * f64::from(q.p0[0])
                        + 2.0 * omu * u * f64::from(q.p1[0])
                        + u * u * f64::from(q.p2[0]);
                    let qy = omu * omu * f64::from(q.p0[1])
                        + 2.0 * omu * u * f64::from(q.p1[1])
                        + u * u * f64::from(q.p2[1]);
                    let dist = ((cx - qx).powi(2) + (cy - qy).powi(2)).sqrt();
                    assert!(
                        dist <= CUBIC_TO_QUAD_TOLERANCE_EM + 1e-5,
                        "peak cubic->quad deviation {dist} exceeds {CUBIC_TO_QUAD_TOLERANCE_EM} em bound"
                    );
                }
            }
        }
    }

    #[test]
    fn bands_are_sorted_descending_and_dynamic_flow_budget_throttles_cleanly() {
        let mut path = BezPath::new();
        path.move_to(Point::new(0.0, -800.0));
        path.curve_to(
            Point::new(400.0, -900.0),
            Point::new(700.0, -400.0),
            Point::new(600.0, 0.0),
        );
        path.line_to(Point::new(0.0, 0.0));
        path.close_path();

        let mut curves = Vec::new();
        assert!(bezpath_to_slug_quads(
            &path,
            INV_SLUG_OUTLINE_UNITS,
            &mut curves
        ));
        let mut curves_words = Vec::new();
        let mut bands_words = Vec::new();
        let entry = append_curves_and_bands(&curves, &mut curves_words, &mut bands_words);
        assert!(entry.band_count >= 1 && entry.band_count <= MAX_BANDS_PER_GLYPH);

        // 校验每条水平分带按 max_x 降序、每条垂直分带按 max_y 降序排列。
        for b in 0..entry.band_count {
            let hdr = bands_words[(entry.band_table_base + b) as usize];
            let mut prev_max_x = f32::INFINITY;
            for i in 0..hdr[1] {
                let eidx = (hdr[0] + i) as usize;
                let cidx = bands_words[eidx >> 2][eidx & 3] as usize;
                let c01 = curves_words[cidx * 2];
                let c2 = curves_words[cidx * 2 + 1];
                let mx = c01[0].max(c01[2]).max(c2[0]);
                assert!(
                    mx <= prev_max_x + 1e-6,
                    "H-band {b} curves must be sorted descending by max_x"
                );
                prev_max_x = mx;
            }
            let mut prev_max_y = f32::INFINITY;
            for j in 0..hdr[3] {
                let eidx = (hdr[2] + j) as usize;
                let cidx = bands_words[eidx >> 2][eidx & 3] as usize;
                let c01 = curves_words[cidx * 2];
                let c2 = curves_words[cidx * 2 + 1];
                let my = c01[1].max(c01[3]).max(c2[1]);
                assert!(
                    my <= prev_max_y + 1e-6,
                    "V-band {b} curves must be sorted descending by max_y"
                );
                prev_max_y = my;
            }
        }

        // 校验 240Hz 动态可变字体流控预算上限：超 128 个不同坐标未命中时触发 BudgetThrottled。
        let blob = parley::fontique::Blob::new(std::sync::Arc::new(zenui_test_support::TUFFY));
        let font = parley::FontData::new(blob, 0);
        let font_ref = FontRef::from_index(font.data.data(), 0).expect("tuffy");
        let gid = Charmap::new(&font_ref).map('A').expect("A").to_u32();

        let mut cache = SlugGlyphCache::new();
        cache.begin_frame();
        let mut compiled = 0usize;
        let mut throttled = 0usize;
        for step in 0..(MAX_DYNAMIC_SLUG_GLYPHS_PER_FRAME + 16) {
            let coord = [step as i16];
            match cache.get_or_compile_glyph(&font, gid, 0.0, 0.0, &coord) {
                SlugLookup::Ready(_) => compiled += 1,
                SlugLookup::BudgetThrottled => throttled += 1,
                other => panic!("unexpected lookup outcome: {other:?}"),
            }
        }
        assert!(compiled > 0 && compiled <= MAX_DYNAMIC_SLUG_GLYPHS_PER_FRAME);
        assert!(
            throttled > 0,
            "dynamic variable-font burst must hit flow-control budget"
        );
        assert_eq!(cache.stats().2, throttled as u64);

        // 缓存命中不消耗动态预算。
        assert!(matches!(
            cache.get_or_compile_glyph(&font, gid, 0.0, 0.0, &[0]),
            SlugLookup::Ready(_)
        ));
    }
}
