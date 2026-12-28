//! 统一自适应平面细分与零接缝合成引擎。
//!
//! 职责：
//! - 为三类超出 GPU 单原语精度的渐变（重复圆锥、非重复偏心圆锥、远心径向）提供统一有界 BFS 自适应细分
//!   与公平预算分配，支持轴对齐及斜向 `0°/360°` 圆锥接缝精确切分；
//! - 通过隔离图层 + 局部垂直像素度量（`1.5 / perp_scale`）贪心着色的分批 `Compose::Plus` 合成，
//!   在 `translateY(0.5px)`、`rotate`、`skew` 及半透明/变透明色标下彻底消除子矩形接缝与四向角针孔。

use std::collections::VecDeque;
use std::f64::consts::PI;

use vello_common::color::{AlphaColor, ColorSpaceTag, HueDirection, Srgb};
use vello_common::kurbo::{Affine, BezPath, Point as KurboPoint, Rect as KurboRect};
use vello_common::peniko::{BlendMode, ColorStops, Compose, Extend, Gradient, Mix};
use zenui_style::cascade::BackgroundImageLayer;

use super::PaintScale;
use super::gradient::MAX_LAYER_BG_TILES;
use super::gradient_avg::{average_1d_interval, average_conic_tile_2d};
use super::gradient_bands::{
    collect_linear_band_leaves, is_linear_grad_lut_safe, unwrap_repeating_conic_entries,
};
use super::gradient_build::{
    ClampedStops, LinearAxis, SUBPIXEL_REPEAT_THRESHOLD, clamp_and_materialize_non_repeating,
    make_rescaled_linear, resolve_linear_dir,
};
use super::gradient_overlay::{
    collect_centered_non_repeating_conic_wedges, emit_repeating_conic_fan_tiles,
};
#[cfg(test)]
pub(super) use super::gradient_radial::far_radial_sagitta_ok;
use super::gradient_radial::{collect_far_radial_leaves, emit_radial_rings, resolve_radial_geom};
use super::gradient_stops::{
    ResolvedEntry, eval_entries_at, eval_wrapped_entries_at, map_color_space, map_hue_direction,
    materialize_stops_for_range, resolve_author_entries,
};
use super::shape::{clip_poly_by_halfplane, poly_area_and_centroid, poly_to_bezpath, rect_corners};
use super::sink::PaintSink;

pub(super) const MAX_SUBDIV_DEPTH: u8 = 12;
pub(super) const TINY_CONIC_MAX_PHASE_ERR: f64 = 0.01;
pub(super) const FAR_RADIAL_MAX_SAGITTA: f64 = 0.01;
/// `vello_gpu` 着色器 `xy_to_unit_angle` 在 45° 八分圆边界的最大跳变（圈数与弧度）。
pub(super) const SWEEP_OCTANT_JUMP_TURNS: f64 = 5.303_603e-5;
pub(super) const SWEEP_OCTANT_JUMP_RAD: f64 = SWEEP_OCTANT_JUMP_TURNS * 2.0 * PI;
/// `vello_gpu` 着色器 `unit_angle * TWO_PI` 在 `[4, 2π)` 上的 `f32` ULP（圈数）。
pub(super) const SWEEP_ANGLE_ULP_TURNS: f64 = 7.589_1e-8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AdaptivePlan {
    RepeatingConic,
    RepeatingConicSweepFan { sectors: u16 },
    NonRepeatingConic,
    FarRadial,
    RadialRings,
    LinearBands { axis: Option<LinearAxis> },
    ProjectedLinear1D { axis: LinearAxis },
}

impl AdaptivePlan {
    /// 返回每可见瓦片在 `prepare_2d_tiles` 中的最小预算成本，确保多瓦片居中圆锥与同心环带不发生预算越界丢瓦片。
    pub(super) fn cost_per_tile(
        self,
        image: &BackgroundImageLayer,
        primary_tile: KurboRect,
    ) -> usize {
        match self {
            Self::RepeatingConicSweepFan { sectors } => usize::from(sectors) + 1,
            Self::NonRepeatingConic => {
                if let BackgroundImageLayer::ConicGradient {
                    from_angle, center, ..
                } = image
                {
                    let cx = primary_tile.x0 + center.x.resolve_px_f64(primary_tile.width());
                    let cy = primary_tile.y0 + center.y.resolve_px_f64(primary_tile.height());
                    let from_deg = from_angle.to_f64_deg().rem_euclid(360.0);
                    if conic_rect_angle_range(primary_tile, cx, cy, from_deg).is_none() {
                        return 12;
                    }
                }
                1
            }
            Self::RadialRings => 4,
            _ => 1,
        }
    }
}

pub(super) enum LeafShape {
    Rect(KurboRect),
    Poly(BezPath),
}

pub(super) enum LeafPaint {
    Solid(AlphaColor<Srgb>),
    Gradient(Gradient, Affine),
}

pub(super) struct SubdivLeaf {
    pub(super) shape: LeafShape,
    pub(super) bbox: KurboRect,
    pub(super) paint: LeafPaint,
}

/// 计算矩形 `rect` 上圆锥切向线性化的最大角度误差上界（弧度）；圆心落入径向包络内时返回 `None`。
pub(super) fn conic_angle_err_rad(rect: KurboRect, cx: f64, cy: f64) -> Option<f64> {
    if rect.width() < 0.0 || rect.height() < 0.0 {
        return None;
    }
    let c = rect.center();
    let dx = c.x - cx;
    let dy = c.y - cy;
    let r_c = dx.hypot(dy);
    if !r_c.is_finite() || r_c <= 0.0 {
        return None;
    }
    let ux = dx / r_c;
    let uy = dy / r_c;
    let hx = 0.5 * rect.width();
    let hy = 0.5 * rect.height();
    let h_r = hx * ux.abs() + hy * uy.abs();
    let h_t = hx * uy.abs() + hy * ux.abs();
    let r_min = r_c - h_r;
    if !r_min.is_finite() || r_min <= 0.0 {
        return None;
    }
    let err = (h_r / r_c) * (h_t / r_min) + (h_t / r_min).powi(3) / 3.0;
    err.is_finite().then_some(err)
}

pub(super) fn tiny_conic_phase_err(rect: KurboRect, cx: f64, cy: f64, span: f64) -> Option<f64> {
    if !span.is_finite() || span <= 0.0 {
        return None;
    }
    let phase_err = conic_angle_err_rad(rect, cx, cy)? / (2.0 * PI * span);
    phase_err.is_finite().then_some(phase_err)
}

