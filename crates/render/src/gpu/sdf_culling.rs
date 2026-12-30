//! 过绘消除与合批调度子系统：CMDC（512 B 不透明支配剔除）、阴影环脏区谓词与全影响域 CDBR（`#![forbid(unsafe_code)]`）。
//!
//! 全部变换与剔除决策遵守严格 0-LSB 等价不变量：
//! - **CMDC（[`OpaqueDominanceMask`]）**：固定 512 字节 `64×64` 屏幕瓦片位图，在根级波次中由严格内缩
//!   `1.0px` 的不透明圆角矩形标注完全覆写瓦片，仅当早期图元外扩 `1.0px` 包围盒所触及的全部瓦片位均为 `1`
//!   且未被任何回读屏障清空时才剔除；
//! - **阴影环脏区谓词（[`should_skip_outer_shadow_for_clear_rects`]）**：仅限主目标 `PersistentTarget`
//!   局部剪裁更新（绝不用于全帧或 `SdfOpacityScratch`/`filter`/`mask` 离屏重绘），当且仅当全部向外对齐
//!   整数物理像素 `clear_rects` 并集严格落于 `cutout_bounds.inset(1.0px)` 内且为非 `inset` 外阴影时跳过；
//! - **全影响域 CDBR（[`CdbrScheduler`]）**：按 `±1.0px` 外扩全影响域（支持显式屏障清空）在有界调度窗口内
//!   建立冲突 DAG，并以画家序管线亲和（阴影 -> 矩形 -> 图层贴回 -> 精灵）拓扑重排，大幅收敛绘制调用与管线切换。

use std::collections::VecDeque;

use super::sdf_backdrop::rounded_rect_contains;
use super::sdf_image::ImageInstance;
use super::sdf_pipeline::{
    LayerBlitInstance, QuadInstance, SdfBatchBuffers, SdfPassTarget, ShadowInstance, ShadowKind,
    SpriteInstance,
};
use super::sdf_planner::intersect_rect4;
use super::sdf_quad_affine::AffineQuadInstance;
use super::slug_text::SlugGlyphInstance;

/// CDBR 单窗口最大节点数；超限时自动按窗口边界冲刷，兼顾 98%+ 合批压缩率与微秒级有界时延。
const CDBR_WINDOW_SIZE: usize = 256;

/// 固定 512 字节 `64×64` 屏幕瓦片不透明支配位图（CMDC）。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(super) struct OpaqueDominanceMask {
    tiles: [u64; 64],
}

/// 精确 2D 碰撞集合：64×64 瓦片位图做 O(1) 负过滤，命中时在 16 条水平分带中执行精确 AABB 求交，
/// 既保持微秒级规划开销，又彻底杜绝粗粒度瓦片误碰撞导致无关邻居在 SDF 与 Vello 间切换。
pub(super) struct ExactRectMask {
    tiles: [u64; 64],
    bands: [Vec<[f32; 4]>; 16],
}

impl Default for ExactRectMask {
    fn default() -> Self {
        Self {
            tiles: [0_u64; 64],
            bands: std::array::from_fn(|_| Vec::new()),
        }
    }
}

impl ExactRectMask {
    #[inline]
    pub(super) fn clear(&mut self) {
        self.tiles = [0_u64; 64];
        for band in &mut self.bands {
            band.clear();
        }
    }

    #[inline]
    fn rect_to_tiles(rect: [f32; 4], inv_w: f32, inv_h: f32) -> Option<(u64, usize, usize)> {
        if !(rect[0].is_finite()
            && rect[1].is_finite()
            && rect[2].is_finite()
            && rect[3].is_finite())
            || rect[2] <= rect[0]
            || rect[3] <= rect[1]
        {
            return None;
        }
        let fx0 = (rect[0] - 1.0) * inv_w;
        let fx1 = (rect[2] + 1.0) * inv_w;
        let fy0 = (rect[1] - 1.0) * inv_h;
        let fy1 = (rect[3] + 1.0) * inv_h;
        if fx1 < 0.0 || fx0 >= 64.0 || fy1 < 0.0 || fy0 >= 64.0 {
            return None;
        }
        let x0 = fx0.floor().clamp(0.0, 63.0) as u32;
        let x1 = fx1.floor().clamp(0.0, 63.0) as u32;
        let y0 = fy0.floor().clamp(0.0, 63.0) as usize;
        let y1 = fy1.floor().clamp(0.0, 63.0) as usize;
        if x1 < x0 || y1 < y0 {
            return None;
        }
        let span = x1 - x0;
        let mask = if span >= 63 {
            u64::MAX
        } else {
            ((1_u64 << (span + 1)) - 1) << x0
        };
        Some((mask, y0, y1))
    }

    #[inline]
    pub(super) fn intersects(&self, rect: [f32; 4], inv_w: f32, inv_h: f32) -> bool {
        let Some((mask, y0, y1)) = Self::rect_to_tiles(rect, inv_w, inv_h) else {
            return false;
        };
        let mut tile_hit = false;
        for &row in &self.tiles[y0..=y1] {
            if (row & mask) != 0 {
                tile_hit = true;
                break;
            }
        }
        if !tile_hit {
            return false;
        }
        let q0 = rect[0] - 1.0;
        let q1 = rect[1] - 1.0;
        let q2 = rect[2] + 1.0;
        let q3 = rect[3] + 1.0;
        let b0 = y0 >> 2;
        let b1 = y1 >> 2;
        for band in &self.bands[b0..=b1] {
            for r in band {
                if q0 < r[2] && q2 > r[0] && q1 < r[3] && q3 > r[1] {
                    return true;
                }
            }
        }
        false
    }

    #[inline]
    pub(super) fn mark(&mut self, rect: [f32; 4], inv_w: f32, inv_h: f32) {
        let Some((mask, y0, y1)) = Self::rect_to_tiles(rect, inv_w, inv_h) else {
            return;
        };
        for row in &mut self.tiles[y0..=y1] {
            *row |= mask;
        }
        let padded = [rect[0] - 1.0, rect[1] - 1.0, rect[2] + 1.0, rect[3] + 1.0];
        let b0 = y0 >> 2;
        let b1 = y1 >> 2;
        for band in &mut self.bands[b0..=b1] {
            band.push(padded);
        }
    }
}

