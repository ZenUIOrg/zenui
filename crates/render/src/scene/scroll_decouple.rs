//! Stage 4B-2：`Tier-1S` 0-LSB 整数物理像素滚动解耦规划器与自适应滚动瓦片环（`#![forbid(unsafe_code)]`）。
//!
//! 严格守住 ADR-0078 0-LSB 逐比特等价契约：
//! - 仅当单一滚动容器（窗口根或元素滚动容器）的物理像素滚动位移 `(dx_phys, dy_phys)` 为精确非零整数、
//!   且容器可见裁剪区为严格整数物理像素对齐的无圆角 100% 不透明纯色矩形时启用；
//! - 严格排除任意 `position: fixed`/`sticky`、跨越滚动区边界的 `backdrop-filter`/`filter`/`mask`/
//!   `opacity < 1`/非 `normal` 混合模式、虚拟化 `For` 修订变化、非平移样式变更与 8-bit 屏幕空间抖动渐变；
//! - 覆盖式滚动条轨道自动从 `blit_clip_phys` 剔除并纳入 `repaint_rects` 随新暴露边缘条带一并重绘；
//! - 物理像素搬移目标区完整计入 `present_damage_phys`（`clip_phys`），满足 ADR-0098 `FLIP_SEQUENTIAL`
//!   `Present1(pDirtyRects)` 不越界不变量。

use std::collections::{HashMap, VecDeque};

use vello_common::kurbo::Rect as KurboRect;
use zenui_presentation::NodeId;
use zenui_style::cascade::{BackgroundBoxVal, BlendModeVal};

use crate::layout::geometry::{Rect, Viewport};
use crate::paint::{CornerRadii, effective_border_widths};
use crate::palette::{RenderPalette, resolve_color};
use crate::scene::{
    ClipId, ClipShape, DisplayItemKey, DisplayList, DisplayPayload, EffectId, ElementPart,
    PaintKey, PropertyTrees, ScrollAxis, ScrollContainer, Visual, effective_paint_bounds,
    intersect_rect,
};
use crate::text::ColorGlyphFormat;

/// 无符号整数物理像素矩形（与 `zenui_gpu::RectU32` 同构，供无 GPU 场景规划复用）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RectU32 {
    /// 左上角物理像素 X 坐标。
    pub x: u32,
    /// 左上角物理像素 Y 坐标。
    pub y: u32,
    /// 矩形物理像素宽度。
    pub width: u32,
    /// 矩形物理像素高度。
    pub height: u32,
}

impl RectU32 {
    /// 构造无符号整数物理像素矩形。
    #[must_use]
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

#[cfg(feature = "gpu")]
impl From<RectU32> for zenui_gpu::RectU32 {
    #[inline]
    fn from(r: RectU32) -> Self {
        Self::new(r.x, r.y, r.width, r.height)
    }
}

#[cfg(feature = "gpu")]
impl From<zenui_gpu::RectU32> for RectU32 {
    #[inline]
    fn from(r: zenui_gpu::RectU32) -> Self {
        Self::new(r.x, r.y, r.width, r.height)
    }
}

/// 自适应滚动瓦片环默认单块瓦片物理边长（像素）。
pub const DEFAULT_SCROLL_TILE_SIZE_PX: u32 = 256;
/// 自适应滚动瓦片环默认显存预算上限（16 MiB，按 4 B/px 或 8 B/px 精确扣账）。
pub const DEFAULT_SCROLL_TILE_RING_MAX_BYTES: usize = 16 * 1024 * 1024;

/// `Tier-1S` 滚动解耦被拒并自动回退常规局部/全帧渲染的精确原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollDecoupleRejection {
    /// 上一帧基线缺失、视口/缩放/调色板/光标/离载省略变化，或快照修订号变化（含虚拟化 `For` 行带变化）。
    BaselineOrRevisionMismatch,
    /// 没有滚动容器发生偏移，或多个滚动容器同时变化。
    NoSingleScrollDelta,
    /// 逻辑滚动偏移乘以 DPI 缩放后非整数物理像素（如 1.25× 下 1px 逻辑滚动 -> 1.25px），回退保 0-LSB。
    NonIntegerPhysicalDelta,
    /// 滚动位移为零或绝对值覆盖整个裁剪区（无存活像素可复用）。
    EmptyOrOversizedDelta,
    /// 滚动容器可见裁剪区非整数物理像素对齐或为空。
    NonIntegerPhysicalClip,
    /// 滚动容器或祖先裁剪包含圆角、超椭圆、`clip-path` 或非轴对齐/负缩放变换。
    UnsupportedContainerClipOrTransform,
    /// 滚动容器不具备 100% 不透明纯色背景（透明/半透明、渐变或多图层背景）。
    NonOpaqueOrTransparentSurface,
    /// 存在跨边界 `backdrop-filter`、`filter`、`mask`、`opacity < 1` 或非 `normal` `mix-blend-mode`。
    HasCrossBoundaryEffectOrBlend,
    /// 滚动区内存在未随容器平移的 `position: fixed`/`sticky`、兄弟覆盖层，或存在平移外的内容/样式/顺序变化。
    HasFixedStickyOrNonScrollMutation,
    /// 8-bit 目标下滚动内容包含屏幕空间抖动渐变（平移会改变 IGN 相位），回退保 0-LSB。
    HasScreenSpaceDitheredGradient,
}

/// 经严格 0-LSB 门禁验证的 `Tier-1S` 物理像素搬移与边缘增量重绘指令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScrollBlitOp {
    /// 发生滚动的容器（`None` 表示窗口根）。
    pub scroll_node: Option<NodeId>,
    /// 整个滚动容器在目标纹理中的物理像素裁剪框（含滚动条轨道，供 `FLIP_SEQUENTIAL` 汇报有效脏区）。
    pub full_clip_phys: RectU32,
    /// 扣除覆盖式滚动条轨道后可安全搬移的物理像素矩形。
    pub blit_clip_phys: RectU32,
    /// 存活像素在 `PersistentTarget` 中的源矩形。
    pub src_copy: RectU32,
    /// 存活像素搬移后的目标矩形（`dst_copy.width == src_copy.width && height == height`）。
    pub dst_copy: RectU32,
    /// 像素搬移向量（物理像素）：`dst(x, y) = src(x - dx_phys, y - dy_phys)`。
    pub dx_phys: i32,
    /// 像素搬移向量 Y（物理像素，向下滚动时内容上移故为负值）。
    pub dy_phys: i32,
    /// 需要重新清绘的物理像素矩形列表（`blit_clip_phys \ dst_copy` 的 1–2 条新暴露边缘条带 + 滚动条轨道）。
    pub repaint_rects: Vec<RectU32>,
}

impl ScrollBlitOp {
    /// 返回须计入 `PersistentTarget` / `FLIP_SEQUENTIAL` `effective_damage` 的物理像素矩形。
    #[must_use]
    pub const fn present_damage_phys(&self) -> RectU32 {
        self.full_clip_phys
    }

    /// 本次搬移复用的物理像素面积（px²）。
    #[must_use]
    pub const fn reused_pixels(&self) -> u64 {
        (self.dst_copy.width as u64) * (self.dst_copy.height as u64)
    }

    /// 本次仅需重绘的边缘增量物理像素总面积（px²）。
    #[must_use]
    pub fn repainted_pixels(&self) -> u64 {
        self.repaint_rects
            .iter()
            .map(|r| (r.width as u64) * (r.height as u64))
            .sum()
    }
}

/// 自适应滚动瓦片环中的单块内容空间瓦片坐标。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollTileCoord {
    /// 所属滚动容器（`None` 表示窗口根）。
    pub scroll_node: Option<NodeId>,
    /// 瓦片 X 网格坐标（内容空间 `x / tile_size`）。
    pub tile_x: i32,
    /// 瓦片 Y 网格坐标（内容空间 `y / tile_size`）。
    pub tile_y: i32,
}

