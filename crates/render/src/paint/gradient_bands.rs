//! 线性渐变 LUT 安全判定、精确子带切分，以及 2D/1D 瓦片网格模棋盘格与纯色折叠决策。
//!
//! 职责：
//! - 单源匹配 `vello_common 0.4.0` `determine_lut_size` 与 `sample_gradient_lut` 截断规则，
//!   统一服务于 `build_linear`、`is_tile_repeat_lut_safe`、线性子带切分与非重复圆锥校验；
//! - 为超出单 LUT 精度的轴对齐与斜向线性渐变（非重复与重复）按可见瓦片夹紧并在色标/硬切边界精确切分；
//! - 统一决策 2D 规则瓦片网格的无共享设备像素模步长 `(s_x, s_y)` 与纯色瓦片带的亚像素/超预算折叠。

use std::collections::VecDeque;

use vello_gpu::color::{AlphaColor, ColorSpaceTag, DynamicColor, HueDirection, Srgb};
use vello_gpu::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use vello_gpu::peniko::{
    BlendMode, ColorStop, ColorStops, Compose, Extend, Gradient, GradientKind, Mix,
};
use zenui_style::cascade::{BackgroundRepeatAxis, BackgroundRepeatLayer};

use super::PaintScale;
use super::gradient::{AxisTiles, MAX_LAYER_BG_TILES, MAX_REPEAT_TILES_PER_AXIS};
use super::gradient_avg::average_1d_interval;
use super::gradient_build::{
    BuiltGradient, ClampedStops, LinearAxis, LinearFastPath, SUBPIXEL_REPEAT_THRESHOLD,
    clamp_and_materialize_non_repeating, make_rescaled_linear,
};
use super::gradient_stops::{ResolvedEntry, eval_entries_at, materialize_stops_for_range};
use super::gradient_subdiv::{LeafPaint, LeafShape, SubdivLeaf, emit_seamless_leaves};
use super::shape::{
    clip_poly_by_halfplane, poly_area_and_centroid, poly_bbox, poly_to_bezpath, rect_corners,
};

const MAX_LUT_COLOR_STEP: f64 = 0.01;

/// 精确镜像 `vello_common 0.4.0` `determine_lut_size`（含 `[0, first]` 与 `[last, 1]` 隐式首尾段）。
pub(super) fn estimate_vello_lut_size(stops: &ColorStops) -> f64 {
    if stops.len() < 2 {
        return 256.0;
    }
    let mut total_ranges = 0usize;
    let mut min_size = 0usize;
    let mut feed_range = |d: f64| {
        total_ranges += 1;
        let res = if d <= 0.0 {
            4096
        } else {
            ((1.0 / d).ceil().min(4096.0) as usize).next_power_of_two()
        };
        min_size = min_size.max(res);
    };
    let first_off = f64::from(stops[0].offset);
    if first_off > 0.0 {
        feed_range(first_off);
    }
    for w in stops.windows(2) {
        feed_range(f64::from(w[1].offset - w[0].offset).max(0.0));
    }
    let last_off = f64::from(stops[stops.len() - 1].offset);
    if last_off < 1.0 {
        feed_range(1.0 - last_off);
    }
    let base_lut: usize = match total_ranges {
        0..=1 => 256,
        2 => 512,
        _ => 1024,
    };
    base_lut.max(min_size).min(4096) as f64
}

fn premul_srgb_max_diff(a: DynamicColor, b: DynamicColor) -> f64 {
    let pa = a.to_alpha_color::<Srgb>().premultiply().components;
    let pb = b.to_alpha_color::<Srgb>().premultiply().components;
    (0..4).fold(0.0_f64, |m, i| m.max(f64::from((pa[i] - pb[i]).abs())))
}

fn seg_color_delta(c0: DynamicColor, c1: DynamicColor, cs: ColorSpaceTag) -> f64 {
    if c0 == c1 {
        return 0.0;
    }
    let d_end = premul_srgb_max_diff(c0, c1);
    if cs == ColorSpaceTag::Srgb {
        d_end
    } else {
        // 非 sRGB / 极坐标圆弧可能弯曲偏离弦长；`materialize_stops_for_range` 已将极坐标降级至 `<= 45°` `Shorter`，
        // 用中点折线长度保守包络最大通道变化。
        let mid = c0.interpolate(c1, cs, HueDirection::Shorter).eval(0.5);
        d_end.max(premul_srgb_max_diff(c0, mid) + premul_srgb_max_diff(mid, c1))
    }
}

