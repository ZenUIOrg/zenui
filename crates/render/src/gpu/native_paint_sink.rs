//! 原生 Tier-1 `PaintSink` 汇聚适配器与矢量/裁剪/隔离层统一执行引擎（`#![forbid(unsafe_code)]`）。
//!
//! 直接实现 [`PaintSink`]，零重复地承接 `paint/*` 全部高级绘制逻辑（多色标/Oklab/径向/锥形/重复
//! 渐变、点线/双线/浮雕边框、波浪装饰线、`background-clip: text` `SrcIn`、全部 16 种 W3C 混合模式、
//! `Compose::Plus`/`PlusLighter`、`clip-path`、`::selection` `EvenOdd` 挖空、模糊 `text-shadow`、
//! 任意深度嵌套隔离层与旋转/大字号字形）：
//! - 无隔离层帧（`!plan.has_layers()`）：所有 `SparseStrips`、彩色精灵与 `R8Unorm` 裁剪掩码直接内联
//!   录制进与 Tier-0 SDF 共享的同一有序 `RenderPass`；
//! - 含隔离/混合/模糊层帧：由 [`IsolationLayerEngine`] 在单命令录制器内按任意嵌套深度执行，
//!   并在根层需要父目标回读（如顶层 `mix-blend-mode`）时自动启用可拷贝离屏根层，严禁回读交换链附件。

use std::collections::HashMap;
use std::ops::Range;

use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};
use vello_common::clip::{ClipShape, ClipState};
use vello_common::color::{AlphaColor, Srgb};
use vello_common::fearless_simd::Level;
use vello_common::geometry::RectU16;
use vello_common::kurbo::{Affine, BezPath, PathEl, Point, Rect as KurboRect, Shape, Stroke};
use vello_common::peniko::{BlendMode, Fill, ImageQuality};
use vello_common::strip_generator::{StripGenerator, StripStorage};
use vello_common::tile::Tile;
use vello_common::transforms::{RootTransforms, Transforms};
use vello_common::util::strip_bbox;
use zenui_gpu::{ExternalAlphaMode, TextureFormat, TextureViewId};

use super::atlas_pool::AtlasPageKind;
use super::clip_mask::{ClipMaskShelfPlanner, ClipMaskSlot, PendingClipSlotDraw};
use super::isolation_layer::{
    IsolationLayerEngine, select_layer_composite_strategy, strategy_needs_backdrop,
};
use super::sdf_atlas::{ColorGlyphSlot, GlyphSmoothingMode, SdfMaskAtlas};
use super::sdf_image::ImageTextureCache;
use super::sdf_pipeline::SpriteInstance;
use super::sparse_strips::{EncodedStripPaint, SparseStripBatch};
use crate::paint::{
    GlyphDrawError, PaintBrush, PaintFilter, PaintGlyphRun, PaintSink, font_embolden_logical_amount,
};

/// 单条模糊滤镜层的高斯标准差与源坐标平移余量。
#[derive(Clone, Copy, Debug)]
pub(super) struct BlurLayerSpec {
    pub(super) sigma_x: f32,
    pub(super) sigma_y: f32,
    pub(super) pad_x: u16,
    pub(super) pad_y: u16,
    pub(super) content_w: u32,
    pub(super) content_h: u32,
}

/// CPU 编码阶段收集的隔离图层元数据。
#[derive(Clone, Debug)]
pub(super) struct PlannedLayer {
    pub(super) layer_size: (u32, u32),
    pub(super) blend: BlendMode,
    pub(super) opacity: f32,
    pub(super) clip_slot: Option<ClipMaskSlot>,
    /// 整数像素对齐轴对齐矩形裁剪直通框（或图集溢出退化包围盒），零 `R8Unorm` 图集占用。
    pub(super) clip_rect: Option<[u32; 4]>,
    pub(super) empty_clip: bool,
    pub(super) blur: Option<BlurLayerSpec>,
    pub(super) dirty_bbox: Option<[u32; 4]>,
}

enum ClipSlotAlloc {
    Empty,
    Slot(ClipMaskSlot),
    Overflow([u32; 4]),
}

/// 原生矢量引擎单帧有序命令流（录制前即完整锁定，支持录制前定容单调 Uniform 分配）。
#[derive(Clone, Debug)]
pub(super) enum NativeCmd {
    DrawStrips {
        range: Range<u32>,
        image_tex: Option<u64>,
    },
    DrawSprites {
        page_kind: AtlasPageKind,
        page: u16,
        range: Range<u32>,
        clip_slot: Option<ClipMaskSlot>,
    },
    PushLayer(usize),
    PopLayer(usize),
}

/// CPU 编码完成后产出的自包含渲染计划。
#[derive(Default)]
pub(crate) struct NativePaintPlan {
    pub(crate) strips: SparseStripBatch,
    pub(crate) clip_planner: ClipMaskShelfPlanner,
    pub(super) clip_draws: Vec<PendingClipSlotDraw>,
    pub(super) sprites: Vec<SpriteInstance>,
    pub(super) sprite_bytes: Vec<u8>,
    pub(super) layers: Vec<PlannedLayer>,
    pub(super) commands: Vec<NativeCmd>,
    pub(super) referenced_images: Vec<u64>,
    pub(super) root_width: u16,
    pub(super) root_height: u16,
}

impl NativePaintPlan {
    pub(crate) fn clear(&mut self, width: u16, height: u16) {
        self.strips.clear();
        self.clip_planner.clear();
        self.clip_draws.clear();
        self.sprites.clear();
        self.sprite_bytes.clear();
        self.layers.clear();
        self.commands.clear();
        self.referenced_images.clear();
        self.root_width = width.max(1);
        self.root_height = height.max(1);
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    #[inline]
    pub(crate) fn has_layers(&self) -> bool {
        !self.layers.is_empty()
    }

    #[inline]
    pub(crate) fn strip_count(&self) -> u32 {
        self.strips.strip_count()
    }

    #[inline]
    pub(crate) fn layer_count(&self) -> u32 {
        self.layers.len() as u32
    }

    #[inline]
    pub(crate) fn clip_slot_count(&self) -> u32 {
        self.clip_draws.len() as u32
    }

    /// 检查根层（depth 0）是否存在任何需要读取父目标像素的混合/合成弹出（决定是否启用可拷贝离屏根层）。
    pub(crate) fn needs_root_backdrop_readback(&self, format: TextureFormat) -> bool {
        let mut depth = 0usize;
        for cmd in &self.commands {
            match *cmd {
                NativeCmd::PushLayer(_) => depth += 1,
                NativeCmd::PopLayer(id) => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        let layer = &self.layers[id];
                        if layer.empty_clip {
                            continue;
                        }
                        let strategy = select_layer_composite_strategy(
                            format,
                            layer.blend,
                            layer.clip_slot.is_some(),
                        );
                        if strategy_needs_backdrop(strategy) {
                            return true;
                        }
                    }
                }
                NativeCmd::DrawStrips { .. } | NativeCmd::DrawSprites { .. } => {}
            }
        }
        false
    }

    /// 估算本帧所需的最大动态 `ViewportUniform`、`IsoBlendUniform` 与高斯模糊 Pass 数量。
    pub(super) fn estimate_budgets(&self) -> (usize, usize, usize) {
        let mut vp_ops = 2usize;
        let mut blend_ops = 1usize; // 预留离屏根层最终回贴
        let mut blur_passes = 0usize;
        for cmd in &self.commands {
            match *cmd {
                NativeCmd::DrawStrips { .. } => {
                    vp_ops += 1;
                }
                NativeCmd::DrawSprites { .. } => {
                    // 单条精灵指令至多同时触发一次通道开启 UBO 与一次按裁剪槽位切换的 UBO。
                    vp_ops += 2;
                }
                NativeCmd::PushLayer(_) => {
                    vp_ops += 1;
                }
                NativeCmd::PopLayer(id) => {
                    blend_ops += 1;
                    vp_ops += 1;
                    if let Some(b) = self.layers[id].blur {
                        blur_passes +=
                            IsolationLayerEngine::estimate_blur_passes(b.sigma_x, b.sigma_y);
                    }
                }
            }
        }
        (vp_ops, blend_ops, blur_passes)
    }
}