const _: () = assert!(std::mem::size_of::<OpaqueDominanceMask>() == 512);

impl Default for OpaqueDominanceMask {
    fn default() -> Self {
        Self::new()
    }
}

impl OpaqueDominanceMask {
    #[inline]
    pub(super) const fn new() -> Self {
        Self { tiles: [0_u64; 64] }
    }

    #[inline]
    pub(super) fn clear(&mut self) {
        self.tiles = [0_u64; 64];
    }

    /// 标记严格内含于 `inner_rect`（已内缩 `1.0px`）的全部屏幕瓦片为完全覆写。
    pub(super) fn mark_contained_rect(&mut self, inner: [f32; 4], vp_w: f32, vp_h: f32) {
        if !(vp_w.is_finite()
            && vp_h.is_finite()
            && vp_w > 0.0
            && vp_h > 0.0
            && inner.iter().all(|v| v.is_finite()))
        {
            return;
        }
        let in_x0 = f64::from(inner[0]).max(0.0);
        let in_y0 = f64::from(inner[1]).max(0.0);
        let in_x1 = f64::from(inner[2]).min(f64::from(vp_w));
        let in_y1 = f64::from(inner[3]).min(f64::from(vp_h));
        if in_x1 <= in_x0 || in_y1 <= in_y0 {
            return;
        }
        let tile_w = f64::from(vp_w) / 64.0;
        let tile_h = f64::from(vp_h) / 64.0;
        if !(tile_w > 0.0 && tile_h > 0.0) {
            return;
        }

        let mut tx0 = (in_x0 / tile_w).ceil().clamp(0.0, 64.0) as usize;
        while tx0 < 64 && (tx0 as f64) * tile_w < in_x0 {
            tx0 += 1;
        }
        let mut tx1 = (in_x1 / tile_w).floor().clamp(0.0, 64.0) as usize;
        while tx1 > 0 && (tx1 as f64) * tile_w > in_x1 {
            tx1 -= 1;
        }
        if tx0 >= tx1 {
            return;
        }

        let mut ty0 = (in_y0 / tile_h).ceil().clamp(0.0, 64.0) as usize;
        while ty0 < 64 && (ty0 as f64) * tile_h < in_y0 {
            ty0 += 1;
        }
        let mut ty1 = (in_y1 / tile_h).floor().clamp(0.0, 64.0) as usize;
        while ty1 > 0 && (ty1 as f64) * tile_h > in_y1 {
            ty1 -= 1;
        }
        if ty0 >= ty1 {
            return;
        }

        let mask = bit_range_mask(tx0, tx1);
        for row in &mut self.tiles[ty0..ty1] {
            *row |= mask;
        }
    }

    /// 标记不透明圆角/椭圆/凸超椭圆矩形（`alpha == 1.0`）的水平与垂直两条最大内切实心条带（均再内缩 `1.0px`）。
    pub(super) fn mark_opaque_rounded_rect(
        &mut self,
        bounds: [f32; 4],
        clip_rect: [f32; 4],
        radii_x: [f32; 4],
        radii_y: [f32; 4],
        vp_w: f32,
        vp_h: f32,
    ) {
        if !(bounds.iter().all(|v| v.is_finite())
            && clip_rect.iter().all(|v| v.is_finite())
            && radii_x.iter().all(|v| v.is_finite() && *v >= 0.0)
            && radii_y.iter().all(|v| v.is_finite() && *v >= 0.0))
        {
            return;
        }
        if bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
            return;
        }
        let left_r = radii_x[0].max(radii_x[3]);
        let right_r = radii_x[1].max(radii_x[2]);
        let top_r = radii_y[0].max(radii_y[1]);
        let bot_r = radii_y[3].max(radii_y[2]);

        let horiz = intersect_rect4(
            [
                bounds[0] + left_r,
                bounds[1],
                bounds[2] - right_r,
                bounds[3],
            ],
            clip_rect,
        );
        self.mark_contained_rect(
            [
                horiz[0] + 1.0,
                horiz[1] + 1.0,
                horiz[2] - 1.0,
                horiz[3] - 1.0,
            ],
            vp_w,
            vp_h,
        );

        let vert = intersect_rect4(
            [bounds[0], bounds[1] + top_r, bounds[2], bounds[3] - bot_r],
            clip_rect,
        );
        self.mark_contained_rect(
            [vert[0] + 1.0, vert[1] + 1.0, vert[2] - 1.0, vert[3] - 1.0],
            vp_w,
            vp_h,
        );
    }

    /// 回读屏障（`backdrop-filter` / `world_input_outset` / 非 `normal` 混合域）：
    /// 清除与外扩 `1.0px` 回读域相交的全部瓦片，确保屏障之后的图元绝不会被屏障前的遮挡体错误剔除。
    pub(super) fn clear_readback_domain(&mut self, domain: [f32; 4], vp_w: f32, vp_h: f32) {
        if !(vp_w.is_finite()
            && vp_h.is_finite()
            && vp_w > 0.0
            && vp_h > 0.0
            && domain.iter().all(|v| v.is_finite()))
        {
            // 非有限坐标保守清空整张支配掩码，确保绝不跨未知回读域误剔除。
            self.clear();
            return;
        }
        let Some((mask, ty0, ty1)) = intersecting_tile_span(domain, vp_w, vp_h) else {
            return;
        };
        let inv = !mask;
        for row in &mut self.tiles[ty0..=ty1] {
            *row &= inv;
        }
    }

    /// 检查外扩 `1.0px` 后的图元影响域是否已被前景不透明瓦片 100% 覆盖（空盒或视口外空域视为已剔除）。
    pub(super) fn is_fully_occluded(&self, bounds: [f32; 4], vp_w: f32, vp_h: f32) -> bool {
        if !(vp_w.is_finite()
            && vp_h.is_finite()
            && vp_w > 0.0
            && vp_h > 0.0
            && bounds.iter().all(|v| v.is_finite()))
        {
            return false;
        }
        if bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
            return true;
        }
        let qx0 = (bounds[0] - 1.0).max(0.0);
        let qy0 = (bounds[1] - 1.0).max(0.0);
        let qx1 = (bounds[2] + 1.0).min(vp_w);
        let qy1 = (bounds[3] + 1.0).min(vp_h);
        if qx1 <= qx0 || qy1 <= qy0 {
            return true;
        }
        let Some((mask, ty0, ty1)) = intersecting_tile_span(bounds, vp_w, vp_h) else {
            return true;
        };
        for &row in &self.tiles[ty0..=ty1] {
            if (row & mask) != mask {
                return false;
            }
        }
        true
    }
}