/// 精确匹配 `vello_common 0.4.0` `determine_lut_size` 与 `vello_gpu_shaders` 最近邻 `textureLoad` 截断规则：
/// 一次线性扫描收集全部 LUT 不安全切点，优先隔离单侧集中簇（<= 2 刀缩放 500x+）并在宽域上按不安全切点中位数
/// 平衡二分，保证任意 `K` 个密集窄段或硬切均在 `O(log K)` 深度内收敛。`span_phys <= 0` 或 `NaN` 直接返回 `None`。
pub(super) fn find_lut_split_offset(
    stops: &ColorStops,
    cs: ColorSpaceTag,
    span_phys: f64,
) -> Option<(f64, f64)> {
    if span_phys.is_nan() || span_phys <= 0.0 || stops.len() < 2 {
        return None;
    }
    let lut_size = estimate_vello_lut_size(stops);
    let texel_phys = span_phys / (lut_size - 1.0);
    let mut unsafe_cuts: Vec<f64> = Vec::new();
    let mut has_any_unsafe = false;
    let mut push_cut = |u: f64| {
        if u > 1e-9 && u < 1.0 - 1e-9 && unsafe_cuts.last().is_none_or(|&prev| u - prev > 1e-9) {
            unsafe_cuts.push(u);
        }
    };

    let mut idx = 0usize;
    while idx + 1 < stops.len() {
        let u0 = f64::from(stops[idx].offset);
        let mut u1 = f64::from(stops[idx + 1].offset);
        let c0 = stops[idx].color;
        let c1 = stops[idx + 1].color;
        let delta_c = seg_color_delta(c0, c1, cs);
        let mut dx = u1 - u0;
        idx += 1;
        if dx <= 0.0 {
            if delta_c > MAX_LUT_COLOR_STEP && u0 > 1e-9 && u0 < 1.0 - 1e-9 && texel_phys > 0.5 {
                has_any_unsafe = true;
                push_cut(u0);
            }
            continue;
        }
        // 将相邻同色平段合并为完整连续平段再度量宽度，避免纯色区间内的冗余中间节点触发误切分，
        // 同时仍精确捕获真实窄纯色带（如 `20px / 200000px`）。
        if delta_c == 0.0 {
            while idx + 1 < stops.len()
                && stops[idx + 1].offset >= stops[idx].offset
                && seg_color_delta(c0, stops[idx + 1].color, cs) == 0.0
            {
                u1 = f64::from(stops[idx + 1].offset);
                idx += 1;
            }
            dx = u1 - u0;
        }
        let seg_phys = dx * span_phys;
        let n_texels = dx * (lut_size - 1.0);
        // 仅放行 `clamp_and_materialize_non_repeating` 生成的 `>= 1.5` 纹素保护垫片；
        // 亚纹素真实纯色首尾段（如 `20px / 200000px`）不得被吞没。
        let is_guard_pad = delta_c == 0.0 && (u0 <= 1e-6 || u1 >= 1.0 - 1e-6) && n_texels >= 1.5;
        if is_guard_pad {
            continue;
        }
        let sub_two_texels = seg_phys >= 0.25 && dx * lut_size < 2.0;
        let banding_or_near_hard = texel_phys > 0.5
            && delta_c > MAX_LUT_COLOR_STEP
            && (delta_c / n_texels.max(1.0)) > MAX_LUT_COLOR_STEP;
        let non_srgb_coarse = cs != ColorSpaceTag::Srgb
            && delta_c > MAX_LUT_COLOR_STEP
            && texel_phys > 0.5
            && n_texels < 16.0;
        if sub_two_texels || banding_or_near_hard || non_srgb_coarse {
            has_any_unsafe = true;
            push_cut(u0);
            push_cut(u1);
        }
    }
    if !has_any_unsafe {
        return None;
    }
    if unsafe_cuts.is_empty() {
        return Some((0.5, lut_size));
    }
    let lo_cut = unsafe_cuts[0];
    let hi_cut = *unsafe_cuts.last().unwrap();
    let u_split = if hi_cut < 0.25 {
        hi_cut
    } else if lo_cut > 0.75 {
        lo_cut
    } else if hi_cut - lo_cut < 0.25 {
        if lo_cut >= 1.0 - hi_cut {
            lo_cut
        } else {
            hi_cut
        }
    } else {
        unsafe_cuts[unsafe_cuts.len() / 2]
    };
    Some((u_split, lut_size))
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
        let lut_size = estimate_vello_lut_size(rep_stops);
        if tile_phys / (lut_size - 1.0) > 0.5 {
            return false;
        }
    }
    true
}

