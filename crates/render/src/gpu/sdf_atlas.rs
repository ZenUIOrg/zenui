//! 原生 GPU `R8Unorm` 单色字形与矢量图标共享掩码图集（`#![forbid(unsafe_code)]`）。
//!
//! 将单色字形（`skrifa` 轮廓 + `vello_common::StripGenerator` 解析覆盖率）与 24×24 矢量图标
//! （含旋转/镜像场景的未旋转物理分辨率缓存）统一打包至单张惰性分配的 `1024×1024 R8Unorm`
//! 纹理（1 MiB CPU 镜像 + 1 MiB GPU 纹理），每块瓦片四周保留 1px 零值保护环以支持
//! `s_nearest`（像素对齐字形/图标）与 `s_linear`（旋转/亚像素精灵）零串色硬件采样。
//!
//! 帧安全复位不变量：
//! - 帧中图集满时只置位 `needs_reset = true` 并对溢出条目返回 `None`（由调用方局部回退 Vello），
//!   绝不在帧中清空已发射精灵引用的旧像素；
//! - 下一帧入口 [`SdfMaskAtlas::begin_frame`] 统一清空货架与缓存表并递增 `generation`，
//!   局部增量规划器核对 `generation` 防止复用陈旧 UV。

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{
    DrawSettings, Engine, HintingInstance, HintingOptions, OutlinePen, SmoothMode, Target,
};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider};
use vello_common::fearless_simd::Level;
use vello_common::geometry::RectU16;
use vello_common::kurbo::{Affine, BezPath, Cap, Join, Shape, Stroke};
use vello_common::peniko::Fill;
use vello_common::strip::{StripAlphaFillSegment, StripFillSegment, visit_strip_fill_segments};
use vello_common::strip_generator::{StripGenerator, StripStorage};
use zenui_gpu::{
    AddressMode, BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId,
    BindSlotResource, BindingSlotKind, Extent3d, FilterMode, Origin3d, RenderDevice,
    SamplerDescriptor, SamplerId, ShaderStageFlags, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureFormat,
    TextureId, TextureUsages, TextureViewDescriptor, TextureViewId,
};

use super::wgpu_backend::WgpuDevice;
use zenui_style::cascade::FontSmoothingVal;

use crate::icon::{ICON_DESIGN_SIZE, IconElement, IconShape};

/// 图集边长（1024×1024 `R8Unorm` = 1 MiB）。
pub(super) const ATLAS_DIM: u32 = 1024;
const ATLAS_DIM_F32: f32 = ATLAS_DIM as f32;
/// 单个字形或图标内容瓦片最大边长（含 1px 保护环后最多 258px）；超大字形/图标回退 Vello。
pub(super) const MAX_TILE_DIM: u16 = 256;
/// `HintingInstance` 小型缓存上限，避免每字形重复构建 TrueType 提示器。
const MAX_HINT_CACHE_ENTRIES: usize = 16;

/// 与 `glifo 0.5.0` 完全一致的垂直平滑提示参数，确保字形基线与笔画对齐 0-LSB 契合。
const HINTING_OPTIONS: HintingOptions = HintingOptions {
    engine: Engine::AutoFallback,
    target: Target::Smooth {
        mode: SmoothMode::Lcd,
        symmetric_rendering: false,
        preserve_linear_metrics: true,
    },
};

/// 图集纹理与采样器所在的 GPU 绑定资源（首次有精灵上传时惰性创建）。
struct AtlasGpuResources {
    device: WgpuDevice,
    texture: TextureId,
    view: TextureViewId,
    nearest: SamplerId,
    linear: SamplerId,
    bind_group: BindGroupId,
}

impl Drop for AtlasGpuResources {
    fn drop(&mut self) {
        self.device.destroy_bind_group(self.bind_group);
        self.device.destroy_sampler(self.linear);
        self.device.destroy_sampler(self.nearest);
        self.device.destroy_texture_view(self.view);
        self.device.destroy_texture(self.texture);
    }
}

/// 单行货架分配记录。
#[derive(Clone, Copy, Debug)]
struct Shelf {
    y: u16,
    height: u16,
    cursor_x: u16,
}

/// 轻量可变字体坐标存储（静态字体与 ≤4 轴可变字体零堆分配）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SmallCoords {
    inline: [i16; 4],
    len: u8,
    overflow: Option<Box<[i16]>>,
}