#[inline]
fn bit_range_mask(start: usize, end_excl: usize) -> u64 {
    let count = end_excl.saturating_sub(start);
    if count == 0 {
        return 0;
    }
    if count >= 64 {
        u64::MAX
    } else {
        ((1_u64 << count) - 1) << start
    }
}

fn intersecting_tile_span(bounds: [f32; 4], vp_w: f32, vp_h: f32) -> Option<(u64, usize, usize)> {
    if !(vp_w.is_finite()
        && vp_h.is_finite()
        && vp_w > 0.0
        && vp_h > 0.0
        && bounds.iter().all(|v| v.is_finite()))
    {
        return None;
    }
    let qx0 = (f64::from(bounds[0]) - 1.0).max(0.0);
    let qy0 = (f64::from(bounds[1]) - 1.0).max(0.0);
    let qx1 = (f64::from(bounds[2]) + 1.0).min(f64::from(vp_w));
    let qy1 = (f64::from(bounds[3]) + 1.0).min(f64::from(vp_h));
    if qx1 <= qx0 || qy1 <= qy0 {
        return None;
    }
    let tile_w = f64::from(vp_w) / 64.0;
    let tile_h = f64::from(vp_h) / 64.0;
    if !(tile_w > 0.0 && tile_h > 0.0) {
        return None;
    }

    let mut tx0 = (qx0 / tile_w).floor().clamp(0.0, 63.0) as usize;
    while tx0 > 0 && (tx0 as f64) * tile_w > qx0 {
        tx0 -= 1;
    }
    let mut tx1 = ((qx1 / tile_w).ceil() - 1.0).clamp(0.0, 63.0) as usize;
    while tx1 < 63 && ((tx1 + 1) as f64) * tile_w < qx1 {
        tx1 += 1;
    }

    let mut ty0 = (qy0 / tile_h).floor().clamp(0.0, 63.0) as usize;
    while ty0 > 0 && (ty0 as f64) * tile_h > qy0 {
        ty0 -= 1;
    }
    let mut ty1 = ((qy1 / tile_h).ceil() - 1.0).clamp(0.0, 63.0) as usize;
    while ty1 < 63 && ((ty1 + 1) as f64) * tile_h < qy1 {
        ty1 += 1;
    }

    Some((bit_range_mask(tx0, tx1 + 1), ty0, ty1))
}

/// 若 `QuadInstance` 属于可证明全不透明的实心遮挡体，返回其不透明圆角矩形 `(bounds, radii_x, radii_y)`。
pub(super) fn quad_opaque_occluder(q: &QuadInstance) -> Option<([f32; 4], [f32; 4], [f32; 4])> {
    // 激活共享 `ClipChain` 时祖先圆角可能挖空内切条带边缘，保守不充当遮挡体。
    if q.shape_clip[1] > 0 {
        return None;
    }
    let mode = q.extra[0];
    // 虚线边框（`mode > 2.5`）留白间隙不视为实心遮挡。
    if !mode.is_finite() || mode > 2.5 {
        return None;
    }
    // Mode 2.0: 2-stop 线性渐变仅当起止双色均有限且完全不透明时全盒不透明。
    if mode > 1.5 {
        let a0 = q.bg_color[3];
        let a1 = q.border_or_bg2[3];
        return (a0.is_finite() && a1.is_finite() && a0 >= 1.0 && a1 >= 1.0)
            .then_some((q.bounds, q.radii, q.radii_y));
    }
    if !q.bg_color[3].is_finite() || q.bg_color[3] < 1.0 {
        return None;
    }
    let has_border =
        (q.border_widths[0] + q.border_widths[1] + q.border_widths[2] + q.border_widths[3]) > 0.0;
    // Mode 0.0 (`border-box`): 背景铺满外盒，即使边框半透明，最终混合结果 Alpha 仍恒为 1.0。
    if mode <= 0.5 || !has_border || (q.border_or_bg2[3].is_finite() && q.border_or_bg2[3] >= 1.0) {
        return Some((q.bounds, q.radii, q.radii_y));
    }
    // Mode 1.0 (`padding-box`) 且边框半透明：仅内边距盒内严格不透明；
    // 任意 `corner-shape` 内角半径恒不超过外角半径 `q.radii` / `q.radii_y`，以此为保守上界绝不越界。
    let bw = q.border_widths;
    let inner = [
        q.bounds[0] + bw[3],
        q.bounds[1] + bw[0],
        q.bounds[2] - bw[1],
        q.bounds[3] - bw[2],
    ];
    if inner[2] <= inner[0] || inner[3] <= inner[1] {
        return None;
    }
    Some((inner, q.radii, q.radii_y))
}

/// 外阴影几何拆分为内容挖空盒与完整阴影环影响域。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ShadowBoundsSplit {
    /// 元素自身边框盒（外阴影严格挖空区域）。
    pub(super) content_bounds: [f32; 4],
    /// 外阴影外扩物理包围盒（含高斯截断余量并受 `clip_rect` 裁切）。
    pub(super) shadow_ring_bounds: [f32; 4],
}

/// 提取单个阴影实例的 `(content_bounds, shadow_ring_bounds)`。
#[inline]
pub(super) fn split_shadow_bounds(shadow: &ShadowInstance) -> ShadowBoundsSplit {
    let ring = if shadow.is_inset {
        // 模糊内阴影的裁剪边界位于 `cutout_bounds`（`padding_box`）；锐利内阴影位于 `shadow_bounds`。
        let active = if shadow.kind == ShadowKind::Blur {
            shadow.cutout_bounds
        } else {
            shadow.shadow_bounds
        };
        intersect_rect4(active, shadow.clip_rect)
    } else {
        let pad = shadow.params[1].max(0.0);
        intersect_rect4(
            [
                shadow.shadow_bounds[0] - pad,
                shadow.shadow_bounds[1] - pad,
                shadow.shadow_bounds[2] + pad,
                shadow.shadow_bounds[3] + pad,
            ],
            shadow.clip_rect,
        )
    };
    ShadowBoundsSplit {
        content_bounds: shadow.cutout_bounds,
        shadow_ring_bounds: ring,
    }
}

