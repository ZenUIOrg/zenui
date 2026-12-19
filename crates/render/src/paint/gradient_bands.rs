//! 线性渐变 LUT 安全判定、精确子带切分，以及 2D/1D 瓦片网格模棋盘格与纯色折叠决策。
//!
//! 职责：
//! - 单源匹配 `vello_common 0.4.0` `determine_lut_size` 与 `sample_gradient_lut` 截断规则，
//!   统一服务于 `build_linear`、`is_tile_repeat_lut_safe`、线性子带切分与非重复圆锥校验；
//! - 为超出单 LUT 精度的轴对齐与斜向线性渐变（非重复与重复）按可见瓦片夹紧并在色标/硬切边界精确切分；
//! - 统一决策 2D 规则瓦片网格的无共享设备像素模步长 `(s_x, s_y)` 与纯色瓦片带的亚像素/超预算折叠。

use std::collections::VecDeque;

use vello_gpu::color::{ColorSpaceTag, HueDirection, Srgb};
use vello_gpu::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use vello_gpu::peniko::{BlendMode, ColorStops, Compose, Extend, Gradient, GradientKind, Mix};

use super::PaintScale;
use super::gradient::{AxisTiles, MAX_LAYER_BG_TILES};
use super::gradient_build::{
    ClampedStops, SUBPIXEL_REPEAT_THRESHOLD, anchor_repeating_linear_segment,
    clamp_and_materialize_non_repeating, make_rescaled_linear,
};
use super::gradient_stops::{ResolvedEntry, eval_entries_at, materialize_stops_for_range};
use super::gradient_subdiv::{
    LeafPaint, LeafShape, SubdivLeaf, clip_poly_by_halfplane, poly_area_and_centroid, poly_bbox,
    poly_to_bezpath, rect_corners,
};

/// 精确匹配 `vello_common 0.4.0` `determine_lut_size` 的保守下界与 `sample_gradient_lut` 截断规则：
/// 若色标列表在物理跨度 `span_phys` 下会被单个原生 LUT 压垮或引发 > 0.5px 硬切偏移，返回首个待切分归一化位置 `u ∈ (0, 1)`。
pub(super) fn find_lut_split_offset(
    stops: &ColorStops,
    cs: ColorSpaceTag,
    span_phys: f64,
) -> Option<(f64, f64)> {
    if !span_phys.is_finite() || span_phys <= 0.0 {
        return Some((0.5, 256.0));
    }
    let mut min_dx = 1.0_f64;
    let mut range_count = 0usize;
    let mut hard_stop_u: Option<f64> = None;
    for w in stops.windows(2) {
        let d = f64::from(w[1].offset - w[0].offset);
        if d > 0.0 {
            range_count += 1;
            min_dx = min_dx.min(d);
        } else if w[0].color != w[1].color
            && w[0].offset > 1e-6
            && w[0].offset < 1.0 - 1e-6
            && hard_stop_u.is_none()
        {
            hard_stop_u = Some(f64::from(w[0].offset));
        }
    }
    let base_lut: usize = match range_count {
        0..=1 => 256,
        2 => 512,
        _ => 1024,
    };
    let min_size = if hard_stop_u.is_some() {
        4096
    } else if min_dx < 1.0 {
        ((1.0 / min_dx).ceil().min(4096.0) as usize).next_power_of_two()
    } else {
        0
    };
    let lut_size = base_lut.max(min_size).min(4096) as f64;
    for w in stops.windows(2) {
        let u0 = f64::from(w[0].offset);
        let u1 = f64::from(w[1].offset);
        let dx = u1 - u0;
        let same_color = w[0].color == w[1].color;
        let edge_pad = same_color && (u0 <= 1e-6 || u1 >= 1.0 - 1e-6);
        if dx > 0.0
            && !edge_pad
            && dx * span_phys >= 0.25
            && (dx * lut_size < 2.0
                || (!same_color && cs != ColorSpaceTag::Srgb && dx < 1.0 / 64.0))
        {
            let u_split = if u0 > 1e-6 {
                u0
            } else if u1 < 1.0 - 1e-6 {
                u1
            } else {
                0.5
            };
            return Some((u_split, lut_size));
        }
    }
    if let Some(u_h) = hard_stop_u
        && span_phys / lut_size > 0.5
    {
        return Some((u_h, lut_size));
    }
    None
}