#[derive(Clone, Copy)]
struct OpenLayerFrame {
    layer_id: usize,
    canvas_size: (u16, u16),
    blur_shift: Option<(u16, u16)>,
}

/// 面向 [`PaintSink`] 的原生 CPU 稀疏带与隔离层编码器（零 `vello_gpu` 依赖）。
pub(crate) struct NativeGpuPaintSink<'a> {
    plan: &'a mut NativePaintPlan,
    atlas: &'a mut SdfMaskAtlas,
    images: &'a ImageTextureCache,
    external_textures: &'a HashMap<u64, (TextureViewId, (u32, u32))>,
    max_tex_dim: u32,
    transforms: Transforms,
    root_transforms: RootTransforms,
    clip_state: ClipState,
    strip_gen: StripGenerator,
    tmp_storage: StripStorage,
    fill_rule: Fill,
    stroke: Stroke,
    brush: PaintBrush,
    /// 当前打开的图层栈。
    open_layers: Vec<OpenLayerFrame>,
    /// 离屏槽位相对场景空间的 TPDF 抖动基偏移（由滤镜/蒙版/嵌套 Backdrop Root 传入）。
    base_dither_origin: [f32; 2],
    /// 当前嵌套高斯模糊层累积的内部平移补偿。
    blur_dither_shift: [f32; 2],
    /// 复用字形轮廓缓存（避免每字形堆分配）。
    glyph_path_scratch: BezPath,
    /// 当前活跃的硬件 `R8Unorm` 裁剪槽缓存（当 `ClipState` 含非矩形路径且精灵需要采样时按需生成）。
    cached_sprite_clip_slot: Option<(u64, ClipMaskSlot)>,
    clip_revision: u64,
}