/// 形式化阴影环脏区谓词：仅在主目标 `PersistentTarget` 局部剪裁更新中调用。
///
/// 当且仅当阴影为非 `inset` 外阴影、`clear_rects` 非空，且全部向外对齐整数物理像素
/// `clear_rects` 并集完全落于 `cutout_bounds.inset(1.0px)` 内时返回 `true`（可 0-LSB 跳过外阴影重绘）。
pub(super) fn should_skip_outer_shadow_for_clear_rects(
    shadow: &ShadowInstance,
    clear_rects: &[[u32; 4]],
) -> bool {
    if shadow.is_inset || clear_rects.is_empty() {
        return false;
    }
    let cb = split_shadow_bounds(shadow).content_bounds;
    if !cb.iter().all(|v| v.is_finite()) || !shadow.cutout_radii.iter().all(|v| v.is_finite()) {
        return false;
    }
    let inset_bounds = [cb[0] + 1.0, cb[1] + 1.0, cb[2] - 1.0, cb[3] - 1.0];
    if inset_bounds[2] <= inset_bounds[0] || inset_bounds[3] <= inset_bounds[1] {
        return false;
    }
    // 精确同心内缩 1.0px 后逐角半径同步减 1.0（不做额外盒宽夹紧，保持单侧大圆角同心圆心不变）。
    let inset_radii = shadow.cutout_radii.map(|r| (r - 1.0).max(0.0));
    let mut saw_non_empty = false;
    for &[x, y, w, h] in clear_rects {
        if w == 0 || h == 0 {
            continue;
        }
        let (Some(x1), Some(y1)) = (x.checked_add(w), y.checked_add(h)) else {
            return false;
        };
        // 超出 `f32` 精确整数表示域时保守不跳过，防止隐式舍入缩小脏矩形。
        if x1 > (1 << 24) || y1 > (1 << 24) {
            return false;
        }
        saw_non_empty = true;
        let rect = [x as f32, y as f32, x1 as f32, y1 as f32];
        if !rounded_rect_contains(inset_bounds, inset_radii, rect, [0.0; 4]) {
            return false;
        }
    }
    saw_non_empty
}

/// CDBR 画家序管线亲和类别（按阴影 -> 矩形 -> 图层贴回 -> 图像 -> 精灵排序，自然解锁后续同管线合批）。
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CdbrBatchKey {
    ShadowRing = 0,
    ShadowBlur = 1,
    ShadowSharpOffset = 2,
    QuadBasic = 3,
    QuadDashed = 4,
    QuadAffine = 5,
    LayerBlit = 6,
    Image = 7,
    Sprite = 8,
    SlugText = 9,
}

const CDBR_KEY_COUNT: usize = 10;

/// 进入 CMDC + CDBR 调度流水线的单个 SDF 原始绘制原语（或显式屏障）。
#[derive(Clone, Copy, Debug)]
pub(super) enum StagedSdfDraw {
    Quad(QuadInstance),
    AffineQuad(AffineQuadInstance),
    Shadow(ShadowInstance),
    Sprite(SpriteInstance),
    Image(ImageInstance),
    SlugText(SlugGlyphInstance),
    LayerBlit(LayerBlitInstance),
    /// 显式冲突屏障（如回读域 / 跨效应边界）：禁止任意原语跨屏障重排或跨屏障剔除。
    Barrier {
        readback_domain: [f32; 4],
    },
}

impl StagedSdfDraw {
    #[inline]
    pub(super) fn influence_bounds(&self) -> [f32; 4] {
        match self {
            Self::Quad(q) => pad_1px(intersect_rect4(q.bounds, q.clip_rect)),
            Self::AffineQuad(aq) => pad_1px(intersect_rect4(aq.screen_aabb, aq.clip_rect)),
            Self::Shadow(s) => pad_1px(split_shadow_bounds(s).shadow_ring_bounds),
            Self::Sprite(sp) => pad_1px(intersect_rect4(sprite_aabb(sp), sp.clip_rect)),
            Self::Image(img) => pad_1px(intersect_rect4(img.bounds, img.clip_rect)),
            Self::SlugText(sl) => pad_1px(intersect_rect4(slug_aabb(sl), sl.clip_rect)),
            Self::LayerBlit(lb) => pad_1px(intersect_rect4(lb.dst_rect, lb.clip_rect)),
            Self::Barrier { readback_domain } => pad_1px(*readback_domain),
        }
    }

    #[inline]
    fn batch_key(&self) -> Option<CdbrBatchKey> {
        match self {
            Self::Quad(q) => Some(if q.extra[0] > 2.5 {
                CdbrBatchKey::QuadDashed
            } else {
                CdbrBatchKey::QuadBasic
            }),
            Self::AffineQuad(_) => Some(CdbrBatchKey::QuadAffine),
            Self::Shadow(s) => Some(match s.kind {
                ShadowKind::Ring => CdbrBatchKey::ShadowRing,
                ShadowKind::Blur => CdbrBatchKey::ShadowBlur,
                ShadowKind::SharpOffset => CdbrBatchKey::ShadowSharpOffset,
            }),
            Self::Sprite(_) => Some(CdbrBatchKey::Sprite),
            Self::Image(_) => Some(CdbrBatchKey::Image),
            Self::SlugText(_) => Some(CdbrBatchKey::SlugText),
            Self::LayerBlit(_) => Some(CdbrBatchKey::LayerBlit),
            Self::Barrier { .. } => None,
        }
    }
}

#[inline]
fn pad_1px(r: [f32; 4]) -> [f32; 4] {
    if !r.iter().all(|v| v.is_finite()) {
        return [-f32::MAX, -f32::MAX, f32::MAX, f32::MAX];
    }
    if r[2] <= r[0] || r[3] <= r[1] {
        return [0.0; 4];
    }
    [r[0] - 1.0, r[1] - 1.0, r[2] + 1.0, r[3] + 1.0]
}