pub(super) fn is_linear_stops_lut_safe(
    stops: &ColorStops,
    cs: ColorSpaceTag,
    span_phys: f64,
) -> bool {
    find_lut_split_offset(stops, cs, span_phys).is_none()
}

pub(super) fn is_linear_grad_lut_safe(
    grad: &Gradient,
    xf: Affine,
    paint_scale: PaintScale,
) -> bool {
    let GradientKind::Linear(pos) = grad.kind else {
        return true;
    };
    let [a, b, c, d, _, _] = xf.as_coeffs();
    let raw_dx = pos.end.x - pos.start.x;
    let raw_dy = pos.end.y - pos.start.y;
    let vx = a * raw_dx + c * raw_dy;
    let vy = b * raw_dx + d * raw_dy;
    let len = vx.hypot(vy);
    if !len.is_finite() || len <= 0.0 {
        return true;
    }
    let span_phys = paint_scale.linear_period_phys(vx / len, vy / len, len);
    is_linear_stops_lut_safe(&grad.stops, grad.interpolation_cs, span_phys)
}

/// 精确判定全瓦片 `Extend::Repeat` LUT 是否安全（绝不对 `<= 256px` 放行，复用单源 `find_lut_split_offset`）。
pub(super) fn is_tile_repeat_lut_safe(
    rep_stops: &ColorStops,
    r_cs: ColorSpaceTag,
    t_lo: f64,
    t_hi: f64,
    clamped_lo: f64,
    clamped_hi: f64,
    tile_phys: f64,
) -> bool {
    if !is_linear_stops_lut_safe(rep_stops, r_cs, tile_phys) {
        return false;
    }
    let full_span = (t_hi - t_lo).abs();
    let clamped_span = (clamped_hi - clamped_lo).abs();
    if full_span > 0.0
        && clamped_span < 0.9 * full_span
        && rep_stops
            .iter()
            .any(|s| s.offset > 1e-6 && s.offset < 1.0 - 1e-6)
    {
        let min_dx = rep_stops
            .windows(2)
            .map(|w| f64::from(w[1].offset - w[0].offset))
            .filter(|&d| d > 0.0)
            .fold(1.0_f64, f64::min);
        let range_count = rep_stops
            .windows(2)
            .filter(|w| w[1].offset > w[0].offset)
            .count();
        let base_lut: usize = match range_count {
            0..=1 => 256,
            2 => 512,
            _ => 1024,
        };
        let min_size = if min_dx < 1.0 {
            ((1.0 / min_dx).ceil().min(4096.0) as usize).next_power_of_two()
        } else {
            0
        };
        let lut_size = base_lut.max(min_size).min(4096) as f64;
        if tile_phys / lut_size > 0.5 {
            return false;
        }
    }
    true
}

fn axis_tile_stride(spans: &[(f64, f64)], perp: f64, item_transform: Affine, is_x: bool) -> usize {
    if spans.len() <= 1 || !perp.is_finite() || perp <= 0.0 {
        return 1;
    }
    let pad = 1.5 / perp;
    let gap = (spans[1].0 - (spans[0].0 + spans[0].1)).max(0.0);
    if gap >= pad {
        return 1;
    }
    let [a, b, c, d, tx, ty] = item_transform.as_coeffs();
    if b.abs() <= 1e-9 && c.abs() <= 1e-9 {
        let (scale, shift) = if is_x { (a, tx) } else { (d, ty) };
        let int_aligned = |v: f64| (v - v.round()).abs() <= 1e-5;
        if spans
            .iter()
            .all(|&(p, l)| int_aligned(scale * p + shift) && int_aligned(scale * (p + l) + shift))
        {
            return 1;
        }
    }
    let step = (spans[1].0 - spans[0].0).abs();
    if !step.is_finite() || step <= 0.0 {
        return spans.len();
    }
    (((spans[0].1 + pad) / step).ceil() as usize).clamp(1, spans.len())
}