/// 自适应滚动瓦片环的观测统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollTileRingStats {
    /// 当前驻留瓦片数。
    pub resident_tiles: usize,
    /// 当前驻留瓦片估算显存字节数。
    pub resident_bytes: usize,
    /// 累计成功执行的 `Tier-1S` 滚动搬移次数。
    pub blits_executed: u64,
    /// 累计因显存预算上限执行的 LRU 驱逐次数。
    pub evictions: u64,
    /// 累计因内容/修订号/尺寸变化触发的失效次数。
    pub invalidations: u64,
}

/// 自适应滚动瓦片环：跟踪 240Hz 滚动容器的内容空间瓦片驻留、LRU 显存预算与速度导向预取规划。
#[derive(Clone, Debug)]
pub struct ScrollTileRing {
    tile_size: u32,
    bytes_per_pixel: usize,
    max_bytes: usize,
    resident: VecDeque<(ScrollTileCoord, u64)>,
    stats: ScrollTileRingStats,
}

impl Default for ScrollTileRing {
    fn default() -> Self {
        Self::new(
            DEFAULT_SCROLL_TILE_SIZE_PX,
            4,
            DEFAULT_SCROLL_TILE_RING_MAX_BYTES,
        )
    }
}

impl ScrollTileRing {
    /// 构造带固定瓦片边长、每像素字节数与显存上限的自适应滚动瓦片环。
    #[must_use]
    pub fn new(tile_size: u32, bytes_per_pixel: usize, max_bytes: usize) -> Self {
        Self {
            tile_size: tile_size.clamp(64, 1024),
            bytes_per_pixel: bytes_per_pixel.clamp(4, 16),
            max_bytes: max_bytes.max(64 * 64 * 4),
            resident: VecDeque::new(),
            stats: ScrollTileRingStats::default(),
        }
    }

    /// 单块瓦片占用的字节数。
    #[must_use]
    pub const fn tile_bytes(&self) -> usize {
        (self.tile_size as usize) * (self.tile_size as usize) * self.bytes_per_pixel
    }

    /// 瓦片环当前能同时容纳的最大瓦片数（严格不超过 `max_bytes` 字节预算）。
    #[must_use]
    pub const fn max_tiles(&self) -> usize {
        match self.max_bytes.checked_div(self.tile_bytes()) {
            Some(n) => n,
            None => 0,
        }
    }

    /// 返回当前统计计数。
    #[must_use]
    pub const fn stats(&self) -> ScrollTileRingStats {
        self.stats
    }

    /// 根据当前可见内容区与滚动速度（物理像素/帧）规划可见瓦片及沿速度方向前瞻 1 环预取瓦片。
    #[must_use]
    pub fn plan_prefetch(
        &self,
        scroll_node: Option<NodeId>,
        visible_content_phys: Rect,
        velocity_px: (f32, f32),
    ) -> Vec<ScrollTileCoord> {
        if !(visible_content_phys.width > 0.0
            && visible_content_phys.height > 0.0
            && visible_content_phys.x.is_finite()
            && visible_content_phys.y.is_finite())
        {
            return Vec::new();
        }
        let ts = self.tile_size as f32;
        let vx = if velocity_px.0.is_finite() {
            velocity_px.0
        } else {
            0.0
        };
        let vy = if velocity_px.1.is_finite() {
            velocity_px.1
        } else {
            0.0
        };
        let pad_left = if vx < -1.0 { ts } else { 0.0 };
        let pad_right = if vx > 1.0 { ts } else { 0.0 };
        let pad_top = if vy < -1.0 { ts } else { 0.0 };
        let pad_bottom = if vy > 1.0 { ts } else { 0.0 };

        let x0 = ((visible_content_phys.x - pad_left) / ts).floor() as i32;
        let y0 = ((visible_content_phys.y - pad_top) / ts).floor() as i32;
        let x1 = ((visible_content_phys.right() + pad_right) / ts).ceil() as i32;
        let y1 = ((visible_content_phys.bottom() + pad_bottom) / ts).ceil() as i32;

        let cap = self.max_tiles().min(128);
        let mut out = Vec::new();
        for ty in y0..y1 {
            for tx in x0..x1 {
                if out.len() >= cap {
                    return out;
                }
                out.push(ScrollTileCoord {
                    scroll_node,
                    tile_x: tx,
                    tile_y: ty,
                });
            }
        }
        out
    }

    /// 登记本帧访问的瓦片坐标并按 LRU 维持显存预算上限。
    pub fn touch_tiles(&mut self, coords: &[ScrollTileCoord], frame_seq: u64) {
        let limit = self.max_tiles();
        if limit == 0 {
            self.resident.clear();
            self.sync_resident_stats();
            return;
        }
        for &coord in coords {
            if let Some(pos) = self.resident.iter().position(|(c, _)| *c == coord) {
                self.resident.remove(pos);
            }
            self.resident.push_back((coord, frame_seq));
        }
        while self.resident.len() > limit {
            self.resident.pop_front();
            self.stats.evictions = self.stats.evictions.saturating_add(1);
        }
        self.sync_resident_stats();
    }

    /// 记入一次成功执行的 `Tier-1S` 滚动搬移。
    pub fn record_blit(&mut self, op: &ScrollBlitOp, frame_seq: u64) {
        self.stats.blits_executed = self.stats.blits_executed.saturating_add(1);
        let vis = Rect::new(
            op.blit_clip_phys.x as f32,
            op.blit_clip_phys.y as f32,
            op.blit_clip_phys.width as f32,
            op.blit_clip_phys.height as f32,
        );
        let coords = self.plan_prefetch(
            op.scroll_node,
            vis,
            ((-op.dx_phys) as f32, (-op.dy_phys) as f32),
        );
        self.touch_tiles(&coords, frame_seq);
    }

    /// 作废指定滚动容器（或 `None` 作废全部）的驻留瓦片。
    pub fn invalidate(&mut self, scroll_node: Option<NodeId>) {
        let before = self.resident.len();
        match scroll_node {
            Some(id) => self.resident.retain(|(c, _)| c.scroll_node != Some(id)),
            None => self.resident.clear(),
        }
        if self.resident.len() != before {
            self.stats.invalidations = self.stats.invalidations.saturating_add(1);
        }
        self.sync_resident_stats();
    }

    fn sync_resident_stats(&mut self) {
        self.stats.resident_tiles = self.resident.len();
        self.stats.resident_bytes = self.resident.len().saturating_mul(self.tile_bytes());
    }
}

fn exact_int_px(v: f32) -> Option<i32> {
    if !v.is_finite() || v != v.round() {
        return None;
    }
    if v < (i32::MIN as f32) || v > (i32::MAX as f32) {
        return None;
    }
    Some(v as i32)
}

fn phys_translation_matches_exact_scroll(
    pm_t: [f32; 2],
    cm_t: [f32; 2],
    dx_phys: i32,
    dy_phys: i32,
    scale: f32,
) -> bool {
    let prev_px = pm_t[0] * scale;
    let cur_px = cm_t[0] * scale;
    let prev_py = pm_t[1] * scale;
    let cur_py = cm_t[1] * scale;
    let (Some(px0), Some(px1), Some(py0), Some(py1)) = (
        exact_int_px(prev_px),
        exact_int_px(cur_px),
        exact_int_px(prev_py),
        exact_int_px(cur_py),
    ) else {
        return false;
    };
    let dxf = dx_phys as f32;
    let dyf = dy_phys as f32;
    px0.checked_add(dx_phys) == Some(px1)
        && py0.checked_add(dy_phys) == Some(py1)
        && prev_px + dxf == cur_px
        && cur_px - dxf == prev_px
        && prev_py + dyf == cur_py
        && cur_py - dyf == prev_py
}

