//! 单轴亚像素无缝平铺的精确 1D 渐变投影引擎。
//!
//! 当背景瓦片恰有一条轴在物理垂直间距下低于 Nyquist 阈值（`< 0.5px`）且无缝重复、
//! 而另一主轴可分辨（`>= 0.5px`）时，将 2D 斜向线性、径向或圆锥渐变降维为单条轴对齐 1D 线性渐变：
//! - 当次轴颜色变化可忽略时，走无损解析中线路径（保留硬切换色标、宽色域与局部 sub-Nyquist 区间均色）；
//! - 当次轴颜色变化显著时（如扁椭圆、极端斜向线性、近中心/各向异性压扁圆锥），沿次轴做精确预乘 sRGB
//!   面积均值卷积并自适应细分，消除中线单点采样的严重色偏与锯齿；
//! - 所有 1D 投影均经 [`make_rescaled_linear`] 缩放至 `O(1)` 局部坐标，避免组合大变换下后端 `f32` 拒绝。

use std::f64::consts::PI;

use vello_common::color::{AlphaColor, ColorSpaceTag, DynamicColor, HueDirection, Srgb};
use vello_common::kurbo::{Point as KurboPoint, Rect as KurboRect};
use vello_common::peniko::{ColorStop, ColorStops, Extend};
use zenui_style::cascade::{BackgroundRepeatAxis, BackgroundRepeatLayer};

use super::PaintScale;
use super::gradient_avg::{
    average_1d_interval, average_conic_line_1d, average_conic_segment_1d, average_conic_tile_2d,
    average_linear_tile_2d, average_radial_line_1d, average_radial_tile_2d, blend_premul_srgb,
};
use super::gradient_bands::{
    anchor_repeating_linear_segment, is_linear_stops_lut_safe, make_1d_projected_gradient,
};
use super::gradient_build::{
    BuiltGradient, LinearAxis, LinearFastPath, SUBPIXEL_REPEAT_THRESHOLD, make_rescaled_linear,
    unique_period_positions,
};
use super::gradient_stops::{
    MAX_NONLINEAR_PROJ_KNOTS, ResolvedEntry, eval_wrapped_entries_at, project_nonlinear_stops_1d,
};

/// 径向/圆锥 1D 投影节点枚举的最大候选求值次数，防止贴边圆心触发百万次空转三角函数 DoS。
const MAX_NONLINEAR_KNOT_CANDIDATES: usize = MAX_NONLINEAR_PROJ_KNOTS * 4;
/// 次轴面积均值自适应 1D 投影的色标上限。
const MAX_MINOR_AVG_STOPS: usize = 512;

/// 判断是否属于恰好单轴无缝亚像素重复（物理垂直间距 `< 0.5px`）而另一轴正常（`>= 0.5px`），
/// 返回 `Some((project_along_x, seamless_major))`。
pub(super) fn single_axis_subpixel_mode(
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    paint_scale: PaintScale,
) -> Option<(bool, bool)> {
    let seamless_x = matches!(
        repeat.x,
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
    );
    let seamless_y = matches!(
        repeat.y,
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
    );
    let phys_w = tile.width() * paint_scale.perp_scale_x();
    let phys_h = tile.height() * paint_scale.perp_scale_y();
    if seamless_y && phys_h < SUBPIXEL_REPEAT_THRESHOLD && phys_w >= SUBPIXEL_REPEAT_THRESHOLD {
        Some((true, seamless_x))
    } else if seamless_x
        && phys_w < SUBPIXEL_REPEAT_THRESHOLD
        && phys_h >= SUBPIXEL_REPEAT_THRESHOLD
    {
        Some((false, seamless_y))
    } else {
        None
    }
}

/// 沿次轴做精确预乘 sRGB 面积均值并自适应细分的通用 1D 投影构造器。
///
/// `eval_avg_at_u(u, side)` 在 `side == 0` 时返回 `u` 处常规次轴均值；若存在 `discontinuity_u`
/// （如圆锥垂足跨 `0°/360°` 接缝），在间断点左右分别以 `side = -1` / `side = 1` 取单侧极限，
/// 自动保留锐利硬切换。
#[allow(clippy::too_many_arguments)]
fn build_minor_averaged_1d_gradient(
    tile: KurboRect,
    project_along_x: bool,
    seamless_major: bool,
    paint_scale: PaintScale,
    seed_knots: &[f64],
    uniform_steps: usize,
    discontinuity_u: Option<f64>,
    eval_avg_at_u: impl Fn(f64, i8) -> AlphaColor<Srgb>,
) -> BuiltGradient {
    let mut seeds = Vec::with_capacity(seed_knots.len().min(192) + uniform_steps + 4);
    seeds.push(0.0_f64);
    seeds.push(1.0_f64);
    if let Some(ud) = discontinuity_u
        && ud.is_finite()
        && ud > 1e-12
        && ud < 1.0 - 1e-12
    {
        seeds.push(ud);
    }
    for &u in seed_knots.iter().take(192) {
        if u.is_finite() && u > 1e-12 && u < 1.0 - 1e-12 {
            seeds.push(u);
        }
    }
    for k in 1..uniform_steps {
        seeds.push(k as f64 / uniform_steps as f64);
    }
    crate::sort_util::sort_f64s(&mut seeds);
    let mut knots: Vec<f64> = Vec::with_capacity(seeds.len());
    for u in seeds {
        if knots.last().is_none_or(|&prev| (u - prev).abs() > 1e-12) {
            knots.push(u);
        }
    }
    if knots.last().copied().unwrap_or(0.0) < 1.0 {
        knots.push(1.0);
    }

    let is_disc = |u: f64| discontinuity_u.is_some_and(|ud| (u - ud).abs() <= 1e-12);

    #[derive(Clone, Copy)]
    struct AvgSeg {
        u0: f64,
        u1: f64,
        c0: AlphaColor<Srgb>,
        c1: AlphaColor<Srgb>,
        um: f64,
        cm: AlphaColor<Srgb>,
        err: f32,
        depth: u8,
    }

    let seg_err = |c0: AlphaColor<Srgb>, cm: AlphaColor<Srgb>, c1: AlphaColor<Srgb>| -> f32 {
        let p0 = c0.premultiply().components;
        let pm = cm.premultiply().components;
        let p1 = c1.premultiply().components;
        let mut max_d = 0.0_f32;
        for ch in 0..4 {
            let lin = 0.5 * (p0[ch] + p1[ch]);
            max_d = max_d.max((pm[ch] - lin).abs());
        }
        max_d
    };

    let make_seg =
        |u0: f64, u1: f64, c0: AlphaColor<Srgb>, c1: AlphaColor<Srgb>, depth: u8| -> AvgSeg {
            let um = 0.5 * (u0 + u1);
            let cm = eval_avg_at_u(um, 0);
            let err = seg_err(c0, cm, c1);
            AvgSeg {
                u0,
                u1,
                c0,
                c1,
                um,
                cm,
                err,
                depth,
            }
        };

    let mut segs = Vec::with_capacity(MAX_MINOR_AVG_STOPS);
    for win in knots.windows(2) {
        let u0 = win[0];
        let u1 = win[1];
        if u1 - u0 <= 1e-12 {
            continue;
        }
        let c0 = if is_disc(u0) {
            eval_avg_at_u(u0, 1)
        } else {
            eval_avg_at_u(u0, 0)
        };
        let c1 = if is_disc(u1) {
            eval_avg_at_u(u1, -1)
        } else {
            eval_avg_at_u(u1, 0)
        };
        segs.push(make_seg(u0, u1, c0, c1, 0));
    }

    // 自适应优先级细分：每次拆最大预乘 sRGB 中点偏差区间，受硬上限 `MAX_MINOR_AVG_STOPS` 约束。
    let max_segs = MAX_MINOR_AVG_STOPS.saturating_sub(4);
    while segs.len() < max_segs {
        let mut best_idx = None;
        let mut best_err = 0.01_f32;
        for (idx, seg) in segs.iter().enumerate() {
            if seg.depth < 6 && (seg.u1 - seg.u0) > 1e-6 && seg.err > best_err {
                best_err = seg.err;
                best_idx = Some(idx);
            }
        }
        let Some(idx) = best_idx else {
            break;
        };
        let seg = segs[idx];
        let next_d = seg.depth.saturating_add(1);
        let left = make_seg(seg.u0, seg.um, seg.c0, seg.cm, next_d);
        let right = make_seg(seg.um, seg.u1, seg.cm, seg.c1, next_d);
        segs[idx] = left;
        segs.push(right);
    }

    crate::sort_util::sort_by_u64_key(&mut segs, |s| crate::sort_util::f64_total_key(s.u0));
    let mut stops = Vec::with_capacity(segs.len() + 2);
    let push_stop = |stops: &mut Vec<ColorStop>, u: f64, c: AlphaColor<Srgb>| {
        let offset = u.clamp(0.0, 1.0) as f32;
        let dc = DynamicColor::from_alpha_color(c);
        if stops
            .last()
            .is_some_and(|prev| prev.offset == offset && prev.color == dc)
        {
            return;
        }
        stops.push(ColorStop { offset, color: dc });
    };
    for seg in &segs {
        push_stop(&mut stops, seg.u0, seg.c0);
        push_stop(&mut stops, seg.u1, seg.c1);
    }
    if stops.is_empty() {
        return BuiltGradient::Solid(eval_avg_at_u(0.5, 0));
    }
    let first_c = stops[0].color;
    if stops.iter().all(|s| s.color == first_c) {
        return BuiltGradient::Solid(first_c.to_alpha_color::<Srgb>());
    }
    make_1d_projected_gradient(
        tile,
        project_along_x,
        seamless_major,
        stops,
        ColorSpaceTag::Srgb,
        paint_scale,
    )
}