/// 当圆心严格位于 `rect` 外部时，返回 `(tau_center, u_min, u_max, r_c)`（圈数与中心距）。
pub(super) fn conic_rect_angle_range(
    rect: KurboRect,
    cx: f64,
    cy: f64,
    from_deg: f64,
) -> Option<(f64, f64, f64, f64)> {
    let eps = rect.width().hypot(rect.height()) * 1e-12;
    let outside =
        cx < rect.x0 - eps || cx > rect.x1 + eps || cy < rect.y0 - eps || cy > rect.y1 + eps;
    if !outside {
        return None;
    }
    let ec = rect.center();
    let mid_x = ec.x - cx;
    let mid_y = ec.y - cy;
    let r_c = mid_x.hypot(mid_y);
    if !r_c.is_finite() || r_c <= 0.0 {
        return None;
    }
    let tau_center = (mid_x.atan2(-mid_y).to_degrees() - from_deg).rem_euclid(360.0) / 360.0;
    let mut d_min = f64::INFINITY;
    let mut d_max = f64::NEG_INFINITY;
    for (px, py) in rect_corners(rect) {
        let vx = px - cx;
        let vy = py - cy;
        let delta = (mid_x * vy - mid_y * vx).atan2(mid_x * vx + mid_y * vy) / (2.0 * PI);
        d_min = d_min.min(delta);
        d_max = d_max.max(delta);
    }
    let u_min = tau_center + d_min;
    let u_max = tau_center + d_max;
    (u_min.is_finite() && u_max.is_finite() && u_max > u_min)
        .then_some((tau_center, u_min, u_max, r_c))
}

/// 将跨 `0°/360°` 接缝矩形的展开角区间 `[u_min, u_max]` 拆分为 `0⁺` 侧上界 `pos_hi`（区间 `[0, pos_hi]`）
/// 与 `1⁻` 侧下界 `neg_lo`（区间 `[neg_lo, 1]`）。
pub(super) fn conic_seam_half_bounds(tau_center: f64, u_min: f64, u_max: f64) -> (f64, f64) {
    if u_min < 0.0 {
        (u_max.clamp(0.0, 1.0), (1.0 + u_min).clamp(0.0, 1.0))
    } else if u_max > 1.0 {
        ((u_max - 1.0).clamp(0.0, 1.0), u_min.clamp(0.0, 1.0))
    } else if tau_center < 0.5 {
        (u_max.clamp(0.0, 1.0), 1.0)
    } else {
        (0.0, u_min.clamp(0.0, 1.0))
    }
}

/// 计算区间 `[dom_lo, dom_hi]` 内非重复作者色标的最小可分辨特征跨度（含过渡提示膝点斜率；纯色返回 `None`，硬切返回 `Some(0.0)`）。
pub(super) fn min_feature_span_in_range(
    entries: &[ResolvedEntry],
    dom_lo: f64,
    dom_hi: f64,
) -> Option<f64> {
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    if last_t <= dom_lo || first_t >= dom_hi {
        return None;
    }
    let eps = ((dom_hi - dom_lo) * 1e-12).max(1e-15);
    let mut min_span = f64::INFINITY;
    for win in entries.windows(2) {
        let (p0, p1) = (win[0].pos, win[1].pos);
        if p1 <= dom_lo + eps || p0 >= dom_hi - eps {
            continue;
        }
        let seg = p1 - p0;
        if seg <= eps {
            if p0 > dom_lo + eps && p0 < dom_hi - eps {
                return Some(0.0);
            }
            continue;
        }
        let mut eff = seg;
        if let Some(ha) = win[1].hint_before {
            let h = ((ha - p0) / seg).clamp(0.0, 1.0);
            if h <= 0.0 {
                if p0 > dom_lo + eps && p0 < dom_hi - eps {
                    return Some(0.0);
                }
                continue;
            }
            if h >= 1.0 {
                if p1 > dom_lo + eps && p1 < dom_hi - eps {
                    return Some(0.0);
                }
                continue;
            }
            if (h - 0.5).abs() > 1e-3 {
                let a = p0.max(dom_lo);
                let b = p1.min(dom_hi);
                let x_a = ((a - p0) / seg).clamp(0.0, 1.0);
                let x_b = ((b - p0) / seg).clamp(0.0, 1.0);
                let p = (0.5_f64).ln() / h.ln();
                if h < 0.5 {
                    eff = if x_a <= h {
                        (2.0 * h * seg).min(seg)
                    } else {
                        let denom = p * x_a.powf(p);
                        if denom > 0.0 && denom.is_finite() {
                            seg.min((x_a * seg) / denom)
                        } else {
                            seg
                        }
                    };
                } else {
                    eff = if x_b >= h {
                        (2.0 * (1.0 - h) * seg).min(seg)
                    } else if x_b > 0.0 {
                        let deriv = p * x_b.powf(p - 1.0);
                        if deriv > 1.0 && deriv.is_finite() {
                            seg / deriv
                        } else {
                            seg
                        }
                    } else {
                        seg
                    };
                }
            }
        }
        min_span = min_span.min(eff);
    }
    if (first_t > dom_lo + eps && first_t < dom_hi - eps)
        || (last_t > dom_lo + eps && last_t < dom_hi - eps)
    {
        min_span = min_span.min((last_t - first_t).max(0.0));
    }
    min_span.is_finite().then_some(min_span)
}

/// 计算重复渐变单周期内的最小可分辨特征跨度（周期回绕色差或零宽硬切返回 `0.0`，供远心径向与重复圆锥共享）。
pub(super) fn min_repeating_feature_span(entries: &[ResolvedEntry], span: f64) -> f64 {
    let eps = (span * 1e-12).max(1e-15);
    if entries[0].color != entries[entries.len() - 1].color {
        return 0.0;
    }
    entries
        .windows(2)
        .map(|w| {
            let seg = w[1].pos - w[0].pos;
            if seg <= eps {
                return 0.0;
            }
            if let Some(ha) = w[1].hint_before {
                let h = ((ha - w[0].pos) / seg).clamp(0.0, 1.0);
                if h <= 0.0 || h >= 1.0 {
                    return 0.0;
                }
                if (h - 0.5).abs() > 1e-3 {
                    return (2.0 * h.min(1.0 - h) * seg).min(seg);
                }
            }
            seg
        })
        .fold(span, f64::min)
}

/// 非重复圆锥单平面切向线性化容差：已分辨平滑过渡（`> 1px`）严格要求 `<= 1%` 颜色误差；硬切/亚像素过渡允许 `<= 0.5px` 空间偏移。
pub(super) fn conic_non_rep_angle_ok(er: f64, r_phys: f64, ms: f64) -> bool {
    let ramp_phys = 2.0 * PI * ms * r_phys;
    if ms <= 0.0 || ramp_phys <= 1.0 {
        er * r_phys <= 0.5
    } else {
        er / (2.0 * PI) <= 0.01 * ms
    }
}