#[inline]
fn slug_aabb(sl: &SlugGlyphInstance) -> [f32; 4] {
    let ox = sl.origin_axis_x[0];
    let oy = sl.origin_axis_x[1];
    let ax = sl.origin_axis_x[2];
    let ay = sl.origin_axis_x[3];
    let bx = sl.axis_y_pad[0];
    let by = sl.axis_y_pad[1];
    let x0 = ox.min(ox + ax).min(ox + bx).min(ox + ax + bx);
    let y0 = oy.min(oy + ay).min(oy + by).min(oy + ay + by);
    let x1 = ox.max(ox + ax).max(ox + bx).max(ox + ax + bx);
    let y1 = oy.max(oy + ay).max(oy + by).max(oy + ay + by);
    [x0, y0, x1, y1]
}

#[inline]
fn sprite_aabb(sp: &SpriteInstance) -> [f32; 4] {
    let ox = sp.origin_axis_x[0];
    let oy = sp.origin_axis_x[1];
    let ax = sp.origin_axis_x[2];
    let ay = sp.origin_axis_x[3];
    let bx = sp.axis_y_flags[0];
    let by = sp.axis_y_flags[1];
    let x0 = ox.min(ox + ax).min(ox + bx).min(ox + ax + bx);
    let y0 = oy.min(oy + ay).min(oy + by).min(oy + ay + by);
    let x1 = ox.max(ox + ax).max(ox + bx).max(ox + ax + bx);
    let y1 = oy.max(oy + ay).max(oy + by).max(oy + ay + by);
    [x0, y0, x1, y1]
}

/// 计算单个包围盒在 `8×8` 粗网格上的 64-bit 碰撞预滤掩码（用于 CDBR O(1) 负过滤）。
#[inline]
fn coarse_mask_8x8(b: [f32; 4], inv_cell_w: f32, inv_cell_h: f32) -> u64 {
    if !b.iter().all(|v| v.is_finite()) {
        return u64::MAX;
    }
    if b[2] <= b[0] || b[3] <= b[1] {
        return 0;
    }
    let fx0 = b[0] * inv_cell_w;
    let fx1 = b[2] * inv_cell_w;
    let fy0 = b[1] * inv_cell_h;
    let fy1 = b[3] * inv_cell_h;
    if fx1 < 0.0 || fx0 >= 8.0 || fy1 < 0.0 || fy0 >= 8.0 {
        return 0;
    }
    let x0 = fx0.floor().clamp(0.0, 7.0) as u32;
    let x1 = fx1.floor().clamp(0.0, 7.0) as u32;
    let y0 = fy0.floor().clamp(0.0, 7.0) as u32;
    let y1 = fy1.floor().clamp(0.0, 7.0) as u32;
    let row_bits = (((1_u64 << (x1 - x0 + 1)) - 1) << x0) & 0xff;
    let mut mask = 0_u64;
    for y in y0..=y1 {
        mask |= row_bits << (y * 8);
    }
    mask
}

/// 跨帧复用的 CMDC + CDBR 调度器（稳态零堆分配）。
pub(super) struct CdbrScheduler {
    dominance: OpaqueDominanceMask,
    kept_flags: Vec<bool>,
    bounds: Vec<[f32; 4]>,
    masks: Vec<u64>,
    in_degree: Vec<u16>,
    adj_head: Vec<u32>,
    adj_to: Vec<u16>,
    adj_next: Vec<u32>,
    ready: [VecDeque<u16>; CDBR_KEY_COUNT],
}

impl Default for CdbrScheduler {
    fn default() -> Self {
        Self {
            dominance: OpaqueDominanceMask::new(),
            kept_flags: Vec::new(),
            bounds: Vec::new(),
            masks: Vec::new(),
            in_degree: Vec::new(),
            adj_head: Vec::new(),
            adj_to: Vec::new(),
            adj_next: Vec::new(),
            ready: std::array::from_fn(|_| VecDeque::new()),
        }
    }
}

/// 单帧 CMDC 剔除与阴影环跳过统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CullingStats {
    pub(super) cmdc_culled_draws: u32,
    pub(super) shadow_ring_skipped: u32,
}

impl CdbrScheduler {
    /// 对单个波次的暂存原语执行可选 CMDC 不透明支配剔除 + 全影响域 CDBR 拓扑重排并写入 `batches`。
    ///
    /// 返回本波次由 CMDC 剔除的原语数量。
    pub(super) fn compile_wave(
        &mut self,
        staged: &[StagedSdfDraw],
        target: SdfPassTarget,
        vp_size: (f32, f32),
        enable_cmdc: bool,
        batches: &mut SdfBatchBuffers,
    ) -> u32 {
        if staged.is_empty() {
            return 0;
        }
        let (vp_w, vp_h) = (vp_size.0.max(1.0), vp_size.1.max(1.0));
        let mut culled = 0_u32;

        // 1. CMDC 逆序不透明支配剔除（从前景向背景扫描，回读屏障即时清空对应瓦片）。
        self.kept_flags.clear();
        self.kept_flags.resize(staged.len(), true);
        if enable_cmdc {
            self.dominance.clear();
            for (i, draw) in staged.iter().enumerate().rev() {
                match draw {
                    StagedSdfDraw::Barrier { readback_domain } => {
                        self.dominance
                            .clear_readback_domain(*readback_domain, vp_w, vp_h);
                    }
                    StagedSdfDraw::Quad(q) => {
                        let b = draw.influence_bounds();
                        if self.dominance.is_fully_occluded(b, vp_w, vp_h) {
                            self.kept_flags[i] = false;
                            culled += 1;
                            continue;
                        }
                        if let Some((ob, orx, ory)) = quad_opaque_occluder(q) {
                            self.dominance.mark_opaque_rounded_rect(
                                ob,
                                q.clip_rect,
                                orx,
                                ory,
                                vp_w,
                                vp_h,
                            );
                        }
                    }
                    StagedSdfDraw::AffineQuad(_)
                    | StagedSdfDraw::Shadow(_)
                    | StagedSdfDraw::Sprite(_)
                    | StagedSdfDraw::Image(_)
                    | StagedSdfDraw::SlugText(_)
                    | StagedSdfDraw::LayerBlit(_) => {
                        let b = draw.influence_bounds();
                        if self.dominance.is_fully_occluded(b, vp_w, vp_h) {
                            self.kept_flags[i] = false;
                            culled += 1;
                        }
                    }
                }
            }
        }

        // 2. 按显式屏障与固定窗口上限分片执行全影响域 CDBR 拓扑重排。
        let inv_cell_w = 8.0 / vp_w;
        let inv_cell_h = 8.0 / vp_h;
        let mut window_indices: [usize; CDBR_WINDOW_SIZE] = [0; CDBR_WINDOW_SIZE];
        let mut window_len = 0usize;

        for (i, draw) in staged.iter().enumerate() {
            if !self.kept_flags[i] {
                continue;
            }
            if matches!(draw, StagedSdfDraw::Barrier { .. }) {
                if window_len > 0 {
                    self.flush_cdbr_window(
                        staged,
                        &window_indices[..window_len],
                        target,
                        inv_cell_w,
                        inv_cell_h,
                        batches,
                    );
                    window_len = 0;
                }
                continue;
            }
            window_indices[window_len] = i;
            window_len += 1;
            if window_len == CDBR_WINDOW_SIZE {
                self.flush_cdbr_window(
                    staged,
                    &window_indices[..window_len],
                    target,
                    inv_cell_w,
                    inv_cell_h,
                    batches,
                );
                window_len = 0;
            }
        }
        if window_len > 0 {
            self.flush_cdbr_window(
                staged,
                &window_indices[..window_len],
                target,
                inv_cell_w,
                inv_cell_h,
                batches,
            );
        }

        culled
    }