/// 斜向线性渐变在次轴颜色变化显著时的精确次轴盒滤波 1D 投影（短周期单周期卷积 + 通用主轴卷积）。
#[allow(clippy::too_many_arguments)]
pub(super) fn project_diagonal_linear_averaged(
    tile: KurboRect,
    project_along_x: bool,
    seamless_major: bool,
    entries: &[ResolvedEntry],
    repeating: bool,
    dx: f64,
    dy: f64,
    axis_len: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
    visible_local_clip: Option<KurboRect>,
) -> BuiltGradient {
    let w = tile.width();
    let h = tile.height();
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    let cx = (tile.x0 + tile.x1) * 0.5;
    let cy = (tile.y0 + tile.y1) * 0.5;
    let (center_major, major0, major_len, minor_len, d_major, d_minor, axis, major_scale) =
        if project_along_x {
            (
                cx,
                tile.x0,
                w,
                h,
                dx,
                dy,
                LinearAxis::Horizontal,
                paint_scale.perp_scale_x(),
            )
        } else {
            (
                cy,
                tile.y0,
                h,
                w,
                dy,
                dx,
                LinearAxis::Vertical,
                paint_scale.perp_scale_y(),
            )
        };
    let s = d_major / axis_len;
    let dt_minor = (minor_len * d_minor).abs() / axis_len;

    if repeating {
        let period_log_major = if s.abs() > 0.0 {
            (span / s).abs()
        } else {
            f64::INFINITY
        };
        let period_phys_major = period_log_major * major_scale;
        if !period_phys_major.is_finite() || period_phys_major < SUBPIXEL_REPEAT_THRESHOLD {
            return BuiltGradient::Solid(average_linear_tile_2d(
                entries, true, w, h, dx, dy, axis_len, cs, hue,
            ));
        }
        // 主轴内含多个周期时，仅在单个周期 `[first_t, last_t]` 上卷积并构造 `Extend::Repeat` 线性渐变。
        if period_log_major < major_len && dt_minor < span * 1e6 {
            let mut t_seeds = Vec::with_capacity(entries.len() * 4 + 66);
            t_seeds.push(0.0_f64);
            t_seeds.push(1.0_f64);
            for &pt in &unique_period_positions(entries, first_t, last_t) {
                for off in [-0.5 * dt_minor, 0.5 * dt_minor] {
                    let frac = ((pt + off - first_t) / span).rem_euclid(1.0);
                    if frac > 1e-12 && frac < 1.0 - 1e-12 {
                        t_seeds.push(frac);
                    }
                }
            }
            for k in 1..64 {
                t_seeds.push(k as f64 / 64.0);
            }
            crate::sort_util::sort_f64s(&mut t_seeds);
            let mut fracs: Vec<f64> = Vec::with_capacity(t_seeds.len());
            for f in t_seeds {
                if fracs.last().is_none_or(|&p| (f - p).abs() > 1e-12) {
                    fracs.push(f);
                }
            }
            if fracs.last().copied().unwrap_or(0.0) < 1.0 {
                fracs.push(1.0);
            }
            let mut stops: Vec<ColorStop> = Vec::with_capacity(fracs.len());
            for f in fracs {
                let t_c = first_t + f * span;
                let c = average_1d_interval(
                    entries,
                    true,
                    t_c - 0.5 * dt_minor,
                    t_c + 0.5 * dt_minor,
                    cs,
                    hue,
                );
                let offset = f as f32;
                let dc = DynamicColor::from_alpha_color(c);
                if !stops
                    .last()
                    .is_some_and(|prev| prev.offset == offset && prev.color == dc)
                {
                    stops.push(ColorStop { offset, color: dc });
                }
            }
            let first_c = stops[0].color;
            if stops.iter().all(|st| st.color == first_c) {
                return BuiltGradient::Solid(first_c.to_alpha_color::<Srgb>());
            }
            let (dir_x, dir_y) = if project_along_x {
                (d_major.signum(), 0.0)
            } else {
                (0.0, d_major.signum())
            };
            let axis_len_major = axis_len / d_major.abs();
            let (p0, p1) = anchor_repeating_linear_segment(
                tile,
                cx,
                cy,
                dir_x,
                dir_y,
                axis_len_major,
                first_t,
                period_log_major,
                visible_local_clip,
            );
            let color_stops = ColorStops::from(stops.as_slice());
            if !is_linear_stops_lut_safe(&color_stops, ColorSpaceTag::Srgb, period_phys_major) {
                return BuiltGradient::Bands1D {
                    axis,
                    p0,
                    p1,
                    extend: Extend::Repeat,
                    stops: Box::new(color_stops),
                    cs: ColorSpaceTag::Srgb,
                    hue: HueDirection::Shorter,
                };
            }
            let (grad, paint_transform) = make_rescaled_linear(
                p0,
                p1,
                color_stops,
                Extend::Repeat,
                ColorSpaceTag::Srgb,
                HueDirection::Shorter,
            );
            return BuiltGradient::Gradient {
                gradient: Box::new(grad),
                paint_transform,
                linear_fast: Some(LinearFastPath {
                    axis,
                    tile_repeat_gradient: None,
                }),
                avg_color: None,
            };
        }
    }

    // 通用非重复或大周期重复：在 `u ∈ [0, 1]` 上按次轴盒滤波 `t(u) ± 0.5 * dt_minor` 卷积。
    let t_at_u = |u: f64| 0.5 + (major0 + u * major_len - center_major) * s;
    let mut seed_knots = Vec::new();
    if s.abs() > 0.0 {
        let mut push_t = |t_target: f64| {
            if seed_knots.len() >= 192 {
                return;
            }
            for off in [-0.5 * dt_minor, 0.5 * dt_minor] {
                let coord = center_major + (t_target + off - 0.5) / s;
                let u = (coord - major0) / major_len;
                if u.is_finite() && u > 1e-12 && u < 1.0 - 1e-12 {
                    seed_knots.push(u);
                }
            }
        };
        if !repeating {
            for e in entries {
                push_t(e.pos);
            }
        } else {
            let t0 = t_at_u(0.0);
            let t1 = t_at_u(1.0);
            let t_lo = t0.min(t1) - 0.5 * dt_minor;
            let t_hi = t0.max(t1) + 0.5 * dt_minor;
            let k_lo_f = ((t_lo - last_t) / span).ceil();
            let k_hi_f = ((t_hi - first_t) / span).floor();
            if k_lo_f.is_finite()
                && k_hi_f.is_finite()
                && k_lo_f.abs() < 1e15
                && k_hi_f.abs() < 1e15
                && k_hi_f >= k_lo_f
            {
                let pts = unique_period_positions(entries, first_t, last_t);
                let k_lo = k_lo_f as i64;
                let count = (k_hi_f as i64).saturating_sub(k_lo).min(32);
                for step in 0..=count {
                    let sh = ((k_lo + step) as f64) * span;
                    for &pt in &pts {
                        push_t(pt + sh);
                    }
                }
            }
        }
    }
    build_minor_averaged_1d_gradient(
        tile,
        project_along_x,
        seamless_major,
        paint_scale,
        &seed_knots,
        64,
        None,
        |u, _| {
            let tc = t_at_u(u);
            average_1d_interval(
                entries,
                repeating,
                tc - 0.5 * dt_minor,
                tc + 0.5 * dt_minor,
                cs,
                hue,
            )
        },
    )
}