/// 将重复线性渐变单周期起点沿等值线正交投影至可见区锚点附近，使 `sx`/`sy` 双向均保持在距锚点 1 个周期内。
#[allow(clippy::too_many_arguments)]
pub(super) fn anchor_repeating_linear_segment(
    tile: KurboRect,
    cx: f64,
    cy: f64,
    dx: f64,
    dy: f64,
    axis_len: f64,
    first_t: f64,
    period_log: f64,
    visible_local_clip: Option<KurboRect>,
) -> (KurboPoint, KurboPoint) {
    let anchor = visible_local_clip
        .and_then(|v| {
            let inter = v.intersect(tile);
            (inter.width() > 0.0 && inter.height() > 0.0).then_some(inter.center())
        })
        .unwrap_or_else(|| tile.origin());
    let dist_anchor = (anchor.x - cx) * dx + (anchor.y - cy) * dy;
    let dist_first = axis_len * (first_t - 0.5);
    let phase_dist = (dist_anchor - dist_first).rem_euclid(period_log);
    let (sx, sy) = if phase_dist.is_finite() {
        (anchor.x - dx * phase_dist, anchor.y - dy * phase_dist)
    } else {
        (
            cx + dx * axis_len * (first_t - 0.5),
            cy + dy * axis_len * (first_t - 0.5),
        )
    };
    (
        KurboPoint::new(sx, sy),
        KurboPoint::new(sx + dx * period_log, sy + dy * period_log),
    )
}

/// 将 1D 投影色标构造为轴对齐渐变；若主轴跨度超出单 LUT 精度，自动转交 `BuiltGradient::Bands1D` 子带切分。
pub(super) fn make_1d_projected_gradient(
    tile: KurboRect,
    project_along_x: bool,
    seamless_major: bool,
    stops: Vec<ColorStop>,
    cs: ColorSpaceTag,
    paint_scale: PaintScale,
) -> BuiltGradient {
    let (p0, p1, axis, span_phys) = if project_along_x {
        (
            KurboPoint::new(tile.x0, 0.0),
            KurboPoint::new(tile.x1, 0.0),
            LinearAxis::Horizontal,
            tile.width() * paint_scale.perp_scale_x(),
        )
    } else {
        (
            KurboPoint::new(0.0, tile.y0),
            KurboPoint::new(0.0, tile.y1),
            LinearAxis::Vertical,
            tile.height() * paint_scale.perp_scale_y(),
        )
    };
    let extend = if seamless_major {
        Extend::Repeat
    } else {
        Extend::Pad
    };
    let color_stops = ColorStops::from(stops.as_slice());
    if !is_linear_stops_lut_safe(&color_stops, cs, span_phys) {
        return BuiltGradient::Bands1D {
            axis,
            p0,
            p1,
            extend,
            stops: Box::new(color_stops),
            cs,
            hue: HueDirection::Shorter,
        };
    }
    let (grad, paint_transform) =
        make_rescaled_linear(p0, p1, color_stops, extend, cs, HueDirection::Shorter);
    let tile_repeat_gradient = seamless_major.then(|| Box::new((grad.clone(), paint_transform)));
    BuiltGradient::Gradient {
        gradient: Box::new(grad),
        paint_transform,
        linear_fast: Some(LinearFastPath {
            axis,
            tile_repeat_gradient,
        }),
        avg_color: None,
    }
}