/// 判断 2D 规则平铺网格是否可走零图层快路径，否则返回无共享设备像素的最小模步长 `(s_x, s_y)`。
/// 返回 `Some((1, 1))` 表示零图层直接绘制；`None` 表示亚像素极密间隙需退化为均值纯色带。
pub(super) fn compute_tile_grid_strides(
    xs: &[(f64, f64)],
    ys: &[(f64, f64)],
    paint_scale: PaintScale,
    item_transform: Affine,
) -> Option<(usize, usize)> {
    let s_x = axis_tile_stride(xs, paint_scale.perp_scale_x(), item_transform, true);
    let s_y = axis_tile_stride(ys, paint_scale.perp_scale_y(), item_transform, false);
    (s_x.saturating_mul(s_y) <= 16).then_some((s_x, s_y))
}

/// 为纯色瓦片带统一决策折叠轴与无共享像素模步长 `(collapse_x, collapse_y, s_x, s_y)`：
/// 折叠无缝/截断/超预算/亚像素周期（`< 0.5px`）及 `s_x * s_y > 16` 的多瓦片 `space` 轴，严守单瓦片 `NoRepeat` 精确边界。
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_solid_band_grid(
    xs: &[(f64, f64)],
    x_seamless: bool,
    x_truncated: bool,
    ys: &[(f64, f64)],
    y_seamless: bool,
    y_truncated: bool,
    limit: usize,
    paint_scale: PaintScale,
    item_transform: Affine,
) -> (bool, bool, usize, usize) {
    let sub_nyq = |spans: &[(f64, f64)], perp: f64| {
        spans.len() > 1
            && perp.is_finite()
            && perp > 0.0
            && (spans[1].0 - spans[0].0).abs() * perp < SUBPIXEL_REPEAT_THRESHOLD
    };
    let mut cx = x_seamless || x_truncated || sub_nyq(xs, paint_scale.perp_scale_x());
    let mut cy = y_seamless || y_truncated || sub_nyq(ys, paint_scale.perp_scale_y());
    if !cx && !cy {
        let total = xs.len().saturating_mul(ys.len());
        if total > 1 && total > limit {
            if ys.len() <= limit && (xs.len() > limit || xs.len() >= ys.len()) {
                cx = true;
            } else if xs.len() <= limit {
                cy = true;
            } else {
                cx = true;
                cy = true;
            }
        }
    }
    if cx && !cy && ys.len() > 1 && ys.len() > limit {
        cy = true;
    }
    if cy && !cx && xs.len() > 1 && xs.len() > limit {
        cx = true;
    }
    let mut s_x = if cx {
        1
    } else {
        axis_tile_stride(xs, paint_scale.perp_scale_x(), item_transform, true)
    };
    let mut s_y = if cy {
        1
    } else {
        axis_tile_stride(ys, paint_scale.perp_scale_y(), item_transform, false)
    };
    if s_x.saturating_mul(s_y) > 16 {
        if s_x >= s_y && !cx && xs.len() > 1 {
            cx = true;
            s_x = 1;
        } else if !cy && ys.len() > 1 {
            cy = true;
            s_y = 1;
        }
        if s_x.saturating_mul(s_y) > 16 {
            if !cx && xs.len() > 1 {
                cx = true;
                s_x = 1;
            } else if !cy && ys.len() > 1 {
                cy = true;
                s_y = 1;
            }
        }
    }
    (cx, cy, s_x, s_y)
}