/// 径向渐变在单轴无缝亚像素重复时的 1D 投影（含次轴面积均值、精确最大局部周期与局部 sub-Nyquist 折叠区）。
#[allow(clippy::too_many_arguments)]
pub(super) fn project_radial_1d(
    tile: KurboRect,
    project_along_x: bool,
    seamless_major: bool,
    entries: &[ResolvedEntry],
    repeating: bool,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
) -> BuiltGradient {
    let w = tile.width();
    let h = tile.height();
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    let (major0, major_len, c_major, r_major, minor0, minor_len, c_minor, r_minor, major_scale) =
        if project_along_x {
            (
                tile.x0,
                w,
                cx,
                rx,
                tile.y0,
                h,
                cy,
                ry,
                paint_scale.perp_scale_x(),
            )
        } else {
            (
                tile.y0,
                h,
                cy,
                ry,
                tile.x0,
                w,
                cx,
                rx,
                paint_scale.perp_scale_y(),
            )
        };
    let s0 = (major0 - c_major) / r_major;
    let ds = major_len / r_major;
    let b0 = (minor0 - c_minor) / r_minor;
    let db = minor_len / r_minor;
    let a = (minor0 + minor_len * 0.5 - c_minor) / r_minor;
    let u_center = (c_major - major0) / major_len;

    let s_end = s0 + ds;
    let s_min = if (s0 <= 0.0 && s_end >= 0.0) || (s0 >= 0.0 && s_end <= 0.0) {
        0.0
    } else {
        s0.abs().min(s_end.abs())
    };
    let b_end = b0 + db;
    let b_min = if (b0 <= 0.0 && b_end >= 0.0) || (b0 >= 0.0 && b_end <= 0.0) {
        0.0
    } else {
        b0.abs().min(b_end.abs())
    };
    let b_max = b0.abs().max(b_end.abs());

    // 精确无相消次轴最大 `t` 变化量：`hypot(s_min, b_max) - hypot(s_min, b_min)`。
    let dt_minor_max = {
        let denom = s_min.hypot(b_max) + s_min.hypot(b_min);
        if denom > 0.0 && denom.is_finite() {
            ((b_max - b_min) * (b_max + b_min)) / denom
        } else {
            0.0
        }
    };
    let span_ref = if repeating { span } else { last_t.max(1e-9) };
    let minor_significant = dt_minor_max * r_major * major_scale >= SUBPIXEL_REPEAT_THRESHOLD
        || dt_minor_max >= 0.15 * span_ref;

    let eval_t_at_u = |u: f64| a.hypot(s0 + u * ds);
    let t0 = eval_t_at_u(0.0);
    let t1 = eval_t_at_u(1.0);
    let t_min_mid = eval_t_at_u(u_center.clamp(0.0, 1.0));
    let total_t_variation = (t0 - t_min_mid) + (t1 - t_min_mid);
    let periods_on_major = if repeating && span > 0.0 && span.is_finite() {
        total_t_variation / span
    } else {
        1.0
    };

    // 精确有限周期最大局部物理宽度（对任意 `b`，`Δs(s, b)` 沿 `|b|` 严格递增，最大值在 `(s_min, b_max)` 取得）。
    if repeating && span > 0.0 && span.is_finite() {
        let t_min_all = s_min.hypot(if minor_significant { b_max } else { a.abs() });
        let num = span * (2.0 * t_min_all + span);
        let denom = (num + s_min * s_min).sqrt() + s_min;
        let max_local_period_phys = if denom > 0.0 && denom.is_finite() {
            r_major * major_scale * (num / denom)
        } else {
            0.0
        };
        let total_var_eff = if minor_significant {
            let t_lo_tile = s_min.hypot(b_min);
            let t_hi_tile = s0.abs().max(s_end.abs()).hypot(b_max);
            (t_hi_tile - t_lo_tile).max(total_t_variation)
        } else {
            total_t_variation
        };
        if total_var_eff > span
            && (!max_local_period_phys.is_finite()
                || max_local_period_phys < SUBPIXEL_REPEAT_THRESHOLD)
        {
            return BuiltGradient::Solid(if minor_significant {
                average_radial_tile_2d(entries, true, tile, cx, cy, rx, ry, cs, hue)
            } else {
                average_radial_line_1d(entries, true, a, s0, ds, cs, hue)
            });
        }
    }

    if minor_significant {
        let mut seed_knots = Vec::new();
        if u_center > 1e-7 && u_center < 1.0 - 1e-7 {
            seed_knots.push(u_center);
        }
        let mut push_tangent = |t_val: f64| {
            if seed_knots.len() >= 192 {
                return;
            }
            for b_ref in [b_min, b_max] {
                if t_val >= b_ref {
                    let s_mag = ((t_val - b_ref).max(0.0) * (t_val + b_ref)).sqrt();
                    for s_signed in [-s_mag, s_mag] {
                        let u = (s_signed - s0) / ds;
                        if u.is_finite() && u > 1e-7 && u < 1.0 - 1e-7 {
                            seed_knots.push(u);
                        }
                    }
                }
            }
        };
        if !repeating {
            for e in entries {
                if e.pos >= 0.0 {
                    push_tangent(e.pos);
                }
            }
        } else if span > 0.0 && span.is_finite() {
            let t_lo = s_min.hypot(b_min);
            let t_hi = s0.abs().max(s_end.abs()).hypot(b_max);
            let k_lo_f = ((t_lo - last_t) / span).ceil();
            let k_hi_f = ((t_hi - first_t) / span).floor();
            if k_lo_f.is_finite()
                && k_hi_f.is_finite()
                && k_lo_f.abs() < 1e15
                && k_hi_f.abs() < 1e15
                && k_hi_f >= k_lo_f
            {
                let pts = unique_period_positions(entries, first_t, last_t);
                let k_lo = k_lo_f as i64;
                let count = (k_hi_f as i64).saturating_sub(k_lo).min(32);
                for step in 0..=count {
                    let sh = ((k_lo + step) as f64) * span;
                    for &pt in &pts {
                        push_tangent(pt + sh);
                    }
                }
            }
        }
        return build_minor_averaged_1d_gradient(
            tile,
            project_along_x,
            seamless_major,
            paint_scale,
            &seed_knots,
            64,
            None,
            |u, _| average_radial_line_1d(entries, repeating, s0 + u * ds, b0, db, cs, hue),
        );
    }

    // 解析无损中线 1D 投影：先计算精确局部 sub-Nyquist 折叠区，仅在可分辨补集上枚举色标断点。
    let mut collapsed_zones: Vec<(f64, f64, DynamicColor)> = Vec::new();
    let mut resolvable_intervals: Vec<(f64, f64)> = vec![(1e-7, 1.0 - 1e-7)];
    if repeating && span > 0.0 && span.is_finite() {
        let rho = (r_major * major_scale * span) / SUBPIXEL_REPEAT_THRESHOLD;
        if rho > 0.0 && rho < 1.0 && a.abs() > 0.0 {
            let s_nyq = a.abs() * rho / (1.0 - rho * rho).sqrt();
            let u_neg = (-s_nyq - s0) / ds;
            let u_pos = (s_nyq - s0) / ds;
            let u_lo = u_neg.min(u_pos).clamp(0.0, 1.0);
            let u_hi = u_neg.max(u_pos).clamp(0.0, 1.0);
            if u_lo > 1e-6 {
                let z_avg = average_radial_line_1d(entries, true, a, s0, ds * u_lo, cs, hue);
                collapsed_zones.push((0.0, u_lo, DynamicColor::from_alpha_color(z_avg)));
            }
            if u_hi < 1.0 - 1e-6 {
                let z_avg = average_radial_line_1d(
                    entries,
                    true,
                    a,
                    s0 + ds * u_hi,
                    ds * (1.0 - u_hi),
                    cs,
                    hue,
                );
                collapsed_zones.push((u_hi, 1.0, DynamicColor::from_alpha_color(z_avg)));
            }
            let r_lo = u_lo.max(1e-7);
            let r_hi = u_hi.min(1.0 - 1e-7);
            resolvable_intervals = if r_hi > r_lo + 1e-7 {
                vec![(r_lo, r_hi)]
            } else {
                Vec::new()
            };
        }
    }

    let in_collapsed = |u: f64| {
        collapsed_zones
            .iter()
            .any(|&(z0, z1, _)| u > z0 + 1e-7 && u < z1 - 1e-7)
    };
    let mut extra_knots = Vec::new();
    if u_center > 1e-7 && u_center < 1.0 - 1e-7 && !in_collapsed(u_center) {
        extra_knots.push(u_center);
    }

    let mut exact_overflow = false;
    let mut candidates = 0usize;
    let mut push_t_knots = |t_val: f64, t_min_r: f64, t_max_r: f64| -> bool {
        candidates += 1;
        if candidates > MAX_NONLINEAR_KNOT_CANDIDATES {
            return false;
        }
        let range_tol = (t_max_r.abs() * 1e-12).max(1e-9);
        if t_val >= t_min_r - range_tol && t_val <= t_max_r + range_tol {
            let d = ((t_val - a.abs()).max(0.0) * (t_val + a.abs())).sqrt() * r_major;
            for coord in [c_major - d, c_major + d] {
                let u = (coord - major0) / major_len;
                if u.is_finite() && u > 1e-7 && u < 1.0 - 1e-7 && !in_collapsed(u) {
                    if extra_knots.len() >= MAX_NONLINEAR_PROJ_KNOTS {
                        return false;
                    }
                    extra_knots.push(u);
                }
                if d <= 1e-9 * r_major {
                    break;
                }
            }
        }
        true
    };

    'radial_intervals: for &(ua, ub) in &resolvable_intervals {
        let ta = eval_t_at_u(ua);
        let tb = eval_t_at_u(ub);
        let t_min_r = eval_t_at_u(u_center.clamp(ua, ub));
        let t_max_r = ta.max(tb);
        if !repeating {
            for e in entries {
                if let Some(ha) = e.hint_before
                    && ha >= 0.0
                    && !push_t_knots(ha, t_min_r, t_max_r)
                {
                    exact_overflow = true;
                    break 'radial_intervals;
                }
                if e.pos >= 0.0 && !push_t_knots(e.pos, t_min_r, t_max_r) {
                    exact_overflow = true;
                    break 'radial_intervals;
                }
            }
        } else if span > 0.0 && span.is_finite() {
            let period_pts = unique_period_positions(entries, first_t, last_t);
            let k_lo_f = ((t_min_r - last_t) / span).ceil();
            let k_hi_f = ((t_max_r - first_t) / span).floor();
            let interior_periods = (k_hi_f - k_lo_f - 1.0).max(0.0);
            if !k_lo_f.is_finite()
                || !k_hi_f.is_finite()
                || k_lo_f.abs() >= 1e15
                || k_hi_f.abs() >= 1e15
                || interior_periods * (period_pts.len() as f64) > MAX_NONLINEAR_PROJ_KNOTS as f64
            {
                exact_overflow = true;
                break 'radial_intervals;
            } else if k_hi_f >= k_lo_f {
                let k_lo = k_lo_f as i64;
                let k_hi = k_hi_f as i64;
                let count = k_hi.saturating_sub(k_lo).saturating_add(1).max(0) as usize;
                for step in 0..count {
                    let shift = ((k_lo + step as i64) as f64) * span;
                    for &pt in &period_pts {
                        if !push_t_knots(pt + shift, t_min_r, t_max_r) {
                            exact_overflow = true;
                            break 'radial_intervals;
                        }
                    }
                }
            }
        }
    }

    let Some((stops, out_cs)) = project_nonlinear_stops_1d(
        entries,
        repeating,
        cs,
        hue,
        &extra_knots,
        exact_overflow,
        false,
        periods_on_major,
        &collapsed_zones,
        &eval_t_at_u,
    ) else {
        return BuiltGradient::Solid(average_radial_line_1d(
            entries, repeating, a, s0, ds, cs, hue,
        ));
    };
    if stops.len() == 1 {
        return BuiltGradient::Solid(stops[0].color.to_alpha_color::<Srgb>());
    }
    make_1d_projected_gradient(
        tile,
        project_along_x,
        seamless_major,
        stops,
        out_cs,
        paint_scale,
    )
}