/// 判断圆锥 `0°/360°`（`from_deg`）接缝射线是否严格穿过 `rect` 内部。
pub(super) fn rect_crosses_conic_seam(rect: KurboRect, cx: f64, cy: f64, from_deg: f64) -> bool {
    let theta = from_deg.to_radians();
    let dx = theta.sin();
    let dy = -theta.cos();
    let eps_x = rect.width() * 1e-12;
    let eps_y = rect.height() * 1e-12;
    let slab = |c: f64, d: f64, lo: f64, hi: f64, eps: f64| -> Option<(f64, f64)> {
        if d.abs() <= 1e-15 {
            (c > lo + eps && c < hi - eps).then_some((f64::NEG_INFINITY, f64::INFINITY))
        } else {
            let t0 = (lo - c) / d;
            let t1 = (hi - c) / d;
            Some((t0.min(t1), t0.max(t1)))
        }
    };
    let Some((tx0, tx1)) = slab(cx, dx, rect.x0, rect.x1, eps_x) else {
        return false;
    };
    let Some((ty0, ty1)) = slab(cy, dy, rect.y0, rect.y1, eps_y) else {
        return false;
    };
    let t_enter = tx0.max(ty0).max(0.0);
    let t_exit = tx1.min(ty1);
    t_exit > t_enter + 1e-12
}

/// 重复圆锥切向线性化（`seam_side`: `+1` 锁定 `0⁺` 侧，`-1` 锁定 `1⁻` 侧，`0` 常规）。
#[allow(clippy::too_many_arguments)]
pub(super) fn linearize_repeating_conic_stops(
    stops: ColorStops,
    g_cs: ColorSpaceTag,
    g_hue: HueDirection,
    first_t: f64,
    span: f64,
    cx: f64,
    cy: f64,
    from_deg: f64,
    eval_center: KurboPoint,
    anchor: KurboPoint,
    seam_side: i8,
) -> (Gradient, Affine) {
    let dx_c = eval_center.x - cx;
    let dy_c = eval_center.y - cy;
    let r_center = dx_c.hypot(dy_c);
    let nx = -dy_c / r_center;
    let ny = dx_c / r_center;
    let period_log = r_center * 2.0 * PI * span;
    let mut t_center = (dx_c.atan2(-dy_c).to_degrees() - from_deg).rem_euclid(360.0) / 360.0;
    if seam_side > 0 && t_center > 0.5 {
        t_center = 0.0;
    } else if seam_side < 0 && t_center < 0.5 {
        t_center = 1.0;
    }
    let phase_dist = ((t_center - first_t).rem_euclid(span) / span) * period_log;
    let delta_proj = (anchor.x - eval_center.x) * nx + (anchor.y - eval_center.y) * ny;
    let shift = (phase_dist + delta_proj).rem_euclid(period_log);
    let p0 = KurboPoint::new(anchor.x - nx * shift, anchor.y - ny * shift);
    let p1 = KurboPoint::new(p0.x + nx * period_log, p0.y + ny * period_log);
    make_rescaled_linear(p0, p1, stops, Extend::Repeat, g_cs, g_hue)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn linearize_non_repeating_conic(
    entries: &[ResolvedEntry],
    anchor: KurboPoint,
    cx: f64,
    cy: f64,
    u_min: f64,
    u_max: f64,
    tau_center: f64,
    r_c: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> Result<(Gradient, Affine), AlphaColor<Srgb>> {
    let (stops, lo, hi, g_cs, g_hue) = match clamp_and_materialize_non_repeating(
        entries,
        u_min,
        u_max,
        cs,
        hue,
        f64::NEG_INFINITY,
        0.0,
    ) {
        ClampedStops::Solid(c) => return Err(c),
        ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => (stops, lo, hi, g_cs, g_hue),
    };
    let ux = (anchor.x - cx) / r_c;
    let uy = (anchor.y - cy) / r_c;
    let nx = -uy;
    let ny = ux;
    let s0 = r_c * 2.0 * PI * (lo - tau_center);
    let s1 = r_c * 2.0 * PI * (hi - tau_center);
    let p0 = KurboPoint::new(anchor.x + nx * s0, anchor.y + ny * s0);
    let p1 = KurboPoint::new(anchor.x + nx * s1, anchor.y + ny * s1);
    Ok(make_rescaled_linear(
        p0,
        p1,
        stops,
        Extend::Pad,
        g_cs,
        g_hue,
    ))
}

fn draw_leaf(target: &mut impl PaintSink, leaf: &SubdivLeaf) {
    let mut has_xf = false;
    match &leaf.paint {
        LeafPaint::Solid(c) => target.set_paint(*c),
        LeafPaint::Gradient(grad, xf) => {
            if *xf != Affine::IDENTITY {
                target.set_paint_transform(*xf);
                has_xf = true;
            }
            target.set_paint(grad.clone());
        }
    }
    match &leaf.shape {
        LeafShape::Rect(r) => target.fill_rect(r),
        LeafShape::Poly(p) => target.fill_path(p),
    }
    if has_xf {
        target.reset_paint_transform();
    }
}

/// 通过隔离图层 + 局部垂直像素分离（`1.5 / perp_scale`）的分批 `Compose::Plus` 无缝输出全部叶子。
pub(super) fn emit_seamless_leaves(
    target: &mut impl PaintSink,
    leaves: &[SubdivLeaf],
    paint_scale: PaintScale,
) {
    if leaves.is_empty() {
        return;
    }
    if leaves.len() == 1 {
        draw_leaf(target, &leaves[0]);
        return;
    }
    let perp_x = paint_scale.perp_scale_x();
    let perp_y = paint_scale.perp_scale_y();
    if !perp_x.is_finite() || perp_x <= 0.0 || !perp_y.is_finite() || perp_y <= 0.0 {
        return;
    }
    // 任意 1×1 设备像素直径为 √2 ≈ 1.414 < 1.5；两局部矩形间距 >= 1.5 / perp_scale 必不共享设备像素。
    let pad_x = 1.5 / perp_x;
    let pad_y = 1.5 / perp_y;

    let mut order: Vec<usize> = (0..leaves.len()).collect();
    order.sort_by(|&a, &b| {
        leaves[a]
            .bbox
            .y0
            .total_cmp(&leaves[b].bbox.y0)
            .then_with(|| leaves[a].bbox.x0.total_cmp(&leaves[b].bbox.x0))
    });

    let mut batches: Vec<Vec<usize>> = Vec::new();
    let mut active: Vec<Vec<(f64, f64, f64)>> = Vec::new();
    for idx in order {
        let r = leaves[idx].bbox;
        let mut placed = false;
        for (b_idx, act) in active.iter_mut().enumerate() {
            act.retain(|&(_, _, y1)| y1 + pad_y > r.y0);
            let conflicts = act
                .iter()
                .any(|&(x0, x1, _)| x1 + pad_x > r.x0 && r.x1 + pad_x > x0);
            if !conflicts {
                batches[b_idx].push(idx);
                act.push((r.x0, r.x1, r.y1));
                placed = true;
                break;
            }
        }
        if !placed {
            batches.push(vec![idx]);
            active.push(vec![(r.x0, r.x1, r.y1)]);
        }
    }

    target.push_layer(None, None, None);
    for &idx in &batches[0] {
        draw_leaf(target, &leaves[idx]);
    }
    for batch in &batches[1..] {
        target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::Plus));
        for &idx in batch {
            draw_leaf(target, &leaves[idx]);
        }
        target.pop_layer();
    }
    target.pop_layer();
}

