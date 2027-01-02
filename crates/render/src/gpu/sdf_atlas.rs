//! 按格式分离的多页 Shelf-LRU 共享字形/图标图集与解析光栅化器（`#![forbid(unsafe_code)]`）。
//!
//! 将三类纹理格式分别隔离在独立的多页 Shelf-LRU 池中（零全图集 CPU 镜像）：
//! - `MaskR8`（`R8Unorm`，最多 4 页）：单色轮廓字形（含 `FontEmbolden` 合成加粗与三态 `FontSmoothingVal`）、
//!   24×24 矢量图标与缺字确定性替换标记（tofu）；
//! - `LcdRgba8`（`Rgba8Unorm`，最多 2 页）：物理从左到右 `(left, center, right)` 3× 超采样 + 3-tap FIR
//!   空间亚像素覆盖率掩码（`.rgb` 存物理左/中/右覆盖率）；
//! - `ColorRgba8`（`Rgba8Unorm`，最多 4 页）：`CBDT`/`CBLC`/`sbix` PNG 与 `COLRv0`/`COLRv1` 预乘彩色字形。
//!
//! 帧安全不变量：
//! - 每帧开始调用 [`SdfMaskAtlas::begin_frame`] 递增 `frame_seq`；任何缓存命中或增量复用均锁定对应页，
//!   帧中绝不驱逐本帧已锁定页；
//! - 满页后原地 LRU 驱逐未锁定老页、同步修剪缓存项并递增 `generation`，增量规划器核对 `generation`
//!   自动失效陈旧 UV。

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use skrifa::FontRef;
use skrifa::instance::NormalizedCoord;
use skrifa::outline::HintingInstance;
use vello_common::fearless_simd::Level;
use vello_common::kurbo::{Affine, BezPath, Shape};
use vello_common::peniko::Fill;
use vello_common::strip_generator::{StripGenerator, StripStorage};
use zenui_gpu::{
    BindGroupId, BindSlotLayoutId, BindingSlotKind, RenderDevice, ShaderStageFlags,
    StaticBindLayoutDescriptor, StaticBindSlotEntry,
};
use zenui_style::cascade::FontSmoothingVal;

use super::PlatformDevice;
use super::atlas_pool::{
    ATLAS_DIM_F32, AtlasPageKind, MAX_TILE_DIM, SharedAtlasSamplers, ShelfLruAtlasPool,
};
use super::color_glyph::{
    BitmapGlyphOutcome, ColrRasterOutcome, try_decode_bitmap_glyph, try_rasterize_colr_glyph,
};
use super::glyph_outline::{rasterize_lcd_spatial_tile, rasterize_tofu_mask_tile};
use crate::icon::{IconElement, ResolvedIconGlyph};

pub use crate::icon::compositor_raster::rasterize_compositor_icon_bgra;
use crate::icon::compositor_raster::{
    IconTileMetrics, ResolvedIconDrawOp, blit_strips_to_plane, compute_icon_tile_metrics,
    rasterize_icon_ops_to_plane, rasterize_icon_ops_to_premul_rgba,
};
use crate::icon::decode::DecodedIconLayer;

const MAX_MASK_PAGES: usize = 4;
const MAX_LCD_PAGES: usize = 2;
const MAX_COLOR_PAGES: usize = 4;

/// 轻量可变字体坐标存储（静态字体与 ≤4 轴可变字体零堆分配）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct SmallCoords {
    inline: [i16; 4],
    len: u8,
    overflow: Option<Box<[i16]>>,
}

impl SmallCoords {
    pub(super) fn from_bits_slice(coords: &[i16]) -> Self {
        let mut inline = [0_i16; 4];
        if coords.len() <= 4 {
            inline[..coords.len()].copy_from_slice(coords);
            Self {
                inline,
                len: coords.len() as u8,
                overflow: None,
            }
        } else {
            Self {
                inline,
                len: 0,
                overflow: Some(coords.to_vec().into_boxed_slice()),
            }
        }
    }
}

/// 与 `paint::fill_glyphs` 严格对齐的三态字形光栅化模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum GlyphSmoothingMode {
    /// `Auto | SubpixelAntialiased`：垂直提示 + 解析抗锯齿 + 平移不变基线 `(y + 0.5).floor()`。
    HintedSmooth,
    /// `Antialiased`：关闭提示 + 解析抗锯齿 + 基线 `.floor()`。
    UnhintedSmooth,
    /// `None`：关闭提示 + `aliasing_threshold = Some(128)` 硬二值像素（无灰阶像素）。
    Aliased,
}

impl GlyphSmoothingMode {
    #[inline]
    pub(super) const fn from_style(smoothing: FontSmoothingVal) -> Self {
        match smoothing {
            FontSmoothingVal::Auto | FontSmoothingVal::SubpixelAntialiased => Self::HintedSmooth,
            FontSmoothingVal::Antialiased => Self::UnhintedSmooth,
            FontSmoothingVal::None => Self::Aliased,
        }
    }
}

/// 图集槽位查找结果（空白字符直接返回 `Empty`，不占图集像素也不发射精灵）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AtlasSlot {
    Empty,
    Occupied(AtlasRect),
}

impl AtlasSlot {
    #[inline]
    fn page(self) -> Option<u16> {
        match self {
            Self::Empty => None,
            Self::Occupied(r) => Some(r.page),
        }
    }
}

/// 彩色字形查找/光栅化结果（按 OpenType `COLR > Bitmap > Outline > Tofu` 严格级联）。
#[derive(Clone, Copy, Debug)]
pub(super) enum ColorGlyphSlot {
    /// 空白字符（无墨迹，不计入 `glyph_fallbacks`）。
    Empty,
    /// `ColorRgba8` 多页图集中的预乘彩色瓦片（支持非 1:1 缩放到 `dest_rel_bounds`）。
    Color {
        rect: AtlasRect,
        dest_rel_bounds: [f32; 4],
        use_linear: bool,
        /// `true` 表示来自 `CBDT`/`CBLC`/`sbix` 位图（尚未在瓦片内烘焙 `skew_tan`，发射时经精灵基底施加）。
        is_bitmap: bool,
    },
    /// 不支持原始位图但存在可见单色轮廓时的 `MaskR8` 轮廓回退（不计入 `glyph_fallbacks`）。
    Mono(AtlasRect),
    /// 无可绘制表示或 PNG 超过 128 ppem 上限：调用方发射豆腐块并递增 `glyph_fallbacks`。
    NeedsTofu,
}

/// 彩色字形表解析缓存项（仅记录 `COLR`/`Bitmap` 层结果；轮廓回退实时委托 `glyph_cache`，避免 4× 亚像素重复缓存）。
#[derive(Clone, Copy, Debug)]
enum ColorGlyphCacheEntry {
    Empty,
    Color {
        rect: AtlasRect,
        dest_rel_bounds: [f32; 4],
        use_linear: bool,
        is_bitmap: bool,
    },
    NeedsTofu,
    FallbackToMono {
        had_unsupported_bitmap: bool,
    },
}