impl SmallCoords {
    fn from_bits_slice(coords: &[i16]) -> Self {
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
    /// `Auto | SubpixelAntialiased`：垂直提示 + 解析抗锯齿 + 基线 `.round()`。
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

/// 已分配内容瓦片在图集中的像素坐标（不含外围 1px 零值保护环）及相对基线/原点的整型偏移。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AtlasRect {
    /// 内容左上角在图集中的 X 坐标（`>= 1`，`x - 1` 为左侧保护像素）。
    pub(super) x: u16,
    /// 内容左上角在图集中的 Y 坐标（`>= 1`，`y - 1` 为顶侧保护像素）。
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
    coords: SmallCoords,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct HintCacheKey {
    font_id: u64,
    font_index: u32,
    size_bits: u32,
    coords: SmallCoords,
}

#[derive(Clone, Debug)]
struct IconAtlasKey {
    shape_hash: u64,
    shape: IconShape,
    design_to_phys_bits: u32,
    stroke_bits: u32,
    fill_explicit: bool,
    stroke_explicit: bool,
    has_fill_paint: bool,
    has_stroke_paint: bool,
    min_x: i16,
    min_y: i16,
    w: u16,
    h: u16,
}

impl PartialEq for IconAtlasKey {
    fn eq(&self, other: &Self) -> bool {
        self.shape_hash == other.shape_hash
            && self.design_to_phys_bits == other.design_to_phys_bits
            && self.stroke_bits == other.stroke_bits
            && self.fill_explicit == other.fill_explicit
            && self.stroke_explicit == other.stroke_explicit
            && self.has_fill_paint == other.has_fill_paint
            && self.has_stroke_paint == other.has_stroke_paint
            && self.min_x == other.min_x
            && self.min_y == other.min_y
            && self.w == other.w
            && self.h == other.h
            && self.shape == other.shape
    }
}

impl Eq for IconAtlasKey {}

impl Hash for IconAtlasKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.shape_hash.hash(state);
        self.design_to_phys_bits.hash(state);
        self.stroke_bits.hash(state);
        self.fill_explicit.hash(state);
        self.stroke_explicit.hash(state);
        self.has_fill_paint.hash(state);
        self.has_stroke_paint.hash(state);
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

impl OutlinePen for OutlinePath {
    #[inline]
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to((f64::from(x), f64::from(y)));
    }

    #[inline]
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to((f64::from(x), f64::from(y)));
    }

    #[inline]
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.path.curve_to(
            (f64::from(cx0), f64::from(cy0)),
            (f64::from(cx1), f64::from(cy1)),
            (f64::from(x), f64::from(y)),
        );
    }

    #[inline]
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.path
            .quad_to((f64::from(cx), f64::from(cy)), (f64::from(x), f64::from(y)));
    }

    #[inline]
    fn close(&mut self) {
        self.path.close_path();
    }
}

/// 挂在 [`super::GpuRenderer`] 内的 `R8Unorm` 共享掩码图集与 CPU 解析光栅化器。
pub(super) struct SdfMaskAtlas {
    /// 惰性分配的 1 MiB CPU 阴影缓冲（无字形/图标场景不分配）。
    cpu_pixels: Vec<u8>,
    shelves: Vec<Shelf>,
    next_y: u16,
    dirty_rect: Option<[u32; 4]>,
    needs_reset: bool,
    generation: u64,
    glyph_cache: HashMap<GlyphAtlasKey, AtlasSlot>,
    icon_cache: HashMap<IconAtlasKey, AtlasSlot>,
    hint_cache: Vec<(HintCacheKey, HintingInstance)>,
    outline_scratch: OutlinePath,
    strip_gen: StripGenerator,
    strip_storage: StripStorage,
    gpu: Option<AtlasGpuResources>,
}

impl SdfMaskAtlas {
    pub(super) fn new() -> Self {
        Self {
            cpu_pixels: Vec::new(),
            shelves: Vec::new(),
            next_y: 0,
            dirty_rect: None,
            needs_reset: false,
            generation: 1,
            glyph_cache: HashMap::new(),
            icon_cache: HashMap::new(),
            hint_cache: Vec::new(),
            outline_scratch: OutlinePath::default(),
            strip_gen: StripGenerator::new(64, 64, Level::new()),
            strip_storage: StripStorage::default(),
            gpu: None,
        }
    }

    /// 创建供 `sdf_sprite.wgsl` 管线布局与图集实例共享的 `@group(1)` 布局。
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

    /// 图集代数（复位时单调递增），供增量规划缓存核验 UV 有效性。
    #[inline]
    pub(super) const fn generation(&self) -> u64 {
        self.generation
    }