fn rect_to_exact_phys_u32(r: Rect, scale: f32, vp_w: u32, vp_h: u32) -> Option<RectU32> {
    let x0 = exact_int_px(r.x * scale)?;
    let y0 = exact_int_px(r.y * scale)?;
    let x1 = exact_int_px(r.right() * scale)?;
    let y1 = exact_int_px(r.bottom() * scale)?;
    let cx0 = x0.max(0) as u32;
    let cy0 = y0.max(0) as u32;
    let cx1 = (x1.max(0) as u32).min(vp_w);
    let cy1 = (y1.max(0) as u32).min(vp_h);
    if cx1 <= cx0 || cy1 <= cy0 {
        return None;
    }
    Some(RectU32::new(cx0, cy0, cx1 - cx0, cy1 - cy0))
}

fn rect_to_outward_phys_u32(r: Rect, scale: f32, vp_w: u32, vp_h: u32) -> Option<RectU32> {
    if !(r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite())
        || r.width <= 0.0
        || r.height <= 0.0
    {
        return None;
    }
    let x0 = (r.x * scale).floor().max(0.0) as u32;
    let y0 = (r.y * scale).floor().max(0.0) as u32;
    let x1 = (r.right() * scale).ceil().max(0.0).min(vp_w as f32) as u32;
    let y1 = (r.bottom() * scale).ceil().max(0.0).min(vp_h as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(RectU32::new(x0, y0, x1 - x0, y1 - y0))
}

fn rect_u32_intersects(a: RectU32, b: RectU32) -> bool {
    let ax1 = a.x.saturating_add(a.width);
    let ay1 = a.y.saturating_add(a.height);
    let bx1 = b.x.saturating_add(b.width);
    let by1 = b.y.saturating_add(b.height);
    a.x < bx1 && ax1 > b.x && a.y < by1 && ay1 > b.y
}

fn rect_u32_contained_in(inner: RectU32, outer: RectU32) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x.saturating_add(inner.width) <= outer.x.saturating_add(outer.width)
        && inner.y.saturating_add(inner.height) <= outer.y.saturating_add(outer.height)
}

fn rect_u32_intersection(a: RectU32, b: RectU32) -> Option<RectU32> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.x.saturating_add(a.width).min(b.x.saturating_add(b.width));
    let y1 =
        a.y.saturating_add(a.height)
            .min(b.y.saturating_add(b.height));
    (x1 > x0 && y1 > y0).then(|| RectU32::new(x0, y0, x1 - x0, y1 - y0))
}

fn effect_is_identity_chain(pt: &PropertyTrees, mut id: EffectId) -> bool {
    loop {
        if id == EffectId::ROOT {
            return true;
        }
        let node = pt.effects.get(id);
        if (node.opacity - 1.0).abs() > 1e-6
            || node.mix_blend_mode != BlendModeVal::Normal
            || node.has_active_filter()
            || node.has_active_backdrop_filter()
            || node.has_active_mask()
            || node.clip_path.is_some()
        {
            return false;
        }
        match node.parent {
            Some(parent) => id = parent,
            None => return true,
        }
    }
}