impl ColorGlyphCacheEntry {
    #[inline]
    fn color_page(self) -> Option<u16> {
        match self {
            Self::Color { rect, .. } => Some(rect.page),
            _ => None,
        }
    }
}

/// 已分配内容瓦片在多页图集中的像素坐标（不含外围 1px 零值保护环）及相对基线/原点的整型偏移。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AtlasRect {
    /// 所属图集池格式分类。
    pub(super) kind: AtlasPageKind,
    /// 所属页索引。
    pub(super) page: u16,
    /// 内容左上角在图集页中的 X 坐标（`>= 1`，`x - 1` 为左侧保护像素）。
    pub(super) x: u16,
    /// 内容左上角在图集页中的 Y 坐标（`>= 1`，`y - 1` 为顶侧保护像素）。
    pub(super) y: u16,
    /// 内容宽度（物理像素，`>= 1`）。
    pub(super) w: u16,
    /// 内容高度（物理像素，`>= 1`）。
    pub(super) h: u16,
    /// 内容左上角相对字形基线或图标原点的物理像素偏移 X。
    pub(super) bearing_x: i16,
    /// 内容左上角相对字形基线或图标原点的物理像素偏移 Y。
    pub(super) bearing_y: i16,
}

impl AtlasRect {
    /// 最近邻（轴对齐整数像素）采样 UV：`[x, y, x+w, y+h] / 1024`。
    #[inline]
    pub(super) fn uv_tight(self) -> [f32; 4] {
        [
            f32::from(self.x) / ATLAS_DIM_F32,
            f32::from(self.y) / ATLAS_DIM_F32,
            f32::from(self.x + self.w) / ATLAS_DIM_F32,
            f32::from(self.y + self.h) / ATLAS_DIM_F32,
        ]
    }

    /// 双线性（旋转/镜像/亚像素）采样 UV：向外各扩 1px 覆盖保护环，`[x-1, y-1, x+w+1, y+h+1] / 1024`。
    #[inline]
    pub(super) fn uv_padded(self) -> [f32; 4] {
        [
            f32::from(self.x - 1) / ATLAS_DIM_F32,
            f32::from(self.y - 1) / ATLAS_DIM_F32,
            f32::from(self.x + self.w + 1) / ATLAS_DIM_F32,
            f32::from(self.y + self.h + 1) / ATLAS_DIM_F32,
        ]
    }

    /// 双线性半纹素保护环中心 UV：边界顶点精确落于四周 1px 零值保护纹素中心
    /// `[x-0.5, y-0.5, x+w+0.5, y+h+0.5] / 1024`，保持内部 UV 映射严格不变且绝不采到邻接瓦片纹素。
    #[inline]
    pub(super) fn uv_padded_center(self) -> [f32; 4] {
        [
            (f32::from(self.x) - 0.5) / ATLAS_DIM_F32,
            (f32::from(self.y) - 0.5) / ATLAS_DIM_F32,
            (f32::from(self.x + self.w) + 0.5) / ATLAS_DIM_F32,
            (f32::from(self.y + self.h) + 0.5) / ATLAS_DIM_F32,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct GlyphAtlasKey {
    font_id: u64,
    font_index: u32,
    glyph_id: u32,
    size_bits: u32,
    smoothing: GlyphSmoothingMode,
    subpixel_x: u8,
    skew_tan_bits: u32,
    embolden_amt_bits: u32,
    coords: SmallCoords,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ColorGlyphAtlasKey {
    font_id: u64,
    font_index: u32,
    glyph_id: u32,
    size_bits: u32,
    skew_tan_bits: u32,
    context_rgba: [u8; 4],
    coords: SmallCoords,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TofuAtlasKey {
    w: u16,
    h: u16,
    stroke_bits: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct HintCacheKey {
    font_id: u64,
    font_index: u32,
    size_bits: u32,
    coords: SmallCoords,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct IconMaskOpSig {
    layer_idx: usize,
    is_fill: bool,
    even_odd: bool,
    stroke_width_bits: u32,
    cap: u8,
    join: u8,
    miter_limit_bits: u32,
}

/// Lane 1（`MaskR8`）图标图集缓存键：剥离纯着色 RGBA，同字形不同前景色 100% 共享掩码瓦片。
#[derive(Clone, Debug)]
struct IconMaskAtlasKey {
    glyph_hash: u64,
    glyph: ResolvedIconGlyph,
    design_to_phys_bits: u32,
    ops_mask_sig: Box<[IconMaskOpSig]>,
    min_x: i16,
    min_y: i16,
    w: u16,
    h: u16,
}

impl PartialEq for IconMaskAtlasKey {
    fn eq(&self, other: &Self) -> bool {
        self.glyph_hash == other.glyph_hash
            && self.design_to_phys_bits == other.design_to_phys_bits
            && self.min_x == other.min_x
            && self.min_y == other.min_y
            && self.w == other.w
            && self.h == other.h
            && self.ops_mask_sig == other.ops_mask_sig
            && self.glyph == other.glyph
    }
}

impl Eq for IconMaskAtlasKey {}

impl Hash for IconMaskAtlasKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.glyph_hash.hash(state);
        self.design_to_phys_bits.hash(state);
        self.ops_mask_sig.hash(state);
        self.min_x.hash(state);
        self.min_y.hash(state);
        self.w.hash(state);
        self.h.hash(state);
    }
}

/// Lane 2（`ColorRgba8`）多色/双色调/半透明多操作图标图集缓存键（包含逐操作精确 RGBA8 颜色）。
#[derive(Clone, Debug)]
struct IconColorAtlasKey {
    glyph_hash: u64,
    glyph: ResolvedIconGlyph,
    design_to_phys_bits: u32,
    ops: Box<[ResolvedIconDrawOp]>,
    min_x: i16,
    min_y: i16,
    w: u16,
    h: u16,
}

impl PartialEq for IconColorAtlasKey {
    fn eq(&self, other: &Self) -> bool {
        self.glyph_hash == other.glyph_hash
            && self.design_to_phys_bits == other.design_to_phys_bits
            && self.min_x == other.min_x
            && self.min_y == other.min_y
            && self.w == other.w
            && self.h == other.h
            && self.ops == other.ops
            && self.glyph == other.glyph
    }
}

impl Eq for IconColorAtlasKey {}

impl Hash for IconColorAtlasKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.glyph_hash.hash(state);
        self.design_to_phys_bits.hash(state);
        self.ops.hash(state);
        self.min_x.hash(state);
        self.min_y.hash(state);
        self.w.hash(state);
        self.h.hash(state);
    }
}

#[derive(Default)]
struct OutlinePath {
    path: BezPath,
}

/// 挂在 [`super::GpuRenderer`] 内的多页格式分离 Shelf-LRU 图集与 CPU 解析光栅化器。
///
/// 字段析构顺序不变量：`mask_pool` / `lcd_pool` / `color_pool` 声明在 `samplers` 之前，
/// 确保全部子 `BindGroupId` 严格在父 `SamplerId` 之前销毁。
pub(super) struct SdfMaskAtlas {
    mask_pool: ShelfLruAtlasPool,
    lcd_pool: ShelfLruAtlasPool,
    color_pool: ShelfLruAtlasPool,
    samplers: Option<SharedAtlasSamplers>,
    frame_seq: u64,
    generation: u64,
    glyph_cache: HashMap<GlyphAtlasKey, AtlasSlot>,
    lcd_glyph_cache: HashMap<GlyphAtlasKey, AtlasSlot>,
    color_glyph_cache: HashMap<ColorGlyphAtlasKey, ColorGlyphCacheEntry>,
    tofu_cache: HashMap<TofuAtlasKey, AtlasRect>,
    icon_cache: HashMap<IconMaskAtlasKey, AtlasSlot>,
    icon_color_cache: HashMap<IconColorAtlasKey, AtlasSlot>,
    hint_cache: Vec<(HintCacheKey, HintingInstance)>,
    outline_scratch: OutlinePath,
    strip_gen: StripGenerator,
    strip_storage: StripStorage,
}

impl SdfMaskAtlas {
    pub(super) fn new() -> Self {
        Self {
            mask_pool: ShelfLruAtlasPool::new(AtlasPageKind::MaskR8, MAX_MASK_PAGES),
            lcd_pool: ShelfLruAtlasPool::new(AtlasPageKind::LcdRgba8, MAX_LCD_PAGES),
            color_pool: ShelfLruAtlasPool::new(AtlasPageKind::ColorRgba8, MAX_COLOR_PAGES),
            samplers: None,
            frame_seq: 0,
            generation: 1,
            glyph_cache: HashMap::new(),
            lcd_glyph_cache: HashMap::new(),
            color_glyph_cache: HashMap::new(),
            tofu_cache: HashMap::new(),
            icon_cache: HashMap::new(),
            icon_color_cache: HashMap::new(),
            hint_cache: Vec::new(),
            outline_scratch: OutlinePath::default(),
            strip_gen: StripGenerator::new(64, 64, Level::new()),
            strip_storage: StripStorage::default(),
        }
    }

    /// 创建供 `sdf_sprite.wgsl`、`sdf_image.wgsl` 与 `sdf_lcd_text.wgsl` 共用的 `@group(1)` 布局。
    pub(super) fn create_bind_group_layout(device: &impl RenderDevice) -> BindSlotLayoutId {
        device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui sdf atlas bgl"),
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
                    StaticBindSlotEntry {
                        binding: 2,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Sampler,
                    },
                ],
            })
            .expect("sdf atlas bind slot layout")
    }