/// 将重复圆锥渐变在可见角域 `[u_lo, u_hi]` 上无损展开为有界非重复色标列（完整保留过渡提示、宽色域与回绕硬切）。
pub(super) fn unwrap_repeating_conic_entries(
    entries: &[ResolvedEntry],
    u_lo: f64,
    u_hi: f64,
    max_periods: usize,
) -> Option<Vec<ResolvedEntry>> {
    if entries.len() < 2 || !u_lo.is_finite() || !u_hi.is_finite() {
        return None;
    }
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    if !span.is_finite() || span <= 0.0 {
        return None;
    }
    let k0 = ((u_lo - first_t) / span).floor();
    let k1 = (((u_hi - first_t) / span).ceil() - 1.0).max(k0);
    let count = k1 - k0 + 1.0;
    if !count.is_finite()
        || count < 1.0
        || count > max_periods as f64
        || k0.abs() > 9e15
        || k1.abs() > 9e15
    {
        return None;
    }
    let k0_i = k0 as i64;
    let k1_i = k1 as i64;
    let mut out = Vec::with_capacity((count as usize) * entries.len());
    for k in k0_i..=k1_i {
        let shift = (k as f64) * span;
        for (idx, e) in entries.iter().enumerate() {
            let hint_before = if idx == 0 && k > k0_i {
                None
            } else {
                e.hint_before.map(|h| h + shift)
            };
            out.push(ResolvedEntry {
                pos: e.pos + shift,
                hint_before,
                color: e.color,
            });
        }
    }
    Some(out)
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
    if !paint_scale.is_invertible() || tile_cap == 0 {
        return Vec::new();
    }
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
        let eval_t = if repeating && entries.len() >= 2 {
            let first_t = entries[0].pos;
            let span = entries[entries.len() - 1].pos - first_t;
            if span.is_finite() && span > 0.0 {
                first_t + (dom_lo.clamp(-1e15, 1e15) - first_t).rem_euclid(span)
            } else {
                dom_lo.clamp(-1e15, 1e15)
            }
        } else {
            dom_lo.clamp(-1e15, 1e15)
        };
        return vec![SubdivLeaf {
            shape: LeafShape::Rect(vis),
            bbox: vis,
            paint: LeafPaint::Solid(
                eval_entries_at(entries, eval_t, cs, hue, true).to_alpha_color::<Srgb>(),
            ),
        }];
    }
    let px_per_t = paint_scale.linear_period_phys(dx, dy, axis_len);
    if !px_per_t.is_finite() || px_per_t <= 0.0 {
        return Vec::new();
    }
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
        let k1 = (((dom_hi - first_t) / span).ceil() - 1.0).max(k0);
        let k_count = k1 - k0 + 1.0;
        if !k_count.is_finite()
            || k_count < 1.0
            || k_count > tile_cap as f64
            || k0.abs() > 9e15
            || k1.abs() > 9e15
        {
            if !px_per_t.is_finite() || px_per_t * span < SUBPIXEL_REPEAT_THRESHOLD {
                return vec![SubdivLeaf {
                    shape: LeafShape::Rect(vis),
                    bbox: vis,
                    paint: LeafPaint::Solid(average_1d_interval(
                        entries, true, dom_lo, dom_hi, cs, hue,
                    )),
                }];
            }
            let (stops, g_cs, g_hue) =
                materialize_stops_for_range(entries, first_t, last_t, cs, hue, false, false);
            let period_phys = px_per_t * span;
            let paint = if period_phys.is_finite()
                && is_linear_stops_lut_safe(&stops, g_cs, period_phys)
            {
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
                LeafPaint::Gradient(grad, xf)
            } else {
                LeafPaint::Solid(average_1d_interval(entries, true, dom_lo, dom_hi, cs, hue))
            };
            return vec![SubdivLeaf {
                shape: LeafShape::Rect(vis),
                bbox: vis,
                paint,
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
        match clamp_and_materialize_non_repeating(entries, a, b, cs, hue, f64::NEG_INFINITY, 0.0) {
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
                let paint = if split_u.is_none() && seg_phys.is_finite() {
                    let t0 = lo + shift;
                    let t1 = hi + shift;
                    let p0 =
                        KurboPoint::new(base_sx + dx * axis_len * t0, base_sy + dy * axis_len * t0);
                    let p1 =
                        KurboPoint::new(base_sx + dx * axis_len * t1, base_sy + dy * axis_len * t1);
                    let (grad, xf) = make_rescaled_linear(p0, p1, stops, Extend::Pad, g_cs, g_hue);
                    LeafPaint::Gradient(grad, xf)
                } else {
                    LeafPaint::Solid(average_1d_interval(entries, false, a, b, cs, hue))
                };
                leaves.push(SubdivLeaf { shape, bbox, paint });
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

fn eval_color_stops_at(
    stops: &ColorStops,
    u: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    right_limit: bool,
    eps: f64,
) -> DynamicColor {
    if stops.is_empty() {
        return DynamicColor::from_alpha_color(AlphaColor::<Srgb>::TRANSPARENT);
    }
    let first_u = f64::from(stops[0].offset);
    if u < first_u - eps {
        return stops[0].color;
    }
    let last_u = f64::from(stops[stops.len() - 1].offset);
    if u > last_u + eps {
        return stops[stops.len() - 1].color;
    }
    let mut tie_first: Option<usize> = None;
    let mut tie_last: usize = 0;
    for (i, s) in stops.iter().enumerate() {
        if (f64::from(s.offset) - u).abs() <= eps {
            if tie_first.is_none() {
                tie_first = Some(i);
            }
            tie_last = i;
        }
    }
    if let Some(first_i) = tie_first {
        return if right_limit {
            stops[tie_last].color
        } else {
            stops[first_i].color
        };
    }
    for w in stops.windows(2) {
        let u0 = f64::from(w[0].offset);
        let u1 = f64::from(w[1].offset);
        if u >= u0 && u <= u1 && u1 > u0 {
            let frac = ((u - u0) / (u1 - u0)).clamp(0.0, 1.0) as f32;
            return w[0].color.interpolate(w[1].color, cs, hue).eval(frac);
        }
    }
    stops[stops.len() - 1].color
}

pub(super) fn slice_color_stops(
    stops: &ColorStops,
    a: f64,
    b: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> Result<ColorStops, AlphaColor<Srgb>> {
    let span = b - a;
    if stops.is_empty() || !span.is_finite() || span <= 1e-15 {
        return Err(eval_color_stops_at(stops, a, cs, hue, true, 1e-9).to_alpha_color::<Srgb>());
    }
    let eps = (span * 1e-9).max(1e-12);
    let c_a = eval_color_stops_at(stops, a, cs, hue, true, eps);
    let c_b = eval_color_stops_at(stops, b, cs, hue, false, eps);
    let mut out = Vec::with_capacity(stops.len() + 2);
    out.push(ColorStop {
        offset: 0.0,
        color: c_a,
    });
    for s in stops.iter() {
        let u = f64::from(s.offset);
        if u > a + eps && u < b - eps {
            out.push(ColorStop {
                offset: ((u - a) / span).clamp(0.0, 1.0) as f32,
                color: s.color,
            });
        }
    }
    out.push(ColorStop {
        offset: 1.0,
        color: c_b,
    });
    let first_c = out[0].color;
    if out.iter().all(|s| s.color == first_c) {
        return Err(first_c.to_alpha_color::<Srgb>());
    }
    Ok(ColorStops::from(out.as_slice()))
}

pub(super) fn average_color_stops(
    stops: &ColorStops,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    if stops.is_empty() {
        return AlphaColor::<Srgb>::TRANSPARENT;
    }
    let entries: Vec<ResolvedEntry> = stops
        .iter()
        .map(|s| ResolvedEntry {
            pos: f64::from(s.offset).clamp(0.0, 1.0),
            hint_before: None,
            color: s.color,
        })
        .collect();
    average_1d_interval(&entries, false, 0.0, 1.0, cs, hue)
}

/// 为 `BuiltGradient::Bands1D` 在可见瓦片 `vis` 上按 `find_lut_split_offset` 有界切分已有 `ColorStops` 子带。
#[allow(clippy::too_many_arguments)]
pub(super) fn collect_stops_1d_leaves(
    primary_tile: KurboRect,
    tile: KurboRect,
    vis: KurboRect,
    axis: LinearAxis,
    p0: KurboPoint,
    p1: KurboPoint,
    extend: Extend,
    stops: &ColorStops,
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
    tile_cap: usize,
) -> Vec<SubdivLeaf> {
    if !paint_scale.is_invertible() || tile_cap == 0 || stops.is_empty() {
        return Vec::new();
    }
    let (dx_t, dy_t) = (tile.x0 - primary_tile.x0, tile.y0 - primary_tile.y0);
    let sp0 = KurboPoint::new(p0.x + dx_t, p0.y + dy_t);
    let sp1 = KurboPoint::new(p1.x + dx_t, p1.y + dy_t);
    let (x_a, x_b, v_a, v_b, perp) = match axis {
        LinearAxis::Horizontal => (sp0.x, sp1.x, vis.x0, vis.x1, paint_scale.perp_scale_x()),
        LinearAxis::Vertical => (sp0.y, sp1.y, vis.y0, vis.y1, paint_scale.perp_scale_y()),
    };
    let dir_len = x_b - x_a;
    if !dir_len.is_finite() || dir_len.abs() <= 1e-15 {
        return vec![SubdivLeaf {
            shape: LeafShape::Rect(vis),
            bbox: vis,
            paint: LeafPaint::Solid(stops[stops.len() - 1].color.to_alpha_color::<Srgb>()),
        }];
    }
    let u0 = (v_a - x_a) / dir_len;
    let u1 = (v_b - x_a) / dir_len;
    let (dom_lo, dom_hi) = if u0 <= u1 { (u0, u1) } else { (u1, u0) };
    let px_per_u = dir_len.abs() * perp;
    let pt_at = |u: f64| match axis {
        LinearAxis::Horizontal => KurboPoint::new(x_a + dir_len * u, sp0.y),
        LinearAxis::Vertical => KurboPoint::new(sp0.x, x_a + dir_len * u),
    };
    let make_slab = |a: f64, b: f64| -> Option<KurboRect> {
        let ca = x_a + dir_len * a;
        let cb = x_a + dir_len * b;
        let r = match axis {
            LinearAxis::Horizontal => KurboRect::new(
                ca.min(cb).max(vis.x0),
                vis.y0,
                ca.max(cb).min(vis.x1),
                vis.y1,
            ),
            LinearAxis::Vertical => KurboRect::new(
                vis.x0,
                ca.min(cb).max(vis.y0),
                vis.x1,
                ca.max(cb).min(vis.y1),
            ),
        };
        (r.width() > 1e-12 && r.height() > 1e-12).then_some(r)
    };

    let mut queue: VecDeque<(f64, f64, f64, u8)> = VecDeque::new();
    if extend == Extend::Repeat {
        let k0 = dom_lo.floor();
        let k1 = (dom_hi.ceil() - 1.0).max(k0);
        let k_count = k1 - k0 + 1.0;
        if !k_count.is_finite()
            || k_count < 1.0
            || k_count > tile_cap as f64
            || k0.abs() > 9e15
            || k1.abs() > 9e15
        {
            if !px_per_u.is_finite() || px_per_u < SUBPIXEL_REPEAT_THRESHOLD {
                return vec![SubdivLeaf {
                    shape: LeafShape::Rect(vis),
                    bbox: vis,
                    paint: LeafPaint::Solid(average_color_stops(stops, cs, hue)),
                }];
            }
            let paint = if px_per_u.is_finite() && is_linear_stops_lut_safe(stops, cs, px_per_u) {
                let k_anchor = (0.5 * (dom_lo + dom_hi)).floor();
                let (ap0, ap1) = if k_anchor.is_finite() && k_anchor.abs() <= 9e15 {
                    (pt_at(k_anchor), pt_at(k_anchor + 1.0))
                } else {
                    (sp0, sp1)
                };
                let (grad, xf) =
                    make_rescaled_linear(ap0, ap1, stops.clone(), Extend::Repeat, cs, hue);
                LeafPaint::Gradient(grad, xf)
            } else {
                LeafPaint::Solid(average_color_stops(stops, cs, hue))
            };
            return vec![SubdivLeaf {
                shape: LeafShape::Rect(vis),
                bbox: vis,
                paint,
            }];
        }
        for k in (k0 as i64)..=(k1 as i64) {
            let shift = k as f64;
            let a = shift.max(dom_lo);
            let b = (shift + 1.0).min(dom_hi);
            if b > a + 1e-15 {
                queue.push_back((a - shift, b - shift, shift, 0));
            }
        }
    } else {
        queue.push_back((dom_lo, dom_hi, 0.0, 0));
    }

    let mut leaves = Vec::new();
    while let Some((a, b, shift, depth)) = queue.pop_front() {
        let Some(rect) = make_slab(a + shift, b + shift) else {
            continue;
        };
        let lo = a.max(0.0);
        let hi = b.min(1.0);
        if hi <= lo + 1e-15 {
            let c = eval_color_stops_at(stops, a.clamp(0.0, 1.0), cs, hue, true, 1e-9)
                .to_alpha_color::<Srgb>();
            leaves.push(SubdivLeaf {
                shape: LeafShape::Rect(rect),
                bbox: rect,
                paint: LeafPaint::Solid(c),
            });
            continue;
        }
        match slice_color_stops(stops, lo, hi, cs, hue) {
            Err(c) => leaves.push(SubdivLeaf {
                shape: LeafShape::Rect(rect),
                bbox: rect,
                paint: LeafPaint::Solid(c),
            }),
            Ok(sub_stops) => {
                let seg_phys = (hi - lo) * px_per_u;
                let split_u = find_lut_split_offset(&sub_stops, cs, seg_phys);
                if let Some((u_split, _)) = split_u
                    && depth < 16
                    && leaves.len() + queue.len() + 2 <= tile_cap
                {
                    let eps = ((b - a) * 1e-9).max(1e-15);
                    let raw_t = lo + u_split * (hi - lo);
                    let snap_tol = (hi - lo) * 1e-6;
                    let mut t_s = stops
                        .iter()
                        .map(|s| f64::from(s.offset))
                        .filter(|&u| (u - raw_t).abs() <= snap_tol)
                        .min_by(|u_a, u_b| (u_a - raw_t).abs().total_cmp(&(u_b - raw_t).abs()))
                        .unwrap_or(raw_t);
                    if t_s <= a + eps || t_s >= b - eps {
                        t_s = 0.5 * (a + b);
                    }
                    if t_s > a + eps && t_s < b - eps {
                        queue.push_back((a, t_s, shift, depth + 1));
                        queue.push_back((t_s, b, shift, depth + 1));
                        continue;
                    }
                }
                let paint = if split_u.is_none() && seg_phys.is_finite() {
                    let (grad, xf) = make_rescaled_linear(
                        pt_at(lo + shift),
                        pt_at(hi + shift),
                        sub_stops,
                        Extend::Pad,
                        cs,
                        hue,
                    );
                    LeafPaint::Gradient(grad, xf)
                } else {
                    LeafPaint::Solid(average_color_stops(&sub_stops, cs, hue))
                };
                leaves.push(SubdivLeaf {
                    shape: LeafShape::Rect(rect),
                    bbox: rect,
                    paint,
                });
            }
        }
    }
    leaves
}

/// 逐轴判断 `primary_tile` 是否在可见裁剪区 `v` 内唯一生效（不出现其他兄弟瓦片）。
///
/// `Space` 在 `n >= 2` 时按 `origin_rect` 均匀锚定而非 `primary_tile`，故严格排除。
pub(super) fn single_visible_tile_axes(
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    v: KurboRect,
) -> (bool, bool) {
    if v.width() <= 0.0 || v.height() <= 0.0 {
        return (false, false);
    }
    let can_clip = |t0: f64, t1: f64, v0: f64, v1: f64, axis: BackgroundRepeatAxis| {
        axis == BackgroundRepeatAxis::NoRepeat
            || (matches!(
                axis,
                BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
            ) && t0 <= v0
                && t1 >= v1)
    };
    (
        can_clip(tile.x0, tile.x1, v.x0, v.x1, repeat.x),
        can_clip(tile.y0, tile.y1, v.y0, v.y1, repeat.y),
    )
}

/// 逐轴收紧有效求值矩形至 `primary_tile ∩ visible_local_clip`，在默认 `repeat` 超大盒下仍能消除
/// 不可见区拉伸导致的 LUT 精度塌缩与远心 `f32` 相消。
pub(super) fn visible_tile_eval_rect(
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    visible_local_clip: Option<KurboRect>,
) -> KurboRect {
    let Some(v) = visible_local_clip else {
        return tile;
    };
    let (cx, cy) = single_visible_tile_axes(tile, repeat, v);
    if !cx && !cy {
        return tile;
    }
    let rx0 = if cx { tile.x0.max(v.x0) } else { tile.x0 };
    let rx1 = if cx { tile.x1.min(v.x1) } else { tile.x1 };
    let ry0 = if cy { tile.y0.max(v.y0) } else { tile.y0 };
    let ry1 = if cy { tile.y1.min(v.y1) } else { tile.y1 };
    if rx1 > rx0 && ry1 > ry0 {
        KurboRect::new(rx0, ry0, rx1, ry1)
    } else {
        tile
    }
}

/// 按 CSS Backgrounds 3 计算单轴平铺区间 `(pos, size)`：
/// - `Round` 的尺寸已在调用方相对 `origin` 缩放完毕，这里与 `Repeat` 共享同一套锚定于 `tile_origin` 的周期网格；
/// - `Space` 相对定位区 `[origin_min, origin_max]` 计算间距，并在绘制区超出定位区时按相同周期延展。
#[allow(clippy::too_many_arguments)]
pub(super) fn tile_positions(
    tile_origin: f64,
    tile_size: f64,
    origin_min: f64,
    origin_max: f64,
    cull_min: f64,
    cull_max: f64,
    axis: BackgroundRepeatAxis,
) -> AxisTiles {
    let empty = AxisTiles {
        spans: Vec::new(),
        truncated: false,
        seamless: false,
        coverage: 1.0,
    };
    if !tile_size.is_finite()
        || tile_size <= 0.0
        || cull_max <= cull_min
        || !((cull_max - cull_min) / tile_size).is_finite()
    {
        return empty;
    }
    match axis {
        BackgroundRepeatAxis::NoRepeat => {
            if tile_origin + tile_size <= cull_min || tile_origin >= cull_max {
                empty
            } else {
                AxisTiles {
                    spans: vec![(tile_origin, tile_size)],
                    truncated: false,
                    seamless: false,
                    coverage: 1.0,
                }
            }
        }
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round => {
            let first_f = ((cull_min - tile_origin) / tile_size).floor();
            let last_f = ((cull_max - tile_origin) / tile_size).ceil() - 1.0;
            if !first_f.is_finite() || !last_f.is_finite() {
                return AxisTiles {
                    spans: vec![(cull_min, cull_max - cull_min)],
                    truncated: true,
                    seamless: true,
                    coverage: 1.0,
                };
            }
            if last_f < first_f {
                return empty;
            }
            let count_f = last_f - first_f + 1.0;
            if !count_f.is_finite()
                || count_f > MAX_REPEAT_TILES_PER_AXIS as f64
                || first_f.abs() >= 1e15
                || last_f.abs() >= 1e15
            {
                return AxisTiles {
                    spans: vec![(cull_min, cull_max - cull_min)],
                    truncated: true,
                    seamless: true,
                    coverage: 1.0,
                };
            }
            let count = count_f as usize;
            let spans = (0..count)
                .map(|i| (tile_origin + (first_f + i as f64) * tile_size, tile_size))
                .collect();
            AxisTiles {
                spans,
                truncated: false,
                seamless: true,
                coverage: 1.0,
            }
        }
        BackgroundRepeatAxis::Space => {
            let origin_span = (origin_max - origin_min).max(0.0);
            let n_f = (origin_span / tile_size).floor();
            if !n_f.is_finite() {
                return AxisTiles {
                    spans: vec![(cull_min, cull_max - cull_min)],
                    truncated: true,
                    seamless: true,
                    coverage: 1.0,
                };
            }
            if n_f <= 1.0 {
                if tile_origin + tile_size <= cull_min || tile_origin >= cull_max {
                    empty
                } else {
                    AxisTiles {
                        spans: vec![(tile_origin, tile_size)],
                        truncated: false,
                        seamless: false,
                        coverage: 1.0,
                    }
                }
            } else {
                let gap = ((origin_span - n_f * tile_size) / (n_f - 1.0)).max(0.0);
                let step = tile_size + gap;
                let seamless = gap <= tile_size * 1e-9;
                let coverage = (tile_size / step).clamp(0.0, 1.0) as f32;
                let k_first_f = ((cull_min - origin_min - tile_size) / step).floor() + 1.0;
                let k_last_f = ((cull_max - origin_min) / step).ceil() - 1.0;
                if !k_first_f.is_finite() || !k_last_f.is_finite() {
                    return AxisTiles {
                        spans: vec![(cull_min, cull_max - cull_min)],
                        truncated: true,
                        seamless,
                        coverage,
                    };
                }
                if k_last_f < k_first_f {
                    return empty;
                }
                let count_f = k_last_f - k_first_f + 1.0;
                if !count_f.is_finite()
                    || count_f > MAX_REPEAT_TILES_PER_AXIS as f64
                    || k_first_f.abs() >= 1e15
                    || k_last_f.abs() >= 1e15
                {
                    return AxisTiles {
                        spans: vec![(cull_min, cull_max - cull_min)],
                        truncated: true,
                        seamless,
                        coverage,
                    };
                }
                let count = count_f as usize;
                let spans = (0..count)
                    .map(|i| (origin_min + (k_first_f + i as f64) * step, tile_size))
                    .filter(|&(pos, sz)| pos + sz > cull_min && pos < cull_max)
                    .collect();
                AxisTiles {
                    spans,
                    truncated: false,
                    seamless,
                    coverage,
                }
            }
        }
    }
}

/// 为 `BuiltGradient::Bands1D` 按公平瓦片预算与 `Compose::Plus` 零接缝合成全部可见瓦片。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_stops_1d_tiles(
    target: &mut vello_gpu::Scene,
    primary_tile: KurboRect,
    axis: LinearAxis,
    p0: KurboPoint,
    p1: KurboPoint,
    extend: Extend,
    stops: &ColorStops,
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
    cull_rect: KurboRect,
    xs: &[(f64, f64)],
    ys: &[(f64, f64)],
    tile_budget: &mut usize,
) {
    if !paint_scale.is_invertible() {
        return;
    }
    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let mut vis_tiles = Vec::new();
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
    let mut all_leaves = Vec::new();
    for (idx, &(tile, vis)) in vis_tiles.iter().enumerate() {
        let layer_rem = limit.saturating_sub(emitted);
        if layer_rem == 0 {
            break;
        }
        let fair_cap = (layer_rem / (total - idx)).max(1);
        let leaves = collect_stops_1d_leaves(
            primary_tile,
            tile,
            vis,
            axis,
            p0,
            p1,
            extend,
            stops,
            cs,
            hue,
            paint_scale,
            fair_cap,
        );
        debug_assert!(leaves.len() <= fair_cap);
        emitted += leaves.len();
        all_leaves.extend(leaves);
    }
    emit_seamless_leaves(target, &all_leaves, paint_scale);
    *tile_budget = tile_budget.saturating_sub(emitted);
}