fn effect_chain_matches(
    prev_pt: &PropertyTrees,
    mut pid: EffectId,
    cur_pt: &PropertyTrees,
    mut cid: EffectId,
    scale: f32,
) -> bool {
    loop {
        if pid == EffectId::ROOT && cid == EffectId::ROOT {
            return true;
        }
        if pid == EffectId::ROOT || cid == EffectId::ROOT {
            return false;
        }
        let pn = prev_pt.effects.get(pid);
        let cn = cur_pt.effects.get(cid);
        if pn.opacity != cn.opacity
            || pn.mix_blend_mode != cn.mix_blend_mode
            || pn.isolation != cn.isolation
            || pn.is_backdrop_root != cn.is_backdrop_root
            || pn.empty_clip != cn.empty_clip
            || pn.filter_ops != cn.filter_ops
            || pn.backdrop_filter != cn.backdrop_filter
            || pn.mask != cn.mask
            || pn.clip_path != cn.clip_path
        {
            return false;
        }
        let pm = prev_pt
            .transforms
            .world_with_offset(pn.transform_id, pn.local_offset)
            .components();
        let cm = cur_pt
            .transforms
            .world_with_offset(cn.transform_id, cn.local_offset)
            .components();
        if pm != cm {
            return false;
        }
        if !clip_chain_matches_with_shift(
            prev_pt,
            pn.clip_id,
            cur_pt,
            cn.clip_id,
            (0, 0),
            scale,
            None,
        ) {
            return false;
        }
        match (pn.parent, cn.parent) {
            (Some(pp), Some(cp)) => {
                pid = pp;
                cid = cp;
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

fn clip_chain_is_pure_axis_rect(pt: &PropertyTrees, mut id: ClipId) -> bool {
    loop {
        let node = pt.clips.get(id);
        let [a, b, c, d, _, _] = pt.transforms.get(node.transform_id).world.components();
        if a != 1.0 || d != 1.0 || b != 0.0 || c != 0.0 {
            return false;
        }
        match &node.shape {
            ClipShape::Rect(_) => {}
            ClipShape::RoundedRect { radii, .. } => {
                if !radii.is_zero() {
                    return false;
                }
            }
            ClipShape::ClipPath(_) => return false,
        }
        match node.parent {
            Some(parent) => id = parent,
            None => return true,
        }
    }
}

fn element_has_screen_space_dithered_gradient(element: &super::PaintElement) -> bool {
    element
        .paint_visuals
        .as_deref()
        .is_some_and(|v| v.bg_layers.is_some())
}

fn element_is_opaque_solid_rect_container(element: &super::PaintElement) -> bool {
    if !matches!(element.visual, Visual::Container) || element.checkbox_native_indicator {
        return false;
    }
    let r = &element.resolved;
    if r.radius > 0.0
        || r.radius_full
        || r.radius_lp.is_some()
        || r.shadow.is_some()
        || r.outline_width() > 0.0
    {
        return false;
    }
    if (r.opacity - 1.0).abs() > 1e-6
        || r.mix_blend_mode != BlendModeVal::Normal
        || r.has_declared_filter
        || r.has_declared_backdrop_filter
        || r.has_declared_mask
    {
        return false;
    }
    if !element.text.is_empty()
        || element.icon.is_some()
        || element.image.is_some()
        || element.caret.is_some()
        || !element.decorations.is_empty()
        || !element.propagated_decorations.is_empty()
    {
        return false;
    }
    if let Some(vis) = element.paint_visuals.as_deref()
        && (vis.corner_radii_x.is_some()
            || vis.corner_radii_y.is_some()
            || vis.corner_shapes.is_some()
            || vis.bg_layers.is_some()
            || vis.box_shadows.is_some()
            || vis.clip_path.is_some()
            || vis.filter_ops.is_some()
            || vis.backdrop_filter_ops.is_some()
            || vis.mask_layers.is_some()
            || !matches!(
                vis.bg_clip,
                BackgroundBoxVal::BorderBox | BackgroundBoxVal::PaddingBox
            )
            || vis.bg_blend_mode != BlendModeVal::Normal)
    {
        return false;
    }
    let Some(bg_color) = r.background else {
        return false;
    };
    let rgba = resolve_color(bg_color);
    rgba[3] == 255
}

fn all_int_phys(vals: &[f32], scale: f32) -> bool {
    vals.iter().all(|&v| exact_int_px(v * scale).is_some())
}

fn rect_has_exact_int_phys(r: Rect, scale: f32) -> bool {
    all_int_phys(&[r.x, r.y, r.width, r.height, r.right(), r.bottom()], scale)
}

/// 校验滚动元素严格落入封闭、可数学证明 0-LSB 整数平移不变的纯 Tier-0 子集：
/// - 仅允许 `Visual::Container | Visual::Text` 且 `paint_visuals.is_none()`（一次性关闭全部梯度、
///   多层/椭圆/超椭圆模糊阴影 2× 降采样金字塔、非 `round` 超椭圆、虚/点线边框与外轮廓、占位符特效与 Tier-1 回退）；
/// - 边框盒、内边距、四边实线边框宽度与均匀圆形圆角半径均为精确整数物理像素；
/// - 无阴影、无外轮廓、无自裁剪溢出、无装饰线/光标/图标/图像（消除 `<image>` 裁剪顶点插值 `local_uv` 漂移）；
/// - 文本仅允许 `<= 64 ppem`、无变体、无斜切的单色字形（光栅定位统一走 `f64` `(x + 0.5).floor()` 严格平移不变）。
fn scrolled_element_has_integer_physical_geometry(
    element: &super::PaintElement,
    scale: f32,
) -> bool {
    if !matches!(element.visual, Visual::Container | Visual::Text)
        || element.paint_visuals.is_some()
        || !rect_has_exact_int_phys(element.rect, scale)
        || !all_int_phys(&element.padding, scale)
        || element.checkbox_native_indicator
        || element.caret.is_some()
        || element.icon.is_some()
        || element.image.is_some()
        || !element.decorations.is_empty()
        || !element.propagated_decorations.is_empty()
    {
        return false;
    }
    let style = element.resolved;
    if style.shadow().is_some()
        || style.outline_width() > 0.0
        || style.effective_overflow_x().clips()
        || style.effective_overflow_y().clips()
        || (style.opacity - 1.0).abs() > 1e-6
        || style.mix_blend_mode != BlendModeVal::Normal
        || style.has_declared_filter
        || style.has_declared_backdrop_filter
        || style.has_declared_mask
    {
        return false;
    }
    let bw = effective_border_widths(element.visual, style, None);
    if !all_int_phys(&bw, scale) {
        return false;
    }
    let local_rect = KurboRect::new(
        f64::from(element.rect.x),
        f64::from(element.rect.y),
        f64::from(element.rect.right()),
        f64::from(element.rect.bottom()),
    );
    let corners = CornerRadii::resolve(style, None, local_rect);
    if !corners.is_all_round()
        || [corners.tl, corners.tr, corners.br, corners.bl]
            .iter()
            .any(|&(rx, ry)| rx != ry || !all_int_phys(&[rx as f32, ry as f32], scale))
    {
        return false;
    }
    if !corners.is_zero() {
        let uniform_bw = bw[0] == bw[1] && bw[0] == bw[2] && bw[0] == bw[3];
        let inner_w = (local_rect.width() - f64::from(bw[1]) - f64::from(bw[3])).max(0.0);
        let inner_h = (local_rect.height() - f64::from(bw[0]) - f64::from(bw[2])).max(0.0);
        let (_, inner_clamped) = corners.inset_clamped(
            f64::from(bw[0]),
            f64::from(bw[1]),
            f64::from(bw[2]),
            f64::from(bw[3]),
            inner_w,
            inner_h,
        );
        if !uniform_bw || inner_clamped {
            return false;
        }
    }
    element.text.iter().all(|run| {
        let phys_size = run.font_size() * scale;
        run.color_glyph_format() == ColorGlyphFormat::Monochrome
            && phys_size.is_finite()
            && phys_size <= 64.0
            && run.normalized_coords().is_empty()
            && run.skew_degrees() == 0.0
    })
}

fn clip_chain_matches_with_shift(
    prev_pt: &PropertyTrees,
    prev_clip: ClipId,
    cur_pt: &PropertyTrees,
    cur_clip: ClipId,
    (dx_phys, dy_phys): (i32, i32),
    scale: f32,
    enclosing_clip_phys: Option<RectU32>,
) -> bool {
    let mut pid = prev_clip;
    let mut cid = cur_clip;
    loop {
        let pn = prev_pt.clips.get(pid);
        let cn = cur_pt.clips.get(cid);
        if pn.shape != cn.shape {
            return false;
        }
        let pm = prev_pt
            .transforms
            .world_with_offset(pn.transform_id, pn.local_offset)
            .components();
        let cm = cur_pt
            .transforms
            .world_with_offset(cn.transform_id, cn.local_offset)
            .components();
        if pm[0] != cm[0] || pm[1] != cm[1] || pm[2] != cm[2] || pm[3] != cm[3] {
            return false;
        }
        let same = pm[4] == cm[4] && pm[5] == cm[5];
        let shifted = (dx_phys != 0 || dy_phys != 0)
            && pm[0] == 1.0
            && pm[3] == 1.0
            && pm[1] == 0.0
            && pm[2] == 0.0
            && phys_translation_matches_exact_scroll(
                [pm[4], pm[5]],
                [cm[4], cm[5]],
                dx_phys,
                dy_phys,
                scale,
            );
        if !same && !shifted {
            return false;
        }
        if shifted {
            let shifted_rect = match &pn.shape {
                ClipShape::Rect(r) => *r,
                ClipShape::RoundedRect { rect, radii } if radii.is_zero() => *rect,
                _ => return false,
            };
            if !rect_has_exact_int_phys(shifted_rect, scale)
                || !phys_translation_matches_exact_scroll(
                    [shifted_rect.x + pm[4], shifted_rect.y + pm[5]],
                    [shifted_rect.x + cm[4], shifted_rect.y + cm[5]],
                    dx_phys,
                    dy_phys,
                    scale,
                )
                || !phys_translation_matches_exact_scroll(
                    [shifted_rect.right() + pm[4], shifted_rect.bottom() + pm[5]],
                    [shifted_rect.right() + cm[4], shifted_rect.bottom() + cm[5]],
                    dx_phys,
                    dy_phys,
                    scale,
                )
            {
                return false;
            }
        }
        // 在平移裁剪链中，仅允许完全包覆当前裁剪祖先（`enclosing_clip_phys`）的静止轴对齐矩形继续保持静止。
        if same && (dx_phys != 0 || dy_phys != 0) {
            if pm[0] != 1.0 || pm[3] != 1.0 || pm[1] != 0.0 || pm[2] != 0.0 {
                return false;
            }
            match &pn.shape {
                ClipShape::Rect(_) => {}
                ClipShape::RoundedRect { radii, .. } if radii.is_zero() => {}
                _ => return false,
            }
            if let Some(full) = enclosing_clip_phys {
                let fx0 = full.x as f32;
                let fy0 = full.y as f32;
                let fx1 = full.x.saturating_add(full.width) as f32;
                let fy1 = full.y.saturating_add(full.height) as f32;
                let ax0 = pn.world_aabb.x * scale;
                let ay0 = pn.world_aabb.y * scale;
                let ax1 = pn.world_aabb.right() * scale;
                let ay1 = pn.world_aabb.bottom() * scale;
                if !(ax0 <= fx0 && ay0 <= fy0 && ax1 >= fx1 && ay1 >= fy1) {
                    return false;
                }
            }
        }
        match (pn.parent, cn.parent) {
            (Some(pp), Some(cp)) => {
                pid = pp;
                cid = cp;
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// 规划两帧之间的 `Tier-1S` 0-LSB 整数物理像素滚动解耦搬移。
///
/// 任何一条 0-LSB 门禁不满足时均返回精确 [`ScrollDecoupleRejection`]，调用方无缝回退常规局部/全帧渲染。
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_tier1s_scroll_decouple(
    prev_pt: &PropertyTrees,
    prev_dl: &DisplayList,
    prev_by_key: &HashMap<DisplayItemKey, usize>,
    prev_offset: i32,
    prev_containers: &[ScrollContainer],
    cur_pt: &PropertyTrees,
    cur_dl: &DisplayList,
    cur_offset: i32,
    cur_containers: &[ScrollContainer],
    viewport: Viewport,
    viewport_phys: (u32, u32),
    palette: RenderPalette,
    _target_is_fp16: bool,
) -> Result<ScrollBlitOp, ScrollDecoupleRejection> {
    let scale = viewport.scale();
    if !(scale.is_finite() && scale > 0.0) || viewport_phys.0 == 0 || viewport_phys.1 == 0 {
        return Err(ScrollDecoupleRejection::BaselineOrRevisionMismatch);
    }
    if prev_containers.len() != cur_containers.len() {
        return Err(ScrollDecoupleRejection::BaselineOrRevisionMismatch);
    }
    // 非整数 DPI（如 1.1×、1.25×）下即便单次滚动位移恰凑整，子元素内部尺寸乘 `scale`
    // 仍会带入非二进分数并在跨越 `f32` 指数段时产生 1-LSB 漂移，故仅放行正整数 DPI。
    if exact_int_px(scale).is_none_or(|s| s < 1) {
        return Err(ScrollDecoupleRejection::NonIntegerPhysicalDelta);
    }

    // 1. 识别唯一发生滚动偏移变化的容器（窗口根或单个元素滚动容器）。
    let mut changed_target: Option<(Option<NodeId>, i32, i32, Rect, Rect)> = None;
    let root_dy = cur_offset.saturating_sub(prev_offset);
    if root_dy != 0 {
        let vp_box = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
        changed_target = Some((None, 0, root_dy, vp_box, vp_box));
    }
    for (p_sc, c_sc) in prev_containers.iter().zip(cur_containers.iter()) {
        if p_sc.node() != c_sc.node()
            || p_sc.border_box() != c_sc.border_box()
            || p_sc.padding_box() != c_sc.padding_box()
        {
            return Err(ScrollDecoupleRejection::BaselineOrRevisionMismatch);
        }
        if p_sc.node().is_none() {
            continue;
        }
        let d_off_x = c_sc.offset().x().saturating_sub(p_sc.offset().x());
        let d_off_y = c_sc.offset().y().saturating_sub(p_sc.offset().y());
        if d_off_x != 0 || d_off_y != 0 {
            if changed_target.is_some() {
                return Err(ScrollDecoupleRejection::NoSingleScrollDelta);
            }
            changed_target = Some((
                c_sc.node(),
                d_off_x,
                d_off_y,
                c_sc.border_box(),
                c_sc.padding_box(),
            ));
        }
    }
    let Some((scroll_node, delta_scroll_x, delta_scroll_y, layout_border_box, layout_padding_box)) =
        changed_target
    else {
        return Err(ScrollDecoupleRejection::NoSingleScrollDelta);
    };

    // 正滚动偏移把内容向负坐标方向平移。
    let dx_logical = -(delta_scroll_x as f32);
    let dy_logical = -(delta_scroll_y as f32);
    let dx_phys =
        exact_int_px(dx_logical * scale).ok_or(ScrollDecoupleRejection::NonIntegerPhysicalDelta)?;
    let dy_phys =
        exact_int_px(dy_logical * scale).ok_or(ScrollDecoupleRejection::NonIntegerPhysicalDelta)?;
    if dx_logical * scale != dx_phys as f32 || dy_logical * scale != dy_phys as f32 {
        return Err(ScrollDecoupleRejection::NonIntegerPhysicalDelta);
    }
    if dx_phys == 0 && dy_phys == 0 {
        return Err(ScrollDecoupleRejection::EmptyOrOversizedDelta);
    }

    // 2. 验证容器背景不透明、纯矩形无圆角、单位线性变换，并将本地 `padding_box` 映射到世界坐标做严格整数对齐。
    let vp_rect = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
    let mut clipped_logical = intersect_rect(layout_padding_box, vp_rect);
    let mut cur_container_idx: Option<usize> = None;
    let mut prev_container_idx: Option<usize> = None;
    if let Some(node_id) = scroll_node {
        let Some((c_idx, container_item)) = cur_dl.items.iter().enumerate().find(|(_, it)| {
            it.scene_element_idx.is_some()
                && matches!(
                    it.key,
                    DisplayItemKey::Element(
                        PaintKey::Node(id),
                        ElementPart::Full | ElementPart::BackdropOnly
                    ) if id == node_id
                )
        }) else {
            return Err(ScrollDecoupleRejection::NonOpaqueOrTransparentSurface);
        };
        let Some(&p_idx) = prev_by_key.get(&container_item.key) else {
            return Err(ScrollDecoupleRejection::BaselineOrRevisionMismatch);
        };
        cur_container_idx = Some(c_idx);
        prev_container_idx = Some(p_idx);
        let DisplayPayload::Element { element, .. } = &container_item.payload else {
            return Err(ScrollDecoupleRejection::NonOpaqueOrTransparentSurface);
        };
        if !element_is_opaque_solid_rect_container(element) {
            return Err(ScrollDecoupleRejection::NonOpaqueOrTransparentSurface);
        }
        if !effect_is_identity_chain(cur_pt, container_item.effect_id) {
            return Err(ScrollDecoupleRejection::HasCrossBoundaryEffectOrBlend);
        }
        if !clip_chain_is_pure_axis_rect(cur_pt, container_item.clip_id) {
            return Err(ScrollDecoupleRejection::UnsupportedContainerClipOrTransform);
        }
        let container_world = cur_pt
            .transforms
            .world_with_offset(container_item.transform_id, container_item.local_offset);
        let [a, b, c, d, _, _] = container_world.components();
        if a != 1.0 || d != 1.0 || b != 0.0 || c != 0.0 {
            return Err(ScrollDecoupleRejection::UnsupportedContainerClipOrTransform);
        }
        let local_pad = Rect::new(
            layout_padding_box.x - layout_border_box.x,
            layout_padding_box.y - layout_border_box.y,
            layout_padding_box.width,
            layout_padding_box.height,
        );
        let world_pad = container_world.map_rect(local_pad);
        clipped_logical = intersect_rect(
            intersect_rect(world_pad, vp_rect),
            cur_pt.clips.get(container_item.clip_id).world_aabb,
        );
    } else if palette.background[3] != 255 {
        return Err(ScrollDecoupleRejection::NonOpaqueOrTransparentSurface);
    }

    let full_clip_phys =
        rect_to_exact_phys_u32(clipped_logical, scale, viewport_phys.0, viewport_phys.1)
            .ok_or(ScrollDecoupleRejection::NonIntegerPhysicalClip)?;

    // 3. 收集落在 `full_clip_phys` 内的覆盖式滚动条轨道（含 ±1px 抗锯齿余量与边缘 inset）：
    //    从搬移矩形中整条剥离并并入互不相交的 `repaint_rects`，防止旧滚动条 thumb 随内容搬移残留重影。
    let mut blit_clip_phys = full_clip_phys;
    let mut scrollbar_repaints: Vec<RectU32> = Vec::new();
    let mut v_strip_right: Option<u32> = None;
    let mut v_strip_left: Option<u32> = None;
    let mut h_strip_bottom: Option<u32> = None;
    let mut h_strip_top: Option<u32> = None;
    for (pt, dl) in [(prev_pt, prev_dl), (cur_pt, cur_dl)] {
        for item in dl.items.iter() {
            if let DisplayPayload::Scrollbar(bar) = &item.payload {
                let Some(raw_sb) = rect_to_outward_phys_u32(
                    effective_paint_bounds(pt, item),
                    scale,
                    viewport_phys.0,
                    viewport_phys.1,
                ) else {
                    continue;
                };
                if !rect_u32_intersects(raw_sb, full_clip_phys) {
                    continue;
                }
                if !rect_u32_contained_in(raw_sb, full_clip_phys) {
                    return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                }
                // 向外扩 1px 覆盖滚动条圆角抗锯齿边缘。
                let pad_x0 = raw_sb.x.saturating_sub(1);
                let pad_y0 = raw_sb.y.saturating_sub(1);
                let pad_x1 = raw_sb
                    .x
                    .saturating_add(raw_sb.width)
                    .saturating_add(1)
                    .min(viewport_phys.0);
                let pad_y1 = raw_sb
                    .y
                    .saturating_add(raw_sb.height)
                    .saturating_add(1)
                    .min(viewport_phys.1);
                let sb_phys = RectU32::new(pad_x0, pad_y0, pad_x1 - pad_x0, pad_y1 - pad_y0);
                let Some(hit) = rect_u32_intersection(sb_phys, full_clip_phys) else {
                    continue;
                };
                let fx0 = full_clip_phys.x;
                let fy0 = full_clip_phys.y;
                let fx1 = fx0 + full_clip_phys.width;
                let fy1 = fy0 + full_clip_phys.height;
                let hx0 = hit.x;
                let hy0 = hit.y;
                let hx1 = hx0 + hit.width;
                let hy1 = hy0 + hit.height;
                match bar.axis() {
                    ScrollAxis::Vertical => {
                        if hx0 >= fx0 + full_clip_phys.width / 2 && hx0 > fx0 {
                            v_strip_right = Some(v_strip_right.map_or(hx0, |v| v.min(hx0)));
                        } else if hx1 <= fx0 + full_clip_phys.width / 2 && hx1 < fx1 {
                            v_strip_left = Some(v_strip_left.map_or(hx1, |v| v.max(hx1)));
                        } else {
                            return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                        }
                    }
                    ScrollAxis::Horizontal => {
                        if hy0 >= fy0 + full_clip_phys.height / 2 && hy0 > fy0 {
                            h_strip_bottom = Some(h_strip_bottom.map_or(hy0, |v| v.min(hy0)));
                        } else if hy1 <= fy0 + full_clip_phys.height / 2 && hy1 < fy1 {
                            h_strip_top = Some(h_strip_top.map_or(hy1, |v| v.max(hy1)));
                        } else {
                            return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                        }
                    }
                }
            }
        }
    }
    if let Some(rx0) = v_strip_right {
        let bx1 = blit_clip_phys.x + blit_clip_phys.width;
        if rx0 <= blit_clip_phys.x {
            return Err(ScrollDecoupleRejection::EmptyOrOversizedDelta);
        }
        scrollbar_repaints.push(RectU32::new(
            rx0,
            blit_clip_phys.y,
            bx1 - rx0,
            blit_clip_phys.height,
        ));
        blit_clip_phys = RectU32::new(
            blit_clip_phys.x,
            blit_clip_phys.y,
            rx0 - blit_clip_phys.x,
            blit_clip_phys.height,
        );
    }
    if let Some(lx1) = v_strip_left {
        if lx1 >= blit_clip_phys.x + blit_clip_phys.width {
            return Err(ScrollDecoupleRejection::EmptyOrOversizedDelta);
        }
        scrollbar_repaints.push(RectU32::new(
            blit_clip_phys.x,
            blit_clip_phys.y,
            lx1 - blit_clip_phys.x,
            blit_clip_phys.height,
        ));
        let bx1 = blit_clip_phys.x + blit_clip_phys.width;
        blit_clip_phys = RectU32::new(lx1, blit_clip_phys.y, bx1 - lx1, blit_clip_phys.height);
    }
    if let Some(by0_strip) = h_strip_bottom {
        let by1 = blit_clip_phys.y + blit_clip_phys.height;
        if by0_strip <= blit_clip_phys.y {
            return Err(ScrollDecoupleRejection::EmptyOrOversizedDelta);
        }
        scrollbar_repaints.push(RectU32::new(
            blit_clip_phys.x,
            by0_strip,
            blit_clip_phys.width,
            by1 - by0_strip,
        ));
        blit_clip_phys = RectU32::new(
            blit_clip_phys.x,
            blit_clip_phys.y,
            blit_clip_phys.width,
            by0_strip - blit_clip_phys.y,
        );
    }
    if let Some(ty1_strip) = h_strip_top {
        let by1 = blit_clip_phys.y + blit_clip_phys.height;
        if ty1_strip >= by1 {
            return Err(ScrollDecoupleRejection::EmptyOrOversizedDelta);
        }
        scrollbar_repaints.push(RectU32::new(
            blit_clip_phys.x,
            blit_clip_phys.y,
            blit_clip_phys.width,
            ty1_strip - blit_clip_phys.y,
        ));
        blit_clip_phys = RectU32::new(
            blit_clip_phys.x,
            ty1_strip,
            blit_clip_phys.width,
            by1 - ty1_strip,
        );
    }

    let bw = blit_clip_phys.width;
    let bh = blit_clip_phys.height;
    let abs_dx = dx_phys.unsigned_abs();
    let abs_dy = dy_phys.unsigned_abs();
    if abs_dx >= bw || abs_dy >= bh {
        return Err(ScrollDecoupleRejection::EmptyOrOversizedDelta);
    }

    // 4. 计算初始存活搬移源/目标矩形（后续可根据新进/滚出项的 1px 保守 AA 边距向内安全裁边）。
    let copy_w = bw - abs_dx;
    let copy_h = bh - abs_dy;
    let (raw_src_x, raw_dst_x) = if dx_phys >= 0 {
        (blit_clip_phys.x, blit_clip_phys.x + abs_dx)
    } else {
        (blit_clip_phys.x + abs_dx, blit_clip_phys.x)
    };
    let (raw_src_y, raw_dst_y) = if dy_phys >= 0 {
        (blit_clip_phys.y, blit_clip_phys.y + abs_dy)
    } else {
        (blit_clip_phys.y + abs_dy, blit_clip_phys.y)
    };
    let raw_src = RectU32::new(raw_src_x, raw_src_y, copy_w, copy_h);
    let raw_dst = RectU32::new(raw_dst_x, raw_dst_y, copy_w, copy_h);
    let raw_src_x1 = raw_src_x.saturating_add(copy_w);
    let raw_src_y1 = raw_src_y.saturating_add(copy_h);
    let raw_dst_x1 = raw_dst_x.saturating_add(copy_w);
    let raw_dst_y1 = raw_dst_y.saturating_add(copy_h);
    let mut trim_dx0 = raw_dst_x;
    let mut trim_dy0 = raw_dst_y;
    let mut trim_dx1 = raw_dst_x1;
    let mut trim_dy1 = raw_dst_y1;
    // 保守 `paint_bounds` 为每个展示项额外加了 1px 逻辑 AA 外边距：仅当新进入/刚滚出的项
    // 沿滚动暴露/退出边缘切入不超过 `seam_pad` 时向内收缩搬移框并把该边界条带交给增量重绘，
    // 既兼容零间距紧贴列表，又保证 `dst_copy` 与所有新增/移除项 100% 不相交（严格 0-LSB）。
    let seam_pad = (2.0 * scale).ceil().max(1.0) as u32;

    // 5. 效果树门禁：禁止任何活跃 `backdrop-filter` / 非 normal 混合 / filter / mask 跨越 `full_clip_phys`。
    for (pt, dl) in [(prev_pt, prev_dl), (cur_pt, cur_dl)] {
        for span in dl.effect_spans.iter() {
            if span.effect_id == EffectId::ROOT {
                continue;
            }
            let eff = pt.effects.get(span.effect_id);
            let risky = eff.has_active_backdrop_filter()
                || eff.has_active_filter()
                || eff.has_active_mask()
                || eff.mix_blend_mode != BlendModeVal::Normal
                || (eff.opacity - 1.0).abs() > 1e-6;
            if !risky {
                continue;
            }
            if let Some(span_phys) =
                rect_to_outward_phys_u32(span.world_bounds, scale, viewport_phys.0, viewport_phys.1)
                && rect_u32_intersects(span_phys, full_clip_phys)
            {
                return Err(ScrollDecoupleRejection::HasCrossBoundaryEffectOrBlend);
            }
            if let Some(bf) = eff.backdrop_filter.as_deref()
                && eff.has_active_backdrop_filter()
            {
                let eff_w = pt.transforms.map_local_rect(
                    eff.transform_id,
                    eff.local_offset,
                    bf.border_rect,
                );
                let [out_l, out_t, out_r, out_b] = bf.world_input_outset;
                let dom = Rect::new(
                    eff_w.x - out_l,
                    eff_w.y - out_t,
                    eff_w.width + out_l + out_r,
                    eff_w.height + out_t + out_b,
                );
                if let Some(dom_phys) =
                    rect_to_outward_phys_u32(dom, scale, viewport_phys.0, viewport_phys.1)
                    && rect_u32_intersects(dom_phys, full_clip_phys)
                {
                    return Err(ScrollDecoupleRejection::HasCrossBoundaryEffectOrBlend);
                }
            }
        }
    }

    // 6. 逐展示项严格 0-LSB 平移不变性证明：
    //    - 凡与 `blit_clip_phys` 相交的非容器项，若两边均存在则必须内容/效果/裁剪一致且世界位置
    //      精确平移 `(dx_logical, dy_logical)`、相对 Z 序严格保序（自动排除 fixed/sticky/样式变化）；
    //    - 仅存在于新帧的项不得落入 `dst_copy`（只允许落在新暴露边缘条带内）；
    //    - 仅存在于旧帧的项不得落入 `src_copy`（只允许落在已滚出边缘外）；
    //    - 位于 `full_clip_phys` 外的项必须零变化。
    let mut cur_keys: HashMap<DisplayItemKey, usize> = HashMap::with_capacity(cur_dl.items.len());
    let mut last_prev_scrolled_idx: Option<usize> = None;
    let mut last_prev_stationary_idx: Option<usize> = None;

    for (cur_idx, cur_item) in cur_dl.items.iter().enumerate() {
        cur_keys.insert(cur_item.key, cur_idx);
        let cur_bounds = effective_paint_bounds(cur_pt, cur_item);
        let cur_phys =
            rect_to_outward_phys_u32(cur_bounds, scale, viewport_phys.0, viewport_phys.1);
        if matches!(cur_item.payload, DisplayPayload::Scrollbar(_))
            && cur_phys.is_some_and(|r| rect_u32_contained_in(r, full_clip_phys))
        {
            continue;
        }
        let cur_hits_blit = cur_phys.is_some_and(|r| rect_u32_intersects(r, blit_clip_phys));

        if let Some(&prev_idx) = prev_by_key.get(&cur_item.key) {
            let prev_item = &prev_dl.items[prev_idx];
            let prev_bounds = effective_paint_bounds(prev_pt, prev_item);
            let prev_phys =
                rect_to_outward_phys_u32(prev_bounds, scale, viewport_phys.0, viewport_phys.1);
            let prev_hits_blit = prev_phys.is_some_and(|r| rect_u32_intersects(r, blit_clip_phys));

            if cur_item.payload != prev_item.payload {
                return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
            }
            let pm = prev_pt
                .transforms
                .world_with_offset(prev_item.transform_id, prev_item.local_offset)
                .components();
            let cm = cur_pt
                .transforms
                .world_with_offset(cur_item.transform_id, cur_item.local_offset)
                .components();
            if pm[0] != cm[0] || pm[1] != cm[1] || pm[2] != cm[2] || pm[3] != cm[3] {
                return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
            }
            let is_stationary = pm[4] == cm[4] && pm[5] == cm[5];
            let is_unit_linear = pm[0] == 1.0 && pm[3] == 1.0 && pm[1] == 0.0 && pm[2] == 0.0;
            let is_exact_scroll = is_unit_linear
                && phys_translation_matches_exact_scroll(
                    [pm[4], pm[5]],
                    [cm[4], cm[5]],
                    dx_phys,
                    dy_phys,
                    scale,
                );

            let is_container_or_behind = match (cur_container_idx, prev_container_idx) {
                (Some(ci), Some(pi)) => cur_idx <= ci && prev_idx <= pi,
                _ => false,
            };
            if is_container_or_behind {
                if !is_stationary
                    || !clip_chain_matches_with_shift(
                        prev_pt,
                        prev_item.clip_id,
                        cur_pt,
                        cur_item.clip_id,
                        (0, 0),
                        scale,
                        None,
                    )
                    || !effect_chain_matches(
                        prev_pt,
                        prev_item.effect_id,
                        cur_pt,
                        cur_item.effect_id,
                        scale,
                    )
                {
                    return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                }
                if let Some(last) = last_prev_stationary_idx
                    && prev_idx <= last
                {
                    return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                }
                last_prev_stationary_idx = Some(prev_idx);
                continue;
            }

            if cur_hits_blit || prev_hits_blit {
                if !is_exact_scroll
                    || !cur_phys.is_none_or(|r| rect_u32_contained_in(r, full_clip_phys))
                    || !prev_phys.is_none_or(|r| rect_u32_contained_in(r, full_clip_phys))
                {
                    // 未随滚动容器平移却覆盖搬移区，或溢出容器裁剪框：拒绝。
                    return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                }
                if !effect_is_identity_chain(prev_pt, prev_item.effect_id)
                    || !effect_is_identity_chain(cur_pt, cur_item.effect_id)
                {
                    return Err(ScrollDecoupleRejection::HasCrossBoundaryEffectOrBlend);
                }
                if !clip_chain_matches_with_shift(
                    prev_pt,
                    prev_item.clip_id,
                    cur_pt,
                    cur_item.clip_id,
                    (dx_phys, dy_phys),
                    scale,
                    Some(full_clip_phys),
                ) {
                    return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                }
                if let DisplayPayload::Element { element, .. } = &cur_item.payload {
                    // 屏幕空间渐变（含 8-bit IGN 抖动与 FP16 `dot(pos, grad) - s0` 绝对坐标求值）
                    // 在整数平移后无法保证逐比特 0-LSB，统一拒绝并回退增量/全帧渲染。
                    if element_has_screen_space_dithered_gradient(element) {
                        return Err(ScrollDecoupleRejection::HasScreenSpaceDitheredGradient);
                    }
                    if !scrolled_element_has_integer_physical_geometry(element, scale) {
                        return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                    }
                }
                if let Some(last) = last_prev_scrolled_idx
                    && prev_idx <= last
                {
                    return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                }
                last_prev_scrolled_idx = Some(prev_idx);
            } else {
                let ok_stationary = is_stationary
                    && clip_chain_matches_with_shift(
                        prev_pt,
                        prev_item.clip_id,
                        cur_pt,
                        cur_item.clip_id,
                        (0, 0),
                        scale,
                        None,
                    )
                    && effect_chain_matches(
                        prev_pt,
                        prev_item.effect_id,
                        cur_pt,
                        cur_item.effect_id,
                        scale,
                    );
                let ok_scrolled_inside = cur_phys
                    .is_none_or(|r| rect_u32_contained_in(r, full_clip_phys))
                    && prev_phys.is_none_or(|r| rect_u32_contained_in(r, full_clip_phys))
                    && is_exact_scroll
                    && effect_is_identity_chain(prev_pt, prev_item.effect_id)
                    && effect_is_identity_chain(cur_pt, cur_item.effect_id)
                    && clip_chain_matches_with_shift(
                        prev_pt,
                        prev_item.clip_id,
                        cur_pt,
                        cur_item.clip_id,
                        (dx_phys, dy_phys),
                        scale,
                        Some(full_clip_phys),
                    );
                if ok_stationary {
                    if let Some(last) = last_prev_stationary_idx
                        && prev_idx <= last
                    {
                        return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                    }
                    last_prev_stationary_idx = Some(prev_idx);
                } else if ok_scrolled_inside {
                    if let DisplayPayload::Element { element, .. } = &cur_item.payload {
                        if element_has_screen_space_dithered_gradient(element) {
                            return Err(ScrollDecoupleRejection::HasScreenSpaceDitheredGradient);
                        }
                        if !scrolled_element_has_integer_physical_geometry(element, scale) {
                            return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                        }
                    }
                } else {
                    return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                }
            }
        } else if let Some(r) = cur_phys {
            if !rect_u32_contained_in(r, full_clip_phys) {
                return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
            }
            if !effect_is_identity_chain(cur_pt, cur_item.effect_id) {
                return Err(ScrollDecoupleRejection::HasCrossBoundaryEffectOrBlend);
            }
            if let DisplayPayload::Element { element, .. } = &cur_item.payload {
                if element_has_screen_space_dithered_gradient(element) {
                    return Err(ScrollDecoupleRejection::HasScreenSpaceDitheredGradient);
                }
                if !scrolled_element_has_integer_physical_geometry(element, scale) {
                    return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                }
            }
            if rect_u32_intersects(r, raw_dst) {
                let r_x1 = r.x.saturating_add(r.width);
                let r_y1 = r.y.saturating_add(r.height);
                if dy_phys < 0 && r.y >= raw_dst_y1.saturating_sub(seam_pad) {
                    trim_dy1 = trim_dy1.min(r.y);
                } else if dy_phys > 0 && r_y1 <= raw_dst_y.saturating_add(seam_pad) {
                    trim_dy0 = trim_dy0.max(r_y1);
                } else if dx_phys < 0 && r.x >= raw_dst_x1.saturating_sub(seam_pad) {
                    trim_dx1 = trim_dx1.min(r.x);
                } else if dx_phys > 0 && r_x1 <= raw_dst_x.saturating_add(seam_pad) {
                    trim_dx0 = trim_dx0.max(r_x1);
                } else {
                    return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                }
            }
        }
    }

    // 检查仅存在于旧帧的项：必须位于容器内，且若仅因 AA 边距轻触 `raw_src` 退出边缘则安全裁边。
    for prev_item in prev_dl.items.iter() {
        if cur_keys.contains_key(&prev_item.key) {
            continue;
        }
        let prev_bounds = effective_paint_bounds(prev_pt, prev_item);
        let prev_phys =
            rect_to_outward_phys_u32(prev_bounds, scale, viewport_phys.0, viewport_phys.1);
        if matches!(prev_item.payload, DisplayPayload::Scrollbar(_))
            && prev_phys.is_some_and(|r| rect_u32_contained_in(r, full_clip_phys))
        {
            continue;
        }
        if let Some(r) = prev_phys {
            if !rect_u32_contained_in(r, full_clip_phys) {
                return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
            }
            if rect_u32_intersects(r, raw_src) {
                let r_x1 = r.x.saturating_add(r.width);
                let r_y1 = r.y.saturating_add(r.height);
                if dy_phys < 0 && r_y1 <= raw_src_y.saturating_add(seam_pad) {
                    let drop_top = r_y1.saturating_sub(raw_src_y);
                    trim_dy0 = trim_dy0.max(raw_dst_y.saturating_add(drop_top));
                } else if dy_phys > 0 && r.y >= raw_src_y1.saturating_sub(seam_pad) {
                    let drop_bot = raw_src_y1.saturating_sub(r.y);
                    trim_dy1 = trim_dy1.min(raw_dst_y1.saturating_sub(drop_bot));
                } else if dx_phys < 0 && r_x1 <= raw_src_x.saturating_add(seam_pad) {
                    let drop_left = r_x1.saturating_sub(raw_src_x);
                    trim_dx0 = trim_dx0.max(raw_dst_x.saturating_add(drop_left));
                } else if dx_phys > 0 && r.x >= raw_src_x1.saturating_sub(seam_pad) {
                    let drop_right = raw_src_x1.saturating_sub(r.x);
                    trim_dx1 = trim_dx1.min(raw_dst_x1.saturating_sub(drop_right));
                } else {
                    return Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation);
                }
            }
        }
    }

    if trim_dx1 <= trim_dx0 || trim_dy1 <= trim_dy0 {
        return Err(ScrollDecoupleRejection::EmptyOrOversizedDelta);
    }
    let final_w = trim_dx1 - trim_dx0;
    let final_h = trim_dy1 - trim_dy0;
    let dst_copy = RectU32::new(trim_dx0, trim_dy0, final_w, final_h);
    let src_copy = RectU32::new(
        (i64::from(trim_dx0) - i64::from(dx_phys)) as u32,
        (i64::from(trim_dy0) - i64::from(dy_phys)) as u32,
        final_w,
        final_h,
    );

    // 精确分解 `blit_clip_phys \ dst_copy` 为至多 4 条互不相交的边缘重绘条带，再追加滚动条轨道。
    let bx0 = blit_clip_phys.x;
    let by0 = blit_clip_phys.y;
    let bx1 = bx0.saturating_add(bw);
    let by1 = by0.saturating_add(bh);
    let mut repaint_rects: Vec<RectU32> = Vec::with_capacity(6);
    if trim_dy0 > by0 {
        repaint_rects.push(RectU32::new(bx0, by0, bw, trim_dy0 - by0));
    }
    if trim_dy1 < by1 {
        repaint_rects.push(RectU32::new(bx0, trim_dy1, bw, by1 - trim_dy1));
    }
    if trim_dx0 > bx0 {
        repaint_rects.push(RectU32::new(bx0, trim_dy0, trim_dx0 - bx0, final_h));
    }
    if trim_dx1 < bx1 {
        repaint_rects.push(RectU32::new(trim_dx1, trim_dy0, bx1 - trim_dx1, final_h));
    }
    for sb in scrollbar_repaints {
        repaint_rects.push(sb);
    }

    Ok(ScrollBlitOp {
        scroll_node,
        full_clip_phys,
        blit_clip_phys,
        src_copy,
        dst_copy,
        dx_phys,
        dy_phys,
        repaint_rects,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_tile_ring_prefetch_and_lru_eviction_respect_memory_cap() {
        // 256×256 × 4 B = 256 KiB / 瓦片；预算 1 MiB -> 最多驻留 4 块瓦片。
        let mut ring = ScrollTileRing::new(256, 4, 1024 * 1024);
        assert_eq!(ring.tile_bytes(), 262_144);
        assert_eq!(ring.max_tiles(), 4);

        let vis = Rect::new(0.0, 0.0, 256.0, 256.0);
        // 向下滚动速度 +20px/frame：应包含可见瓦片 `(0,0)` 与前瞻瓦片 `(0,1)`。
        let prefetch = ring.plan_prefetch(None, vis, (0.0, 20.0));
        assert!(prefetch.contains(&ScrollTileCoord {
            scroll_node: None,
            tile_x: 0,
            tile_y: 0,
        }));
        assert!(prefetch.contains(&ScrollTileCoord {
            scroll_node: None,
            tile_x: 0,
            tile_y: 1,
        }));

        // 连续访问 6 块独立瓦片 -> 仅保留最新 4 块，驱逐 2 次，显存不超过 1 MiB。
        let six: Vec<ScrollTileCoord> = (0..6)
            .map(|ty| ScrollTileCoord {
                scroll_node: None,
                tile_x: 0,
                tile_y: ty,
            })
            .collect();
        ring.touch_tiles(&six, 1);
        let st = ring.stats();
        assert_eq!(st.resident_tiles, 4);
        assert_eq!(st.resident_bytes, 1024 * 1024);
        assert_eq!(st.evictions, 2);

        ring.invalidate(None);
        assert_eq!(ring.stats().resident_tiles, 0);
        assert_eq!(ring.stats().invalidations, 1);

        // 字节预算低于单块瓦片大小时 `max_tiles() == 0`，`touch_tiles` 严格维持 `resident_bytes <= max_bytes`。
        let mut zero_cap = ScrollTileRing::new(512, 4, 64 * 64 * 4);
        assert_eq!(zero_cap.max_tiles(), 0);
        zero_cap.touch_tiles(&six[..1], 1);
        assert_eq!(zero_cap.stats().resident_tiles, 0);
        assert_eq!(zero_cap.stats().resident_bytes, 0);
    }

    #[test]
    fn exact_int_px_rejects_fractional_dpi_scroll_deltas() {
        assert_eq!(exact_int_px(-12.0), Some(-12));
        assert_eq!(exact_int_px(-12.000_05), None);
        // 1.25× DPI 下 1px 逻辑滚动产生 1.25px 物理偏移，必须严格拒绝。
        assert_eq!(exact_int_px(-1.25), None);
        assert_eq!(exact_int_px(f32::NAN), None);
        assert_eq!(exact_int_px(f32::INFINITY), None);
    }
}