    /// 帧首调用：若上一帧发生图集溢出，清空货架/缓存表并将 CPU/GPU 像素全量归零，
    /// 确保双线性采样在 1px 保护环外侧 0.5px 处绝不会混入上一代陈旧像素。
    pub(super) fn begin_frame(&mut self) {
        if self.needs_reset {
            self.shelves.clear();
            self.next_y = 0;
            if !self.cpu_pixels.is_empty() {
                self.cpu_pixels.fill(0);
            }
            self.dirty_rect = self.gpu.is_some().then_some([0, 0, ATLAS_DIM, ATLAS_DIM]);
            self.glyph_cache.clear();
            self.icon_cache.clear();
            self.needs_reset = false;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// 首次使用时惰性分配 GPU `R8Unorm` 纹理与采样器，并将本帧合并脏矩形一次性上传。
    pub(super) fn flush_to_gpu(
        &mut self,
        device: &WgpuDevice,
        bgl: BindSlotLayoutId,
    ) -> Option<BindGroupId> {
        if self.cpu_pixels.is_empty() {
            return self.gpu.as_ref().map(|g| g.bind_group);
        }
        if self.gpu.is_none() {
            let texture = device
                .create_texture(&TextureDescriptor::d2(
                    Some("zenui sdf mask atlas r8"),
                    ATLAS_DIM,
                    ATLAS_DIM,
                    TextureFormat::R8Unorm,
                    TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                ))
                .expect("sdf atlas texture");
            let view = device
                .create_texture_view(texture, &TextureViewDescriptor::default())
                .expect("sdf atlas view");
            let nearest = device
                .create_sampler(&SamplerDescriptor {
                    label: Some("zenui sdf atlas nearest"),
                    address_mode_u: AddressMode::ClampToEdge,
                    address_mode_v: AddressMode::ClampToEdge,
                    address_mode_w: AddressMode::ClampToEdge,
                    mag_filter: FilterMode::Nearest,
                    min_filter: FilterMode::Nearest,
                    mipmap_filter: FilterMode::Nearest,
                })
                .expect("sdf atlas nearest sampler");
            let linear = device
                .create_sampler(&SamplerDescriptor {
                    label: Some("zenui sdf atlas linear"),
                    address_mode_u: AddressMode::ClampToEdge,
                    address_mode_v: AddressMode::ClampToEdge,
                    address_mode_w: AddressMode::ClampToEdge,
                    mag_filter: FilterMode::Linear,
                    min_filter: FilterMode::Linear,
                    mipmap_filter: FilterMode::Nearest,
                })
                .expect("sdf atlas linear sampler");
            let bind_group = device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui sdf atlas bg"),
                    layout: bgl,
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::TextureView(view),
                        },
                        BindSlotEntry {
                            binding: 1,
                            resource: BindSlotResource::Sampler(nearest),
                        },
                        BindSlotEntry {
                            binding: 2,
                            resource: BindSlotResource::Sampler(linear),
                        },
                    ],
                })
                .expect("sdf atlas bind group");
            self.gpu = Some(AtlasGpuResources {
                device: device.clone(),
                texture,
                view,
                nearest,
                linear,
                bind_group,
            });
        }

        let gpu = self.gpu.as_ref().expect("atlas gpu initialized");
        if let Some([x0, y0, x1, y1]) = self.dirty_rect.take() {
            let w = x1 - x0;
            let h = y1 - y0;
            if w > 0 && h > 0 {
                let start = (y0 * ATLAS_DIM + x0) as usize;
                device
                    .write_texture_region(
                        TextureCopyOrigin {
                            texture: gpu.texture,
                            mip_level: 0,
                            origin: Origin3d::d2(x0, y0),
                        },
                        &self.cpu_pixels[start..],
                        TextureDataLayout {
                            offset: 0,
                            bytes_per_row: ATLAS_DIM,
                            rows_per_image: Some(h),
                        },
                        Extent3d::d2(w, h),
                    )
                    .expect("sdf atlas upload");
            }
        }
        Some(gpu.bind_group)
    }

    #[inline]
    pub(super) fn bind_group(&self) -> Option<BindGroupId> {
        self.gpu.as_ref().map(|g| g.bind_group)
    }

    /// 当 `SdfPipelines` 因格式变化被重建前释放引用旧 `atlas_bgl` 的 GPU 绑定组与纹理，并在下次冲刷时整页重传。
    pub(super) fn clear_gpu_for_layout_change(&mut self) {
        if self.gpu.take().is_some() && !self.cpu_pixels.is_empty() {
            self.dirty_rect = Some([0, 0, ATLAS_DIM, ATLAS_DIM]);
        }
    }

    /// 查找或光栅化单个单色轮廓字形。
    ///
    /// 返回 `None` 表示字体缺少轮廓（须回退 Vello 以保留 `glyph_fallbacks` 计数与占位盒）、
    /// 瓦片超限（`> 256px`）或图集本帧已满。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn get_or_rasterize_glyph(
        &mut self,
        font: &parley::FontData,
        glyph_id: u32,
        phys_size: f32,
        smoothing: GlyphSmoothingMode,
        subpixel_x: u8,
        skew_tan: f32,
        normalized_coords: &[i16],
    ) -> Option<AtlasSlot> {
        if !(phys_size.is_finite() && phys_size > 0.0 && phys_size <= 256.0) {
            return None;
        }
        let norm_size = if phys_size == 0.0 { 0.0 } else { phys_size };
        let norm_skew = if skew_tan == 0.0 || !skew_tan.is_finite() {
            0.0
        } else {
            skew_tan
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
            coords: coords.clone(),
        };
        if let Some(&slot) = self.glyph_cache.get(&key) {
            return Some(slot);
        }

        let font_ref = FontRef::from_index(font.data.data(), font.index).ok()?;
        let outlines = font_ref.outline_glyphs();
        let outline = outlines.get(GlyphId::from(glyph_id))?;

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

        let mut unhinted_scale = 1.0_f64;
        self.outline_scratch.path.truncate(0);
        let draw_ok = match smoothing {
            GlyphSmoothingMode::HintedSmooth => {
                let hint_key = HintCacheKey {
                    font_id: font.data.id(),
                    font_index: font.index,
                    size_bits: norm_size.to_bits(),
                    coords,
                };
                let hinter = get_or_create_hinter(
                    &mut self.hint_cache,
                    hint_key,
                    &outlines,
                    norm_size,
                    skrifa_coords,
                )?;
                outline
                    .draw(
                        DrawSettings::hinted(hinter, false),
                        &mut self.outline_scratch,
                    )
                    .is_ok()
            }
            GlyphSmoothingMode::UnhintedSmooth | GlyphSmoothingMode::Aliased => {
                // 与 `glifo::GlyphScaleProperties` 一致：非提示模式按 `upem` 提取连续无量化轮廓再按
                // `phys_size / upem` 浮点缩放，避免 `Size::new(phys_size)` 引入 F26Dot6 1/64 量化偏移。
                let upem = f32::from(font_ref.head().ok()?.units_per_em());
                if !(upem.is_finite() && upem > 0.0) {
                    return None;
                }
                unhinted_scale = f64::from(norm_size / upem);
                outline
                    .draw(
                        DrawSettings::unhinted(Size::new(upem), LocationRef::new(skrifa_coords)),
                        &mut self.outline_scratch,
                    )
                    .is_ok()
            }
        };
        if !draw_ok {
            return None;
        }

        if self.outline_scratch.path.elements().is_empty() {
            self.glyph_cache.insert(key, AtlasSlot::Empty);
            return Some(AtlasSlot::Empty);
        }

        // 与 `glifo` 一致：按 `unhinted_scale` 缩放并翻转 Y 轴（字体 Y 向上 -> 屏幕 Y 向下），再施加水平合成斜切。
        let scale_flip = Affine::scale_non_uniform(unhinted_scale, -unhinted_scale);
        let flip_skew = if norm_skew != 0.0 {
            Affine::skew(-f64::from(norm_skew), 0.0) * scale_flip
        } else {
            scale_flip
        };
        self.outline_scratch.path.apply_affine(flip_skew);
        let bbox = self.outline_scratch.path.bounding_box();
        if !(bbox.x0.is_finite()
            && bbox.y0.is_finite()
            && bbox.x1.is_finite()
            && bbox.y1.is_finite())
        {
            return None;
        }
        if bbox.width() <= 0.0 || bbox.height() <= 0.0 {
            self.glyph_cache.insert(key, AtlasSlot::Empty);
            return Some(AtlasSlot::Empty);
        }

        let min_x = bbox.x0.floor() as i64;
        let max_x = (bbox.x1.ceil() as i64).saturating_add(1);
        let min_y = bbox.y0.floor() as i64;
        let max_y = bbox.y1.ceil() as i64;
        let w_i64 = max_x.saturating_sub(min_x);
        let h_i64 = max_y.saturating_sub(min_y);
        if w_i64 <= 0 || h_i64 <= 0 {
            self.glyph_cache.insert(key, AtlasSlot::Empty);
            return Some(AtlasSlot::Empty);
        }
        if w_i64 > i64::from(MAX_TILE_DIM)
            || h_i64 > i64::from(MAX_TILE_DIM)
            || min_x < i64::from(i16::MIN)
            || min_x > i64::from(i16::MAX)
            || min_y < i64::from(i16::MIN)
            || min_y > i64::from(i16::MAX)
        {
            return None;
        }

        let w = w_i64 as u16;
        let h = h_i64 as u16;
        let min_x = min_x as i32;
        let min_y = min_y as i32;
        let (slot_x, slot_y) = self.alloc_tile_with_guard(w, h)?;
        let content_x = slot_x + 1;
        let content_y = slot_y + 1;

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
        blit_strips_to_atlas(
            &mut self.cpu_pixels,
            &self.strip_storage,
            content_x,
            content_y,
            w,
            h,
            false,
        );

        let rect = AtlasRect {
            x: content_x,
            y: content_y,
            w,
            h,
            bearing_x: min_x as i16,
            bearing_y: min_y as i16,
        };
        let slot = AtlasSlot::Occupied(rect);
        self.glyph_cache.insert(key, slot);
        Some(slot)
    }

    /// 查找或光栅化单个单色矢量图标（按未旋转物理尺寸缓存一次，旋转动画每帧 100% 命中）。
    ///
    /// 调用方须已校验：图标为各向同性正交变换（允许旋转与镜像）、颜色一致且多路径半透明场景已回退。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn get_or_rasterize_icon(
        &mut self,
        icon: &IconElement,
        phys_scale: f32,
        fill_explicit: bool,
        stroke_explicit: bool,
        has_fill_paint: bool,
        has_stroke_paint: bool,
    ) -> Option<AtlasSlot> {
        let Some(metrics) = compute_icon_tile_metrics(
            icon,
            phys_scale,
            fill_explicit,
            stroke_explicit,
            has_fill_paint,
            has_stroke_paint,
            MAX_TILE_DIM,
        )?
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
        let design_stroke = if icon.stroke() == 0.0 {
            0.0
        } else {
            icon.stroke()
        };
        let key = IconAtlasKey {
            shape_hash: icon.shape().content_hash(),
            shape: icon.shape().clone(),
            design_to_phys_bits: design_to_phys.to_bits(),
            stroke_bits: design_stroke.to_bits(),
            fill_explicit,
            stroke_explicit,
            has_fill_paint,
            has_stroke_paint,
            min_x: min_x as i16,
            min_y: min_y as i16,
            w,
            h,
        };
        if let Some(&slot) = self.icon_cache.get(&key) {
            return Some(slot);
        }

        let (slot_x, slot_y) = self.alloc_tile_with_guard(w, h)?;
        let content_x = slot_x + 1;
        let content_y = slot_y + 1;

        rasterize_icon_to_plane(
            icon,
            design_to_phys,
            design_stroke,
            fill_explicit,
            stroke_explicit,
            has_fill_paint,
            has_stroke_paint,
            min_x,
            min_y,
            w,
            h,
            &mut self.strip_gen,
            &mut self.strip_storage,
            &mut self.cpu_pixels,
            ATLAS_DIM as usize,
            content_x,
            content_y,
        );

        let rect = AtlasRect {
            x: content_x,
            y: content_y,
            w,
            h,
            bearing_x: min_x as i16,
            bearing_y: min_y as i16,
        };
        let slot = AtlasSlot::Occupied(rect);
        self.icon_cache.insert(key, slot);
        Some(slot)
    }

    /// 分配 `(w + 2) × (h + 2)`（含四周 1px 透明保护环）区域并抹零该区域、并入脏矩形。
    fn alloc_tile_with_guard(&mut self, w: u16, h: u16) -> Option<(u16, u16)> {
        let alloc_w = w.checked_add(2)?;
        let alloc_h = h.checked_add(2)?;
        if u32::from(alloc_w) > ATLAS_DIM || u32::from(alloc_h) > ATLAS_DIM {
            return None;
        }
        let Some((x, y)) = self.shelf_alloc(alloc_w, alloc_h) else {
            self.needs_reset = true;
            return None;
        };

        if self.cpu_pixels.is_empty() {
            self.cpu_pixels.resize((ATLAS_DIM * ATLAS_DIM) as usize, 0);
        }

        // 抹零本次分配的整块区域（内容 + 1px 保护环），保证复位复用后无陈旧像素残留。
        let x0 = usize::from(x);
        let aw = usize::from(alloc_w);
        let stride = ATLAS_DIM as usize;
        for row in 0..usize::from(alloc_h) {
            let off = (usize::from(y) + row) * stride + x0;
            self.cpu_pixels[off..off + aw].fill(0);
        }

        let rx0 = u32::from(x);
        let ry0 = u32::from(y);
        let rx1 = rx0 + u32::from(alloc_w);
        let ry1 = ry0 + u32::from(alloc_h);
        self.dirty_rect = Some(match self.dirty_rect {
            Some([dx0, dy0, dx1, dy1]) => [dx0.min(rx0), dy0.min(ry0), dx1.max(rx1), dy1.max(ry1)],
            None => [rx0, ry0, rx1, ry1],
        });
        Some((x, y))
    }

    fn shelf_alloc(&mut self, alloc_w: u16, alloc_h: u16) -> Option<(u16, u16)> {
        // 选择高度最贴合（`h <= shelf.height <= h * 2`）且剩余宽度足够的货架，减少纵向上界浪费。
        let mut best_idx: Option<usize> = None;
        let mut best_waste = u16::MAX;
        for (i, shelf) in self.shelves.iter().enumerate() {
            if alloc_h <= shelf.height
                && shelf.height <= alloc_h.saturating_mul(2).max(alloc_h + 8)
                && u32::from(shelf.cursor_x) + u32::from(alloc_w) <= ATLAS_DIM
            {
                let waste = shelf.height - alloc_h;
                if waste < best_waste {
                    best_waste = waste;
                    best_idx = Some(i);
                    if waste == 0 {
                        break;
                    }
                }
            }
        }
        if let Some(i) = best_idx {
            let shelf = &mut self.shelves[i];
            let x = shelf.cursor_x;
            let y = shelf.y;
            shelf.cursor_x += alloc_w;
            return Some((x, y));
        }

        if u32::from(self.next_y) + u32::from(alloc_h) > ATLAS_DIM {
            return None;
        }
        let y = self.next_y;
        self.next_y += alloc_h;
        self.shelves.push(Shelf {
            y,
            height: alloc_h,
            cursor_x: alloc_w,
        });
        Some((0, y))
    }
}