    fn flush_cdbr_window(
        &mut self,
        staged: &[StagedSdfDraw],
        indices: &[usize],
        target: SdfPassTarget,
        inv_cell_w: f32,
        inv_cell_h: f32,
        batches: &mut SdfBatchBuffers,
    ) {
        let n = indices.len();
        if n == 0 {
            return;
        }
        if n == 1 {
            emit_single_staged(&staged[indices[0]], target, batches);
            return;
        }

        self.bounds.clear();
        self.masks.clear();
        self.in_degree.clear();
        self.adj_head.clear();
        self.adj_to.clear();
        self.adj_next.clear();
        for q in &mut self.ready {
            q.clear();
        }

        for &idx in indices {
            let b = staged[idx].influence_bounds();
            self.bounds.push(b);
            self.masks.push(coarse_mask_8x8(b, inv_cell_w, inv_cell_h));
        }
        self.in_degree.resize(n, 0);
        self.adj_head.resize(n, u32::MAX);

        // 构造冲突 DAG：任意两项 `u < v` 只要全影响域相交即建立有向边 `u -> v`，
        // 保证任意像素上的片元写入序与原始 CSS 2.2 Appendix E 严格一致。
        for v in 1..n {
            let bv = self.bounds[v];
            let mv = self.masks[v];
            if mv == 0 {
                continue;
            }
            for u in 0..v {
                if (self.masks[u] & mv) == 0 {
                    continue;
                }
                let bu = self.bounds[u];
                if bu[0] < bv[2] && bu[2] > bv[0] && bu[1] < bv[3] && bu[3] > bv[1] {
                    let edge_idx = self.adj_to.len() as u32;
                    self.adj_to.push(v as u16);
                    self.adj_next.push(self.adj_head[u]);
                    self.adj_head[u] = edge_idx;
                    self.in_degree[v] += 1;
                }
            }
        }

        for (u, &deg) in self.in_degree.iter().enumerate() {
            if deg == 0
                && let Some(key) = staged[indices[u]].batch_key()
            {
                self.ready[key as usize].push_back(u as u16);
            }
        }

        let mut active_key: Option<usize> = None;
        let mut emitted = 0usize;
        while emitted < n {
            let chosen_key = if let Some(k) = active_key
                && !self.ready[k].is_empty()
            {
                k
            } else {
                let Some(next_k) = self.ready.iter().position(|q| !q.is_empty()) else {
                    break;
                };
                active_key = Some(next_k);
                next_k
            };

            let u = self.ready[chosen_key]
                .pop_front()
                .expect("non-empty ready queue") as usize;
            emit_single_staged(&staged[indices[u]], target, batches);
            emitted += 1;

            let mut edge = self.adj_head[u];
            while edge != u32::MAX {
                let v = self.adj_to[edge as usize] as usize;
                self.in_degree[v] -= 1;
                if self.in_degree[v] == 0
                    && let Some(key) = staged[indices[v]].batch_key()
                {
                    self.ready[key as usize].push_back(v as u16);
                }
                edge = self.adj_next[edge as usize];
            }
        }
        debug_assert_eq!(emitted, n, "CDBR conflict graph is strictly acyclic");
    }
}