    /// 图集代数（LRU 驱逐或格式重建时单调递增），供增量规划缓存核验 UV 有效性。
    #[inline]
    pub(super) const fn generation(&self) -> u64 {
        self.generation
    }

    /// 各池页数统计 `(mask_pages, lcd_pages, color_pages)`，供诊断与回归测试核验。
    #[inline]
    pub(super) fn page_counts(&self) -> (usize, usize, usize) {
        (
            self.mask_pool.page_count(),
            self.lcd_pool.page_count(),
            self.color_pool.page_count(),
        )
    }

    /// 各池累计 LRU 驱逐次数 `(mask, lcd, color)`，供诊断与压力测试核验。
    #[inline]
    pub(super) fn eviction_counts(&self) -> (u64, u64, u64) {
        (
            self.mask_pool.eviction_count(),
            self.lcd_pool.eviction_count(),
            self.color_pool.eviction_count(),
        )
    }

    /// 帧首递增帧序，使未在本帧命中的历史页可在需要时按 LRU 安全回收。
    pub(super) fn begin_frame(&mut self) {
        self.frame_seq = self.frame_seq.saturating_add(1);
    }

    /// 锁定本帧复用精灵所引用的图集页（增量规划复用缓存精灵时调用，防止同帧驱逐活跃页）。
    #[inline]
    pub(super) fn pin_page(&mut self, kind: AtlasPageKind, page: u16) {
        let seq = self.frame_seq;
        match kind {
            AtlasPageKind::MaskR8 => self.mask_pool.pin_page(page, seq),
            AtlasPageKind::LcdRgba8 => self.lcd_pool.pin_page(page, seq),
            AtlasPageKind::ColorRgba8 => self.color_pool.pin_page(page, seq),
        }
    }

    /// 惰性初始化并返回与图像管线共享的 `(nearest, linear)` 采样器对。
    pub(super) fn ensure_shared_samplers(
        &mut self,
        device: &PlatformDevice,
    ) -> &SharedAtlasSamplers {
        self.samplers
            .get_or_insert_with(|| SharedAtlasSamplers::new(device))
    }

    /// 冲刷三类多页图集池中的全部待上传瓦片并惰性建立对应页的 GPU 纹理与绑定组。
    pub(super) fn flush_to_gpu(&mut self, device: &PlatformDevice, bgl: BindSlotLayoutId) {
        if self.mask_pool.page_count() == 0
            && self.lcd_pool.page_count() == 0
            && self.color_pool.page_count() == 0
        {
            return;
        }
        let samplers = self
            .samplers
            .get_or_insert_with(|| SharedAtlasSamplers::new(device));
        self.mask_pool.flush_to_gpu(device, bgl, samplers);
        self.lcd_pool.flush_to_gpu(device, bgl, samplers);
        self.color_pool.flush_to_gpu(device, bgl, samplers);
    }

    #[inline]
    pub(super) fn page_bind_group(&self, kind: AtlasPageKind, page: u16) -> Option<BindGroupId> {
        match kind {
            AtlasPageKind::MaskR8 => self.mask_pool.page_bind_group(page),
            AtlasPageKind::LcdRgba8 => self.lcd_pool.page_bind_group(page),
            AtlasPageKind::ColorRgba8 => self.color_pool.page_bind_group(page),
        }
    }