fn get_or_create_hinter<'a>(
    cache: &'a mut Vec<(HintCacheKey, HintingInstance)>,
    key: HintCacheKey,
    outlines: &skrifa::outline::OutlineGlyphCollection<'_>,
    size: f32,
    coords: &[NormalizedCoord],
) -> Option<&'a HintingInstance> {
    if let Some(pos) = cache.iter().position(|(k, _)| *k == key) {
        if pos + 1 != cache.len() {
            let entry = cache.remove(pos);
            cache.push(entry);
        }
        return cache.last().map(|(_, h)| h);
    }
    let hinter = HintingInstance::new(
        outlines,
        Size::new(size),
        LocationRef::new(coords),
        HINTING_OPTIONS,
    )
    .ok()?;
    if cache.len() >= MAX_HINT_CACHE_ENTRIES {
        cache.remove(0);
    }
    cache.push((key, hinter));
    cache.last().map(|(_, h)| h)
}

#[inline]
fn blend_coverage_src_over(dst: u8, src: u8) -> u8 {
    if src == 0 || dst == 255 {
        return dst;
    }
    if dst == 0 || src == 255 {
        return src;
    }
    let rem = 255_u32 - u32::from(dst);
    let add = (u32::from(src) * rem + 127) / 255;
    (u32::from(dst) + add).min(255) as u8
}