/// 当圆锥中心落在单轴亚像素投影中线上且次轴角跨度可忽略时，沿中线只有至多两条恒定角度射线。
#[allow(clippy::too_many_arguments)]
fn build_collinear_conic_1d(
    tile: KurboRect,
    project_along_x: bool,
    seamless_major: bool,
    entries: &[ResolvedEntry],
    repeating: bool,
    cx: f64,
    cy: f64,
    from_deg: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
) -> BuiltGradient {
    let w = tile.width();
    let h = tile.height();
    let from_deg = from_deg.rem_euclid(360.0);
    let u_center = if project_along_x {
        (cx - tile.x0) / w
    } else {
        (cy - tile.y0) / h
    };

    let eval_ray = |dir_x: f64, dir_y: f64| -> DynamicColor {
        let t_ray = (dir_x.atan2(-dir_y).to_degrees() - from_deg).rem_euclid(360.0) / 360.0;
        let at_seam = t_ray <= 1e-7 || t_ray >= 1.0 - 1e-7;
        let t_below = if at_seam { 1.0 } else { t_ray };
        let t_above = if at_seam { 0.0 } else { t_ray };
        let c_below = eval_wrapped_entries_at(entries, repeating, t_below, cs, hue, false);
        let c_above = eval_wrapped_entries_at(entries, repeating, t_above, cs, hue, true);
        if c_below == c_above {
            return c_above;
        }
        let (w_below, w_above) = if project_along_x {
            let frac_top = ((cy - tile.y0) / h).clamp(0.0, 1.0);
            if dir_x > 0.0 {
                (frac_top, 1.0 - frac_top)
            } else {
                (1.0 - frac_top, frac_top)
            }
        } else {
            let frac_left = ((cx - tile.x0) / w).clamp(0.0, 1.0);
            if dir_y < 0.0 {
                (frac_left, 1.0 - frac_left)
            } else {
                (1.0 - frac_left, frac_left)
            }
        };
        if w_below <= 1e-6 {
            c_above
        } else if w_above <= 1e-6 {
            c_below
        } else {
            blend_premul_srgb(c_below, w_below, c_above, w_above)
        }
    };

    let (dir_neg, dir_pos) = if project_along_x {
        ((-1.0, 0.0), (1.0, 0.0))
    } else {
        ((0.0, -1.0), (0.0, 1.0))
    };
    if u_center <= 0.0 {
        return BuiltGradient::Solid(eval_ray(dir_pos.0, dir_pos.1).to_alpha_color::<Srgb>());
    }
    if u_center >= 1.0 {
        return BuiltGradient::Solid(eval_ray(dir_neg.0, dir_neg.1).to_alpha_color::<Srgb>());
    }
    let c_left = eval_ray(dir_neg.0, dir_neg.1);
    let c_right = eval_ray(dir_pos.0, dir_pos.1);
    if c_left == c_right {
        return BuiltGradient::Solid(c_left.to_alpha_color::<Srgb>());
    }
    let (major_len, major_scale) = if project_along_x {
        (w, paint_scale.perp_scale_x())
    } else {
        (h, paint_scale.perp_scale_y())
    };
    let u_c = u_center as f32;
    let rep_stops = vec![
        ColorStop {
            offset: 0.0,
            color: c_left,
        },
        ColorStop {
            offset: u_c,
            color: c_left,
        },
        ColorStop {
            offset: u_c,
            color: c_right,
        },
        ColorStop {
            offset: 1.0,
            color: c_right,
        },
    ];
    let rep_lut_safe = seamless_major
        && (1.0 / 2048.0..=1.0 - 1.0 / 2048.0).contains(&u_center)
        && is_linear_stops_lut_safe(
            &ColorStops::from(rep_stops.as_slice()),
            cs,
            major_len * major_scale,
        );
    // 非无缝主轴、贴边圆心或大瓦片硬切超出单 LUT 精度时，将 `Extend::Pad` 对称硬切夹紧在 `<= 2px` 物理宽内，
    // 确保跃变严格落在 `offset = 0.5`（纹素宽 <= 0.0005px），单次绘制即可零偏移还原任意尺寸瓦片。
    if !rep_lut_safe {
        let (major0, major1, c_major, axis) = if project_along_x {
            (tile.x0, tile.x1, cx, LinearAxis::Horizontal)
        } else {
            (tile.y0, tile.y1, cy, LinearAxis::Vertical)
        };
        let half = (c_major - major0)
            .min(major1 - c_major)
            .min(1.0 / major_scale.max(1e-9));
        let (p0, p1) = if project_along_x {
            (
                KurboPoint::new(c_major - half, 0.0),
                KurboPoint::new(c_major + half, 0.0),
            )
        } else {
            (
                KurboPoint::new(0.0, c_major - half),
                KurboPoint::new(0.0, c_major + half),
            )
        };
        let stops = ColorStops::from(
            [
                ColorStop {
                    offset: 0.0,
                    color: c_left,
                },
                ColorStop {
                    offset: 0.5,
                    color: c_left,
                },
                ColorStop {
                    offset: 0.5,
                    color: c_right,
                },
                ColorStop {
                    offset: 1.0,
                    color: c_right,
                },
            ]
            .as_slice(),
        );
        let (gradient, paint_transform) =
            make_rescaled_linear(p0, p1, stops, Extend::Pad, cs, HueDirection::Shorter);
        return BuiltGradient::Gradient {
            gradient: Box::new(gradient),
            paint_transform,
            linear_fast: Some(LinearFastPath {
                axis,
                tile_repeat_gradient: None,
            }),
            avg_color: None,
        };
    }
    make_1d_projected_gradient(
        tile,
        project_along_x,
        seamless_major,
        rep_stops,
        cs,
        paint_scale,
    )
}