#[inline]
fn emit_single_staged(draw: &StagedSdfDraw, target: SdfPassTarget, batches: &mut SdfBatchBuffers) {
    match *draw {
        StagedSdfDraw::Quad(q) => batches.push_quad_to(target, q),
        StagedSdfDraw::AffineQuad(aq) => batches.push_affine_quad_to(target, aq),
        StagedSdfDraw::Shadow(s) => batches.push_shadow_to(target, s),
        StagedSdfDraw::Sprite(sp) => batches.push_sprite_to(target, sp),
        StagedSdfDraw::Image(img) => batches.push_image_to(target, img),
        StagedSdfDraw::SlugText(sl) => batches.push_slug_to(target, sl),
        StagedSdfDraw::LayerBlit(lb) => batches.push_layer_blit_to(target, lb),
        StagedSdfDraw::Barrier { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::atlas_pool::AtlasPageKind;
    use crate::gpu::sdf_pipeline::{QuadKind, SdfDrawRun};

    fn make_solid_quad(bounds: [f32; 4], alpha: f32) -> QuadInstance {
        QuadInstance {
            bounds,
            clip_rect: [0.0, 0.0, 640.0, 640.0],
            radii: [0.0; 4],
            border_widths: [0.0; 4],
            bg_color: [1.0, 0.0, 0.0, alpha],
            border_or_bg2: [0.0; 4],
            extra: [0.0; 4],
            radii_y: [0.0; 4],
            shape_clip: [0; 4],
        }
    }

    fn make_outer_shadow(
        bounds: [f32; 4],
        cutout_radii: [f32; 4],
        is_inset: bool,
    ) -> ShadowInstance {
        ShadowInstance {
            kind: ShadowKind::Blur,
            is_inset,
            shadow_bounds: bounds,
            clip_rect: [0.0, 0.0, 640.0, 640.0],
            cutout_bounds: bounds,
            cutout_radii,
            color: [0.0, 0.0, 0.0, 0.5],
            params: [6.0, 24.0, if is_inset { 1.0 } else { 0.0 }, 0.0],
            shadow_radii: cutout_radii,
            clip_chain: [0; 4],
        }
    }

    fn make_sprite(x: f32, y: f32, w: f32, h: f32) -> SpriteInstance {
        SpriteInstance {
            page_kind: AtlasPageKind::MaskR8,
            page: 0,
            origin_axis_x: [x, y, w, 0.0],
            axis_y_flags: [0.0, h, 0.0, 0.0],
            uv_rect: [0.0, 0.0, 0.1, 0.1],
            clip_rect: [0.0, 0.0, 640.0, 640.0],
            color: [0.0, 0.0, 0.0, 1.0],
            clip_chain: [0; 4],
        }
    }

    #[test]
    fn cmdc_mask_is_512_bytes_and_strictly_conservative_with_readback_barriers() {
        assert_eq!(std::mem::size_of::<OpaqueDominanceMask>(), 512);
        let mut mask = OpaqueDominanceMask::new();
        // 视口 640×640，每瓦片 10×10px；不透明矩形 [0, 0, 200, 200] 内缩 1px -> [1, 1, 199, 199]，
        // 严格包含瓦片 1..19（即 [10, 10, 190, 190]），不包含边界瓦片 0 与 19。
        mask.mark_opaque_rounded_rect(
            [0.0, 0.0, 200.0, 200.0],
            [0.0, 0.0, 640.0, 640.0],
            [0.0; 4],
            [0.0; 4],
            640.0,
            640.0,
        );
        assert!(mask.is_fully_occluded([25.0, 25.0, 160.0, 160.0], 640.0, 640.0));
        assert!(
            !mask.is_fully_occluded([5.0, 25.0, 160.0, 160.0], 640.0, 640.0),
            "edge tile must never be marked occluded"
        );
        // 清除中间回读屏障域后，与屏障相交的早期图元不再被剔除。
        mask.clear_readback_domain([80.0, 80.0, 120.0, 120.0], 640.0, 640.0);
        assert!(!mask.is_fully_occluded([70.0, 70.0, 130.0, 130.0], 640.0, 640.0));
        assert!(mask.is_fully_occluded([25.0, 25.0, 60.0, 60.0], 640.0, 640.0));
        // 空盒在空掩码上也直接返回已剔除，而非外扩到 [-1, -1, 1, 1] 探测瓦片 (0, 0)。
        assert!(OpaqueDominanceMask::new().is_fully_occluded([0.0; 4], 640.0, 640.0));
        // 非有限回读域保守清空整张掩码，杜绝跨未知回读域误剔除。
        mask.clear_readback_domain([f32::NAN, 0.0, 10.0, 10.0], 640.0, 640.0);
        assert!(!mask.is_fully_occluded([25.0, 25.0, 60.0, 60.0], 640.0, 640.0));
    }

    #[test]
    fn shadow_ring_dirty_predicate_enforces_1px_inset_rounded_containment_and_excludes_inset() {
        let outer = make_outer_shadow([100.0, 100.0, 300.0, 300.0], [20.0; 4], false);
        // 严格落于内缩 1px 的中心区域：跳过。
        assert!(should_skip_outer_shadow_for_clear_rects(
            &outer,
            &[[140, 140, 80, 60]]
        ));
        // 触及 1px 内缩边界：不可跳过。
        assert!(!should_skip_outer_shadow_for_clear_rects(
            &outer,
            &[[100, 140, 40, 40]]
        ));
        // 落入圆角外侧（矩形在边框盒内但在圆角弧外）：不可跳过。
        assert!(!should_skip_outer_shadow_for_clear_rects(
            &outer,
            &[[102, 102, 6, 6]]
        ));
        // 只要多个脏矩形之一越界，并集就不被包含：不可跳过。
        assert!(!should_skip_outer_shadow_for_clear_rects(
            &outer,
            &[[140, 140, 40, 40], [295, 140, 10, 40]]
        ));
        // `inset` 内阴影绝不跳过。
        let inset = make_outer_shadow([100.0, 100.0, 300.0, 300.0], [20.0; 4], true);
        assert!(!should_skip_outer_shadow_for_clear_rects(
            &inset,
            &[[140, 140, 80, 60]]
        ));
    }

    #[test]
    fn cdbr_collapses_disjoint_cards_from_60_draws_to_3_while_preserving_overlapping_zorder() {
        let mut sched = CdbrScheduler::default();
        let mut staged = Vec::new();
        // 20 张互不相交卡片，每张顺序为 [ShadowBlur, QuadBasic, Sprite]。
        for i in 0..20 {
            let col = (i % 5) as f32;
            let row = (i / 5) as f32;
            let x = 20.0 + col * 120.0;
            let y = 20.0 + row * 120.0;
            let mut sh = make_outer_shadow([x, y, x + 60.0, y + 60.0], [8.0; 4], false);
            sh.params[1] = 10.0; // pad=10 -> [x-10..x+70], 与相邻间隔 40px 严格不相交
            staged.push(StagedSdfDraw::Shadow(sh));
            staged.push(StagedSdfDraw::Quad(make_solid_quad(
                [x, y, x + 60.0, y + 60.0],
                1.0,
            )));
            staged.push(StagedSdfDraw::Sprite(make_sprite(
                x + 10.0,
                y + 10.0,
                20.0,
                12.0,
            )));
        }
        let mut batches = SdfBatchBuffers::default();
        let culled = sched.compile_wave(
            &staged,
            SdfPassTarget::Pre,
            (640.0, 640.0),
            true,
            &mut batches,
        );
        assert_eq!(culled, 0);
        assert_eq!(
            batches.pre_runs.len(),
            3,
            "20 disjoint cards must coalesce from 60 runs into exactly 3 runs: {:?}",
            batches.pre_runs
        );
        assert_eq!(
            batches.pre_runs,
            vec![
                SdfDrawRun::Shadows {
                    kind: ShadowKind::Blur,
                    range: 0..20,
                },
                SdfDrawRun::Quads {
                    kind: QuadKind::Basic,
                    range: 0..20,
                },
                SdfDrawRun::Sprites {
                    page_kind: AtlasPageKind::MaskR8,
                    page: 0,
                    range: 0..20,
                },
            ]
        );

        // 重叠校验：Quad0 -> Sprite0 -> Quad1（覆盖同一像素）绝不可把 Quad1 提前到 Sprite0 之前。
        let overlap_staged = vec![
            StagedSdfDraw::Quad(make_solid_quad([50.0, 50.0, 150.0, 150.0], 0.5)),
            StagedSdfDraw::Sprite(make_sprite(60.0, 60.0, 40.0, 20.0)),
            StagedSdfDraw::Quad(make_solid_quad([55.0, 55.0, 120.0, 120.0], 0.5)),
        ];
        batches.clear();
        sched.compile_wave(
            &overlap_staged,
            SdfPassTarget::Pre,
            (640.0, 640.0),
            true,
            &mut batches,
        );
        assert_eq!(
            batches.pre_runs,
            vec![
                SdfDrawRun::Quads {
                    kind: QuadKind::Basic,
                    range: 0..1,
                },
                SdfDrawRun::Sprites {
                    page_kind: AtlasPageKind::MaskR8,
                    page: 0,
                    range: 0..1,
                },
                SdfDrawRun::Quads {
                    kind: QuadKind::Basic,
                    range: 1..2,
                },
            ]
        );
    }

    #[test]
    fn cmdc_culls_fully_occluded_background_draws_behind_opaque_modal() {
        let mut sched = CdbrScheduler::default();
        let staged = vec![
            StagedSdfDraw::Quad(make_solid_quad([80.0, 80.0, 160.0, 160.0], 1.0)),
            StagedSdfDraw::Sprite(make_sprite(90.0, 90.0, 30.0, 20.0)),
            // 前景全不透明弹窗严格覆盖 [40, 40, 260, 260]
            StagedSdfDraw::Quad(make_solid_quad([40.0, 40.0, 260.0, 260.0], 1.0)),
        ];
        let mut batches = SdfBatchBuffers::default();
        let culled = sched.compile_wave(
            &staged,
            SdfPassTarget::Pre,
            (640.0, 640.0),
            true,
            &mut batches,
        );
        assert_eq!(culled, 2, "both occluded quad and sprite must be culled");
        assert_eq!(batches.total_quads(), 1);
        assert_eq!(batches.total_sprites(), 0);
    }

    #[test]
    fn cdbr_barrier_prevents_reordering_and_clears_cmdc_readback_domain() {
        let mut sched = CdbrScheduler::default();
        let staged = vec![
            // 背景矩形位于回读屏障之后：尽管前景存在全屏不透明弹窗，但中间的回读屏障读取该区域，绝不可剔除。
            StagedSdfDraw::Quad(make_solid_quad([80.0, 80.0, 140.0, 140.0], 1.0)),
            StagedSdfDraw::Barrier {
                readback_domain: [60.0, 60.0, 160.0, 160.0],
            },
            StagedSdfDraw::Quad(make_solid_quad([20.0, 20.0, 260.0, 260.0], 1.0)),
        ];
        let mut batches = SdfBatchBuffers::default();
        let culled = sched.compile_wave(
            &staged,
            SdfPassTarget::Pre,
            (640.0, 640.0),
            true,
            &mut batches,
        );
        assert_eq!(
            culled, 0,
            "CMDC must not cull behind an intervening readback barrier"
        );
        assert_eq!(batches.total_quads(), 2);

        // 屏障阻止后侧高优先级管线（Quad）越过屏障抢排到前侧低优先级管线（Sprite）之前。
        let disjoint = vec![
            StagedSdfDraw::Sprite(make_sprite(10.0, 10.0, 20.0, 10.0)),
            StagedSdfDraw::Barrier {
                readback_domain: [200.0, 200.0, 220.0, 220.0],
            },
            StagedSdfDraw::Quad(make_solid_quad([300.0, 10.0, 340.0, 50.0], 0.5)),
        ];
        batches.clear();
        sched.compile_wave(
            &disjoint,
            SdfPassTarget::Pre,
            (640.0, 640.0),
            false,
            &mut batches,
        );
        assert_eq!(
            batches.pre_runs,
            vec![
                SdfDrawRun::Sprites {
                    page_kind: AtlasPageKind::MaskR8,
                    page: 0,
                    range: 0..1,
                },
                SdfDrawRun::Quads {
                    kind: QuadKind::Basic,
                    range: 0..1,
                },
            ],
            "barrier must prevent post-barrier Quad from reordering ahead of pre-barrier Sprite"
        );
    }

    #[test]
    fn quad_opaque_occluder_respects_border_box_padding_box_dashed_and_gradients() {
        let mut q = make_solid_quad([10.0, 10.0, 100.0, 100.0], 1.0);
        assert!(quad_opaque_occluder(&q).is_some());

        // 半透明背景不可作为遮挡体。
        q.bg_color[3] = 0.99;
        assert!(quad_opaque_occluder(&q).is_none());

        // 虚线边框（mode > 2.5）不可作为遮挡体。
        q.bg_color[3] = 1.0;
        q.extra[0] = 3.0;
        assert!(quad_opaque_occluder(&q).is_none());

        // 2-stop 渐变起止均不透明才可遮挡。
        q.extra[0] = 2.0;
        q.border_or_bg2[3] = 0.5;
        assert!(quad_opaque_occluder(&q).is_none());
        q.border_or_bg2[3] = 1.0;
        assert!(quad_opaque_occluder(&q).is_some());

        // padding-box 模式下若边框半透明，仅内缩后的内盒不透明。
        q.extra[0] = 1.0;
        q.border_widths = [4.0, 2.0, 4.0, 2.0];
        q.border_or_bg2[3] = 0.5;
        let (inner, _, _) = quad_opaque_occluder(&q).expect("padding-box inner opaque");
        assert_eq!(inner, [12.0, 14.0, 98.0, 96.0]);

        // 激活 ClipChain 时保守不作为不透明遮挡体。
        q.shape_clip[1] = 1;
        assert!(quad_opaque_occluder(&q).is_none());
    }
}