/// 将 `vello_common::StripStorage` 中的 4×4 列优先覆盖率段写入图集 CPU 缓冲。
fn blit_strips_to_atlas(
    cpu_pixels: &mut [u8],
    storage: &StripStorage,
    dst_x: u16,
    dst_y: u16,
    w: u16,
    h: u16,
    src_over: bool,
) {
    blit_strips_to_plane(
        cpu_pixels,
        ATLAS_DIM as usize,
        storage,
        dst_x,
        dst_y,
        w,
        h,
        src_over,
    );
}

#[allow(clippy::too_many_arguments)]
fn blit_strips_to_plane(
    cpu_pixels: &mut [u8],
    stride: usize,
    storage: &StripStorage,
    dst_x: u16,
    dst_y: u16,
    w: u16,
    h: u16,
    src_over: bool,
) {
    let tile_bounds = RectU16::new(0, 0, w.div_ceil(4), h.div_ceil(4));
    let alphas = &storage.alphas;
    let ox = usize::from(dst_x);
    let oy = usize::from(dst_y);
    let wu = usize::from(w);
    let hu = usize::from(h);

    let mut pixels_ctx: &mut [u8] = cpu_pixels;
    visit_strip_fill_segments(
        &storage.strips,
        tile_bounds,
        &mut pixels_ctx,
        |pixels, seg: StripAlphaFillSegment| {
            let base = seg.alpha_idx as usize;
            let x0 = usize::from(seg.fill.x0());
            let x1 = usize::from(seg.fill.x1());
            let y0 = usize::from(seg.fill.y());
            let cols = x1.saturating_sub(x0);
            for dx in 0..cols {
                let px = x0 + dx;
                if px >= wu {
                    break;
                }
                let col_off = base + dx * 4;
                if col_off + 4 > alphas.len() {
                    break;
                }
                for row in 0..4 {
                    let py = y0 + row;
                    if py >= hu {
                        break;
                    }
                    let cov = alphas[col_off + row];
                    if cov == 0 {
                        continue;
                    }
                    let idx = (oy + py) * stride + (ox + px);
                    pixels[idx] = if src_over {
                        blend_coverage_src_over(pixels[idx], cov)
                    } else {
                        cov
                    };
                }
            }
        },
        |pixels, seg: StripFillSegment| {
            let x0 = usize::from(seg.x0()).min(wu);
            let x1 = usize::from(seg.x1()).min(wu);
            let y0 = usize::from(seg.y()).min(hu);
            let y1 = (usize::from(seg.y()) + 4).min(hu);
            for py in y0..y1 {
                let row_start = (oy + py) * stride + ox;
                pixels[row_start + x0..row_start + x1].fill(255);
            }
        },
    );
}