/// 圆锥渐变在单轴无缝亚像素重复时的 1D 投影（含次轴面积均值、精确最大局部周期与局部 sub-Nyquist 折叠区）。
#[allow(clippy::too_many_arguments)]
pub(super) fn project_conic_1d(
    tile: KurboRect,
    project_along_x: bool,
    seamless_major: bool,
    entries: &[ResolvedEntry],
    repeating: bool,
    cx: f64,
    cy: f64,
    from_deg: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
) -> BuiltGradient {
    let w = tile.width();
    let h = tile.height();
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    let from_deg = from_deg.rem_euclid(360.0);

    let (p0, p1, major0, major_len, c_major, minor0, minor_len, c_minor, major_scale) =
        if project_along_x {
            let y_mid = tile.y0 + h * 0.5;
            (
                (tile.x0, y_mid),
                (tile.x1, y_mid),
                tile.x0,
                w,
                cx,
                tile.y0,
                h,
                cy,
                paint_scale.perp_scale_x(),
            )
        } else {
            let x_mid = tile.x0 + w * 0.5;
            (
                (x_mid, tile.y0),
                (x_mid, tile.y1),
                tile.y0,
                h,
                cy,
                tile.x0,
                w,
                cx,
                paint_scale.perp_scale_y(),
            )
        };
    let u_foot = (c_major - major0) / major_len;
    let h_off = (minor0 + minor_len * 0.5 - c_minor).abs();

    // 远离 `< 1px` 奇点的最坏次轴角跨度 `dt_minor_eff`，在共线判断前先识别次轴变化显著的情形（如 `scale(1, 0.001)`）。
    let d0 = minor0 - c_minor;
    let d1 = minor0 + minor_len - c_minor;
    let dx_a = major0 - c_major;
    let dx_b = major0 + major_len - c_major;
    let dx_hi = dx_a.abs().max(dx_b.abs());
    let dx_min = if (0.0..=1.0).contains(&u_foot) {
        0.0
    } else {
        dx_a.abs().min(dx_b.abs())
    };
    let one_px_log = if major_scale > 0.0 && major_scale.is_finite() {
        1.0 / major_scale
    } else {
        0.0
    };
    let dx_lo = dx_min.max(one_px_log.min(dx_hi));
    let dx_star = if d0 * d1 <= 0.0 {
        dx_lo
    } else {
        (d0 * d1).sqrt().clamp(dx_lo, dx_hi)
    };
    let dt_minor_eff = (dx_star * minor_len)
        .atan2(dx_star * dx_star + d0 * d1)
        .abs()
        / (2.0 * PI);
    let span_ref = if repeating { span } else { 1.0 };
    let minor_significant = dt_minor_eff >= 0.15 * span_ref;

    if minor_significant {
        if repeating && span > 0.0 && span.is_finite() {
            let max_r_phys = paint_scale.conic_max_radius_phys(tile, cx, cy);
            let max_arc_period_phys = max_r_phys * 2.0 * PI * span;
            if !max_arc_period_phys.is_finite() || max_arc_period_phys < SUBPIXEL_REPEAT_THRESHOLD {
                return BuiltGradient::Solid(average_conic_tile_2d(
                    entries, true, tile, cx, cy, from_deg, cs, hue,
                ));
            }
        }
        let mut seed_knots = Vec::new();
        if u_foot > 1e-7 && u_foot < 1.0 - 1e-7 {
            seed_knots.push(u_foot);
        }
        let log_scale = h_off.max(minor_len * 0.5).max(one_px_log);
        if log_scale > 0.0 && log_scale < major_len * 0.5 {
            for mult in [0.25_f64, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0] {
                let du = (log_scale * mult) / major_len;
                if u_foot - du > 1e-7 && u_foot - du < 1.0 - 1e-7 {
                    seed_knots.push(u_foot - du);
                }
                if u_foot + du > 1e-7 && u_foot + du < 1.0 - 1e-7 {
                    seed_knots.push(u_foot + du);
                }
            }
        }
        // 在次轴展宽小于半周期且主轴局部可分辨的区域注入中线断点种子，兼顾锐利外环与平滑中心。
        if h_off > 1e-9 * major_len {
            let mut push_ray_seed = |t_val: f64| {
                if seed_knots.len() >= 192 {
                    return;
                }
                let theta = (from_deg + t_val * 360.0).to_radians();
                let dir_x = theta.sin();
                let dir_y = -theta.cos();
                let u = if project_along_x {
                    let y_mid = tile.y0 + h * 0.5;
                    if dir_y.abs() <= 1e-9 {
                        return;
                    }
                    let s = (y_mid - cy) / dir_y;
                    if s <= 0.0 {
                        return;
                    }
                    (cx + s * dir_x - tile.x0) / w
                } else {
                    let x_mid = tile.x0 + w * 0.5;
                    if dir_x.abs() <= 1e-9 {
                        return;
                    }
                    let s = (x_mid - cx) / dir_x;
                    if s <= 0.0 {
                        return;
                    }
                    (cy + s * dir_y - tile.y0) / h
                };
                if !u.is_finite() || u <= 1e-7 || u >= 1.0 - 1e-7 {
                    return;
                }
                let x_off = (major0 + u * major_len - c_major).abs();
                let local_dt_minor =
                    (x_off * minor_len).atan2(x_off * x_off + d0 * d1).abs() / (2.0 * PI);
                let local_lambda = if repeating {
                    span * 2.0 * PI * major_scale * (x_off * x_off + h_off * h_off) / h_off
                } else {
                    f64::INFINITY
                };
                if local_dt_minor < 0.5 * span_ref && local_lambda >= SUBPIXEL_REPEAT_THRESHOLD {
                    seed_knots.push(u);
                }
            };
            if !repeating {
                for e in entries {
                    if (0.0..=1.0).contains(&e.pos) {
                        push_ray_seed(e.pos);
                    }
                }
            } else if span > 0.0 && span.is_finite() {
                let pts = unique_period_positions(entries, first_t, last_t);
                // 从主轴外侧两端的角度出发向内枚举至多 ±32 个周期，确保即使整圆上万周期仍能完整锚定外侧可分辨条纹。
                let t_edge_0 = ((p0.0 - cx).atan2(-(p0.1 - cy)).to_degrees() - from_deg)
                    .rem_euclid(360.0)
                    / 360.0;
                let t_edge_1 = ((p1.0 - cx).atan2(-(p1.1 - cy)).to_degrees() - from_deg)
                    .rem_euclid(360.0)
                    / 360.0;
                let k_min_all = ((0.0 - last_t) / span).ceil() as i64;
                let k_max_all = ((1.0 - first_t) / span).floor() as i64;
                for t_edge in [t_edge_0, t_edge_1] {
                    let k_center = ((t_edge - first_t) / span).floor() as i64;
                    let k_lo = k_center.saturating_sub(32).max(k_min_all);
                    let k_hi = k_center.saturating_add(32).min(k_max_all);
                    for k in k_lo..=k_hi {
                        let sh = (k as f64) * span;
                        for &pt in &pts {
                            let tv = pt + sh;
                            if (0.0..=1.0).contains(&tv) {
                                push_ray_seed(tv);
                            }
                        }
                    }
                }
            }
        }

        let eval_foot_side = |side: i8| -> AlphaColor<Srgb> {
            // `u == u_foot` 且次轴穿过圆心时，精确取左右/上下单侧极限的双射线加权混合（保留 0°/360° 接缝硬切）。
            let (t_neg_ray, t_pos_ray, neg_above, pos_above) = if project_along_x {
                let t_up = (0.0 - from_deg).rem_euclid(360.0) / 360.0;
                let t_dn = (180.0 - from_deg).rem_euclid(360.0) / 360.0;
                (t_up, t_dn, side >= 0, side < 0)
            } else {
                let t_left = (270.0 - from_deg).rem_euclid(360.0) / 360.0;
                let t_right = (90.0 - from_deg).rem_euclid(360.0) / 360.0;
                (t_left, t_right, side < 0, side >= 0)
            };
            let eval_limit = |t_ray: f64, above: bool| {
                let at_seam = t_ray <= 1e-7 || t_ray >= 1.0 - 1e-7;
                let tv = if at_seam {
                    if above { 0.0 } else { 1.0 }
                } else {
                    t_ray
                };
                eval_wrapped_entries_at(entries, repeating, tv, cs, hue, above)
            };
            let w_neg = ((c_minor - minor0) / minor_len).clamp(0.0, 1.0);
            let w_pos = 1.0 - w_neg;
            let c_neg = eval_limit(t_neg_ray, neg_above);
            let c_pos = eval_limit(t_pos_ray, pos_above);
            if w_neg <= 1e-6 {
                c_pos.to_alpha_color::<Srgb>()
            } else if w_pos <= 1e-6 {
                c_neg.to_alpha_color::<Srgb>()
            } else {
                blend_premul_srgb(c_neg, w_neg, c_pos, w_pos).to_alpha_color::<Srgb>()
            }
        };

        let disc_u = (u_foot > 1e-7 && u_foot < 1.0 - 1e-7).then_some(u_foot);
        return build_minor_averaged_1d_gradient(
            tile,
            project_along_x,
            seamless_major,
            paint_scale,
            &seed_knots,
            128,
            disc_u,
            |u, side| {
                let coord = major0 + u * major_len;
                let off = coord - c_major;
                if off.abs() <= 1e-9 * minor_len || (side != 0 && (u - u_foot).abs() <= 1e-7) {
                    return eval_foot_side(if side != 0 {
                        side
                    } else if u <= 1e-7 {
                        1
                    } else if u >= 1.0 - 1e-7 {
                        -1
                    } else if off >= 0.0 {
                        1
                    } else {
                        -1
                    });
                }
                let (sp0, sp1) = if project_along_x {
                    ((coord, tile.y0), (coord, tile.y1))
                } else {
                    ((tile.x0, coord), (tile.x1, coord))
                };
                average_conic_segment_1d(entries, repeating, sp0, sp1, cx, cy, from_deg, cs, hue)
            },
        );
    }

    // 尺度无关共线判定：`cross = h_off * major_len <= 1e-9 * major_len^2`。
    let dx0 = p0.0 - cx;
    let dy0 = p0.1 - cy;
    let dx1 = p1.0 - cx;
    let dy1 = p1.1 - cy;
    let cross = dx0 * dy1 - dy0 * dx1;
    if cross.abs() <= 1e-9 * major_len * major_len {
        return build_collinear_conic_1d(
            tile,
            project_along_x,
            seamless_major,
            entries,
            repeating,
            cx,
            cy,
            from_deg,
            cs,
            hue,
            paint_scale,
        );
    }

    let eval_t_at_u = |u: f64| {
        let (x, y) = if project_along_x {
            (tile.x0 + u * w, tile.y0 + h * 0.5)
        } else {
            (tile.x0 + w * 0.5, tile.y0 + u * h)
        };
        ((x - cx).atan2(-(y - cy)).to_degrees() - from_deg).rem_euclid(360.0) / 360.0
    };
    let dot = dx0 * dx1 + dy0 * dy1;
    let dt_turn = cross.atan2(dot) / (2.0 * PI);
    let periods_on_major = if repeating && span > 0.0 && span.is_finite() {
        dt_turn.abs() / span
    } else {
        1.0
    };

    // 精确最大局部物理周期判定（替代失真的调和平均周期）+ 精确局部 sub-Nyquist 折叠区。
    let mut collapsed_zones: Vec<(f64, f64, DynamicColor)> = Vec::new();
    let mut resolvable_intervals: Vec<(f64, f64)> = vec![(1e-7, 1.0 - 1e-7)];
    if repeating && span > 0.0 && span.is_finite() {
        let max_local_period_phys =
            span * 2.0 * PI * major_scale * (dx_hi * dx_hi + h_off * h_off) / h_off;
        if dt_turn.abs() > span
            && (!max_local_period_phys.is_finite()
                || max_local_period_phys < SUBPIXEL_REPEAT_THRESHOLD)
        {
            return BuiltGradient::Solid(average_conic_line_1d(
                entries,
                true,
                tile,
                project_along_x,
                cx,
                cy,
                from_deg,
                cs,
                hue,
            ));
        }
        let x_nyq_sq =
            (SUBPIXEL_REPEAT_THRESHOLD * h_off) / (2.0 * PI * span * major_scale) - h_off * h_off;
        if x_nyq_sq > 0.0 && x_nyq_sq.is_finite() {
            let x_nyq = x_nyq_sq.sqrt();
            let u_z0 = ((c_major - x_nyq - major0) / major_len).clamp(0.0, 1.0);
            let u_z1 = ((c_major + x_nyq - major0) / major_len).clamp(0.0, 1.0);
            if u_z1 > u_z0 + 1e-6 {
                let (zp0, zp1) = if project_along_x {
                    let y_mid = tile.y0 + h * 0.5;
                    ((tile.x0 + u_z0 * w, y_mid), (tile.x0 + u_z1 * w, y_mid))
                } else {
                    let x_mid = tile.x0 + w * 0.5;
                    ((x_mid, tile.y0 + u_z0 * h), (x_mid, tile.y0 + u_z1 * h))
                };
                let z_avg =
                    average_conic_segment_1d(entries, true, zp0, zp1, cx, cy, from_deg, cs, hue);
                collapsed_zones.push((u_z0, u_z1, DynamicColor::from_alpha_color(z_avg)));
                resolvable_intervals.clear();
                if u_z0 > 1e-7 + 1e-7 {
                    resolvable_intervals.push((1e-7, u_z0));
                }
                if u_z1 < 1.0 - 2e-7 {
                    resolvable_intervals.push((u_z1, 1.0 - 1e-7));
                }
            }
        }
    }

    let in_collapsed = |u: f64| {
        collapsed_zones
            .iter()
            .any(|&(z0, z1, _)| u > z0 + 1e-7 && u < z1 - 1e-7)
    };
    let mut extra_knots = Vec::new();
    let mut exact_overflow = false;
    let mut candidates = 0usize;
    if u_foot > 1e-7 && u_foot < 1.0 - 1e-7 && !in_collapsed(u_foot) {
        extra_knots.push(u_foot);
    }
    if h_off > 1e-9 * major_len && h_off < major_len * 0.25 {
        for mult in [0.5_f64, 1.0, 2.0, 4.0, 8.0, 16.0] {
            let du = (h_off * mult) / major_len;
            for cand in [u_foot - du, u_foot + du] {
                if cand > 1e-7 && cand < 1.0 - 1e-7 && !in_collapsed(cand) {
                    extra_knots.push(cand);
                }
            }
        }
    }

    let mut push_angle_knot = |t_val: f64| -> bool {
        candidates += 1;
        if candidates > MAX_NONLINEAR_KNOT_CANDIDATES {
            return false;
        }
        let theta = (from_deg + t_val * 360.0).to_radians();
        let dir_x = theta.sin();
        let dir_y = -theta.cos();
        let u = if project_along_x {
            let y_mid = tile.y0 + h * 0.5;
            if dir_y.abs() <= 1e-9 {
                return true;
            }
            let s = (y_mid - cy) / dir_y;
            if s <= 0.0 {
                return true;
            }
            (cx + s * dir_x - tile.x0) / w
        } else {
            let x_mid = tile.x0 + w * 0.5;
            if dir_x.abs() <= 1e-9 {
                return true;
            }
            let s = (x_mid - cx) / dir_x;
            if s <= 0.0 {
                return true;
            }
            (cy + s * dir_y - tile.y0) / h
        };
        if u.is_finite() && u > 1e-7 && u < 1.0 - 1e-7 && !in_collapsed(u) {
            if extra_knots.len() >= MAX_NONLINEAR_PROJ_KNOTS {
                return false;
            }
            extra_knots.push(u);
        }
        true
    };

    'conic_intervals: for &(ua, ub) in &resolvable_intervals {
        let (pin0, pin1) = if project_along_x {
            let y_mid = tile.y0 + h * 0.5;
            ((tile.x0 + ua * w, y_mid), (tile.x0 + ub * w, y_mid))
        } else {
            let x_mid = tile.x0 + w * 0.5;
            ((x_mid, tile.y0 + ua * h), (x_mid, tile.y0 + ub * h))
        };
        let idx0 = pin0.0 - cx;
        let idy0 = pin0.1 - cy;
        let idx1 = pin1.0 - cx;
        let idy1 = pin1.1 - cy;
        let dt_turn_in = (idx0 * idy1 - idy0 * idx1).atan2(idx0 * idx1 + idy0 * idy1) / (2.0 * PI);
        let t_in_0 = eval_t_at_u(ua);
        let t_in_end = t_in_0 + dt_turn_in;
        let lo_u = t_in_0.min(t_in_end);
        let hi_u = t_in_0.max(t_in_end);
        let mut intervals_inner: Vec<(f64, f64)> = Vec::with_capacity(2);
        let crosses_seam = lo_u < 0.0 || hi_u > 1.0;
        if lo_u < 0.0 {
            if hi_u > 1e-9 {
                intervals_inner.push((0.0, hi_u));
            }
            if lo_u + 1.0 < 1.0 - 1e-9 {
                intervals_inner.push((lo_u + 1.0, 1.0));
            }
        } else if hi_u > 1.0 {
            if lo_u < 1.0 - 1e-9 {
                intervals_inner.push((lo_u, 1.0));
            }
            if hi_u - 1.0 > 1e-9 {
                intervals_inner.push((0.0, hi_u - 1.0));
            }
        } else if hi_u > lo_u + 1e-12 {
            intervals_inner.push((lo_u, hi_u));
        }

        if crosses_seam && !push_angle_knot(0.0) {
            exact_overflow = true;
            break 'conic_intervals;
        }
        if !repeating {
            for e in entries {
                if let Some(ha) = e.hint_before
                    && (0.0..=1.0).contains(&ha)
                    && !push_angle_knot(ha)
                {
                    exact_overflow = true;
                    break 'conic_intervals;
                }
                if (0.0..=1.0).contains(&e.pos) && !push_angle_knot(e.pos) {
                    exact_overflow = true;
                    break 'conic_intervals;
                }
            }
        } else if span > 0.0 && span.is_finite() {
            let period_pts = unique_period_positions(entries, first_t, last_t);
            for &(iv_a, iv_b) in &intervals_inner {
                let k_lo_f = ((iv_a - last_t) / span).ceil();
                let k_hi_f = ((iv_b - first_t) / span).floor();
                let interior_periods = (k_hi_f - k_lo_f - 1.0).max(0.0);
                if !k_lo_f.is_finite()
                    || !k_hi_f.is_finite()
                    || k_lo_f.abs() >= 1e15
                    || k_hi_f.abs() >= 1e15
                    || interior_periods * (period_pts.len() as f64)
                        > MAX_NONLINEAR_PROJ_KNOTS as f64
                {
                    exact_overflow = true;
                    break 'conic_intervals;
                }
                if k_hi_f < k_lo_f {
                    continue;
                }
                let k_lo = k_lo_f as i64;
                let k_hi = k_hi_f as i64;
                let count = k_hi.saturating_sub(k_lo).saturating_add(1).max(0) as usize;
                for step in 0..count {
                    let shift = ((k_lo + step as i64) as f64) * span;
                    for &pt in &period_pts {
                        let t_shifted = pt + shift;
                        if (iv_a..=iv_b).contains(&t_shifted) && !push_angle_knot(t_shifted) {
                            exact_overflow = true;
                            break 'conic_intervals;
                        }
                    }
                }
            }
        }
    }

    let Some((stops, out_cs)) = project_nonlinear_stops_1d(
        entries,
        repeating,
        cs,
        hue,
        &extra_knots,
        exact_overflow,
        true,
        periods_on_major,
        &collapsed_zones,
        &eval_t_at_u,
    ) else {
        return BuiltGradient::Solid(average_conic_line_1d(
            entries,
            repeating,
            tile,
            project_along_x,
            cx,
            cy,
            from_deg,
            cs,
            hue,
        ));
    };
    if stops.len() == 1 {
        return BuiltGradient::Solid(stops[0].color.to_alpha_color::<Srgb>());
    }
    make_1d_projected_gradient(
        tile,
        project_along_x,
        seamless_major,
        stops,
        out_cs,
        paint_scale,
    )
}