impl<'a> NativeGpuPaintSink<'a> {
    pub(crate) fn new(
        plan: &'a mut NativePaintPlan,
        atlas: &'a mut SdfMaskAtlas,
        images: &'a ImageTextureCache,
        external_textures: &'a HashMap<u64, (TextureViewId, (u32, u32))>,
        width: u16,
        height: u16,
        max_tex_dim: u32,
    ) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        plan.clear(w, h);
        Self {
            plan,
            atlas,
            images,
            external_textures,
            max_tex_dim: max_tex_dim.clamp(256, u32::from(u16::MAX)),
            transforms: Transforms::new(),
            root_transforms: RootTransforms::new(),
            clip_state: ClipState::new(),
            strip_gen: StripGenerator::new(w, h, Level::new()),
            tmp_storage: StripStorage::default(),
            fill_rule: Fill::NonZero,
            stroke: Stroke::default(),
            brush: PaintBrush::Solid(AlphaColor::<Srgb>::BLACK),
            open_layers: Vec::new(),
            base_dither_origin: [0.0, 0.0],
            blur_dither_shift: [0.0, 0.0],
            glyph_path_scratch: BezPath::new(),
            cached_sprite_clip_slot: None,
            clip_revision: 0,
        }
    }

    /// 设置离屏渲染槽位还原场景空间像素坐标的 TPDF 抖动偏移 `[scene_origin_x - slot_x, scene_origin_y - slot_y]`。
    pub(crate) fn set_dither_origin(&mut self, origin: [f32; 2]) {
        self.base_dither_origin = origin;
        self.sync_dither_offset();
    }

    #[inline]
    fn sync_dither_offset(&mut self) {
        self.plan.strips.set_dither_offset([
            self.base_dither_origin[0] + self.blur_dither_shift[0],
            self.base_dither_origin[1] + self.blur_dither_shift[1],
        ]);
    }

    #[inline]
    fn current_canvas_size(&self) -> (u16, u16) {
        self.open_layers
            .last()
            .map_or((self.plan.root_width, self.plan.root_height), |f| {
                f.canvas_size
            })
    }

    #[inline]
    fn current_tile_bounds(&self) -> RectU16 {
        let (w, h) = self.current_canvas_size();
        RectU16::new(0, 0, w.div_ceil(Tile::WIDTH), h.div_ceil(Tile::HEIGHT))
    }

    #[inline]
    fn effective_path_transform(&self) -> Affine {
        self.root_transforms
            .effective_path_transform(&self.transforms)
    }

    #[inline]
    fn effective_paint_transform(&self) -> Affine {
        self.root_transforms
            .effective_paint_transform(&self.transforms)
    }

    fn note_draw_bounds(&mut self, bbox: [u32; 4]) {
        if bbox[2] <= bbox[0] || bbox[3] <= bbox[1] {
            return;
        }
        if let Some(frame) = self.open_layers.last() {
            let layer = &mut self.plan.layers[frame.layer_id];
            layer.dirty_bbox = Some(match layer.dirty_bbox {
                Some(old) => [
                    old[0].min(bbox[0]),
                    old[1].min(bbox[1]),
                    old[2].max(bbox[2]),
                    old[3].max(bbox[3]),
                ],
                None => bbox,
            });
        }
    }

    fn encode_current_paint(&mut self) -> Option<EncodedStripPaint> {
        let paint_xf = self.effective_paint_transform();
        match &self.brush {
            PaintBrush::Solid(c) => {
                if c.components[3] <= 0.0 && c.components.iter().all(|&v| v <= 0.0) {
                    return None;
                }
                Some(self.plan.strips.encode_solid(*c))
            }
            PaintBrush::Gradient(g) => self.plan.strips.encode_gradient(g, paint_xf),
            PaintBrush::ExternalImage(img) => {
                if img.alpha <= 0.0 {
                    return None;
                }
                let (tex_size, source_is_srgb) =
                    if let Some(sz) = self.images.image_dimensions(img.texture_id) {
                        (sz, true)
                    } else if let Some(&(_, sz)) = self.external_textures.get(&img.texture_id) {
                        // 离屏滤镜/背景模糊图集纹理与当前渲染器共享同一工作格式，在 FP16 目标上已是线性空间。
                        (sz, false)
                    } else {
                        return None;
                    };
                let use_linear = !matches!(img.quality, ImageQuality::Low);
                let encoded = self.plan.strips.encode_image_brush(
                    img.texture_id,
                    tex_size,
                    img.region,
                    paint_xf,
                    img.alpha,
                    use_linear,
                    ExternalAlphaMode::Premultiplied,
                    source_is_srgb,
                )?;
                if !self.plan.referenced_images.contains(&img.texture_id) {
                    self.plan.referenced_images.push(img.texture_id);
                }
                Some(encoded)
            }
        }
    }

    fn emit_tmp_storage(&mut self, paint: EncodedStripPaint) {
        if self.tmp_storage.strips.len() < 2 {
            return;
        }
        let tile_bounds = self.current_tile_bounds();
        if let Some(bbox) = strip_bbox(&self.tmp_storage.strips) {
            let (cw, ch) = self.current_canvas_size();
            let b = [
                u32::from(bbox.x0).min(u32::from(cw)),
                u32::from(bbox.y0).min(u32::from(ch)),
                u32::from(bbox.x1).min(u32::from(cw)),
                u32::from(bbox.y1).min(u32::from(ch)),
            ];
            self.note_draw_bounds(b);
        }
        let range = self
            .plan
            .strips
            .push_strip_storage(&self.tmp_storage, tile_bounds, paint, 0);
        self.push_strip_draw_cmd(range, paint.image_texture_id);
    }

    fn push_strip_draw_cmd(&mut self, range: Range<u32>, image_texture_id: Option<u64>) {
        if range.start >= range.end {
            return;
        }
        if let Some(NativeCmd::DrawStrips {
            range: prev_range,
            image_tex,
        }) = self.plan.commands.last_mut()
            && *image_tex == image_texture_id
            && prev_range.end == range.start
        {
            prev_range.end = range.end;
        } else {
            self.plan.commands.push(NativeCmd::DrawStrips {
                range,
                image_tex: image_texture_id,
            });
        }
    }

    /// 将任意已生成的裁剪条带分配为 `R8Unorm` 裁剪图集槽位；区分空裁剪与图集容量溢出，绝不将溢出误判为空裁剪。
    fn allocate_clip_slot_from_tmp(&mut self, canvas_size: (u16, u16)) -> ClipSlotAlloc {
        if self.tmp_storage.strips.len() < 2 {
            return ClipSlotAlloc::Empty;
        }
        let Some(bbox) = strip_bbox(&self.tmp_storage.strips) else {
            return ClipSlotAlloc::Empty;
        };
        let x0 = bbox.x0.min(canvas_size.0);
        let y0 = bbox.y0.min(canvas_size.1);
        let x1 = bbox.x1.min(canvas_size.0);
        let y1 = bbox.y1.min(canvas_size.1);
        let w = x1.saturating_sub(x0);
        let h = y1.saturating_sub(y0);
        if w == 0 || h == 0 {
            return ClipSlotAlloc::Empty;
        }
        let Some(slot) = self
            .plan
            .clip_planner
            .alloc_slot(x0, y0, w, h, self.max_tex_dim)
        else {
            return ClipSlotAlloc::Overflow([
                u32::from(x0),
                u32::from(y0),
                u32::from(x1),
                u32::from(y1),
            ]);
        };
        let tile_bounds = RectU16::new(
            x0 / Tile::WIDTH,
            y0 / Tile::HEIGHT,
            x1.div_ceil(Tile::WIDTH),
            y1.div_ceil(Tile::HEIGHT),
        );
        let dummy = self.plan.strips.encode_solid(AlphaColor::<Srgb>::WHITE);
        let range = self
            .plan
            .strips
            .push_strip_storage(&self.tmp_storage, tile_bounds, dummy, 0);
        self.plan.clip_draws.push(PendingClipSlotDraw {
            slot,
            strip_start: range.start,
            strip_end: range.end,
        });
        ClipSlotAlloc::Slot(slot)
    }

    fn resolve_sprite_clip(&mut self) -> ([f32; 4], Option<ClipMaskSlot>, bool) {
        let (cw, ch) = self.current_canvas_size();
        let full = [0.0_f32, 0.0, f32::from(cw), f32::from(ch)];
        let Some(clip_ref) = self.clip_state.get() else {
            return (full, None, false);
        };
        match clip_ref.shape {
            ClipShape::AxisAlignedRect(r) => {
                let c = [
                    (r.x0 as f32).clamp(0.0, f32::from(cw)),
                    (r.y0 as f32).clamp(0.0, f32::from(ch)),
                    (r.x1 as f32).clamp(0.0, f32::from(cw)),
                    (r.y1 as f32).clamp(0.0, f32::from(ch)),
                ];
                let empty = c[2] <= c[0] || c[3] <= c[1];
                (c, None, empty)
            }
            ClipShape::Path => {
                if clip_ref.path.bbox.is_empty() || clip_ref.path.strips.len() < 2 {
                    return ([0.0; 4], None, true);
                }
                if let Some((rev, slot)) = self.cached_sprite_clip_slot
                    && rev == self.clip_revision
                {
                    return (full, Some(slot), false);
                }
                // 将当前 `ClipContext` 路径条带物化为 `R8Unorm` 裁剪槽，确保彩色字形严格遵守任意 `clip-path`/`EvenOdd`。
                self.tmp_storage.clear();
                self.tmp_storage
                    .strips
                    .extend_from_slice(clip_ref.path.strips);
                self.tmp_storage
                    .alphas
                    .extend_from_slice(clip_ref.path.alphas);
                match self.allocate_clip_slot_from_tmp((cw, ch)) {
                    ClipSlotAlloc::Slot(slot) => {
                        self.cached_sprite_clip_slot = Some((self.clip_revision, slot));
                        (full, Some(slot), false)
                    }
                    ClipSlotAlloc::Empty => ([0.0; 4], None, true),
                    ClipSlotAlloc::Overflow(bbox) => (
                        [
                            bbox[0] as f32,
                            bbox[1] as f32,
                            bbox[2] as f32,
                            bbox[3] as f32,
                        ],
                        None,
                        false,
                    ),
                }
            }
        }
    }

    fn push_color_sprite(
        &mut self,
        sprite: SpriteInstance,
        bounds: [u32; 4],
        clip_slot: Option<ClipMaskSlot>,
    ) {
        self.note_draw_bounds(bounds);
        let idx = self.plan.sprites.len() as u32;
        self.plan.sprites.push(sprite);
        for v in [
            sprite.origin_axis_x,
            sprite.axis_y_flags,
            sprite.uv_rect,
            sprite.clip_rect,
            sprite.color,
        ] {
            for f in v {
                self.plan.sprite_bytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        if let Some(NativeCmd::DrawSprites {
            page_kind,
            page,
            range,
            clip_slot: prev_clip,
        }) = self.plan.commands.last_mut()
            && *page_kind == sprite.page_kind
            && *page == sprite.page
            && *prev_clip == clip_slot
            && range.end == idx
        {
            range.end = idx + 1;
        } else {
            self.plan.commands.push(NativeCmd::DrawSprites {
                page_kind: sprite.page_kind,
                page: sprite.page,
                range: idx..(idx + 1),
                clip_slot,
            });
        }
    }

    fn push_layer_internal(
        &mut self,
        clip_path: Option<&BezPath>,
        blend_mode: Option<BlendMode>,
        opacity: Option<f32>,
        filter: Option<PaintFilter>,
    ) {
        let parent_size_u16 = self.current_canvas_size();
        let parent_size = (u32::from(parent_size_u16.0), u32::from(parent_size_u16.1));
        let layer_transform = self.effective_path_transform();

        // 计算可选高斯模糊层的物理标准差与源平移余量（含 1px 零值 gutter，防边缘裁切变暗）。
        // 矩阵行范数 `hypot(a, c)` / `hypot(b, d)` 给出各向同性高斯核经线性变换 `M * M^T` 后在屏幕 X/Y 轴的标准差。
        let blur = filter.map(|PaintFilter::GaussianBlur { std_deviation }| {
            let [a, b, c, d, _, _] = layer_transform.as_coeffs();
            let sx = a.hypot(c) as f32;
            let sy = b.hypot(d) as f32;
            let sigma_x = if std_deviation.is_finite() && sx.is_finite() {
                (std_deviation * sx).max(0.0)
            } else {
                0.0
            };
            let sigma_y = if std_deviation.is_finite() && sy.is_finite() {
                (std_deviation * sy).max(0.0)
            } else {
                0.0
            };
            let max_content = self.max_tex_dim.saturating_sub(2).max(1);
            let max_pad_x = max_content.saturating_sub(parent_size.0) / 2;
            let max_pad_y = max_content.saturating_sub(parent_size.1) / 2;
            let pad_x = ((sigma_x * 3.0).ceil() as u32).min(max_pad_x).min(512) as u16;
            let pad_y = ((sigma_y * 3.0).ceil() as u32).min(max_pad_y).min(512) as u16;
            let content_w = (parent_size.0 + 2 * u32::from(pad_x)).min(max_content);
            let content_h = (parent_size.1 + 2 * u32::from(pad_y)).min(max_content);
            BlurLayerSpec {
                sigma_x,
                sigma_y,
                pad_x,
                pad_y,
                content_w,
                content_h,
            }
        });

        let (clip_slot, clip_rect, empty_clip) = if let Some(path) = clip_path {
            let existing = self.clip_state.get();
            let fast_integer_rect = path_as_axis_aligned_rect(path)
                .and_then(|r| is_fast_axis_rect(r, layer_transform))
                .and_then(|screen_r| {
                    let canvas = KurboRect::new(
                        0.0,
                        0.0,
                        f64::from(parent_size_u16.0),
                        f64::from(parent_size_u16.1),
                    );
                    let mut clipped = screen_r.intersect(canvas);
                    if let Some(clip) = existing {
                        match clip.shape {
                            ClipShape::AxisAlignedRect(cr) => clipped = clipped.intersect(cr),
                            ClipShape::Path => return None,
                        }
                    }
                    let is_int = |v: f64| (v - v.round()).abs() <= 1e-5;
                    if is_int(clipped.x0)
                        && is_int(clipped.y0)
                        && is_int(clipped.x1)
                        && is_int(clipped.y1)
                    {
                        let x0 = clipped.x0.round().clamp(0.0, f64::from(parent_size_u16.0)) as u32;
                        let y0 = clipped.y0.round().clamp(0.0, f64::from(parent_size_u16.1)) as u32;
                        let x1 = clipped.x1.round().clamp(0.0, f64::from(parent_size_u16.0)) as u32;
                        let y1 = clipped.y1.round().clamp(0.0, f64::from(parent_size_u16.1)) as u32;
                        Some([x0, y0, x1, y1])
                    } else {
                        None
                    }
                });

            if let Some(cr) = fast_integer_rect {
                if cr[2] <= cr[0] || cr[3] <= cr[1] {
                    (None, None, true)
                } else {
                    (None, Some(cr), false)
                }
            } else {
                self.tmp_storage.clear();
                self.strip_gen.generate_filled_path(
                    path.elements().iter().copied(),
                    self.fill_rule,
                    layer_transform,
                    None,
                    &mut self.tmp_storage,
                    existing.map(|c| c.path),
                );
                match self.allocate_clip_slot_from_tmp(parent_size_u16) {
                    ClipSlotAlloc::Slot(slot) => (Some(slot), None, false),
                    ClipSlotAlloc::Empty => (None, None, true),
                    ClipSlotAlloc::Overflow(bbox) => (None, Some(bbox), false),
                }
            }
        } else {
            (None, None, false)
        };

        let (layer_size, child_canvas_u16, blur_shift) = if let Some(b) = blur {
            let tex_w = (b.content_w + 2).min(self.max_tex_dim);
            let tex_h = (b.content_h + 2).min(self.max_tex_dim);
            let shift_x = b.pad_x.saturating_add(1);
            let shift_y = b.pad_y.saturating_add(1);
            self.root_transforms
                .push_root(Affine::translate((f64::from(shift_x), f64::from(shift_y))));
            let cw = tex_w.min(u32::from(u16::MAX)) as u16;
            let ch = tex_h.min(u32::from(u16::MAX)) as u16;
            self.strip_gen.reset(cw, ch);
            self.clip_state
                .push_root_viewport((shift_x, shift_y), &mut self.strip_gen);
            self.clip_revision = self.clip_revision.wrapping_add(1);
            self.cached_sprite_clip_slot = None;
            self.blur_dither_shift[0] -= f32::from(shift_x);
            self.blur_dither_shift[1] -= f32::from(shift_y);
            self.sync_dither_offset();
            ((tex_w, tex_h), (cw, ch), Some((shift_x, shift_y)))
        } else {
            self.root_transforms.push_root(Affine::IDENTITY);
            (parent_size, parent_size_u16, None)
        };

        let layer_id = self.plan.layers.len();
        self.plan.layers.push(PlannedLayer {
            layer_size,
            blend: blend_mode.unwrap_or_default(),
            opacity: opacity.unwrap_or(1.0).clamp(0.0, 1.0),
            clip_slot,
            clip_rect,
            empty_clip,
            blur,
            dirty_bbox: None,
        });
        self.open_layers.push(OpenLayerFrame {
            layer_id,
            canvas_size: child_canvas_u16,
            blur_shift,
        });
        self.plan.commands.push(NativeCmd::PushLayer(layer_id));
    }
}

fn path_as_axis_aligned_rect(path: &BezPath) -> Option<KurboRect> {
    let mut pts: [Point; 4] = [Point::ZERO; 4];
    let mut len = 0usize;
    let mut closed = false;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                if len != 0 || !(p.x.is_finite() && p.y.is_finite()) {
                    return None;
                }
                pts[0] = p;
                len = 1;
            }
            PathEl::LineTo(p) => {
                if closed || len == 0 || !(p.x.is_finite() && p.y.is_finite()) {
                    return None;
                }
                let prev = pts[len - 1];
                if (p.x - prev.x).abs() <= 1e-6 && (p.y - prev.y).abs() <= 1e-6 {
                    continue;
                }
                if len == 4 {
                    if (p.x - pts[0].x).abs() <= 1e-6 && (p.y - pts[0].y).abs() <= 1e-6 {
                        closed = true;
                        continue;
                    }
                    return None;
                }
                pts[len] = p;
                len += 1;
            }
            PathEl::ClosePath => {
                closed = true;
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => return None,
        }
    }
    if len != 4 {
        return None;
    }
    let mut prev_horizontal: Option<bool> = None;
    for i in 0..4 {
        let a = pts[i];
        let b = pts[(i + 1) % 4];
        let dx = (b.x - a.x).abs();
        let dy = (b.y - a.y).abs();
        let is_h = dy <= 1e-6 && dx > 1e-6;
        let is_v = dx <= 1e-6 && dy > 1e-6;
        if is_h == is_v {
            return None;
        }
        if let Some(ph) = prev_horizontal
            && ph == is_h
        {
            return None;
        }
        prev_horizontal = Some(is_h);
    }
    let min_x = pts[0].x.min(pts[1].x).min(pts[2].x).min(pts[3].x);
    let max_x = pts[0].x.max(pts[1].x).max(pts[2].x).max(pts[3].x);
    let min_y = pts[0].y.min(pts[1].y).min(pts[2].y).min(pts[3].y);
    let max_y = pts[0].y.max(pts[1].y).max(pts[2].y).max(pts[3].y);
    Some(KurboRect::new(min_x, min_y, max_x, max_y))
}