#[derive(Clone, Copy)]
struct IconTileMetrics {
    design_to_phys: f32,
    min_x: i32,
    min_y: i32,
    w: u16,
    h: u16,
}

/// 校验并计算矢量图标未旋转物理瓦片尺寸与偏移（`SdfMaskAtlas` 与合成器精灵单源共用）。
///
/// 返回 `None` 表示越界、非有限或超限须回退；`Some(None)` 表示无可见像素；`Some(Some(m))` 表示可光栅化。
#[allow(clippy::too_many_arguments)]
fn compute_icon_tile_metrics(
    icon: &IconElement,
    phys_scale: f32,
    fill_explicit: bool,
    stroke_explicit: bool,
    has_fill_paint: bool,
    has_stroke_paint: bool,
    max_dim: u16,
) -> Option<Option<IconTileMetrics>> {
    let icon_scale = icon.scale();
    if !(icon_scale.is_finite() && icon_scale > 0.0 && phys_scale.is_finite() && phys_scale > 0.0) {
        return None;
    }
    let design_to_phys = icon_scale * phys_scale;
    if !(design_to_phys.is_finite() && design_to_phys > 0.0) {
        return None;
    }

    let rect = icon.rect();
    let side = ICON_DESIGN_SIZE * icon_scale;
    let origin_x = rect.x + (rect.width - side) * 0.5;
    let origin_y = rect.y + (rect.height - side) * 0.5;
    let half = icon.stroke_width() * 0.5;
    let clip_x0 = ((rect.x - half) - origin_x) * phys_scale;
    let clip_y0 = ((rect.y - half) - origin_y) * phys_scale;
    let clip_x1 = ((rect.right() + half) - origin_x) * phys_scale;
    let clip_y1 = ((rect.bottom() + half) - origin_y) * phys_scale;
    if !(clip_x0.is_finite() && clip_y0.is_finite() && clip_x1.is_finite() && clip_y1.is_finite()) {
        return None;
    }

    let clip_design_x0 = f64::from(clip_x0 / design_to_phys);
    let clip_design_y0 = f64::from(clip_y0 / design_to_phys);
    let clip_design_x1 = f64::from(clip_x1 / design_to_phys);
    let clip_design_y1 = f64::from(clip_y1 / design_to_phys);
    let half_design = f64::from(icon.stroke()) * 0.5;
    let mut has_any_draw = false;
    for path in icon.shape().paths() {
        let should_fill = path.is_filled() || fill_explicit;
        let should_stroke = !path.is_filled() || stroke_explicit;
        let draw_fill = should_fill && has_fill_paint;
        let draw_stroke = should_stroke && icon.stroke() > 0.0 && has_stroke_paint;
        if !draw_fill && !draw_stroke {
            continue;
        }
        let bez = path.design_bez_path();
        if bez.elements().is_empty() {
            continue;
        }
        let pad = if draw_stroke { half_design } else { 0.0 };
        let bb = bez.bounding_box();
        if !(bb.x0.is_finite() && bb.y0.is_finite() && bb.x1.is_finite() && bb.y1.is_finite()) {
            return None;
        }
        if bb.x0 - pad < clip_design_x0 - 1e-3
            || bb.y0 - pad < clip_design_y0 - 1e-3
            || bb.x1 + pad > clip_design_x1 + 1e-3
            || bb.y1 + pad > clip_design_y1 + 1e-3
        {
            return None;
        }
        has_any_draw = true;
    }
    if !has_any_draw {
        return Some(None);
    }

    let min_x = clip_x0.floor() as i64;
    let min_y = clip_y0.floor() as i64;
    let max_x = clip_x1.ceil() as i64;
    let max_y = clip_y1.ceil() as i64;
    let w_i64 = max_x.saturating_sub(min_x);
    let h_i64 = max_y.saturating_sub(min_y);
    if w_i64 <= 0 || h_i64 <= 0 {
        return Some(None);
    }
    if w_i64 > i64::from(max_dim)
        || h_i64 > i64::from(max_dim)
        || min_x < i64::from(i16::MIN)
        || min_x > i64::from(i16::MAX)
        || min_y < i64::from(i16::MIN)
        || min_y > i64::from(i16::MAX)
    {
        return None;
    }
    Some(Some(IconTileMetrics {
        design_to_phys,
        min_x: min_x as i32,
        min_y: min_y as i32,
        w: w_i64 as u16,
        h: h_i64 as u16,
    }))
}