    /// 当 `SdfPipelines` 因格式变化被重建前释放全部引用旧 `atlas_bgl` 的页绑定组并递增代数。
    pub(super) fn clear_gpu_for_layout_change(&mut self) {
        self.mask_pool.clear_all();
        self.lcd_pool.clear_all();
        self.color_pool.clear_all();
        self.glyph_cache.clear();
        self.lcd_glyph_cache.clear();
        self.color_glyph_cache.clear();
        self.tofu_cache.clear();
        self.icon_cache.clear();
        self.icon_color_cache.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    fn handle_eviction(&mut self, kind: AtlasPageKind, evicted: Option<u16>) {
        let Some(page) = evicted else {
            return;
        };
        match kind {
            AtlasPageKind::MaskR8 => {
                self.glyph_cache.retain(|_, s| s.page() != Some(page));
                self.icon_cache.retain(|_, s| s.page() != Some(page));
                self.tofu_cache.retain(|_, r| r.page != page);
            }
            AtlasPageKind::LcdRgba8 => {
                self.lcd_glyph_cache.retain(|_, s| s.page() != Some(page));
            }
            AtlasPageKind::ColorRgba8 => {
                self.color_glyph_cache
                    .retain(|_, s| s.color_page() != Some(page));
                self.icon_color_cache.retain(|_, s| s.page() != Some(page));
            }
        }
        self.generation = self.generation.wrapping_add(1);
    }

    /// 查找或光栅化单个单色轮廓字形（支持三态 `FontSmoothingVal`、合成倾斜与 `FontEmbolden` 合成加粗）。
    ///
    /// 返回 `Ok(AtlasSlot)` 表示绘制就绪或为空白字符；
    /// 返回 `Err(MonoGlyphMiss::NoOutline)` 表示字体无轮廓，调用方应发射缺字豆腐块并递增 `glyph_fallbacks`；
    /// 返回 `Err(MonoGlyphMiss::OversizedOrFull)` 表示尺寸超限或本帧全页已锁定，回退上层处理。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn get_or_rasterize_glyph(
        &mut self,
        font: &parley::FontData,
        glyph_id: u32,
        phys_size: f32,
        smoothing: GlyphSmoothingMode,
        subpixel_x: u8,
        skew_tan: f32,
        embolden_amt_phys: f32,
        normalized_coords: &[i16],
    ) -> Result<AtlasSlot, MonoGlyphMiss> {
        if !(phys_size.is_finite() && phys_size > 0.0 && phys_size <= 256.0) {
            return Err(MonoGlyphMiss::OversizedOrFull);
        }
        let norm_size = if phys_size == 0.0 { 0.0 } else { phys_size };
        let norm_skew = if skew_tan == 0.0 || !skew_tan.is_finite() {
            0.0
        } else {
            skew_tan
        };
        let norm_embolden = if embolden_amt_phys.is_finite() && embolden_amt_phys > 0.0 {
            embolden_amt_phys
        } else {
            0.0
        };
        let coords = SmallCoords::from_bits_slice(normalized_coords);
        let key = GlyphAtlasKey {
            font_id: font.data.id(),
            font_index: font.index,
            glyph_id,
            size_bits: norm_size.to_bits(),
            smoothing,
            subpixel_x: subpixel_x.min(3),
            skew_tan_bits: norm_skew.to_bits(),
            embolden_amt_bits: norm_embolden.to_bits(),
            coords: coords.clone(),
        };
        if let Some(&slot) = self.glyph_cache.get(&key) {
            if let Some(p) = slot.page() {
                self.mask_pool.pin_page(p, self.frame_seq);
            }
            return Ok(slot);
        }

        let (min_x, min_y, w, h) = match self.prepare_monochrome_outline(
            font,
            glyph_id,
            norm_size,
            smoothing,
            norm_skew,
            norm_embolden,
            normalized_coords,
            coords,
        )? {
            OutlinePrep::Empty => {
                self.glyph_cache.insert(key, AtlasSlot::Empty);
                return Ok(AtlasSlot::Empty);
            }
            OutlinePrep::Ready { min_x, min_y, w, h } => (min_x, min_y, w, h),
        };

        let Some(alloc) = self.mask_pool.alloc_tile_with_guard(w, h, self.frame_seq) else {
            return Err(MonoGlyphMiss::OversizedOrFull);
        };
        self.handle_eviction(AtlasPageKind::MaskR8, alloc.evicted_page);

        let pw = usize::from(w) + 2;
        let ph = usize::from(h) + 2;
        let mut padded = vec![0_u8; pw * ph];
        let subpixel_offset = f64::from(subpixel_x.min(3)) * 0.25;
        let aliasing_threshold = matches!(smoothing, GlyphSmoothingMode::Aliased).then_some(128);
        self.strip_gen.reset(w, h);
        self.strip_storage.clear();
        self.strip_gen.generate_filled_path(
            self.outline_scratch.path.elements().iter().copied(),
            Fill::NonZero,
            Affine::translate((-f64::from(min_x) + subpixel_offset, -f64::from(min_y))),
            aliasing_threshold,
            &mut self.strip_storage,
            None,
        );
        blit_strips_to_plane(&mut padded, pw, &self.strip_storage, 1, 1, w, h, false);
        self.mask_pool.enqueue_tile_upload(
            alloc.page,
            alloc.outer_x,
            alloc.outer_y,
            w + 2,
            h + 2,
            padded,
        );

        let rect = AtlasRect {
            kind: AtlasPageKind::MaskR8,
            page: alloc.page,
            x: alloc.outer_x + 1,
            y: alloc.outer_y + 1,
            w,
            h,
            bearing_x: min_x as i16,
            bearing_y: min_y as i16,
        };
        let slot = AtlasSlot::Occupied(rect);
        self.glyph_cache.insert(key, slot);
        Ok(slot)
    }