fn is_fast_axis_rect(rect: KurboRect, xf: Affine) -> Option<KurboRect> {
    let [a, b, c, d, tx, ty] = xf.as_coeffs();
    if b.abs() > 1e-6 || c.abs() > 1e-6 {
        return None;
    }
    let x0 = rect.x0 * a + tx;
    let x1 = rect.x1 * a + tx;
    let y0 = rect.y0 * d + ty;
    let y1 = rect.y1 * d + ty;
    if !(x0.is_finite() && x1.is_finite() && y0.is_finite() && y1.is_finite()) {
        return None;
    }
    Some(KurboRect::new(
        x0.min(x1),
        y0.min(y1),
        x0.max(x1),
        y0.max(y1),
    ))
}

impl PaintSink for NativeGpuPaintSink<'_> {
    #[inline]
    fn width(&self) -> u16 {
        self.plan.root_width
    }

    #[inline]
    fn height(&self) -> u16 {
        self.plan.root_height
    }

    #[inline]
    fn set_transform(&mut self, transform: Affine) {
        self.transforms.set_transform(transform);
    }

    #[inline]
    fn reset_transform(&mut self) {
        self.transforms.reset_transform();
    }

    #[inline]
    fn set_paint_transform(&mut self, transform: Affine) {
        self.transforms.set_paint_transform(transform);
    }

    #[inline]
    fn reset_paint_transform(&mut self) {
        self.transforms.reset_paint_transform();
    }

    #[inline]
    fn set_fill_rule(&mut self, fill_rule: Fill) {
        self.fill_rule = fill_rule;
    }

    #[inline]
    fn set_stroke(&mut self, stroke: Stroke) {
        self.stroke = stroke;
    }

    #[inline]
    fn set_brush(&mut self, brush: PaintBrush) {
        self.brush = brush;
    }

    fn push_clip_rect(&mut self, rect: &KurboRect) {
        let xf = self.transforms.clip_path_transform();
        if let Some(axis_rect) = is_fast_axis_rect(*rect, xf) {
            self.clip_state
                .push_clip_rect(&axis_rect, &mut self.strip_gen);
        } else {
            let path = rect.to_path(0.1);
            self.clip_state
                .push_clip_path(&path, &mut self.strip_gen, Fill::NonZero, xf, None);
        }
        self.clip_revision = self.clip_revision.wrapping_add(1);
    }

    fn push_clip_path(&mut self, path: &BezPath) {
        let xf = self.transforms.clip_path_transform();
        self.clip_state
            .push_clip_path(path, &mut self.strip_gen, self.fill_rule, xf, None);
        self.clip_revision = self.clip_revision.wrapping_add(1);
    }

    fn pop_clip(&mut self) {
        self.clip_state.pop_clip();
        self.clip_revision = self.clip_revision.wrapping_add(1);
    }

    fn push_layer(
        &mut self,
        clip_path: Option<&BezPath>,
        blend_mode: Option<BlendMode>,
        opacity: Option<f32>,
    ) {
        self.push_layer_internal(clip_path, blend_mode, opacity, None);
    }

    fn push_clip_layer(&mut self, clip_path: &BezPath) {
        self.push_layer_internal(Some(clip_path), None, None, None);
    }

    fn push_blend_layer(&mut self, blend_mode: BlendMode) {
        self.push_layer_internal(None, Some(blend_mode), None, None);
    }

    fn push_opacity_layer(&mut self, opacity: f32) {
        self.push_layer_internal(None, None, Some(opacity), None);
    }

    fn push_filter_layer(&mut self, filter: PaintFilter) {
        self.push_layer_internal(None, None, None, Some(filter));
    }

    fn pop_layer(&mut self) {
        let Some(OpenLayerFrame {
            layer_id,
            blur_shift,
            ..
        }) = self.open_layers.pop()
        else {
            debug_assert!(false, "NativeGpuPaintSink layer stack underflow");
            return;
        };
        self.root_transforms.pop_root();
        let (pw, ph) = self.current_canvas_size();
        if let Some((shift_x, shift_y)) = blur_shift {
            self.strip_gen.reset(pw, ph);
            self.clip_state.pop_root_viewport(&mut self.strip_gen);
            self.clip_revision = self.clip_revision.wrapping_add(1);
            self.cached_sprite_clip_slot = None;
            self.blur_dither_shift[0] += f32::from(shift_x);
            self.blur_dither_shift[1] += f32::from(shift_y);
            self.sync_dither_offset();
        }

        // 将子图层的有效影响域向上传播到父图层，便于外层混合精准收紧拷贝包围盒。
        let child_bbox = {
            let layer = &self.plan.layers[layer_id];
            if layer.empty_clip {
                None
            } else if let Some(slot) = layer.clip_slot {
                Some([
                    u32::from(slot.screen_x),
                    u32::from(slot.screen_y),
                    u32::from(slot.screen_x) + u32::from(slot.width),
                    u32::from(slot.screen_y) + u32::from(slot.height),
                ])
            } else if let Some(cr) = layer.clip_rect {
                Some(cr)
            } else if let Some(b) = layer.blur {
                layer.dirty_bbox.map(|db| {
                    let px = u32::from(b.pad_x).saturating_add(1);
                    let py = u32::from(b.pad_y).saturating_add(1);
                    let rx =
                        ((b.sigma_x * 3.0).ceil().clamp(0.0, 65_536.0) as u32).saturating_add(2);
                    let ry =
                        ((b.sigma_y * 3.0).ceil().clamp(0.0, 65_536.0) as u32).saturating_add(2);
                    [
                        db[0].saturating_sub(px.saturating_add(rx)),
                        db[1].saturating_sub(py.saturating_add(ry)),
                        db[2]
                            .saturating_add(rx)
                            .saturating_sub(px)
                            .min(u32::from(pw)),
                        db[3]
                            .saturating_add(ry)
                            .saturating_sub(py)
                            .min(u32::from(ph)),
                    ]
                })
            } else {
                layer.dirty_bbox
            }
        };
        if let Some(bb) = child_bbox {
            self.note_draw_bounds(bb);
        }
        self.plan.commands.push(NativeCmd::PopLayer(layer_id));
    }

    fn fill_rect(&mut self, rect: &KurboRect) {
        let Some(paint) = self.encode_current_paint() else {
            return;
        };
        let xf = self.effective_path_transform();
        self.tmp_storage.clear();
        let clip_ref = self.clip_state.get();
        if let Some(axis_rect) = is_fast_axis_rect(*rect, xf) {
            let (cw, ch) = self.current_canvas_size();
            let mut r = axis_rect.intersect(KurboRect::new(0.0, 0.0, f64::from(cw), f64::from(ch)));
            let mut fast_rect_ok = true;
            if let Some(clip) = clip_ref {
                match clip.shape {
                    ClipShape::AxisAlignedRect(cr) => r = r.intersect(cr),
                    ClipShape::Path => fast_rect_ok = false,
                }
            }
            if fast_rect_ok
                && r.x0.fract() == 0.0
                && r.y0.fract() == 0.0
                && r.x1.fract() == 0.0
                && r.y1.fract() == 0.0
            {
                if r.x1 > r.x0 && r.y1 > r.y0 && r.x0 >= 0.0 && r.y0 >= 0.0 {
                    let x0 = r.x0 as u16;
                    let y0 = r.y0 as u16;
                    let x1 = r.x1 as u16;
                    let y1 = r.y1 as u16;
                    self.note_draw_bounds([
                        u32::from(x0),
                        u32::from(y0),
                        u32::from(x1),
                        u32::from(y1),
                    ]);
                    let range =
                        self.plan
                            .strips
                            .push_dense_rect_strip(x0, y0, x1 - x0, y1 - y0, paint, 0);
                    self.push_strip_draw_cmd(range, paint.image_texture_id);
                }
                return;
            }
            self.strip_gen
                .generate_filled_rect_fast(&axis_rect, &mut self.tmp_storage, clip_ref);
        } else {
            let path = rect.to_path(0.1);
            self.strip_gen.generate_filled_path(
                path.elements().iter().copied(),
                self.fill_rule,
                xf,
                None,
                &mut self.tmp_storage,
                clip_ref.map(|c| c.path),
            );
        }
        self.emit_tmp_storage(paint);
    }

    fn fill_path(&mut self, path: &BezPath) {
        let Some(paint) = self.encode_current_paint() else {
            return;
        };
        let xf = self.effective_path_transform();
        self.tmp_storage.clear();
        let clip_ref = self.clip_state.get();
        self.strip_gen.generate_filled_path(
            path.elements().iter().copied(),
            self.fill_rule,
            xf,
            None,
            &mut self.tmp_storage,
            clip_ref.map(|c| c.path),
        );
        self.emit_tmp_storage(paint);
    }

    fn stroke_rect(&mut self, rect: &KurboRect) {
        let path = rect.to_path(0.1);
        self.stroke_path(&path);
    }

    fn stroke_path(&mut self, path: &BezPath) {
        let Some(paint) = self.encode_current_paint() else {
            return;
        };
        let xf = self.effective_path_transform();
        self.tmp_storage.clear();
        let clip_ref = self.clip_state.get();
        self.strip_gen.generate_stroked_path(
            path.elements().iter().copied(),
            &self.stroke,
            xf,
            None,
            &mut self.tmp_storage,
            clip_ref.map(|c| c.path),
        );
        self.emit_tmp_storage(paint);
    }

    fn fill_blurred_rounded_rect_in(
        &mut self,
        shape: &BezPath,
        rect: &KurboRect,
        radius: f32,
        std_dev: f32,
        inset: bool,
    ) {
        let color = match self.brush {
            PaintBrush::Solid(c) => c,
            _ => AlphaColor::<Srgb>::BLACK,
        };
        if color.components[3] <= 0.0 {
            return;
        }
        let paint_xf = self.effective_paint_transform();
        let Some(paint) = self
            .plan
            .strips
            .encode_blurred_rounded_rect(*rect, color, radius, std_dev, inset, paint_xf)
        else {
            return;
        };
        let xf = self.effective_path_transform();
        self.tmp_storage.clear();
        let clip_ref = self.clip_state.get();
        self.strip_gen.generate_filled_path(
            shape.elements().iter().copied(),
            self.fill_rule,
            xf,
            None,
            &mut self.tmp_storage,
            clip_ref.map(|c| c.path),
        );
        self.emit_tmp_storage(paint);
    }

    fn fill_glyphs(
        &mut self,
        params: &PaintGlyphRun<'_>,
        glyphs: &[glifo::Glyph],
    ) -> Result<(), GlyphDrawError> {
        if glyphs.is_empty() || !(params.font_size.is_finite() && params.font_size > 0.0) {
            return Ok(());
        }
        let Some(paint) = self.encode_current_paint() else {
            return Ok(());
        };
        let eff_path = self.effective_path_transform();
        let [a, b, c, d, _, _] = eff_path.as_coeffs();
        if !(a.is_finite() && b.is_finite() && c.is_finite() && d.is_finite()) {
            return Ok(());
        }
        let uniform_axis_scale =
            if a > 1e-5 && (a - d).abs() < 1e-4 && b.abs() < 1e-5 && c.abs() < 1e-5 {
                Some(a as f32)
            } else {
                None
            };
        let phys_scale = uniform_axis_scale.unwrap_or_else(|| {
            let sx = a.hypot(b) as f32;
            let sy = c.hypot(d) as f32;
            sx.max(sy).max(1e-3)
        });
        let has_color_tables = FontRef::from_index(params.font.data.data(), params.font.index)
            .ok()
            .is_some_and(|fr| fr.colr().is_ok() || !fr.bitmap_strikes().is_empty());

        let logical_emb = if params.embolden {
            font_embolden_logical_amount(params.font_size) as f32
        } else {
            0.0
        };
        let skew_tan = params.skew_tan.unwrap_or(0.0) as f32;
        let aliasing_threshold = params.aliased.then_some(128_u8);
        let solid_rgba_u8: Option<[u8; 4]> = match self.brush {
            PaintBrush::Solid(col) => {
                let c = col.components;
                Some([
                    (c[0] * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
                    (c[1] * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
                    (c[2] * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
                    (c[3] * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
                ])
            }
            _ => None,
        };
        let smoothing = if params.aliased {
            GlyphSmoothingMode::Aliased
        } else if params.hint {
            GlyphSmoothingMode::HintedSmooth
        } else {
            GlyphSmoothingMode::UnhintedSmooth
        };

        let mut first_skipped: Option<usize> = None;
        let mut skipped_count = 0usize;

        for (idx, &glyph) in glyphs.iter().enumerate() {
            // 1. 优先尝试原生 `COLRv0`/`COLRv1`/`CBDT`/`CBLC`/`sbix` 彩色字形（直接复用 `SdfMaskAtlas`）。
            if has_color_tables && let Some(fg_rgba) = solid_rgba_u8 {
                let phys_size = params.font_size * phys_scale;
                let gx_phys = eff_path
                    * vello_common::kurbo::Point::new(f64::from(glyph.x), f64::from(glyph.y));
                let subpixel_x = if uniform_axis_scale.is_some() {
                    let px_q = (gx_phys.x * 4.0).round();
                    let px_floor = (px_q * 0.25).floor();
                    ((px_q - px_floor * 4.0) as u8).min(3)
                } else {
                    0
                };
                if let Some(slot) = self.atlas.get_or_rasterize_color_glyph(
                    params.font,
                    glyph.id,
                    phys_size,
                    smoothing,
                    subpixel_x,
                    skew_tan,
                    logical_emb * phys_scale,
                    fg_rgba,
                    params.normalized_coords,
                ) {
                    match slot {
                        ColorGlyphSlot::Empty => continue,
                        ColorGlyphSlot::NeedsTofu => {
                            first_skipped.get_or_insert(idx);
                            skipped_count += 1;
                            continue;
                        }
                        ColorGlyphSlot::Color {
                            rect,
                            dest_rel_bounds,
                            use_linear,
                            is_bitmap,
                        } => {
                            let gw = dest_rel_bounds[2] - dest_rel_bounds[0];
                            let gh = dest_rel_bounds[3] - dest_rel_bounds[1];
                            if !(gw.is_finite() && gh.is_finite() && gw > 0.0 && gh > 0.0) {
                                continue;
                            }
                            let (sprite_clip, clip_slot, is_empty) = self.resolve_sprite_clip();
                            if !is_empty {
                                let gx = gx_phys.x as f32;
                                let gy = gx_phys.y as f32;
                                let has_bitmap_skew = is_bitmap && skew_tan != 0.0;
                                let (ox, oy, ax_x, ax_y, ay_x, ay_y, lin, uv_rect) =
                                    if uniform_axis_scale.is_some() {
                                        let gx0 = gx + dest_rel_bounds[0];
                                        let gy0 = gy + dest_rel_bounds[1];
                                        let is_fractional = (gx0 - gx0.round()).abs() > 1e-3
                                            || (gy0 - gy0.round()).abs() > 1e-3;
                                        let lin = use_linear || is_fractional || has_bitmap_skew;
                                        if lin {
                                            // 向外各扩 1 个源纹素以对齐 `uv_padded()` 的透明保护环，与 Tier-0 SDF 路径保持像素一致。
                                            let pad_x = gw / f32::from(rect.w.max(1));
                                            let pad_y = gh / f32::from(rect.h.max(1));
                                            let aw = gw + 2.0 * pad_x;
                                            let ah = gh + 2.0 * pad_y;
                                            if has_bitmap_skew {
                                                let rx0 = dest_rel_bounds[0] - pad_x;
                                                let ry0 = dest_rel_bounds[1] - pad_y;
                                                let ox = gx + rx0 - skew_tan * ry0;
                                                let oy = gy + ry0;
                                                let ay_x = -skew_tan * ah;
                                                (ox, oy, aw, 0.0, ay_x, ah, true, rect.uv_padded())
                                            } else {
                                                (
                                                    gx0 - pad_x,
                                                    gy0 - pad_y,
                                                    aw,
                                                    0.0,
                                                    0.0,
                                                    ah,
                                                    true,
                                                    rect.uv_padded(),
                                                )
                                            }
                                        } else {
                                            (
                                                gx0.round(),
                                                gy0.round(),
                                                gw,
                                                0.0,
                                                0.0,
                                                gh,
                                                false,
                                                rect.uv_tight(),
                                            )
                                        }
                                    } else {
                                        // 仿射旋转/非等比缩放：先外扩 1 个源纹素以对齐 `uv_padded()` 保护环，再经归一化矩阵映射。
                                        let inv_s = 1.0 / f64::from(phys_scale);
                                        let ma = (a * inv_s) as f32;
                                        let mb = (b * inv_s) as f32;
                                        let mc = (c * inv_s) as f32;
                                        let md = (d * inv_s) as f32;
                                        let pad_x = gw / f32::from(rect.w.max(1));
                                        let pad_y = gh / f32::from(rect.h.max(1));
                                        let lx0 = dest_rel_bounds[0] - pad_x;
                                        let ly0 = dest_rel_bounds[1] - pad_y;
                                        let lw = gw + 2.0 * pad_x;
                                        let lh = gh + 2.0 * pad_y;
                                        let local_ox = if has_bitmap_skew {
                                            lx0 - skew_tan * ly0
                                        } else {
                                            lx0
                                        };
                                        let local_ay_x =
                                            if has_bitmap_skew { -skew_tan * lh } else { 0.0 };
                                        (
                                            gx + ma * local_ox + mc * ly0,
                                            gy + mb * local_ox + md * ly0,
                                            ma * lw,
                                            mb * lw,
                                            ma * local_ay_x + mc * lh,
                                            mb * local_ay_x + md * lh,
                                            true,
                                            rect.uv_padded(),
                                        )
                                    };
                                let corners_x = [ox, ox + ax_x, ox + ay_x, ox + ax_x + ay_x];
                                let corners_y = [oy, oy + ax_y, oy + ay_y, oy + ax_y + ay_y];
                                let bx0 = corners_x
                                    .into_iter()
                                    .fold(f32::INFINITY, f32::min)
                                    .floor()
                                    .max(0.0) as u32;
                                let by0 = corners_y
                                    .into_iter()
                                    .fold(f32::INFINITY, f32::min)
                                    .floor()
                                    .max(0.0) as u32;
                                let bx1 = corners_x
                                    .into_iter()
                                    .fold(f32::NEG_INFINITY, f32::max)
                                    .ceil()
                                    .max(0.0) as u32;
                                let by1 = corners_y
                                    .into_iter()
                                    .fold(f32::NEG_INFINITY, f32::max)
                                    .ceil()
                                    .max(0.0) as u32;
                                // `get_or_rasterize_color_glyph` 已把 `fg_rgba`（含 Alpha）预乘烘焙进 COLR `0xFFFF` 图层，
                                // 固定调色板与位图表情不受文字前景色二次衰减，因此精灵乘色恒为 `[1, 1, 1, 1]`。
                                let sprite = SpriteInstance {
                                    page_kind: AtlasPageKind::ColorRgba8,
                                    page: rect.page,
                                    origin_axis_x: [ox, oy, ax_x, ax_y],
                                    axis_y_flags: [ay_x, ay_y, if lin { 1.0 } else { 0.0 }, 1.0],
                                    uv_rect,
                                    clip_rect: sprite_clip,
                                    color: [1.0, 1.0, 1.0, 1.0],
                                };
                                self.push_color_sprite(sprite, [bx0, by0, bx1, by1], clip_slot);
                            }
                            continue;
                        }
                        ColorGlyphSlot::Mono(_) => {}
                    }
                }
            }

            // 2. 通用单色轮廓直绘至 `SparseStrips`（完整支持旋转、大字号、任意渐变画刷、`EvenOdd` 挖空与 `FontEmbolden`）。
            let (extract_size, extract_hint, extract_emb, draw_xf) =
                if let Some(s) = uniform_axis_scale {
                    let pt = eff_path
                        * vello_common::kurbo::Point::new(f64::from(glyph.x), f64::from(glyph.y));
                    let snapped_y = if params.hint {
                        pt.y.round()
                    } else {
                        pt.y.floor()
                    };
                    (
                        params.font_size * s,
                        params.hint,
                        logical_emb * s,
                        Affine::translate((pt.x, snapped_y)),
                    )
                } else {
                    (
                        params.font_size,
                        false,
                        logical_emb,
                        eff_path * Affine::translate((f64::from(glyph.x), f64::from(glyph.y))),
                    )
                };

            match self.atlas.extract_monochrome_outline(
                params.font,
                glyph.id,
                extract_size,
                extract_hint,
                skew_tan,
                extract_emb,
                params.normalized_coords,
            ) {
                Ok(Some(path)) => {
                    self.glyph_path_scratch.truncate(0);
                    self.glyph_path_scratch
                        .extend(path.elements().iter().copied());
                    self.tmp_storage.clear();
                    let clip_ref = self.clip_state.get();
                    self.strip_gen.generate_filled_path(
                        self.glyph_path_scratch.elements().iter().copied(),
                        Fill::NonZero,
                        draw_xf,
                        aliasing_threshold,
                        &mut self.tmp_storage,
                        clip_ref.map(|c| c.path),
                    );
                    self.emit_tmp_storage(paint);
                }
                Ok(None) => {}
                Err(()) => {
                    first_skipped.get_or_insert(idx);
                    skipped_count += 1;
                }
            }
        }

        if let Some(first_skipped_index) = first_skipped {
            Err(GlyphDrawError {
                first_skipped_index,
                skipped_count,
            })
        } else {
            Ok(())
        }
    }

    fn probe_skipped_glyphs(
        &mut self,
        item_transform: Affine,
        params: &PaintGlyphRun<'_>,
        candidates: &[glifo::Glyph],
        max_skipped: usize,
        out_indices: &mut Vec<usize>,
    ) {
        if max_skipped == 0 || candidates.is_empty() {
            return;
        }
        let [a, b, c, d, _, _] = item_transform.as_coeffs();
        let phys_scale = (a.hypot(b).max(c.hypot(d)) as f32).max(1e-3);
        let phys_size = params.font_size * phys_scale;
        let logical_emb = if params.embolden {
            font_embolden_logical_amount(params.font_size) as f32
        } else {
            0.0
        };
        let skew_tan = params.skew_tan.unwrap_or(0.0) as f32;
        let smoothing = if params.aliased {
            GlyphSmoothingMode::Aliased
        } else if params.hint {
            GlyphSmoothingMode::HintedSmooth
        } else {
            GlyphSmoothingMode::UnhintedSmooth
        };
        let fg_rgba = match self.brush {
            PaintBrush::Solid(col) => {
                let c = col.components;
                [
                    (c[0] * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
                    (c[1] * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
                    (c[2] * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
                    (c[3] * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
                ]
            }
            _ => [0, 0, 0, 255],
        };
        let has_color_tables = FontRef::from_index(params.font.data.data(), params.font.index)
            .ok()
            .is_some_and(|fr| fr.colr().is_ok() || !fr.bitmap_strikes().is_empty());
        let mut remaining = max_skipped;
        for (idx, &glyph) in candidates.iter().enumerate() {
            let skipped = if has_color_tables {
                match self.atlas.get_or_rasterize_color_glyph(
                    params.font,
                    glyph.id,
                    phys_size,
                    smoothing,
                    0,
                    skew_tan,
                    logical_emb * phys_scale,
                    fg_rgba,
                    params.normalized_coords,
                ) {
                    Some(ColorGlyphSlot::NeedsTofu) => true,
                    Some(_) => false,
                    None => self
                        .atlas
                        .extract_monochrome_outline(
                            params.font,
                            glyph.id,
                            params.font_size,
                            false,
                            skew_tan,
                            logical_emb,
                            params.normalized_coords,
                        )
                        .is_err(),
                }
            } else {
                self.atlas
                    .extract_monochrome_outline(
                        params.font,
                        glyph.id,
                        params.font_size,
                        false,
                        skew_tan,
                        logical_emb,
                        params.normalized_coords,
                    )
                    .is_err()
            };
            if skipped {
                out_indices.push(idx);
                remaining -= 1;
                if remaining == 0 {
                    break;
                }
            }
        }
    }
}