pub(super) fn push_split_x(
    queue: &mut VecDeque<(KurboRect, u8)>,
    sub: KurboRect,
    mx: f64,
    depth: u8,
) {
    queue.push_back((KurboRect::new(sub.x0, sub.y0, mx, sub.y1), depth + 1));
    queue.push_back((KurboRect::new(mx, sub.y0, sub.x1, sub.y1), depth + 1));
}

pub(super) fn push_split_y(
    queue: &mut VecDeque<(KurboRect, u8)>,
    sub: KurboRect,
    my: f64,
    depth: u8,
) {
    queue.push_back((KurboRect::new(sub.x0, sub.y0, sub.x1, my), depth + 1));
    queue.push_back((KurboRect::new(sub.x0, my, sub.x1, sub.y1), depth + 1));
}

pub(super) fn push_split_quad(queue: &mut VecDeque<(KurboRect, u8)>, sub: KurboRect, depth: u8) {
    let mx = 0.5 * (sub.x0 + sub.x1);
    let my = 0.5 * (sub.y0 + sub.y1);
    queue.push_back((KurboRect::new(sub.x0, sub.y0, mx, my), depth + 1));
    queue.push_back((KurboRect::new(mx, sub.y0, sub.x1, my), depth + 1));
    queue.push_back((KurboRect::new(sub.x0, my, mx, sub.y1), depth + 1));
    queue.push_back((KurboRect::new(mx, my, sub.x1, sub.y1), depth + 1));
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_repeating_conic_leaves(
    vis: KurboRect,
    cx: f64,
    cy: f64,
    from_deg: f64,
    entries: &[ResolvedEntry],
    first_t: f64,
    span: f64,
    has_seam_disc: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    norm_stops: &ColorStops,
    g_cs: ColorSpaceTag,
    g_hue: HueDirection,
    paint_scale: PaintScale,
    tile_cap: usize,
) -> Vec<SubdivLeaf> {
    if !paint_scale.is_invertible() || tile_cap == 0 {
        return Vec::new();
    }
    let sx = paint_scale.axis_x();
    let sy = paint_scale.axis_y();
    let theta = from_deg.to_radians();
    let seam_dx = theta.sin();
    let seam_dy = -theta.cos();
    let seam_nx = theta.cos();
    let seam_ny = theta.sin();

    let mut queue: VecDeque<(KurboRect, u8)> = VecDeque::new();
    queue.push_back((vis, 0));
    let mut leaves: Vec<SubdivLeaf> = Vec::new();
    while let Some((sub, depth)) = queue.pop_front() {
        let arc_phys = paint_scale.conic_max_radius_phys(sub, cx, cy) * 2.0 * PI * span;
        if !arc_phys.is_finite() || arc_phys < SUBPIXEL_REPEAT_THRESHOLD {
            leaves.push(SubdivLeaf {
                shape: LeafShape::Rect(sub),
                bbox: sub,
                paint: LeafPaint::Solid(average_conic_tile_2d(
                    entries, true, sub, cx, cy, from_deg, cs, hue,
                )),
            });
            continue;
        }
        let phase_err = tiny_conic_phase_err(sub, cx, cy, span);
        let crosses_seam = has_seam_disc && rect_crosses_conic_seam(sub, cx, cy, from_deg);
        let pw = sub.width() * sx;
        let ph = sub.height() * sy;
        let can_depth = depth < MAX_SUBDIV_DEPTH && pw.max(ph) >= 1.5;
        let can_2 = can_depth && leaves.len() + queue.len() + 2 <= tile_cap;
        let can_4 = can_depth && leaves.len() + queue.len() + 4 <= tile_cap;

        if crosses_seam {
            if seam_dx.abs() <= 1e-12 && cx > sub.x0 && cx < sub.x1 && can_2 {
                push_split_x(&mut queue, sub, cx, depth);
                continue;
            }
            if seam_dy.abs() <= 1e-12 && cy > sub.y0 && cy < sub.y1 && can_2 {
                push_split_y(&mut queue, sub, cy, depth);
                continue;
            }
            if phase_err.is_some_and(|e| e <= TINY_CONIC_MAX_PHASE_ERR) {
                if leaves.len() + queue.len() + 2 <= tile_cap {
                    let corners = rect_corners(sub);
                    let seam_bounds = conic_rect_angle_range(sub, cx, cy, from_deg).map(
                        |(tau_center, u_min, u_max, _)| {
                            conic_seam_half_bounds(tau_center, u_min, u_max)
                        },
                    );
                    let mut half_leaves: Vec<SubdivLeaf> = Vec::with_capacity(2);
                    let mut all_lut_safe = true;
                    for (keep_pos, side) in [(true, 1_i8), (false, -1_i8)] {
                        let poly =
                            clip_poly_by_halfplane(&corners, cx, cy, seam_nx, seam_ny, keep_pos);
                        let (area, centroid) = poly_area_and_centroid(&poly);
                        if area > 1e-12 {
                            let (grad, xf) = linearize_repeating_conic_stops(
                                norm_stops.clone(),
                                g_cs,
                                g_hue,
                                first_t,
                                span,
                                cx,
                                cy,
                                from_deg,
                                centroid,
                                centroid,
                                side,
                            );
                            let mut leaf_paint = LeafPaint::Gradient(grad, xf);
                            let mut leaf_safe = match &leaf_paint {
                                LeafPaint::Gradient(g, g_xf) => {
                                    is_linear_grad_lut_safe(g, *g_xf, paint_scale)
                                }
                                LeafPaint::Solid(_) => true,
                            };
                            if !leaf_safe && let Some((pos_hi, neg_lo)) = seam_bounds {
                                let (lo_s, hi_s) = if keep_pos {
                                    (0.0, pos_hi)
                                } else {
                                    (neg_lo, 1.0)
                                };
                                let dx_p = centroid.x - cx;
                                let dy_p = centroid.y - cy;
                                let r_p = dx_p.hypot(dy_p);
                                if hi_s <= lo_s + 1e-12 || !r_p.is_finite() || r_p <= 1e-12 {
                                    leaf_paint = LeafPaint::Solid(
                                        eval_wrapped_entries_at(
                                            entries,
                                            true,
                                            if keep_pos { 0.0 } else { 1.0 },
                                            cs,
                                            hue,
                                            keep_pos,
                                        )
                                        .to_alpha_color::<Srgb>(),
                                    );
                                    leaf_safe = true;
                                } else if let Some(unrolled) =
                                    unwrap_repeating_conic_entries(entries, lo_s, hi_s, 2)
                                {
                                    let mut tau_p = (dx_p.atan2(-dy_p).to_degrees() - from_deg)
                                        .rem_euclid(360.0)
                                        / 360.0;
                                    if keep_pos && tau_p > 0.5 {
                                        tau_p = 0.0;
                                    } else if !keep_pos && tau_p < 0.5 {
                                        tau_p = 1.0;
                                    }
                                    match linearize_non_repeating_conic(
                                        &unrolled, centroid, cx, cy, lo_s, hi_s, tau_p, r_p, cs,
                                        hue,
                                    ) {
                                        Err(c) => {
                                            leaf_paint = LeafPaint::Solid(c);
                                            leaf_safe = true;
                                        }
                                        Ok((ug, uxf)) => {
                                            if is_linear_grad_lut_safe(&ug, uxf, paint_scale) {
                                                leaf_paint = LeafPaint::Gradient(ug, uxf);
                                                leaf_safe = true;
                                            }
                                        }
                                    }
                                }
                            }
                            if !leaf_safe {
                                all_lut_safe = false;
                            }
                            half_leaves.push(SubdivLeaf {
                                shape: LeafShape::Poly(poly_to_bezpath(&poly)),
                                bbox: sub,
                                paint: leaf_paint,
                            });
                        }
                    }
                    if !half_leaves.is_empty() && all_lut_safe {
                        leaves.extend(half_leaves);
                        continue;
                    }
                    if !all_lut_safe && can_2 {
                        // 超出单 LUT 精度时继续细分收窄角域。
                        if pw >= ph {
                            push_split_x(&mut queue, sub, 0.5 * (sub.x0 + sub.x1), depth);
                        } else {
                            push_split_y(&mut queue, sub, 0.5 * (sub.y0 + sub.y1), depth);
                        }
                        continue;
                    }
                }
                leaves.push(SubdivLeaf {
                    shape: LeafShape::Rect(sub),
                    bbox: sub,
                    paint: LeafPaint::Solid(average_conic_tile_2d(
                        entries, true, sub, cx, cy, from_deg, cs, hue,
                    )),
                });
                continue;
            }
        } else if phase_err.is_some_and(|e| e <= TINY_CONIC_MAX_PHASE_ERR) {
            let sc = sub.center();
            let mut clamped_paint: Option<LeafPaint> = None;
            let mut lut_ok = false;
            if let Some((tau_c, u_min, u_max, r_c)) = conic_rect_angle_range(sub, cx, cy, from_deg)
            {
                // 整周期（`!has_seam_disc`）跨越 `0/1` 时沿实数角域连续，保留未夹紧 `[u_min, u_max]` 展开回绕侧；
                // 非整周期仅在未跨缝时进入此处，夹紧 `[0, 1]` 避免 1-ULP 边界触碰引入无效 `k = -1` 周期。
                let (lo_u, hi_u) = if has_seam_disc {
                    (u_min.clamp(0.0, 1.0), u_max.clamp(0.0, 1.0))
                } else {
                    (u_min, u_max)
                };
                if let Some(unrolled) = unwrap_repeating_conic_entries(entries, lo_u, hi_u, 2) {
                    match linearize_non_repeating_conic(
                        &unrolled, sc, cx, cy, lo_u, hi_u, tau_c, r_c, cs, hue,
                    ) {
                        Err(c) => {
                            clamped_paint = Some(LeafPaint::Solid(c));
                            lut_ok = true;
                        }
                        Ok((grad, xf)) => {
                            lut_ok = is_linear_grad_lut_safe(&grad, xf, paint_scale);
                            clamped_paint = Some(LeafPaint::Gradient(grad, xf));
                        }
                    }
                }
            }
            let paint = if let Some(p) = clamped_paint {
                p
            } else {
                let (grad, xf) = linearize_repeating_conic_stops(
                    norm_stops.clone(),
                    g_cs,
                    g_hue,
                    first_t,
                    span,
                    cx,
                    cy,
                    from_deg,
                    sc,
                    sc,
                    0,
                );
                lut_ok = is_linear_grad_lut_safe(&grad, xf, paint_scale);
                LeafPaint::Gradient(grad, xf)
            };
            if lut_ok {
                leaves.push(SubdivLeaf {
                    shape: LeafShape::Rect(sub),
                    bbox: sub,
                    paint,
                });
                continue;
            }
            if !can_2 {
                leaves.push(SubdivLeaf {
                    shape: LeafShape::Rect(sub),
                    bbox: sub,
                    paint: LeafPaint::Solid(average_conic_tile_2d(
                        entries, true, sub, cx, cy, from_deg, cs, hue,
                    )),
                });
                continue;
            }
        }

        if can_4 && pw >= 1.5 && ph >= 1.5 && pw <= 2.0 * ph && ph <= 2.0 * pw {
            push_split_quad(&mut queue, sub, depth);
            continue;
        }
        if can_2 {
            if pw >= ph {
                push_split_x(&mut queue, sub, 0.5 * (sub.x0 + sub.x1), depth);
            } else {
                push_split_y(&mut queue, sub, 0.5 * (sub.y0 + sub.y1), depth);
            }
            continue;
        }
        if !crosses_seam && phase_err.is_some_and(|e| e <= 0.15 || pw.max(ph) <= 1.5) {
            let sc = sub.center();
            let (grad, xf) = linearize_repeating_conic_stops(
                norm_stops.clone(),
                g_cs,
                g_hue,
                first_t,
                span,
                cx,
                cy,
                from_deg,
                sc,
                sc,
                0,
            );
            let paint = if is_linear_grad_lut_safe(&grad, xf, paint_scale) {
                LeafPaint::Gradient(grad, xf)
            } else {
                LeafPaint::Solid(average_conic_tile_2d(
                    entries, true, sub, cx, cy, from_deg, cs, hue,
                ))
            };
            leaves.push(SubdivLeaf {
                shape: LeafShape::Rect(sub),
                bbox: sub,
                paint,
            });
        } else {
            leaves.push(SubdivLeaf {
                shape: LeafShape::Rect(sub),
                bbox: sub,
                paint: LeafPaint::Solid(average_conic_tile_2d(
                    entries, true, sub, cx, cy, from_deg, cs, hue,
                )),
            });
        }
    }
    leaves
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_non_repeating_conic_leaves(
    tile: KurboRect,
    vis: KurboRect,
    cx: f64,
    cy: f64,
    from_deg: f64,
    entries: &[ResolvedEntry],
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
    tile_cap: usize,
) -> Vec<SubdivLeaf> {
    if !paint_scale.is_invertible() || tile_cap == 0 {
        return Vec::new();
    }
    if conic_rect_angle_range(vis, cx, cy, from_deg).is_none() {
        return collect_centered_non_repeating_conic_wedges(
            tile,
            vis,
            cx,
            cy,
            from_deg,
            entries,
            cs,
            hue,
            paint_scale,
            tile_cap,
        );
    }
    let sx = paint_scale.axis_x();
    let sy = paint_scale.axis_y();
    let theta = from_deg.to_radians();
    let seam_dx = theta.sin();
    let seam_dy = -theta.cos();
    let seam_nx = theta.cos();
    let seam_ny = theta.sin();
    let mut queue: VecDeque<(KurboRect, u8)> = VecDeque::new();
    queue.push_back((vis, 0));
    let mut leaves: Vec<SubdivLeaf> = Vec::new();
    while let Some((sub, depth)) = queue.pop_front() {
        let Some((tau_c, u_min, u_max, r_c)) = conic_rect_angle_range(sub, cx, cy, from_deg) else {
            leaves.push(SubdivLeaf {
                shape: LeafShape::Rect(sub),
                bbox: sub,
                paint: LeafPaint::Solid(average_conic_tile_2d(
                    entries, false, sub, cx, cy, from_deg, cs, hue,
                )),
            });
            continue;
        };
        let crosses_seam = rect_crosses_conic_seam(sub, cx, cy, from_deg);
        let sub_r_phys = paint_scale.conic_max_radius_phys(sub, cx, cy);
        let err_rad = conic_angle_err_rad(sub, cx, cy);
        let pw = sub.width() * sx;
        let ph = sub.height() * sy;
        let can_depth = depth < MAX_SUBDIV_DEPTH && pw.max(ph) >= 1.5;
        let can_2 = can_depth && leaves.len() + queue.len() + 2 <= tile_cap;
        let can_4 = can_depth && leaves.len() + queue.len() + 4 <= tile_cap;

        if crosses_seam {
            if seam_dx.abs() <= 1e-12 && cx > sub.x0 && cx < sub.x1 && can_2 {
                push_split_x(&mut queue, sub, cx, depth);
                continue;
            }
            if seam_dy.abs() <= 1e-12 && cy > sub.y0 && cy < sub.y1 && can_2 {
                push_split_y(&mut queue, sub, cy, depth);
                continue;
            }
            let (pos_hi, neg_lo) = conic_seam_half_bounds(tau_c, u_min, u_max);
            let pos_ok = min_feature_span_in_range(entries, 0.0, pos_hi).is_none_or(|ms| {
                err_rad.is_some_and(|er| conic_non_rep_angle_ok(er, sub_r_phys, ms))
            });
            let neg_ok = min_feature_span_in_range(entries, neg_lo, 1.0).is_none_or(|ms| {
                err_rad.is_some_and(|er| conic_non_rep_angle_ok(er, sub_r_phys, ms))
            });
            if (pos_ok && neg_ok) || !can_2 {
                if leaves.len() + queue.len() + 2 <= tile_cap {
                    let corners = rect_corners(sub);
                    let mut pending = Vec::with_capacity(2);
                    let mut lut_unsafe = false;
                    for (keep_pos, lo_s, hi_s) in [(true, 0.0, pos_hi), (false, neg_lo, 1.0)] {
                        let poly =
                            clip_poly_by_halfplane(&corners, cx, cy, seam_nx, seam_ny, keep_pos);
                        let (area, centroid) = poly_area_and_centroid(&poly);
                        if area <= 1e-12 {
                            continue;
                        }
                        let dx_p = centroid.x - cx;
                        let dy_p = centroid.y - cy;
                        let r_p = dx_p.hypot(dy_p);
                        let mut tau_p =
                            (dx_p.atan2(-dy_p).to_degrees() - from_deg).rem_euclid(360.0) / 360.0;
                        if keep_pos && tau_p > 0.5 {
                            tau_p = 0.0;
                        } else if !keep_pos && tau_p < 0.5 {
                            tau_p = 1.0;
                        }
                        let paint = if min_feature_span_in_range(entries, lo_s, hi_s).is_none()
                            || !r_p.is_finite()
                            || r_p <= 0.0
                        {
                            LeafPaint::Solid(
                                eval_entries_at(entries, tau_p, cs, hue, keep_pos)
                                    .to_alpha_color::<Srgb>(),
                            )
                        } else {
                            match linearize_non_repeating_conic(
                                entries, centroid, cx, cy, lo_s, hi_s, tau_p, r_p, cs, hue,
                            ) {
                                Ok((g, xf)) => {
                                    if is_linear_grad_lut_safe(&g, xf, paint_scale) {
                                        LeafPaint::Gradient(g, xf)
                                    } else if can_2 {
                                        lut_unsafe = true;
                                        break;
                                    } else {
                                        LeafPaint::Solid(average_1d_interval(
                                            entries, false, lo_s, hi_s, cs, hue,
                                        ))
                                    }
                                }
                                Err(c) => LeafPaint::Solid(c),
                            }
                        };
                        pending.push(SubdivLeaf {
                            shape: LeafShape::Poly(poly_to_bezpath(&poly)),
                            bbox: sub,
                            paint,
                        });
                    }
                    if !lut_unsafe && !pending.is_empty() {
                        leaves.extend(pending);
                        continue;
                    }
                    if lut_unsafe {
                        // 接缝一侧线性化仍超 LUT 精度时继续细分。
                    } else {
                        leaves.push(SubdivLeaf {
                            shape: LeafShape::Rect(sub),
                            bbox: sub,
                            paint: LeafPaint::Solid(average_conic_tile_2d(
                                entries, false, sub, cx, cy, from_deg, cs, hue,
                            )),
                        });
                        continue;
                    }
                } else {
                    leaves.push(SubdivLeaf {
                        shape: LeafShape::Rect(sub),
                        bbox: sub,
                        paint: LeafPaint::Solid(average_conic_tile_2d(
                            entries, false, sub, cx, cy, from_deg, cs, hue,
                        )),
                    });
                    continue;
                }
            }
        } else {
            let lo = u_min.clamp(0.0, 1.0);
            let hi = u_max.clamp(0.0, 1.0);
            let Some(ms) = min_feature_span_in_range(entries, lo, hi) else {
                leaves.push(SubdivLeaf {
                    shape: LeafShape::Rect(sub),
                    bbox: sub,
                    paint: LeafPaint::Solid(
                        eval_entries_at(entries, tau_c, cs, hue, true).to_alpha_color::<Srgb>(),
                    ),
                });
                continue;
            };
            let linear_ok = err_rad.is_some_and(|er| conic_non_rep_angle_ok(er, sub_r_phys, ms));
            if linear_ok || !can_2 {
                let linearized = linearize_non_repeating_conic(
                    entries,
                    sub.center(),
                    cx,
                    cy,
                    lo,
                    hi,
                    tau_c,
                    r_c,
                    cs,
                    hue,
                );
                let safe = match &linearized {
                    Ok((g, xf)) => is_linear_grad_lut_safe(g, *xf, paint_scale),
                    Err(_) => true,
                };
                if safe {
                    let paint = match linearized {
                        Ok((g, xf)) => LeafPaint::Gradient(g, xf),
                        Err(c) => LeafPaint::Solid(c),
                    };
                    leaves.push(SubdivLeaf {
                        shape: LeafShape::Rect(sub),
                        bbox: sub,
                        paint,
                    });
                    continue;
                }
                if !can_2 {
                    leaves.push(SubdivLeaf {
                        shape: LeafShape::Rect(sub),
                        bbox: sub,
                        paint: LeafPaint::Solid(average_conic_tile_2d(
                            entries, false, sub, cx, cy, from_deg, cs, hue,
                        )),
                    });
                    continue;
                }
            }
        }
        if can_4 && pw >= 1.5 && ph >= 1.5 && pw <= 2.0 * ph && ph <= 2.0 * pw {
            push_split_quad(&mut queue, sub, depth);
        } else if pw >= ph {
            push_split_x(&mut queue, sub, 0.5 * (sub.x0 + sub.x1), depth);
        } else {
            push_split_y(&mut queue, sub, 0.5 * (sub.y0 + sub.y1), depth);
        }
    }
    leaves
}

/// 统一执行自适应细分瓦片绘制，按剩余瓦片数公平分配预算并以 `Compose::Plus` 消除任意变换下的接缝。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_adaptive_tiles(
    target: &mut impl PaintSink,
    plan: AdaptivePlan,
    image: &BackgroundImageLayer,
    primary_tile: KurboRect,
    opacity: f32,
    paint_scale: PaintScale,
    strides: (usize, usize),
    cull_rect: KurboRect,
    xs: &[(f64, f64)],
    ys: &[(f64, f64)],
    tile_budget: &mut usize,
) {
    if !paint_scale.is_invertible() {
        return;
    }
    if let (
        AdaptivePlan::RadialRings,
        BackgroundImageLayer::RadialGradient {
            repeating,
            shape,
            size,
            center,
            interpolation,
            stops: raw_stops,
        },
    ) = (plan, image)
    {
        if xs.is_empty() || ys.is_empty() {
            return;
        }
        let cs = map_color_space(interpolation.color_space);
        let hue = map_hue_direction(interpolation.hue_direction);
        let (_, _, rx, ry) = resolve_radial_geom(*shape, *size, *center, primary_tile);
        if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
            return;
        }
        let Some(entries) = resolve_author_entries(raw_stops, rx, false, opacity) else {
            return;
        };
        if entries.len() < 2 {
            return;
        }
        emit_radial_rings(
            target,
            *repeating,
            *shape,
            *size,
            *center,
            &entries,
            cs,
            hue,
            paint_scale,
            strides,
            cull_rect,
            xs,
            ys,
            tile_budget,
        );
        return;
    }
    if let (
        AdaptivePlan::RepeatingConicSweepFan { sectors },
        BackgroundImageLayer::ConicGradient {
            from_angle,
            center,
            interpolation,
            stops: raw_stops,
            ..
        },
    ) = (plan, image)
    {
        let cs = map_color_space(interpolation.color_space);
        let hue = map_hue_direction(interpolation.hue_direction);
        let Some(entries) = resolve_author_entries(raw_stops, 1.0, true, opacity) else {
            return;
        };
        if entries.len() < 2 {
            return;
        }
        let (first_t, last_t) = (entries[0].pos, entries[entries.len() - 1].pos);
        let span = last_t - first_t;
        if !span.is_finite() || span <= 0.0 {
            return;
        }
        let from_deg = from_angle.to_f64_deg().rem_euclid(360.0);
        let (norm_stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        emit_repeating_conic_fan_tiles(
            target,
            sectors,
            center.x,
            center.y,
            from_deg,
            &entries,
            first_t,
            span,
            &norm_stops,
            cs,
            hue,
            g_cs,
            g_hue,
            paint_scale,
            strides,
            cull_rect,
            xs,
            ys,
            tile_budget,
        );
        return;
    }

    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let mut vis_tiles: Vec<(KurboRect, KurboRect)> = Vec::new();
    'collect: for &(tx, tw) in xs {
        for &(ty, th) in ys {
            let tile = KurboRect::new(tx, ty, tx + tw, ty + th);
            let vis = tile.intersect(cull_rect);
            if vis.width() > 0.0 && vis.height() > 0.0 {
                vis_tiles.push((tile, vis));
                if vis_tiles.len() >= limit {
                    break 'collect;
                }
            }
        }
    }
    let total = vis_tiles.len();
    if total == 0 {
        return;
    }

    let mut emitted = 0usize;
    let mut run_tiles =
        |mut build_leaves: Box<dyn FnMut(KurboRect, KurboRect, usize) -> Vec<SubdivLeaf>>| {
            let mut all_leaves: Vec<SubdivLeaf> = Vec::new();
            for (idx, &(tile, vis)) in vis_tiles.iter().enumerate() {
                let layer_rem = limit.saturating_sub(emitted);
                if layer_rem == 0 {
                    break;
                }
                let fair_cap = (layer_rem / (total - idx)).max(1);
                let leaves = build_leaves(tile, vis, fair_cap);
                debug_assert!(leaves.len() <= fair_cap);
                emitted += leaves.len();
                all_leaves.extend(leaves);
            }
            emit_seamless_leaves(target, &all_leaves, paint_scale);
        };
    match (plan, image) {
        (
            AdaptivePlan::RepeatingConic | AdaptivePlan::NonRepeatingConic,
            BackgroundImageLayer::ConicGradient {
                repeating,
                from_angle,
                center,
                interpolation,
                stops: raw_stops,
            },
        ) => {
            let cs = map_color_space(interpolation.color_space);
            let hue = map_hue_direction(interpolation.hue_direction);
            let Some(entries) = resolve_author_entries(raw_stops, 1.0, true, opacity) else {
                return;
            };
            if entries.len() < 2 {
                return;
            }
            let from_deg = from_angle.to_f64_deg().rem_euclid(360.0);
            if plan == AdaptivePlan::RepeatingConic {
                let (first_t, last_t) = (entries[0].pos, entries[entries.len() - 1].pos);
                let span = last_t - first_t;
                if !span.is_finite() || span <= 0.0 {
                    return;
                }
                let cycles = 1.0 / span;
                let has_seam_disc = !cycles.is_finite() || (cycles - cycles.round()).abs() > 1e-4;
                let (norm_stops, g_cs, g_hue) =
                    materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
                run_tiles(Box::new(move |tile, vis, fair_cap| {
                    let cx = tile.x0 + center.x.resolve_px_f64(tile.width());
                    let cy = tile.y0 + center.y.resolve_px_f64(tile.height());
                    collect_repeating_conic_leaves(
                        vis,
                        cx,
                        cy,
                        from_deg,
                        &entries,
                        first_t,
                        span,
                        has_seam_disc,
                        cs,
                        hue,
                        &norm_stops,
                        g_cs,
                        g_hue,
                        paint_scale,
                        fair_cap,
                    )
                }));
            } else if *repeating {
                let (first_t, last_t) = (entries[0].pos, entries[entries.len() - 1].pos);
                let span = last_t - first_t;
                let cycles = if span > 0.0 { 1.0 / span } else { 0.0 };
                let has_seam_disc = !cycles.is_finite() || (cycles - cycles.round()).abs() > 1e-4;
                let (norm_stops, g_cs, g_hue) = if span.is_finite() && span > 0.0 {
                    materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false)
                } else {
                    (ColorStops::default(), cs, hue)
                };
                run_tiles(Box::new(move |tile, vis, fair_cap| {
                    let cx = tile.x0 + center.x.resolve_px_f64(tile.width());
                    let cy = tile.y0 + center.y.resolve_px_f64(tile.height());
                    let (u_lo, u_hi) = match conic_rect_angle_range(vis, cx, cy, from_deg) {
                        Some((_, u_min, u_max, _))
                            if !rect_crosses_conic_seam(vis, cx, cy, from_deg) =>
                        {
                            (u_min.clamp(0.0, 1.0), u_max.clamp(0.0, 1.0))
                        }
                        _ => (0.0, 1.0),
                    };
                    if let Some(unrolled) = unwrap_repeating_conic_entries(&entries, u_lo, u_hi, 64)
                    {
                        collect_non_repeating_conic_leaves(
                            tile,
                            vis,
                            cx,
                            cy,
                            from_deg,
                            &unrolled,
                            cs,
                            hue,
                            paint_scale,
                            fair_cap,
                        )
                    } else if span.is_finite() && span > 0.0 {
                        collect_repeating_conic_leaves(
                            vis,
                            cx,
                            cy,
                            from_deg,
                            &entries,
                            first_t,
                            span,
                            has_seam_disc,
                            cs,
                            hue,
                            &norm_stops,
                            g_cs,
                            g_hue,
                            paint_scale,
                            fair_cap,
                        )
                    } else {
                        Vec::new()
                    }
                }));
            } else {
                run_tiles(Box::new(move |tile, vis, fair_cap| {
                    let cx = tile.x0 + center.x.resolve_px_f64(tile.width());
                    let cy = tile.y0 + center.y.resolve_px_f64(tile.height());
                    collect_non_repeating_conic_leaves(
                        tile,
                        vis,
                        cx,
                        cy,
                        from_deg,
                        &entries,
                        cs,
                        hue,
                        paint_scale,
                        fair_cap,
                    )
                }));
            }
        }
        (
            AdaptivePlan::FarRadial,
            BackgroundImageLayer::RadialGradient {
                repeating,
                shape,
                size,
                center,
                interpolation,
                stops: raw_stops,
            },
        ) => {
            let cs = map_color_space(interpolation.color_space);
            let hue = map_hue_direction(interpolation.hue_direction);
            let (_, _, rx, ry) = resolve_radial_geom(*shape, *size, *center, primary_tile);
            if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
                return;
            }
            let Some(entries) = resolve_author_entries(raw_stops, rx, false, opacity) else {
                return;
            };
            if entries.len() < 2 {
                return;
            }
            let rep_stops = if *repeating {
                let (first_t, last_t) = (entries[0].pos, entries[entries.len() - 1].pos);
                let span = last_t - first_t;
                if !span.is_finite() || span <= 0.0 {
                    return;
                }
                let lo = first_t.rem_euclid(span);
                let (st, g_cs, g_hue) =
                    materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
                Some((st, lo, lo + span, g_cs, g_hue))
            } else {
                None
            };
            let repeating = *repeating;
            let (shape, size, center) = (*shape, *size, *center);
            run_tiles(Box::new(move |tile, vis, fair_cap| {
                let (cx, cy, trx, try_) = resolve_radial_geom(shape, size, center, tile);
                if !trx.is_finite() || !try_.is_finite() || trx <= 0.0 || try_ <= 0.0 {
                    return Vec::new();
                }
                collect_far_radial_leaves(
                    vis,
                    repeating,
                    cx,
                    cy,
                    trx,
                    try_,
                    &entries,
                    rep_stops.as_ref(),
                    cs,
                    hue,
                    paint_scale,
                    fair_cap,
                )
            }));
        }
        (
            AdaptivePlan::LinearBands { .. } | AdaptivePlan::ProjectedLinear1D { .. },
            BackgroundImageLayer::LinearGradient {
                repeating,
                direction,
                interpolation,
                stops: raw_stops,
            },
        ) => {
            let cs = map_color_space(interpolation.color_space);
            let hue = map_hue_direction(interpolation.hue_direction);
            let (dx, dy) =
                resolve_linear_dir(*direction, primary_tile.width(), primary_tile.height());
            let axis_len = (primary_tile.width() * dx).abs() + (primary_tile.height() * dy).abs();
            if !axis_len.is_finite() || axis_len <= 0.0 {
                return;
            }
            let Some(entries) = resolve_author_entries(raw_stops, axis_len, false, opacity) else {
                return;
            };
            if entries.len() < 2 {
                return;
            }
            let (band_dx, band_dy, band_len) = match plan {
                AdaptivePlan::ProjectedLinear1D { axis } => {
                    let d_major = match axis {
                        LinearAxis::Horizontal => dx,
                        LinearAxis::Vertical => dy,
                    };
                    if d_major.abs() <= 1e-12 {
                        return;
                    }
                    let (pdx, pdy) = match axis {
                        LinearAxis::Horizontal => (d_major.signum(), 0.0),
                        LinearAxis::Vertical => (0.0, d_major.signum()),
                    };
                    (pdx, pdy, axis_len / d_major.abs())
                }
                _ => (dx, dy, axis_len),
            };
            let repeating = *repeating;
            run_tiles(Box::new(move |tile, vis, fair_cap| {
                collect_linear_band_leaves(
                    tile,
                    vis,
                    repeating,
                    band_dx,
                    band_dy,
                    band_len,
                    &entries,
                    cs,
                    hue,
                    paint_scale,
                    fair_cap,
                )
            }));
        }
        _ => {}
    }
    *tile_budget = tile_budget.saturating_sub(emitted);
}