#[allow(clippy::too_many_arguments)]
fn rasterize_icon_to_plane(
    icon: &IconElement,
    design_to_phys: f32,
    design_stroke: f32,
    fill_explicit: bool,
    stroke_explicit: bool,
    has_fill_paint: bool,
    has_stroke_paint: bool,
    min_x: i32,
    min_y: i32,
    w: u16,
    h: u16,
    strip_gen: &mut StripGenerator,
    strip_storage: &mut StripStorage,
    plane: &mut [u8],
    plane_stride: usize,
    dst_x: u16,
    dst_y: u16,
) {
    let transform = Affine::translate((-f64::from(min_x), -f64::from(min_y)))
        * Affine::scale(f64::from(design_to_phys));
    let stroke_style = Stroke::new(f64::from(design_stroke))
        .with_caps(Cap::Round)
        .with_join(Join::Round);
    let mut first_op = true;
    for path in icon.shape().paths() {
        let bez = path.design_bez_path();
        if bez.elements().is_empty() {
            continue;
        }
        let should_fill = path.is_filled() || fill_explicit;
        let should_stroke = !path.is_filled() || stroke_explicit;
        if should_fill && has_fill_paint {
            strip_gen.reset(w, h);
            strip_storage.clear();
            strip_gen.generate_filled_path(
                bez.elements().iter().copied(),
                Fill::NonZero,
                transform,
                None,
                strip_storage,
                None,
            );
            blit_strips_to_plane(
                plane,
                plane_stride,
                strip_storage,
                dst_x,
                dst_y,
                w,
                h,
                !first_op,
            );
            first_op = false;
        }
        if should_stroke && design_stroke > 0.0 && has_stroke_paint {
            strip_gen.reset(w, h);
            strip_storage.clear();
            strip_gen.generate_stroked_path(
                bez.elements().iter().copied(),
                &stroke_style,
                transform,
                None,
                strip_storage,
                None,
            );
            blit_strips_to_plane(
                plane,
                plane_stride,
                strip_storage,
                dst_x,
                dst_y,
                w,
                h,
                !first_op,
            );
            first_op = false;
        }
    }
}

/// 校验合成器离载图标是否满足物理瓦片尺寸与轮廓裁剪守卫（单源复用 `SdfMaskAtlas` 判定）。
pub(crate) fn can_rasterize_compositor_icon(
    sprite: &crate::scene::CompositorSpriteSpec,
    max_dim: u16,
) -> Option<bool> {
    compute_icon_tile_metrics(
        &sprite.icon,
        sprite.dpi_scale,
        sprite.fill_explicit,
        sprite.stroke_explicit,
        sprite.has_fill,
        sprite.has_stroke,
        max_dim,
    )
    .map(|opt| opt.is_some())
}