    /// 查找或光栅化单个空间 LCD `(left, center, right)` 亚像素字形至 `LcdRgba8` 池。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn get_or_rasterize_lcd_glyph(
        &mut self,
        font: &parley::FontData,
        glyph_id: u32,
        phys_size: f32,
        smoothing: GlyphSmoothingMode,
        subpixel_x: u8,
        skew_tan: f32,
        embolden_amt_phys: f32,
        normalized_coords: &[i16],
    ) -> Result<AtlasSlot, MonoGlyphMiss> {
        if !(phys_size.is_finite() && phys_size > 0.0 && phys_size <= 256.0) {
            return Err(MonoGlyphMiss::OversizedOrFull);
        }
        let norm_size = if phys_size == 0.0 { 0.0 } else { phys_size };
        let norm_skew = if skew_tan == 0.0 || !skew_tan.is_finite() {
            0.0
        } else {
            skew_tan
        };
        let norm_embolden = if embolden_amt_phys.is_finite() && embolden_amt_phys > 0.0 {
            embolden_amt_phys
        } else {
            0.0
        };
        let coords = SmallCoords::from_bits_slice(normalized_coords);
        let key = GlyphAtlasKey {
            font_id: font.data.id(),
            font_index: font.index,
            glyph_id,
            size_bits: norm_size.to_bits(),
            smoothing,
            subpixel_x: subpixel_x.min(3),
            skew_tan_bits: norm_skew.to_bits(),
            embolden_amt_bits: norm_embolden.to_bits(),
            coords: coords.clone(),
        };
        if let Some(&slot) = self.lcd_glyph_cache.get(&key) {
            if let Some(p) = slot.page() {
                self.lcd_pool.pin_page(p, self.frame_seq);
            }
            return Ok(slot);
        }

        let (min_x, min_y, w, h) = match self.prepare_monochrome_outline(
            font,
            glyph_id,
            norm_size,
            smoothing,
            norm_skew,
            norm_embolden,
            normalized_coords,
            coords,
        )? {
            OutlinePrep::Empty => {
                self.lcd_glyph_cache.insert(key, AtlasSlot::Empty);
                return Ok(AtlasSlot::Empty);
            }
            OutlinePrep::Ready { min_x, min_y, w, h } => (min_x, min_y, w, h),
        };
        // 为 3-tap FIR 滤波左右各扩 1px 像素余量。
        let lcd_w = w
            .checked_add(2)
            .filter(|&v| v <= MAX_TILE_DIM)
            .ok_or(MonoGlyphMiss::OversizedOrFull)?;
        let lcd_min_x = min_x.checked_sub(1).ok_or(MonoGlyphMiss::OversizedOrFull)?;
        if lcd_min_x < i32::from(i16::MIN) || lcd_min_x > i32::from(i16::MAX) {
            return Err(MonoGlyphMiss::OversizedOrFull);
        }

        let subpixel_offset = f64::from(subpixel_x.min(3)) * 0.25;
        let Some(padded) = rasterize_lcd_spatial_tile(
            &self.outline_scratch.path,
            lcd_min_x,
            min_y,
            lcd_w,
            h,
            subpixel_offset,
            &mut self.strip_gen,
            &mut self.strip_storage,
        ) else {
            return Err(MonoGlyphMiss::OversizedOrFull);
        };
        let Some(alloc) = self
            .lcd_pool
            .alloc_tile_with_guard(lcd_w, h, self.frame_seq)
        else {
            return Err(MonoGlyphMiss::OversizedOrFull);
        };
        self.handle_eviction(AtlasPageKind::LcdRgba8, alloc.evicted_page);
        self.lcd_pool.enqueue_tile_upload(
            alloc.page,
            alloc.outer_x,
            alloc.outer_y,
            lcd_w + 2,
            h + 2,
            padded,
        );

        let rect = AtlasRect {
            kind: AtlasPageKind::LcdRgba8,
            page: alloc.page,
            x: alloc.outer_x + 1,
            y: alloc.outer_y + 1,
            w: lcd_w,
            h,
            bearing_x: lcd_min_x as i16,
            bearing_y: min_y as i16,
        };
        let slot = AtlasSlot::Occupied(rect);
        self.lcd_glyph_cache.insert(key, slot);
        Ok(slot)
    }

    /// 查找或光栅化单个彩色字形（`COLRv0`/`COLRv1` > `CBDT`/`CBLC`/`sbix` PNG > 轮廓回退 > 豆腐块）。
    ///
    /// 返回 `None` 仅当超大 COLR 瓦片超过单页上限（`> 256px`）或本帧全页已锁定需局部回退上层。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn get_or_rasterize_color_glyph(
        &mut self,
        font: &parley::FontData,
        glyph_id: u32,
        phys_size: f32,
        smoothing: GlyphSmoothingMode,
        subpixel_x: u8,
        skew_tan: f32,
        embolden_amt_phys: f32,
        context_rgba: [u8; 4],
        normalized_coords: &[i16],
    ) -> Option<ColorGlyphSlot> {
        if !(phys_size.is_finite() && phys_size > 0.0) {
            return None;
        }
        let norm_skew = if skew_tan == 0.0 || !skew_tan.is_finite() {
            0.0
        } else {
            skew_tan
        };
        let coords = SmallCoords::from_bits_slice(normalized_coords);
        let key = ColorGlyphAtlasKey {
            font_id: font.data.id(),
            font_index: font.index,
            glyph_id,
            size_bits: phys_size.to_bits(),
            skew_tan_bits: norm_skew.to_bits(),
            context_rgba,
            coords,
        };
        if let Some(&entry) = self.color_glyph_cache.get(&key) {
            return match entry {
                ColorGlyphCacheEntry::Color {
                    rect,
                    dest_rel_bounds,
                    use_linear,
                    is_bitmap,
                } => {
                    self.color_pool.pin_page(rect.page, self.frame_seq);
                    Some(ColorGlyphSlot::Color {
                        rect,
                        dest_rel_bounds,
                        use_linear,
                        is_bitmap,
                    })
                }
                ColorGlyphCacheEntry::Empty => Some(ColorGlyphSlot::Empty),
                ColorGlyphCacheEntry::NeedsTofu => Some(ColorGlyphSlot::NeedsTofu),
                ColorGlyphCacheEntry::FallbackToMono {
                    had_unsupported_bitmap,
                } => self.resolve_color_mono_fallback(
                    font,
                    glyph_id,
                    phys_size,
                    smoothing,
                    subpixel_x,
                    norm_skew,
                    embolden_amt_phys,
                    normalized_coords,
                    had_unsupported_bitmap,
                ),
            };
        }

        let font_ref = FontRef::from_index(font.data.data(), font.index).ok()?;
        let mut stack_coords = [NormalizedCoord::default(); 4];
        let heap_coords: Vec<NormalizedCoord>;
        let skrifa_coords: &[NormalizedCoord] = if normalized_coords.len() <= 4 {
            for (i, &bits) in normalized_coords.iter().enumerate() {
                stack_coords[i] = NormalizedCoord::from_bits(bits);
            }
            &stack_coords[..normalized_coords.len()]
        } else {
            heap_coords = normalized_coords
                .iter()
                .map(|&bits| NormalizedCoord::from_bits(bits))
                .collect();
            &heap_coords
        };

        // 1. COLRv0 / COLRv1 最高优先级。
        match try_rasterize_colr_glyph(
            &font_ref,
            glyph_id,
            phys_size,
            norm_skew,
            skrifa_coords,
            context_rgba,
            &mut self.strip_gen,
            &mut self.strip_storage,
        ) {
            ColrRasterOutcome::Rendered(tile) => {
                let alloc = self.color_pool.alloc_tile_with_guard(
                    tile.content_w,
                    tile.content_h,
                    self.frame_seq,
                )?;
                self.handle_eviction(AtlasPageKind::ColorRgba8, alloc.evicted_page);
                self.color_pool.enqueue_tile_upload(
                    alloc.page,
                    alloc.outer_x,
                    alloc.outer_y,
                    tile.content_w + 2,
                    tile.content_h + 2,
                    tile.padded_rgba,
                );
                let rect = AtlasRect {
                    kind: AtlasPageKind::ColorRgba8,
                    page: alloc.page,
                    x: alloc.outer_x + 1,
                    y: alloc.outer_y + 1,
                    w: tile.content_w,
                    h: tile.content_h,
                    bearing_x: 0,
                    bearing_y: 0,
                };
                self.color_glyph_cache.insert(
                    key,
                    ColorGlyphCacheEntry::Color {
                        rect,
                        dest_rel_bounds: tile.dest_rel_bounds,
                        use_linear: tile.use_linear,
                        is_bitmap: false,
                    },
                );
                return Some(ColorGlyphSlot::Color {
                    rect,
                    dest_rel_bounds: tile.dest_rel_bounds,
                    use_linear: tile.use_linear,
                    is_bitmap: false,
                });
            }
            ColrRasterOutcome::Empty => {
                self.color_glyph_cache
                    .insert(key, ColorGlyphCacheEntry::Empty);
                return Some(ColorGlyphSlot::Empty);
            }
            ColrRasterOutcome::TooLargeOrFailed => return None,
            ColrRasterOutcome::NotColr => {}
        }

        // 2. CBDT / CBLC / sbix PNG 位图次优先级。
        let mut had_unsupported_bitmap = false;
        match try_decode_bitmap_glyph(&font_ref, glyph_id, phys_size) {
            BitmapGlyphOutcome::Decoded(tile) => {
                let alloc = self.color_pool.alloc_tile_with_guard(
                    tile.content_w,
                    tile.content_h,
                    self.frame_seq,
                )?;
                self.handle_eviction(AtlasPageKind::ColorRgba8, alloc.evicted_page);
                self.color_pool.enqueue_tile_upload(
                    alloc.page,
                    alloc.outer_x,
                    alloc.outer_y,
                    tile.content_w + 2,
                    tile.content_h + 2,
                    tile.padded_rgba,
                );
                let rect = AtlasRect {
                    kind: AtlasPageKind::ColorRgba8,
                    page: alloc.page,
                    x: alloc.outer_x + 1,
                    y: alloc.outer_y + 1,
                    w: tile.content_w,
                    h: tile.content_h,
                    bearing_x: 0,
                    bearing_y: 0,
                };
                self.color_glyph_cache.insert(
                    key,
                    ColorGlyphCacheEntry::Color {
                        rect,
                        dest_rel_bounds: tile.dest_rel_bounds,
                        use_linear: tile.use_linear,
                        is_bitmap: true,
                    },
                );
                return Some(ColorGlyphSlot::Color {
                    rect,
                    dest_rel_bounds: tile.dest_rel_bounds,
                    use_linear: tile.use_linear,
                    is_bitmap: true,
                });
            }
            BitmapGlyphOutcome::OversizedNeedsTofu => {
                self.color_glyph_cache
                    .insert(key, ColorGlyphCacheEntry::NeedsTofu);
                return Some(ColorGlyphSlot::NeedsTofu);
            }
            BitmapGlyphOutcome::UnsupportedOrCorrupt => {
                had_unsupported_bitmap = true;
            }
            BitmapGlyphOutcome::None => {}
        }

        // 3. 缓存“退回单色轮廓”决策并委托 `glyph_cache` 按精确亚像素与 `FontEmbolden` 求值。
        self.color_glyph_cache.insert(
            key,
            ColorGlyphCacheEntry::FallbackToMono {
                had_unsupported_bitmap,
            },
        );
        self.resolve_color_mono_fallback(
            font,
            glyph_id,
            phys_size,
            smoothing,
            subpixel_x,
            norm_skew,
            embolden_amt_phys,
            normalized_coords,
            had_unsupported_bitmap,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_color_mono_fallback(
        &mut self,
        font: &parley::FontData,
        glyph_id: u32,
        phys_size: f32,
        smoothing: GlyphSmoothingMode,
        subpixel_x: u8,
        norm_skew: f32,
        embolden_amt_phys: f32,
        normalized_coords: &[i16],
        had_unsupported_bitmap: bool,
    ) -> Option<ColorGlyphSlot> {
        match self.get_or_rasterize_glyph(
            font,
            glyph_id,
            phys_size,
            smoothing,
            subpixel_x,
            norm_skew,
            embolden_amt_phys,
            normalized_coords,
        ) {
            Ok(AtlasSlot::Occupied(rect)) => Some(ColorGlyphSlot::Mono(rect)),
            Ok(AtlasSlot::Empty) => Some(if had_unsupported_bitmap {
                ColorGlyphSlot::NeedsTofu
            } else {
                ColorGlyphSlot::Empty
            }),
            Err(MonoGlyphMiss::NoOutline) => Some(ColorGlyphSlot::NeedsTofu),
            Err(MonoGlyphMiss::OversizedOrFull) => None,
        }
    }

    /// 查找或光栅化确定性缺字替换标记（tofu）至 `MaskR8` 池。
    pub(super) fn get_or_rasterize_tofu(
        &mut self,
        w: u16,
        h: u16,
        stroke_w: f32,
    ) -> Option<AtlasRect> {
        if w == 0 || h == 0 || w > MAX_TILE_DIM || h > MAX_TILE_DIM {
            return None;
        }
        let sw = stroke_w.clamp(0.5, 4.0);
        let key = TofuAtlasKey {
            w,
            h,
            stroke_bits: sw.to_bits(),
        };
        if let Some(&rect) = self.tofu_cache.get(&key) {
            self.mask_pool.pin_page(rect.page, self.frame_seq);
            return Some(rect);
        }
        let alloc = self.mask_pool.alloc_tile_with_guard(w, h, self.frame_seq)?;
        self.handle_eviction(AtlasPageKind::MaskR8, alloc.evicted_page);
        let padded =
            rasterize_tofu_mask_tile(w, h, sw, &mut self.strip_gen, &mut self.strip_storage);
        self.mask_pool.enqueue_tile_upload(
            alloc.page,
            alloc.outer_x,
            alloc.outer_y,
            w + 2,
            h + 2,
            padded,
        );
        let rect = AtlasRect {
            kind: AtlasPageKind::MaskR8,
            page: alloc.page,
            x: alloc.outer_x + 1,
            y: alloc.outer_y + 1,
            w,
            h,
            bearing_x: 0,
            bearing_y: 0,
        };
        self.tofu_cache.insert(key, rect);
        Some(rect)
    }

    /// 单源提取单个单色字形的轮廓路径（含 hinting、`FontEmbolden` 扩张与合成斜切），
    /// 供 `NativeGpuPaintSink` 矢量回退路径复用，不施加图集单瓦片 `MAX_TILE_DIM` 尺寸上限。
    ///
    /// 返回 `Ok(Some(&BezPath))` 表示含可见轮廓、`Ok(None)` 表示合法空白字符、
    /// `Err(())` 表示字体缺少轮廓（应计入 `GlyphDrawError` 并补绘豆腐块）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn extract_monochrome_outline(
        &mut self,
        font: &parley::FontData,
        glyph_id: u32,
        logical_size: f32,
        hint: bool,
        skew_tan: f32,
        embolden_amt_logical: f32,
        normalized_coords: &[i16],
    ) -> Result<Option<&BezPath>, ()> {
        if !(logical_size.is_finite() && logical_size > 0.0) {
            return Ok(None);
        }
        let smoothing = if hint {
            GlyphSmoothingMode::HintedSmooth
        } else {
            GlyphSmoothingMode::UnhintedSmooth
        };
        let norm_skew = if skew_tan.is_finite() { skew_tan } else { 0.0 };
        let norm_emb = if embolden_amt_logical.is_finite() && embolden_amt_logical > 0.0 {
            embolden_amt_logical
        } else {
            0.0
        };
        let coords = SmallCoords::from_bits_slice(normalized_coords);
        match self.prepare_monochrome_outline_raw(
            font,
            glyph_id,
            logical_size,
            smoothing,
            norm_skew,
            norm_emb,
            normalized_coords,
            coords,
        ) {
            Ok(true) => Ok(Some(&self.outline_scratch.path)),
            Ok(false) => Ok(None),
            Err(()) => Err(()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_monochrome_outline_raw(
        &mut self,
        font: &parley::FontData,
        glyph_id: u32,
        norm_size: f32,
        smoothing: GlyphSmoothingMode,
        norm_skew: f32,
        embolden_amt: f32,
        normalized_coords: &[i16],
        coords: SmallCoords,
    ) -> Result<bool, ()> {
        let use_hint = matches!(smoothing, GlyphSmoothingMode::HintedSmooth);
        let hint_key = use_hint.then_some(HintCacheKey {
            font_id: font.data.id(),
            font_index: font.index,
            size_bits: norm_size.to_bits(),
            coords,
        });
        super::glyph_outline::extract_monochrome_outline_raw(
            font,
            glyph_id,
            norm_size,
            hint_key,
            norm_skew,
            embolden_amt,
            normalized_coords,
            &mut self.hint_cache,
            &mut self.outline_scratch.path,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_monochrome_outline(
        &mut self,
        font: &parley::FontData,
        glyph_id: u32,
        norm_size: f32,
        smoothing: GlyphSmoothingMode,
        norm_skew: f32,
        embolden_amt_phys: f32,
        normalized_coords: &[i16],
        coords: SmallCoords,
    ) -> Result<OutlinePrep, MonoGlyphMiss> {
        let has_elements = self
            .prepare_monochrome_outline_raw(
                font,
                glyph_id,
                norm_size,
                smoothing,
                norm_skew,
                embolden_amt_phys,
                normalized_coords,
                coords,
            )
            .map_err(|()| MonoGlyphMiss::NoOutline)?;
        if !has_elements {
            return Ok(OutlinePrep::Empty);
        }

        let bbox = self.outline_scratch.path.bounding_box();
        if !(bbox.x0.is_finite()
            && bbox.y0.is_finite()
            && bbox.x1.is_finite()
            && bbox.y1.is_finite())
        {
            return Err(MonoGlyphMiss::OversizedOrFull);
        }
        if bbox.width() <= 0.0 || bbox.height() <= 0.0 {
            return Ok(OutlinePrep::Empty);
        }

        let min_x = bbox.x0.floor() as i64;
        let max_x = (bbox.x1.ceil() as i64).saturating_add(1);
        let min_y = bbox.y0.floor() as i64;
        let max_y = bbox.y1.ceil() as i64;
        let w_i64 = max_x.saturating_sub(min_x);
        let h_i64 = max_y.saturating_sub(min_y);
        if w_i64 <= 0 || h_i64 <= 0 {
            return Ok(OutlinePrep::Empty);
        }
        if w_i64 > i64::from(MAX_TILE_DIM)
            || h_i64 > i64::from(MAX_TILE_DIM)
            || min_x < i64::from(i16::MIN)
            || min_x > i64::from(i16::MAX)
            || min_y < i64::from(i16::MIN)
            || min_y > i64::from(i16::MAX)
        {
            return Err(MonoGlyphMiss::OversizedOrFull);
        }
        Ok(OutlinePrep::Ready {
            min_x: min_x as i32,
            min_y: min_y as i32,
            w: w_i64 as u16,
            h: h_i64 as u16,
        })
    }

    /// Lane 1（`MaskR8`）：查找或光栅化单色矢量图标至 `MaskR8` 多页图集。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn get_or_rasterize_icon_mask(
        &mut self,
        icon: &IconElement,
        layers: &[DecodedIconLayer],
        ops: &[ResolvedIconDrawOp],
        design_to_phys: f32,
    ) -> Option<AtlasSlot> {
        let Some(metrics) =
            compute_icon_tile_metrics(icon, layers, ops, design_to_phys, false, MAX_TILE_DIM)?
        else {
            return Some(AtlasSlot::Empty);
        };
        let IconTileMetrics {
            design_to_phys,
            min_x,
            min_y,
            w,
            h,
        } = metrics;
        let ops_mask_sig: Box<[IconMaskOpSig]> = ops
            .iter()
            .map(|op| IconMaskOpSig {
                layer_idx: op.layer_idx,
                is_fill: op.is_fill,
                even_odd: op.even_odd,
                stroke_width_bits: op.stroke_width_bits,
                cap: op.cap as u8,
                join: op.join as u8,
                miter_limit_bits: op.miter_limit_bits,
            })
            .collect();
        let key = IconMaskAtlasKey {
            glyph_hash: icon.glyph().content_hash(),
            glyph: icon.glyph().clone(),
            design_to_phys_bits: design_to_phys.to_bits(),
            ops_mask_sig,
            min_x: min_x as i16,
            min_y: min_y as i16,
            w,
            h,
        };
        if let Some(&slot) = self.icon_cache.get(&key) {
            if let Some(p) = slot.page() {
                self.mask_pool.pin_page(p, self.frame_seq);
            }
            return Some(slot);
        }

        let alloc = self.mask_pool.alloc_tile_with_guard(w, h, self.frame_seq)?;
        self.handle_eviction(AtlasPageKind::MaskR8, alloc.evicted_page);

        let (vb_w, _) = icon.viewbox_size();
        let pw = usize::from(w) + 2;
        let ph = usize::from(h) + 2;
        let mut padded = vec![0_u8; pw * ph];
        rasterize_icon_ops_to_plane(
            layers,
            ops,
            design_to_phys,
            vb_w,
            false,
            min_x,
            min_y,
            w,
            h,
            &mut self.strip_gen,
            &mut self.strip_storage,
            &mut padded,
            pw,
            1,
            1,
        );
        self.mask_pool.enqueue_tile_upload(
            alloc.page,
            alloc.outer_x,
            alloc.outer_y,
            w + 2,
            h + 2,
            padded,
        );

        let rect = AtlasRect {
            kind: AtlasPageKind::MaskR8,
            page: alloc.page,
            x: alloc.outer_x + 1,
            y: alloc.outer_y + 1,
            w,
            h,
            bearing_x: min_x as i16,
            bearing_y: min_y as i16,
        };
        let slot = AtlasSlot::Occupied(rect);
        self.icon_cache.insert(key, slot);
        Some(slot)
    }

    /// Lane 2（`ColorRgba8`）：查找或光栅化多色/双色调/半透明多操作图标至 `ColorRgba8` 多页图集。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn get_or_rasterize_icon_color(
        &mut self,
        icon: &IconElement,
        layers: &[DecodedIconLayer],
        ops: &[ResolvedIconDrawOp],
        design_to_phys: f32,
    ) -> Option<AtlasSlot> {
        let Some(metrics) =
            compute_icon_tile_metrics(icon, layers, ops, design_to_phys, false, MAX_TILE_DIM)?
        else {
            return Some(AtlasSlot::Empty);
        };
        let IconTileMetrics {
            design_to_phys,
            min_x,
            min_y,
            w,
            h,
        } = metrics;
        let key = IconColorAtlasKey {
            glyph_hash: icon.glyph().content_hash(),
            glyph: icon.glyph().clone(),
            design_to_phys_bits: design_to_phys.to_bits(),
            ops: ops.to_vec().into_boxed_slice(),
            min_x: min_x as i16,
            min_y: min_y as i16,
            w,
            h,
        };
        if let Some(&slot) = self.icon_color_cache.get(&key) {
            if let Some(p) = slot.page() {
                self.color_pool.pin_page(p, self.frame_seq);
            }
            return Some(slot);
        }

        let alloc = self
            .color_pool
            .alloc_tile_with_guard(w, h, self.frame_seq)?;
        self.handle_eviction(AtlasPageKind::ColorRgba8, alloc.evicted_page);

        let (vb_w, _) = icon.viewbox_size();
        let pw = usize::from(w) + 2;
        let ph = usize::from(h) + 2;
        let mut padded_rgba = vec![0_u8; pw * ph * 4];
        rasterize_icon_ops_to_premul_rgba(
            layers,
            ops,
            design_to_phys,
            vb_w,
            false,
            min_x,
            min_y,
            w,
            h,
            &mut self.strip_gen,
            &mut self.strip_storage,
            &mut padded_rgba,
            pw,
            1,
            1,
        );
        self.color_pool.enqueue_tile_upload(
            alloc.page,
            alloc.outer_x,
            alloc.outer_y,
            w + 2,
            h + 2,
            padded_rgba,
        );

        let rect = AtlasRect {
            kind: AtlasPageKind::ColorRgba8,
            page: alloc.page,
            x: alloc.outer_x + 1,
            y: alloc.outer_y + 1,
            w,
            h,
            bearing_x: min_x as i16,
            bearing_y: min_y as i16,
        };
        let slot = AtlasSlot::Occupied(rect);
        self.icon_color_cache.insert(key, slot);
        Some(slot)
    }
}

/// 将已落盘图集槽位的字形瓦片发射进前景精灵暂存缓冲并更新边界（自动接入共享 `ClipChain` 裁剪）。
#[allow(clippy::too_many_arguments)]
pub(super) fn push_atlas_glyph_sprite(
    ar: AtlasRect,
    px_floor: f64,
    py_base: f64,
    mode_flag: f32,
    text_clip_phys: [f32; 4],
    ancestor_clips: &[super::clip_chain::ClipChainNode],
    clip_dedup_floor: usize,
    clip_arena: &mut super::clip_chain::ClipChainArena,
    color_f32: [f32; 4],
    sprites: &mut Vec<super::sdf_pipeline::SpriteInstance>,
    prims: &mut Vec<super::sdf_foreground::ForegroundPrim>,
    text_stage_bounds: &mut [f32; 4],
    overall: &mut [f32; 4],
) -> Option<()> {
    let gx0 = (px_floor as f32) + f32::from(ar.bearing_x);
    let gy0 = (py_base as f32) + f32::from(ar.bearing_y);
    let gw = f32::from(ar.w);
    let gh = f32::from(ar.h);
    let gb = [gx0, gy0, gx0 + gw, gy0 + gh];
    let clipped = super::sdf_planner::intersect_rect4(gb, text_clip_phys);
    if clipped[2] <= clipped[0] || clipped[3] <= clipped[1] {
        return Some(());
    }
    let cc_ref = super::clip_chain::build_pruned_clip_chain(
        ancestor_clips,
        gb,
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        clip_dedup_floor,
        clip_arena,
    )?;
    *text_stage_bounds = super::sdf_planner::union_rect4(*text_stage_bounds, gb);
    *overall = super::sdf_planner::union_rect4(*overall, clipped);
    let si = sprites.len();
    sprites.push(super::sdf_pipeline::SpriteInstance {
        page_kind: ar.kind,
        page: ar.page,
        origin_axis_x: [gx0, gy0, gw, 0.0],
        axis_y_flags: [0.0, gh, 0.0, mode_flag],
        uv_rect: ar.uv_tight(),
        clip_rect: text_clip_phys,
        color: color_f32,
        clip_chain: [cc_ref.start, cc_ref.count, 0, 0],
    });
    prims.push(super::sdf_foreground::ForegroundPrim::Sprite(si));
    Some(())
}

/// 单色轮廓字形缺失分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MonoGlyphMiss {
    /// 字体缺少该字形轮廓，须发射确定性豆腐块并计入 `glyph_fallbacks`。
    NoOutline,
    /// 字形超出瓦片上限或图集本帧全部页均已锁定，回退上层处理。
    OversizedOrFull,
}

enum OutlinePrep {
    Empty,
    Ready {
        min_x: i32,
        min_y: i32,
        w: u16,
        h: u16,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrifa::charmap::Charmap;

    #[test]
    fn tuffy_hinted_unhinted_aliased_and_emboldened_produce_distinct_masks() {
        let blob = parley::fontique::Blob::new(std::sync::Arc::new(zenui_test_support::TUFFY));
        let font = parley::FontData::new(blob, 0);
        let font_ref = FontRef::from_index(font.data.data(), 0).expect("tuffy");
        let charmap = Charmap::new(&font_ref);
        let mut atlas = SdfMaskAtlas::new();
        atlas.begin_frame();
        let mut any_hint_diff = false;
        let mut any_embolden_wider = false;
        for ch in "Smoothing OQ8".chars() {
            let gid = charmap.map(ch).expect("gid").to_u32();
            let hinted = atlas
                .get_or_rasterize_glyph(
                    &font,
                    gid,
                    20.0,
                    GlyphSmoothingMode::HintedSmooth,
                    0,
                    0.0,
                    0.0,
                    &[],
                )
                .expect("hinted");
            let unhinted = atlas
                .get_or_rasterize_glyph(
                    &font,
                    gid,
                    20.0,
                    GlyphSmoothingMode::UnhintedSmooth,
                    0,
                    0.0,
                    0.0,
                    &[],
                )
                .expect("unhinted");
            let bold = atlas
                .get_or_rasterize_glyph(
                    &font,
                    gid,
                    20.0,
                    GlyphSmoothingMode::UnhintedSmooth,
                    0,
                    0.0,
                    0.4,
                    &[],
                )
                .expect("bold");
            let aliased = atlas
                .get_or_rasterize_glyph(
                    &font,
                    gid,
                    20.0,
                    GlyphSmoothingMode::Aliased,
                    0,
                    0.0,
                    0.0,
                    &[],
                )
                .expect("aliased");
            if let (AtlasSlot::Occupied(h), AtlasSlot::Occupied(u)) = (hinted, unhinted)
                && (h.w != u.w
                    || h.h != u.h
                    || h.bearing_x != u.bearing_x
                    || h.bearing_y != u.bearing_y)
            {
                any_hint_diff = true;
            }
            if let (AtlasSlot::Occupied(u), AtlasSlot::Occupied(b)) = (unhinted, bold)
                && (b.w > u.w || b.h > u.h)
            {
                any_embolden_wider = true;
            }
            assert!(matches!(aliased, AtlasSlot::Occupied(_) | AtlasSlot::Empty));
        }
        assert!(
            any_hint_diff,
            "hinted vs unhinted must produce distinct metrics"
        );
        assert!(
            any_embolden_wider,
            "FontEmbolden outline expansion must enlarge glyph bounding box"
        );
        assert_eq!(atlas.page_counts(), (1, 0, 0));
    }
}