/// 为超出单 LUT 精度的线性渐变按可见瓦片夹紧并在精确色标/硬切边界切分 1D 无损子带（支持轴对齐与任意斜角、非重复与重复）。
#[allow(clippy::too_many_arguments)]
pub(super) fn collect_linear_band_leaves(
    tile: KurboRect,
    vis: KurboRect,
    repeating: bool,
    dx: f64,
    dy: f64,
    axis_len: f64,
    entries: &[ResolvedEntry],
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
    tile_cap: usize,
) -> Vec<SubdivLeaf> {
    let cx = (tile.x0 + tile.x1) * 0.5;
    let cy = (tile.y0 + tile.y1) * 0.5;
    let base_sx = cx - dx * axis_len * 0.5;
    let base_sy = cy - dy * axis_len * 0.5;
    let t_of = |x: f64, y: f64| 0.5 + ((x - cx) * dx + (y - cy) * dy) / axis_len;
    let ts = [
        t_of(vis.x0, vis.y0),
        t_of(vis.x1, vis.y0),
        t_of(vis.x0, vis.y1),
        t_of(vis.x1, vis.y1),
    ];
    let dom_lo = ts.into_iter().fold(f64::INFINITY, f64::min);
    let dom_hi = ts.into_iter().fold(f64::NEG_INFINITY, f64::max);
    if !dom_lo.is_finite() || !dom_hi.is_finite() || dom_hi <= dom_lo {
        return vec![SubdivLeaf {
            shape: LeafShape::Rect(vis),
            bbox: vis,
            paint: LeafPaint::Solid(
                eval_entries_at(entries, dom_lo.clamp(-1e15, 1e15), cs, hue, true)
                    .to_alpha_color::<Srgb>(),
            ),
        }];
    }
    let px_per_t = paint_scale.linear_period_phys(dx, dy, axis_len);
    let corners = rect_corners(vis);
    let make_slab = |a: f64, b: f64| -> Option<(LeafShape, KurboRect)> {
        let full_eps = ((dom_hi - dom_lo) * 1e-12).max(1e-15);
        if a <= dom_lo + full_eps && b >= dom_hi - full_eps {
            return Some((LeafShape::Rect(vis), vis));
        }
        if dy == 0.0 {
            let xa = base_sx + dx * axis_len * a;
            let xb = base_sx + dx * axis_len * b;
            let r = KurboRect::new(
                xa.min(xb).max(vis.x0),
                vis.y0,
                xa.max(xb).min(vis.x1),
                vis.y1,
            );
            return (r.width() > 1e-12 && r.height() > 1e-12).then_some((LeafShape::Rect(r), r));
        }
        if dx == 0.0 {
            let ya = base_sy + dy * axis_len * a;
            let yb = base_sy + dy * axis_len * b;
            let r = KurboRect::new(
                vis.x0,
                ya.min(yb).max(vis.y0),
                vis.x1,
                ya.max(yb).min(vis.y1),
            );
            return (r.width() > 1e-12 && r.height() > 1e-12).then_some((LeafShape::Rect(r), r));
        }
        let pa = (base_sx + dx * axis_len * a, base_sy + dy * axis_len * a);
        let pb = (base_sx + dx * axis_len * b, base_sy + dy * axis_len * b);
        let poly = clip_poly_by_halfplane(&corners, pa.0, pa.1, dx, dy, true);
        let poly = clip_poly_by_halfplane(&poly, pb.0, pb.1, dx, dy, false);
        let (area, _) = poly_area_and_centroid(&poly);
        (area > 1e-12).then(|| (LeafShape::Poly(poly_to_bezpath(&poly)), poly_bbox(&poly)))
    };

    let mut queue: VecDeque<(f64, f64, f64, u8)> = VecDeque::new();
    if repeating {
        let first_t = entries[0].pos;
        let last_t = entries[entries.len() - 1].pos;
        let span = last_t - first_t;
        let k0 = ((dom_lo - first_t) / span).floor();
        let k1 = ((dom_hi - first_t) / span).ceil() - 1.0;
        let k_count = k1 - k0 + 1.0;
        if !k_count.is_finite()
            || k_count < 1.0
            || k_count > tile_cap as f64
            || k0.abs() > 9e15
            || k1.abs() > 9e15
        {
            let (stops, g_cs, g_hue) =
                materialize_stops_for_range(entries, first_t, last_t, cs, hue, false, false);
            let (p0, p1) = anchor_repeating_linear_segment(
                tile,
                cx,
                cy,
                dx,
                dy,
                axis_len,
                first_t,
                axis_len * span,
                Some(vis),
            );
            let (grad, xf) = make_rescaled_linear(p0, p1, stops, Extend::Repeat, g_cs, g_hue);
            return vec![SubdivLeaf {
                shape: LeafShape::Rect(vis),
                bbox: vis,
                paint: LeafPaint::Gradient(grad, xf),
            }];
        }
        for k in (k0 as i64)..=(k1 as i64) {
            let shift = (k as f64) * span;
            let a = (first_t + shift).max(dom_lo);
            let b = (last_t + shift).min(dom_hi);
            if b > a + 1e-15 {
                queue.push_back((a - shift, b - shift, shift, 0));
            }
        }
    } else {
        queue.push_back((dom_lo, dom_hi, 0.0, 0));
    }

    let mut leaves = Vec::new();
    while let Some((a, b, shift, depth)) = queue.pop_front() {
        let Some((shape, bbox)) = make_slab(a + shift, b + shift) else {
            continue;
        };
        match clamp_and_materialize_non_repeating(entries, a, b, cs, hue, true, 0.0) {
            ClampedStops::Solid(c) => {
                leaves.push(SubdivLeaf {
                    shape,
                    bbox,
                    paint: LeafPaint::Solid(c),
                });
            }
            ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => {
                let seg_phys = (hi - lo) * px_per_t;
                let split_u = find_lut_split_offset(&stops, g_cs, seg_phys);
                if let Some((u_split, _)) = split_u
                    && depth < 16
                    && leaves.len() + queue.len() + 2 <= tile_cap
                {
                    let eps = ((b - a) * 1e-9).max(1e-15);
                    let mut t_split = lo + u_split * (hi - lo);
                    if t_split <= a + eps || t_split >= b - eps {
                        t_split = 0.5 * (a + b);
                    }
                    if t_split > a + eps && t_split < b - eps {
                        queue.push_back((a, t_split, shift, depth + 1));
                        queue.push_back((t_split, b, shift, depth + 1));
                        continue;
                    }
                }
                let t0 = lo + shift;
                let t1 = hi + shift;
                let p0 =
                    KurboPoint::new(base_sx + dx * axis_len * t0, base_sy + dy * axis_len * t0);
                let p1 =
                    KurboPoint::new(base_sx + dx * axis_len * t1, base_sy + dy * axis_len * t1);
                let (grad, xf) = make_rescaled_linear(p0, p1, stops, Extend::Pad, g_cs, g_hue);
                leaves.push(SubdivLeaf {
                    shape,
                    bbox,
                    paint: LeafPaint::Gradient(grad, xf),
                });
            }
        }
    }
    leaves
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_1d_repeat_strips(
    target: &mut vello_gpu::Scene,
    rep_grad: &Gradient,
    rep_xf: Affine,
    cull_rect: KurboRect,
    axis: &AxisTiles,
    horizontal_strips: bool,
    paint_scale: PaintScale,
    item_transform: Affine,
    tile_budget: &mut usize,
) {
    if axis.spans.is_empty() {
        return;
    }
    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let full_x = [(cull_rect.x0, cull_rect.width())];
    let full_y = [(cull_rect.y0, cull_rect.height())];
    let strides = if horizontal_strips {
        compute_tile_grid_strides(&full_x, &axis.spans, paint_scale, item_transform)
    } else {
        compute_tile_grid_strides(&axis.spans, &full_y, paint_scale, item_transform)
    };
    let Some((s_x, s_y)) =
        strides.filter(|_| !axis.truncated && !(axis.spans.len() > 1 && axis.spans.len() > limit))
    else {
        let dim = !axis.seamless && axis.coverage < 1.0 - 1e-4;
        if dim {
            target.push_opacity_layer(axis.coverage);
        }
        if rep_xf != Affine::IDENTITY {
            target.set_paint_transform(rep_xf);
        }
        target.set_paint(rep_grad.clone());
        target.fill_rect(&cull_rect);
        if rep_xf != Affine::IDENTITY {
            target.reset_paint_transform();
        }
        if dim {
            target.pop_layer();
        }
        *tile_budget = tile_budget.saturating_sub(1);
        return;
    };
    let stride = if horizontal_strips { s_y } else { s_x };
    let draw_strip = |target: &mut vello_gpu::Scene, pos: f64, len: f64| {
        if rep_xf != Affine::IDENTITY {
            target.set_paint_transform(rep_xf);
        }
        target.set_paint(rep_grad.clone());
        if horizontal_strips {
            target.fill_rect(&KurboRect::new(cull_rect.x0, pos, cull_rect.x1, pos + len));
        } else {
            target.fill_rect(&KurboRect::new(pos, cull_rect.y0, pos + len, cull_rect.y1));
        }
        if rep_xf != Affine::IDENTITY {
            target.reset_paint_transform();
        }
    };
    if stride <= 1 {
        for &(pos, len) in &axis.spans {
            draw_strip(target, pos, len);
        }
    } else {
        target.push_layer(None, None, None, None, None);
        for batch in 0..stride {
            if batch > 0 {
                target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::Plus));
            }
            for &(pos, len) in axis.spans.iter().skip(batch).step_by(stride) {
                draw_strip(target, pos, len);
            }
            if batch > 0 {
                target.pop_layer();
            }
        }
        target.pop_layer();
    }
    *tile_budget = tile_budget.saturating_sub(axis.spans.len());
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_gradient_tiles(
    target: &mut vello_gpu::Scene,
    cull_rect: KurboRect,
    gradient: &Gradient,
    paint_transform: Affine,
    primary_tile: KurboRect,
    strides: (usize, usize),
    xs: &[(f64, f64)],
    ys: &[(f64, f64)],
    tile_budget: &mut usize,
) {
    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let mut emitted = 0usize;
    let draw_tile = |target: &mut vello_gpu::Scene, tx: f64, tw: f64, ty: f64, th: f64| {
        let tile = KurboRect::new(tx, ty, tx + tw, ty + th);
        let dx = tx - primary_tile.x0;
        let dy = ty - primary_tile.y0;
        let mut tile_xf = if dx == 0.0 && dy == 0.0 {
            paint_transform
        } else {
            Affine::translate((dx, dy)) * paint_transform
        };
        // 对所有 `Extend::Repeat` 线性渐变（重复线性、对角 1D 投影、远心线性化圆锥/径向）按周期取模并沿等值线
        // 正交重锚定到当前瓦片可见中心，防止超大平铺位移（如 `-20_000_000px`）在 GPU `f32` 中丢失相位。
        if gradient.extend == Extend::Repeat
            && let GradientKind::Linear(pos) = gradient.kind
        {
            let [a, b, c, d, _, _] = paint_transform.as_coeffs();
            let v = pos.end - pos.start;
            let px = a * v.x + c * v.y;
            let py = b * v.x + d * v.y;
            let p_sq = px * px + py * py;
            if p_sq.is_finite() && p_sq > 0.0 {
                let vis = tile.intersect(cull_rect);
                let anchor = if vis.width() > 0.0 && vis.height() > 0.0 {
                    vis.center()
                } else {
                    tile.center()
                };
                let base_o = paint_transform * pos.start;
                let rel_x = (anchor.x - base_o.x) - dx;
                let rel_y = (anchor.y - base_o.y) - dy;
                if dx != 0.0 || dy != 0.0 || rel_x.abs().max(rel_y.abs()) > 1024.0 * p_sq.sqrt() {
                    let alpha = (rel_x * px + rel_y * py) / p_sq;
                    let beta = (rel_x * (-py) + rel_y * px) / p_sq;
                    let k = alpha.floor();
                    if k.is_finite() && beta.is_finite() && k.abs() <= 9e15 {
                        let sx = k * px - beta * py;
                        let sy = k * py + beta * px;
                        if sx.is_finite() && sy.is_finite() {
                            tile_xf = Affine::translate((dx + sx, dy + sy)) * paint_transform;
                        }
                    }
                }
            }
        }
        if tile_xf != Affine::IDENTITY {
            target.set_paint_transform(tile_xf);
        }
        target.set_paint(gradient.clone());
        target.fill_rect(&tile);
        if tile_xf != Affine::IDENTITY {
            target.reset_paint_transform();
        }
    };

    let (s_x, s_y) = strides;
    if s_x <= 1 && s_y <= 1 {
        'tiles: for &(tx, tw) in xs {
            for &(ty, th) in ys {
                if emitted >= limit {
                    break 'tiles;
                }
                emitted += 1;
                draw_tile(target, tx, tw, ty, th);
            }
        }
    } else {
        target.push_layer(None, None, None, None, None);
        let mut first_batch = true;
        'batches: for bx in 0..s_x {
            for by in 0..s_y {
                if emitted >= limit {
                    break 'batches;
                }
                let pushed_blend = !first_batch;
                first_batch = false;
                if pushed_blend {
                    target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::Plus));
                }
                'batch_tiles: for &(tx, tw) in xs.iter().skip(bx).step_by(s_x) {
                    for &(ty, th) in ys.iter().skip(by).step_by(s_y) {
                        if emitted >= limit {
                            break 'batch_tiles;
                        }
                        emitted += 1;
                        draw_tile(target, tx, tw, ty, th);
                    }
                }
                if pushed_blend {
                    target.pop_layer();
                }
            }
        }
        target.pop_layer();
    }
    *tile_budget = tile_budget.saturating_sub(emitted);
}