/// 为原生平台合成器（如 DirectComposition）将未旋转 0° 矢量图标光栅化为带 1px 透明保护环的
/// 预乘 `BGRA8` 像素瓦片，覆盖率与着色舍入同源对齐 `SdfMaskAtlas` 与 `sdf_sprite.wgsl`。
pub fn rasterize_compositor_icon_bgra(
    sprite: &crate::scene::CompositorSpriteSpec,
) -> Option<crate::scene::RasterizedCompositorSprite> {
    let metrics = compute_icon_tile_metrics(
        &sprite.icon,
        sprite.dpi_scale,
        sprite.fill_explicit,
        sprite.stroke_explicit,
        sprite.has_fill,
        sprite.has_stroke,
        crate::scene::MAX_COMPOSITOR_SPRITE_DIM,
    )??;
    let pw = usize::from(metrics.w) + 2;
    let ph = usize::from(metrics.h) + 2;
    let mut alpha_plane = vec![0_u8; pw * ph];
    let mut strip_gen = StripGenerator::new(metrics.w, metrics.h, Level::new());
    let mut strip_storage = StripStorage::default();
    let design_stroke = if sprite.icon.stroke() == 0.0 {
        0.0
    } else {
        sprite.icon.stroke()
    };
    rasterize_icon_to_plane(
        &sprite.icon,
        metrics.design_to_phys,
        design_stroke,
        sprite.fill_explicit,
        sprite.stroke_explicit,
        sprite.has_fill,
        sprite.has_stroke,
        metrics.min_x,
        metrics.min_y,
        metrics.w,
        metrics.h,
        &mut strip_gen,
        &mut strip_storage,
        &mut alpha_plane,
        pw,
        1,
        1,
    );

    let [r, g, b, tint_a] = sprite.effective_tint_srgb;
    let mut premul_bgra = vec![0_u8; pw * ph * 4];
    for (i, &cov) in alpha_plane.iter().enumerate() {
        if cov == 0 || tint_a == 0 {
            continue;
        }
        let a_eff = ((u32::from(cov) * u32::from(tint_a) + 127) / 255) as u8;
        if a_eff == 0 {
            continue;
        }
        let off = i * 4;
        premul_bgra[off] = ((u32::from(b) * u32::from(a_eff) + 127) / 255) as u8;
        premul_bgra[off + 1] = ((u32::from(g) * u32::from(a_eff) + 127) / 255) as u8;
        premul_bgra[off + 2] = ((u32::from(r) * u32::from(a_eff) + 127) / 255) as u8;
        premul_bgra[off + 3] = a_eff;
    }

    Some(crate::scene::RasterizedCompositorSprite {
        width: metrics.w,
        height: metrics.h,
        bearing_x: metrics.min_x as i16,
        bearing_y: metrics.min_y as i16,
        premul_bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrifa::charmap::Charmap;

    #[test]
    fn tuffy_hinted_vs_unhinted_vs_aliased_produce_distinct_masks() {
        let blob = parley::fontique::Blob::new(std::sync::Arc::new(zenui_test_support::TUFFY));
        let font = parley::FontData::new(blob, 0);
        let font_ref = FontRef::from_index(font.data.data(), 0).expect("tuffy");
        let charmap = Charmap::new(&font_ref);
        let mut atlas = SdfMaskAtlas::new();
        let mut any_hint_diff = false;
        let mut any_aliased_ink = false;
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
                    &[],
                )
                .expect("unhinted");
            let aliased = atlas
                .get_or_rasterize_glyph(&font, gid, 20.0, GlyphSmoothingMode::Aliased, 0, 0.0, &[])
                .expect("aliased");
            let extract = |slot: AtlasSlot| -> Vec<u8> {
                let AtlasSlot::Occupied(r) = slot else {
                    return Vec::new();
                };
                let mut out = Vec::new();
                for row in 0..usize::from(r.h) {
                    let off = (usize::from(r.y) + row) * (ATLAS_DIM as usize) + usize::from(r.x);
                    out.extend_from_slice(&atlas.cpu_pixels[off..off + usize::from(r.w)]);
                }
                out
            };
            let m_h = extract(hinted);
            let m_u = extract(unhinted);
            let m_a = extract(aliased);
            if m_h != m_u {
                any_hint_diff = true;
            }
            if m_a.contains(&255) {
                any_aliased_ink = true;
            }
            assert!(
                m_a.iter().all(|&b| b == 0 || b == 255),
                "aliased glyph {ch:?} must emit strictly binary coverage"
            );
        }
        assert!(
            any_hint_diff,
            "hinted vs unhinted upem-scaled masks must differ on Tuffy 20px"
        );
        assert!(any_aliased_ink, "aliased glyphs must produce non-empty ink");
    }

    #[test]
    fn atlas_reset_zeroes_entire_canvas_beyond_guard_rings() {
        let mut atlas = SdfMaskAtlas::new();
        let (x, y) = atlas.alloc_tile_with_guard(16, 16).expect("alloc tile");
        let stale_off = (usize::from(y) + 20) * (ATLAS_DIM as usize) + usize::from(x) + 20;
        atlas.cpu_pixels[stale_off] = 255;
        atlas.needs_reset = true;
        let gen_before = atlas.generation();

        atlas.begin_frame();
        assert_eq!(atlas.generation(), gen_before + 1);
        assert_eq!(
            atlas.cpu_pixels[stale_off], 0,
            "atlas reset must clear all stale texels beyond new tile guard rings"
        );
        assert!(
            atlas.cpu_pixels.iter().all(|&b| b == 0),
            "entire 1 MiB atlas canvas must be zero after reset"
        );
    }
}
