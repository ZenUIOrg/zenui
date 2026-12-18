//! CSS 渐变几何构建与单轴亚像素精确 1D 投影。
//!
//! 消费 [`super::gradient_stops`] 提供的宽色域无损色标物化与几何感知均色积分：
//! - 线性、径向、圆锥及其 `repeating-*` 渐变统一经无损 `(cs, HueDirection::Shorter)` 路径物化；
//! - 单轴亚像素无缝平铺时，斜向线性渐变解析投影为精确 1D 线性渐变（零重采样、保留硬切换与宽色域），
//!   径向/圆锥渐变按精确可见参数域、精确优先节点合并、共线射线快路径与区间自适应细分构造无损 1D 渐变；
//! - 双轴亚像素无缝平铺与超 Nyquist 上限的回退均色严格按真实二维/一维可见参数域积分。

use std::f64::consts::PI;

use vello_gpu::color::{AlphaColor, ColorSpaceTag, DynamicColor, HueDirection, Srgb};
use vello_gpu::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use vello_gpu::peniko::{
    ColorStop, ColorStops, Extend, Gradient, GradientKind, RadialGradientPosition,
    SweepGradientPosition,
};
use zenui_style::cascade::{
    BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer, GradientColorInterpolation,
    GradientStopItem, LinearGradientDirection, RadialExtent, RadialShape, RadialSize,
};

use super::gradient_stops::{
    ResolvedEntry, average_1d_interval, average_2d_grid, blend_premul_srgb, eval_hint_progress,
    eval_wrapped_entries_at, is_polar_color_space, map_color_space, map_hue_direction,
    materialize_stops_for_range, resolve_author_entries, to_dynamic_color,
};

/// 亚像素单轴投影阈值（像素）：低于该阈值的无缝重复轴已超过物理像素分辨极限。
pub(super) const SUBPIXEL_REPEAT_THRESHOLD: f64 = 0.5;
const MAX_NONLINEAR_PROJ_CYCLES: usize = 64;
const MAX_NONLINEAR_PROJ_KNOTS: usize = 512;
const MAX_NONLINEAR_PROJ_STOPS: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LinearAxis {
    /// 沿 X 变化、沿 Y 恒定（如 `90deg` / `270deg` / `to right` / `to left`）。
    Horizontal,
    /// 沿 Y 变化、沿 X 恒定（如 `0deg` / `180deg` / `to top` / `to bottom`）。
    Vertical,
}

pub(super) struct LinearFastPath {
    pub(super) axis: LinearAxis,
    /// 非重复轴对齐线性渐变（或单轴亚像素投影渐变）将 `[0, 1]` 裁剪规范化后的 `Extend::Repeat` 渐变，
    /// 用于单次绘制整条重复轴。
    pub(super) tile_repeat_gradient: Option<Box<Gradient>>,
}

pub(super) enum BuiltGradient {
    Solid(AlphaColor<Srgb>),
    Gradient {
        gradient: Box<Gradient>,
        paint_transform: Affine,
        linear_fast: Option<LinearFastPath>,
        avg_color: AlphaColor<Srgb>,
    },
}

pub(super) fn build_gradient_paint(
    image: &BackgroundImageLayer,
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    opacity: f32,
) -> Option<BuiltGradient> {
    match image {
        BackgroundImageLayer::None => None,
        BackgroundImageLayer::LinearGradient {
            repeating,
            direction,
            interpolation,
            stops,
        } => build_linear(
            *repeating,
            *direction,
            *interpolation,
            stops,
            tile,
            repeat,
            opacity,
        ),
        BackgroundImageLayer::RadialGradient {
            repeating,
            shape,
            size,
            center,
            interpolation,
            stops,
        } => build_radial(
            *repeating,
            *shape,
            *size,
            *center,
            *interpolation,
            stops,
            tile,
            repeat,
            opacity,
        ),
        BackgroundImageLayer::ConicGradient {
            repeating,
            from_angle,
            center,
            interpolation,
            stops,
        } => build_conic(
            *repeating,
            *from_angle,
            *center,
            *interpolation,
            stops,
            tile,
            repeat,
            opacity,
        ),
    }
}

/// 判断是否属于恰好单轴无缝亚像素重复（`< 0.5px`）而另一轴正常（`>= 0.5px`），
/// 返回 `Some((project_along_x, seamless_major))`。
fn single_axis_subpixel_mode(
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
) -> Option<(bool, bool)> {
    let seamless_x = matches!(
        repeat.x,
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
    );
    let seamless_y = matches!(
        repeat.y,
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
    );
    let w = tile.width();
    let h = tile.height();
    if seamless_y && h < SUBPIXEL_REPEAT_THRESHOLD && w >= SUBPIXEL_REPEAT_THRESHOLD {
        Some((true, seamless_x))
    } else if seamless_x && w < SUBPIXEL_REPEAT_THRESHOLD && h >= SUBPIXEL_REPEAT_THRESHOLD {
        Some((false, seamless_y))
    } else {
        None
    }
}

/// 斜向线性渐变在单轴无缝亚像素重复时的精确解析 1D 投影（沿中线解析映射端点，零重采样、
/// 完整保留任意硬切换色标、高频重复周期与宽色域插值空间）。
#[allow(clippy::too_many_arguments)]
fn project_diagonal_linear_exact(
    tile: KurboRect,
    project_along_x: bool,
    entries: &[ResolvedEntry],
    repeating: bool,
    dx: f64,
    dy: f64,
    axis_len: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> BuiltGradient {
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let cx = (tile.x0 + tile.x1) * 0.5;
    let cy = (tile.y0 + tile.y1) * 0.5;
    let (center_major, major0, major1, s, axis) = if project_along_x {
        (cx, tile.x0, tile.x1, dx / axis_len, LinearAxis::Horizontal)
    } else {
        (cy, tile.y0, tile.y1, dy / axis_len, LinearAxis::Vertical)
    };
    let pos_at = |t: f64| center_major + (t - 0.5) / s;
    let pt_for = |coord: f64| {
        if project_along_x {
            KurboPoint::new(coord, 0.0)
        } else {
            KurboPoint::new(0.0, coord)
        }
    };
    let t_at_0 = 0.5 + (major0 - center_major) * s;
    let t_at_1 = 0.5 + (major1 - center_major) * s;
    let (t_lo, t_hi, rep_p0, rep_p1) = if t_at_0 <= t_at_1 {
        (t_at_0, t_at_1, pt_for(major0), pt_for(major1))
    } else {
        (t_at_1, t_at_0, pt_for(major1), pt_for(major0))
    };

    if repeating {
        // 若沿主轴本身的重复周期也低于物理像素分辨极限，则按可见参数域求均色。
        let period_px = (pos_at(last_t) - pos_at(first_t)).abs();
        if period_px < SUBPIXEL_REPEAT_THRESHOLD {
            return BuiltGradient::Solid(average_1d_interval(entries, true, t_lo, t_hi, cs, hue));
        }
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(entries, first_t, last_t, cs, hue, false, false);
        let mut gradient =
            Gradient::new_linear(pt_for(pos_at(first_t)), pt_for(pos_at(last_t))).with_stops(stops);
        gradient.extend = Extend::Repeat;
        gradient.interpolation_cs = g_cs;
        gradient.hue_direction = g_hue;
        return BuiltGradient::Gradient {
            gradient: Box::new(gradient),
            paint_transform: Affine::IDENTITY,
            linear_fast: Some(LinearFastPath {
                axis,
                tile_repeat_gradient: None,
            }),
            avg_color: AlphaColor::<Srgb>::TRANSPARENT,
        };
    }

    let lo = first_t.min(0.0);
    let hi = last_t.max(1.0);
    let (norm_stops, g_cs, g_hue) =
        materialize_stops_for_range(entries, lo, hi, cs, hue, true, true);
    let mut gradient =
        Gradient::new_linear(pt_for(pos_at(lo)), pt_for(pos_at(hi))).with_stops(norm_stops);
    gradient.extend = Extend::Pad;
    gradient.interpolation_cs = g_cs;
    gradient.hue_direction = g_hue;

    let (rep_stops, r_cs, r_hue) =
        materialize_stops_for_range(entries, t_lo, t_hi, cs, hue, false, false);
    let mut rep = Gradient::new_linear(rep_p0, rep_p1).with_stops(rep_stops);
    rep.extend = Extend::Repeat;
    rep.interpolation_cs = r_cs;
    rep.hue_direction = r_hue;

    BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform: Affine::IDENTITY,
        linear_fast: Some(LinearFastPath {
            axis,
            tile_repeat_gradient: Some(Box::new(rep)),
        }),
        avg_color: AlphaColor::<Srgb>::TRANSPARENT,
    }
}

/// 解析区间端点的真实参数极限：若 `t_raw` 相对区间内侧 `t_in` 跨接缝/奇点跳变，则返回 `t_in` 同侧极限。
fn resolve_interval_limit(t_raw: f64, t_in: f64) -> f64 {
    if (t_raw - t_in).abs() <= 1e-3 {
        return t_raw;
    }
    if t_in > 0.5 && t_raw < 0.5 && (1.0 - t_in) < 0.1 {
        1.0
    } else if t_in < 0.5 && t_raw > 0.5 && t_in < 0.1 {
        0.0
    } else {
        t_in
    }
}

/// 在已按所有不连续点切分完毕的平滑区间 `(u_a, u_b)` 上发出无损 `ColorStop` 序列：
/// - 始终使用 `cs + HueDirection::Shorter`（兼容 `t(u)` 递减、极坐标 `longer/increasing/decreasing`
///   与宽色域 `DynamicColor`，无 sRGB 烘焙裁切）；
/// - 若该区间落于单个作者色标段且跨极坐标大色相弧或含过渡提示，递归二分至步长 `<= 45°` 且提示误差 `< 0.03`。
#[allow(clippy::too_many_arguments)]
fn emit_smooth_interval(
    stops: &mut Vec<ColorStop>,
    entries: &[ResolvedEntry],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    u_a: f64,
    u_b: f64,
    t_a: f64,
    t_b: f64,
    t_mid: f64,
    prefer_right_a: bool,
    prefer_right_b: bool,
    eval_t_at_u: &impl Fn(f64) -> f64,
) {
    let push_stop = |stops: &mut Vec<ColorStop>, u: f64, c: DynamicColor| {
        let offset = u.clamp(0.0, 1.0) as f32;
        if stops
            .last()
            .is_some_and(|prev| prev.offset == offset && prev.color == c)
        {
            return;
        }
        stops.push(ColorStop { offset, color: c });
    };

    let c_a = eval_wrapped_entries_at(entries, repeating, t_a, cs, hue, prefer_right_a);
    let c_b = eval_wrapped_entries_at(entries, repeating, t_b, cs, hue, prefer_right_b);

    // 定位包含 `t_mid` 的单个作者段，检查是否需要为极坐标色相弧或非线性过渡提示做细分。
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span_all = last_t - first_t;
    let wrap_t = |t: f64| -> f64 {
        if repeating && span_all > 1e-6 {
            first_t + (t - first_t).rem_euclid(span_all)
        } else {
            t
        }
    };
    let t_mid_w = wrap_t(t_mid);
    let active_seg = entries.windows(2).find(|w| {
        let s = w[1].pos - w[0].pos;
        s > 1e-9 && t_mid_w >= w[0].pos - 1e-9 && t_mid_w <= w[1].pos + 1e-9
    });

    let Some(seg) = active_seg else {
        push_stop(stops, u_a, c_a);
        push_stop(stops, u_b, c_b);
        return;
    };
    let e0 = seg[0];
    let e1 = seg[1];
    let seg_span = e1.pos - e0.pos;
    let h_norm = e1
        .hint_before
        .map(|ha| ((ha - e0.pos) / seg_span).clamp(0.0, 1.0));
    let is_degenerate_hint = h_norm.is_some_and(|h| h <= 1e-4 || h >= 1.0 - 1e-4);
    let has_non_mid_hint = h_norm.is_some_and(|h| (h - 0.5).abs() > 1e-3);
    let needs_subdiv = !is_degenerate_hint && (is_polar_color_space(cs) || has_non_mid_hint);
    if !needs_subdiv {
        push_stop(stops, u_a, c_a);
        push_stop(stops, u_b, c_b);
        return;
    }

    let interp = e0.color.interpolate(e1.color, cs, hue);
    let seg_u = |t_val: f64, prefer_right: bool| -> f64 {
        let tw = if repeating && span_all > 1e-6 {
            let rem = (t_val - first_t).rem_euclid(span_all);
            if rem <= 1e-7 || (span_all - rem).abs() <= 1e-7 {
                if prefer_right { first_t } else { last_t }
            } else {
                first_t + rem
            }
        } else {
            t_val
        };
        let x = ((tw - e0.pos) / seg_span).clamp(0.0, 1.0);
        eval_hint_progress(x, h_norm)
    };

    #[allow(clippy::too_many_arguments)]
    fn subdivide(
        stops: &mut Vec<ColorStop>,
        interp: &vello_gpu::color::Interpolator,
        u0: f64,
        u1: f64,
        s0: f64,
        s1: f64,
        c0: DynamicColor,
        c1: DynamicColor,
        depth: u8,
        polar: bool,
        has_hint: bool,
        eval_t_at_u: &impl Fn(f64) -> f64,
        seg_u: &impl Fn(f64, bool) -> f64,
    ) {
        let um = 0.5 * (u0 + u1);
        let sm = seg_u(eval_t_at_u(um), true);
        let need_polar = polar && (s1 - s0).abs() > 1.0 / 8.0;
        let need_hint = has_hint && (sm - 0.5 * (s0 + s1)).abs() > 0.03;
        if depth < 4 && stops.len() + 2 < MAX_NONLINEAR_PROJ_STOPS && (need_polar || need_hint) {
            let cm = interp.eval(sm as f32);
            subdivide(
                stops,
                interp,
                u0,
                um,
                s0,
                sm,
                c0,
                cm,
                depth + 1,
                polar,
                has_hint,
                eval_t_at_u,
                seg_u,
            );
            subdivide(
                stops,
                interp,
                um,
                u1,
                sm,
                s1,
                cm,
                c1,
                depth + 1,
                polar,
                has_hint,
                eval_t_at_u,
                seg_u,
            );
        } else {
            let off0 = u0.clamp(0.0, 1.0) as f32;
            if !stops
                .last()
                .is_some_and(|prev| prev.offset == off0 && prev.color == c0)
            {
                stops.push(ColorStop {
                    offset: off0,
                    color: c0,
                });
            }
            let off1 = u1.clamp(0.0, 1.0) as f32;
            if !stops
                .last()
                .is_some_and(|prev| prev.offset == off1 && prev.color == c1)
            {
                stops.push(ColorStop {
                    offset: off1,
                    color: c1,
                });
            }
        }
    }

    let s_a = seg_u(t_a, prefer_right_a);
    let s_b = seg_u(t_b, prefer_right_b);
    let polar = is_polar_color_space(cs);
    subdivide(
        stops,
        &interp,
        u_a,
        u_b,
        s_a,
        s_b,
        interp.eval(s_a as f32),
        interp.eval(s_b as f32),
        0,
        polar,
        has_non_mid_hint,
        eval_t_at_u,
        &seg_u,
    );
}

/// 径向/圆锥渐变在单轴无缝亚像素重复时的精确优先节点保真无损 1D 投影：
/// 1. 精确作者/周期/中心/接缝节点绝对优先保留，永不被均匀采样网格吞并；
/// 2. 逐平滑区间重构并防御恒定 `t` 射线锯齿；
/// 3. 始终保持原色空间 `cs` 与 `HueDirection::Shorter`（无 sRGB 烘焙、无反向极坐标彩虹）。
#[allow(clippy::too_many_arguments)]
fn project_nonlinear_to_1d(
    tile: KurboRect,
    project_along_x: bool,
    seamless_major: bool,
    entries: &[ResolvedEntry],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    fallback_avg: impl FnOnce() -> AlphaColor<Srgb>,
    extra_knots: &[f64],
    periods_on_major: f64,
    eval_t_at_u: impl Fn(f64) -> f64,
) -> BuiltGradient {
    let major_len = if project_along_x {
        tile.width()
    } else {
        tile.height()
    };
    if repeating
        && (periods_on_major > MAX_NONLINEAR_PROJ_CYCLES as f64
            || (periods_on_major > 1e-6
                && major_len / periods_on_major < SUBPIXEL_REPEAT_THRESHOLD))
    {
        return BuiltGradient::Solid(fallback_avg());
    }

    // 1. 优先整理全部精确不连续节点（去重仅发生在精确节点之间，并做有界上限保护）。
    let mut exact: Vec<f64> = extra_knots
        .iter()
        .copied()
        .filter(|&u| u.is_finite() && u > 1e-7 && u < 1.0 - 1e-7)
        .collect();
    exact.sort_by(|a, b| a.total_cmp(b));
    let mut exact_dedup: Vec<f64> = Vec::with_capacity(exact.len().min(MAX_NONLINEAR_PROJ_KNOTS));
    for u in exact {
        if exact_dedup
            .last()
            .is_none_or(|&prev| (u - prev).abs() > 1e-7)
        {
            exact_dedup.push(u);
        }
    }
    if exact_dedup.len() > MAX_NONLINEAR_PROJ_KNOTS {
        if repeating && periods_on_major > 1.0 {
            return BuiltGradient::Solid(fallback_avg());
        }
        let step = (exact_dedup.len() as f64) / (MAX_NONLINEAR_PROJ_KNOTS as f64);
        exact_dedup = (0..MAX_NONLINEAR_PROJ_KNOTS)
            .map(|i| exact_dedup[((i as f64) * step) as usize])
            .collect();
    }

    let mut exact_all = Vec::with_capacity(exact_dedup.len() + 2);
    exact_all.push(0.0);
    exact_all.extend_from_slice(&exact_dedup);
    exact_all.push(1.0);

    // 2. 仅在距离所有精确节点 `> 1e-5` 处补充均匀基础网格，杜绝网格吞并硬切换色标。
    let base_steps = if repeating {
        ((periods_on_major.ceil() as usize).saturating_mul(16)).clamp(32, 256)
    } else {
        32
    };
    let mut knots = exact_all.clone();
    for k in 1..base_steps {
        let u = (k as f64) / (base_steps as f64);
        let pos = exact_all.partition_point(|&e| e < u);
        let near_prev = pos > 0 && (u - exact_all[pos - 1]).abs() <= 1e-5;
        let near_next = pos < exact_all.len() && (exact_all[pos] - u).abs() <= 1e-5;
        if !near_prev && !near_next {
            knots.push(u);
        }
    }
    knots.sort_by(|a, b| a.total_cmp(b));

    // 3. 逐平滑区间 `(u_a, u_b)` 无损重构 `ColorStops`。
    let mut stops: Vec<ColorStop> =
        Vec::with_capacity((knots.len() * 2).min(MAX_NONLINEAR_PROJ_STOPS));
    for win in knots.windows(2) {
        if stops.len() + 2 > MAX_NONLINEAR_PROJ_STOPS {
            break;
        }
        let u_a = win[0];
        let u_b = win[1];
        let du = u_b - u_a;
        if du <= 1e-9 {
            continue;
        }
        let eps_in = (du * 1e-3).min(1e-7);
        let t_a_in = eval_t_at_u(u_a + eps_in);
        let t_mid = eval_t_at_u(0.5 * (u_a + u_b));
        let t_b_in = eval_t_at_u(u_b - eps_in);
        let t_a = resolve_interval_limit(eval_t_at_u(u_a), t_a_in);
        let t_b = resolve_interval_limit(eval_t_at_u(u_b), t_b_in);

        let dt = t_b_in - t_a_in;
        if dt.abs() <= 1e-12 {
            // 恒定 `t` 射线：统一取单侧极限色，绝不交替发出相反硬切换造成锯齿条纹。
            let c = eval_wrapped_entries_at(entries, repeating, t_mid, cs, hue, true);
            for u in [u_a, u_b] {
                let offset = u.clamp(0.0, 1.0) as f32;
                if !stops
                    .last()
                    .is_some_and(|prev| prev.offset == offset && prev.color == c)
                {
                    stops.push(ColorStop { offset, color: c });
                }
            }
            continue;
        }

        let increasing = dt > 0.0;
        emit_smooth_interval(
            &mut stops,
            entries,
            repeating,
            cs,
            hue,
            u_a,
            u_b,
            t_a,
            t_b,
            t_mid,
            increasing,
            !increasing,
            &eval_t_at_u,
        );
    }

    if stops.is_empty() {
        return BuiltGradient::Solid(fallback_avg());
    }
    if stops.len() == 1 {
        return BuiltGradient::Solid(stops[0].color.to_alpha_color::<Srgb>());
    }
    make_1d_projected_gradient(tile, project_along_x, seamless_major, stops, cs)
}

fn make_1d_projected_gradient(
    tile: KurboRect,
    project_along_x: bool,
    seamless_major: bool,
    stops: Vec<ColorStop>,
    cs: ColorSpaceTag,
) -> BuiltGradient {
    let (p0, p1, axis) = if project_along_x {
        (
            KurboPoint::new(tile.x0, 0.0),
            KurboPoint::new(tile.x1, 0.0),
            LinearAxis::Horizontal,
        )
    } else {
        (
            KurboPoint::new(0.0, tile.y0),
            KurboPoint::new(0.0, tile.y1),
            LinearAxis::Vertical,
        )
    };
    let mut grad = Gradient::new_linear(p0, p1).with_stops(ColorStops::from(stops.as_slice()));
    grad.extend = if seamless_major {
        Extend::Repeat
    } else {
        Extend::Pad
    };
    grad.interpolation_cs = cs;
    grad.hue_direction = HueDirection::Shorter;
    let tile_repeat_gradient = seamless_major.then(|| Box::new(grad.clone()));
    BuiltGradient::Gradient {
        gradient: Box::new(grad),
        paint_transform: Affine::IDENTITY,
        linear_fast: Some(LinearFastPath {
            axis,
            tile_repeat_gradient,
        }),
        avg_color: AlphaColor::<Srgb>::TRANSPARENT,
    }
}

fn build_linear(
    repeating: bool,
    direction: LinearGradientDirection,
    interpolation: GradientColorInterpolation,
    raw_stops: &[GradientStopItem],
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    opacity: f32,
) -> Option<BuiltGradient> {
    let w = tile.width();
    let h = tile.height();
    let (dx, dy) = match direction {
        LinearGradientDirection::Angle(deg) => {
            let rad = deg.to_f64_deg().to_radians();
            (rad.sin(), -rad.cos())
        }
        LinearGradientDirection::ToTop => (0.0, -1.0),
        LinearGradientDirection::ToBottom => (0.0, 1.0),
        LinearGradientDirection::ToLeft => (-1.0, 0.0),
        LinearGradientDirection::ToRight => (1.0, 0.0),
        LinearGradientDirection::ToTopRight => norm_dir(h, -w),
        LinearGradientDirection::ToTopLeft => norm_dir(-h, -w),
        LinearGradientDirection::ToBottomRight => norm_dir(h, w),
        LinearGradientDirection::ToBottomLeft => norm_dir(-h, w),
    };
    let axis_len = (w * dx).abs() + (h * dy).abs();
    if axis_len <= 1e-6 {
        return last_stop_solid(raw_stops, opacity);
    }
    let cs = map_color_space(interpolation.color_space);
    let hue = map_hue_direction(interpolation.hue_direction);
    let entries = resolve_author_entries(raw_stops, axis_len, false, opacity)?;
    if entries.len() == 1 {
        return Some(BuiltGradient::Solid(
            entries[0].color.to_alpha_color::<Srgb>(),
        ));
    }
    let first_t = entries.first()?.pos;
    let last_t = entries.last()?.pos;
    if repeating && last_t - first_t <= 1e-6 {
        return Some(BuiltGradient::Solid(
            entries.last()?.color.to_alpha_color::<Srgb>(),
        ));
    }
    let cx = (tile.x0 + tile.x1) * 0.5;
    let cy = (tile.y0 + tile.y1) * 0.5;
    let axis = if dy.abs() <= 1e-9 {
        Some(LinearAxis::Horizontal)
    } else if dx.abs() <= 1e-9 {
        Some(LinearAxis::Vertical)
    } else {
        None
    };

    // 斜向线性渐变若恰好在单轴上亚像素无缝平铺，解析投影为精确 1D 线性渐变。
    if axis.is_none()
        && let Some((project_along_x, _)) = single_axis_subpixel_mode(tile, repeat)
    {
        return Some(project_diagonal_linear_exact(
            tile,
            project_along_x,
            &entries,
            repeating,
            dx,
            dy,
            axis_len,
            cs,
            hue,
        ));
    }

    let avg_color = if w < SUBPIXEL_REPEAT_THRESHOLD || h < SUBPIXEL_REPEAT_THRESHOLD {
        average_1d_interval(&entries, repeating, 0.0, 1.0, cs, hue)
    } else {
        AlphaColor::<Srgb>::TRANSPARENT
    };

    let (norm_stops, t0, t1, extend, g_cs, g_hue) = if repeating {
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        (stops, first_t, last_t, Extend::Repeat, g_cs, g_hue)
    } else {
        let lo = first_t.min(0.0);
        let hi = last_t.max(1.0);
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, lo, hi, cs, hue, true, true);
        (stops, lo, hi, Extend::Pad, g_cs, g_hue)
    };

    let base_sx = cx - dx * axis_len * 0.5;
    let base_sy = cy - dy * axis_len * 0.5;
    let start = KurboPoint::new(base_sx + dx * axis_len * t0, base_sy + dy * axis_len * t0);
    let end = KurboPoint::new(base_sx + dx * axis_len * t1, base_sy + dy * axis_len * t1);

    let mut gradient = Gradient::new_linear(start, end).with_stops(norm_stops);
    gradient.extend = extend;
    gradient.interpolation_cs = g_cs;
    gradient.hue_direction = g_hue;

    let linear_fast = axis.map(|axis| {
        let tile_repeat_gradient = if !repeating {
            let (rep_stops, r_cs, r_hue) =
                materialize_stops_for_range(&entries, 0.0, 1.0, cs, hue, false, false);
            let unit_start = KurboPoint::new(base_sx, base_sy);
            let unit_end = KurboPoint::new(base_sx + dx * axis_len, base_sy + dy * axis_len);
            let mut rep = Gradient::new_linear(unit_start, unit_end).with_stops(rep_stops);
            rep.extend = Extend::Repeat;
            rep.interpolation_cs = r_cs;
            rep.hue_direction = r_hue;
            Some(Box::new(rep))
        } else {
            None
        };
        LinearFastPath {
            axis,
            tile_repeat_gradient,
        }
    });

    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform: Affine::IDENTITY,
        linear_fast,
        avg_color,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_radial(
    repeating: bool,
    shape: RadialShape,
    size: RadialSize,
    center: zenui_style::cascade::ObjectPositionVal,
    interpolation: GradientColorInterpolation,
    raw_stops: &[GradientStopItem],
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    opacity: f32,
) -> Option<BuiltGradient> {
    let w = tile.width();
    let h = tile.height();
    let cx = tile.x0 + f64::from(center.x.resolve_px(w as f32));
    let cy = tile.y0 + f64::from(center.y.resolve_px(h as f32));
    let dx_min = (cx - tile.x0).abs().min((tile.x1 - cx).abs());
    let dx_max = (cx - tile.x0).abs().max((tile.x1 - cx).abs());
    let dy_min = (cy - tile.y0).abs().min((tile.y1 - cy).abs());
    let dy_max = (cy - tile.y0).abs().max((tile.y1 - cy).abs());

    let (rx, ry) = match size {
        RadialSize::CircleRadius(r) => {
            let v = f64::from(r.to_f32_px()).max(0.0);
            (v, v)
        }
        RadialSize::EllipseRadii(rx_lp, ry_lp) => (
            f64::from(rx_lp.resolve_px(w as f32)).max(0.0),
            f64::from(ry_lp.resolve_px(h as f32)).max(0.0),
        ),
        RadialSize::Extent(extent) => match shape {
            RadialShape::Circle => {
                let r = match extent {
                    RadialExtent::ClosestSide => dx_min.min(dy_min),
                    RadialExtent::FarthestSide => dx_max.max(dy_max),
                    RadialExtent::ClosestCorner => dx_min.hypot(dy_min),
                    RadialExtent::FarthestCorner => dx_max.hypot(dy_max),
                };
                (r, r)
            }
            RadialShape::Ellipse => {
                let s2 = std::f64::consts::SQRT_2;
                match extent {
                    RadialExtent::ClosestSide => (dx_min, dy_min),
                    RadialExtent::FarthestSide => (dx_max, dy_max),
                    RadialExtent::ClosestCorner => (dx_min * s2, dy_min * s2),
                    RadialExtent::FarthestCorner => (dx_max * s2, dy_max * s2),
                }
            }
        },
    };
    if rx <= 1e-6 || ry <= 1e-6 {
        return last_stop_solid(raw_stops, opacity);
    }

    let cs = map_color_space(interpolation.color_space);
    let hue = map_hue_direction(interpolation.hue_direction);
    let entries = resolve_author_entries(raw_stops, rx, false, opacity)?;
    if entries.len() == 1 {
        return Some(BuiltGradient::Solid(
            entries[0].color.to_alpha_color::<Srgb>(),
        ));
    }
    let first_t = entries.first()?.pos;
    let last_t = entries.last()?.pos;
    let span = last_t - first_t;
    if repeating {
        if span <= 1e-6 {
            return Some(BuiltGradient::Solid(
                entries.last()?.color.to_alpha_color::<Srgb>(),
            ));
        }
    } else if last_t <= 1e-9 {
        return Some(BuiltGradient::Solid(
            entries.last()?.color.to_alpha_color::<Srgb>(),
        ));
    }

    if let Some((project_along_x, seamless_major)) = single_axis_subpixel_mode(tile, repeat) {
        let (major0, major_len, c_major, r_major, a) = if project_along_x {
            let y_mid = tile.y0 + h * 0.5;
            (tile.x0, w, cx, rx, (y_mid - cy) / ry)
        } else {
            let x_mid = tile.x0 + w * 0.5;
            (tile.y0, h, cy, ry, (x_mid - cx) / rx)
        };
        let eval_t_at_u = |u: f64| {
            let coord = major0 + u * major_len;
            a.hypot((coord - c_major) / r_major)
        };
        let u_center = (c_major - major0) / major_len;
        let t0 = eval_t_at_u(0.0);
        let t1 = eval_t_at_u(1.0);
        let t_min = eval_t_at_u(u_center.clamp(0.0, 1.0));
        let t_max = t0.max(t1);
        // 统一同时覆盖“圆心在 tile 外（单调区间 `[t_min, t_max]`）”与“圆心在 tile 内（往返 `t0 -> t_min -> t1`）”。
        let total_t_variation = (t0 - t_min) + (t1 - t_min);
        let periods_on_major = if repeating && span > 1e-6 {
            total_t_variation / span
        } else {
            1.0
        };
        let fallback_avg = || average_1d_interval(&entries, repeating, t_min, t_max, cs, hue);
        let mut extra_knots = Vec::new();
        if u_center > 1e-7 && u_center < 1.0 - 1e-7 {
            extra_knots.push(u_center);
        }
        let mut push_t_knots = |t_val: f64| {
            if t_val >= t_min - 1e-9 && t_val <= t_max + 1e-9 {
                let d = (t_val * t_val - a * a).max(0.0).sqrt() * r_major;
                extra_knots.push(((c_major - d) - major0) / major_len);
                extra_knots.push(((c_major + d) - major0) / major_len);
            }
        };
        if !repeating {
            for e in &entries {
                if let Some(ha) = e.hint_before
                    && ha >= 0.0
                {
                    push_t_knots(ha);
                }
                if e.pos >= 0.0 {
                    push_t_knots(e.pos);
                }
            }
        } else if periods_on_major <= MAX_NONLINEAR_PROJ_CYCLES as f64 && span > 1e-6 {
            let k_lo = ((t_min - last_t) / span).floor() as i64;
            let k_hi = ((t_max - first_t) / span).ceil() as i64;
            let count = k_hi.saturating_sub(k_lo).saturating_add(1).max(0) as usize;
            if count.saturating_mul(entries.len()).saturating_mul(2) > MAX_NONLINEAR_PROJ_KNOTS
                && periods_on_major > 1.0
            {
                return Some(BuiltGradient::Solid(fallback_avg()));
            }
            for step in 0..count {
                let shift = ((k_lo + step as i64) as f64) * span;
                for e in &entries {
                    if let Some(ha) = e.hint_before {
                        push_t_knots(ha + shift);
                    }
                    push_t_knots(e.pos + shift);
                }
            }
        }
        return Some(project_nonlinear_to_1d(
            tile,
            project_along_x,
            seamless_major,
            &entries,
            repeating,
            cs,
            hue,
            fallback_avg,
            &extra_knots,
            periods_on_major,
            eval_t_at_u,
        ));
    }

    let avg_color = if w < SUBPIXEL_REPEAT_THRESHOLD && h < SUBPIXEL_REPEAT_THRESHOLD {
        let px = cx.clamp(tile.x0, tile.x1);
        let py = cy.clamp(tile.y0, tile.y1);
        let t_min_2d = ((px - cx) / rx).hypot((py - cy) / ry);
        let t_max_2d = (dx_max / rx).hypot(dy_max / ry);
        if repeating && span > 1e-6 && (t_max_2d - t_min_2d) >= 4.0 * span {
            average_1d_interval(&entries, true, first_t, last_t, cs, hue)
        } else {
            average_2d_grid(&entries, repeating, cs, hue, |u, v| {
                let x = tile.x0 + u * w;
                let y = tile.y0 + v * h;
                ((x - cx) / rx).hypot((y - cy) / ry)
            })
        }
    } else {
        AlphaColor::<Srgb>::TRANSPARENT
    };

    let (norm_stops, start_r, end_r, extend, g_cs, g_hue) = if repeating {
        let mut lo = first_t;
        let mut hi = last_t;
        if lo < 0.0 {
            let shift = (-lo / span).ceil() * span;
            lo += shift;
            hi += shift;
        }
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        (stops, lo, hi, Extend::Repeat, g_cs, g_hue)
    } else {
        // CSS Images 3：径向渐变负半径色标本身不绘制，但参与 `r = 0` 处跨越段的颜色插值；
        // 仅裁剪左端 `< 0` 区域，完整保留 `hi` 处硬切换色标供 `Extend::Pad` 外延。
        let hi = last_t.max(1.0);
        let preserve_left = first_t >= 0.0;
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, 0.0, hi, cs, hue, preserve_left, true);
        (stops, 0.0, hi, Extend::Pad, g_cs, g_hue)
    };

    // 用单位圆径向渐变 + 仿射缩放实现精确椭圆径向渐变（正圆时直接写圆心与半径，无需仿射变换）。
    let mut gradient = Gradient {
        kind: GradientKind::Radial(RadialGradientPosition::new_two_point(
            KurboPoint::ZERO,
            start_r as f32,
            KurboPoint::ZERO,
            end_r as f32,
        )),
        extend,
        interpolation_cs: g_cs,
        hue_direction: g_hue,
        stops: norm_stops,
        ..Default::default()
    };
    if (rx - ry).abs() <= 1e-4 {
        gradient.kind = GradientKind::Radial(RadialGradientPosition::new_two_point(
            KurboPoint::new(cx, cy),
            (start_r * rx) as f32,
            KurboPoint::new(cx, cy),
            (end_r * rx) as f32,
        ));
        return Some(BuiltGradient::Gradient {
            gradient: Box::new(gradient),
            paint_transform: Affine::IDENTITY,
            linear_fast: None,
            avg_color,
        });
    }
    let paint_transform = Affine::translate((cx, cy)) * Affine::scale_non_uniform(rx, ry);
    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform,
        linear_fast: None,
        avg_color,
    })
}

/// 当圆锥中心落在单轴亚像素投影中线上时，沿中线只有至多两条恒定角度射线：
/// 若射线恰落在硬切换或 `0°/360°` 接缝上，按次轴上下/左右半 tile 占比精确加权混合，彻底消除锯齿条纹。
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
) -> BuiltGradient {
    let w = tile.width();
    let h = tile.height();
    let u_center = if project_along_x {
        (cx - tile.x0) / w
    } else {
        (cy - tile.y0) / h
    };

    let eval_ray = |dir_x: f64, dir_y: f64| -> DynamicColor {
        let t_ray = (dir_x.atan2(-dir_y).to_degrees() - from_deg).rem_euclid(360.0) / 360.0;
        let c_below = eval_wrapped_entries_at(entries, repeating, t_ray, cs, hue, false);
        let c_above = eval_wrapped_entries_at(entries, repeating, t_ray, cs, hue, true);
        if c_below == c_above {
            return c_above;
        }
        // 次轴上高于/低于圆锥中心的两侧对应相反角限；按中心在次轴上的分点加权混合。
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
    if u_center <= 1e-7 {
        return BuiltGradient::Solid(eval_ray(dir_pos.0, dir_pos.1).to_alpha_color::<Srgb>());
    }
    if u_center >= 1.0 - 1e-7 {
        return BuiltGradient::Solid(eval_ray(dir_neg.0, dir_neg.1).to_alpha_color::<Srgb>());
    }
    let c_left = eval_ray(dir_neg.0, dir_neg.1);
    let c_right = eval_ray(dir_pos.0, dir_pos.1);
    if c_left == c_right {
        return BuiltGradient::Solid(c_left.to_alpha_color::<Srgb>());
    }
    let u_c = u_center as f32;
    let stops = vec![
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
    make_1d_projected_gradient(tile, project_along_x, seamless_major, stops, cs)
}

#[allow(clippy::too_many_arguments)]
fn build_conic(
    repeating: bool,
    from_angle: zenui_style::cascade::FixedDeg,
    center: zenui_style::cascade::ObjectPositionVal,
    interpolation: GradientColorInterpolation,
    raw_stops: &[GradientStopItem],
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    opacity: f32,
) -> Option<BuiltGradient> {
    let w = tile.width();
    let h = tile.height();
    let cx = tile.x0 + f64::from(center.x.resolve_px(w as f32));
    let cy = tile.y0 + f64::from(center.y.resolve_px(h as f32));
    let cs = map_color_space(interpolation.color_space);
    let hue = map_hue_direction(interpolation.hue_direction);
    let entries = resolve_author_entries(raw_stops, 1.0, true, opacity)?;
    if entries.len() == 1 {
        return Some(BuiltGradient::Solid(
            entries[0].color.to_alpha_color::<Srgb>(),
        ));
    }
    let first_t = entries.first()?.pos;
    let last_t = entries.last()?.pos;
    let span = last_t - first_t;
    if repeating && span <= 1e-6 {
        return Some(BuiltGradient::Solid(
            entries.last()?.color.to_alpha_color::<Srgb>(),
        ));
    }
    let from_deg = from_angle.to_f64_deg();

    if let Some((project_along_x, seamless_major)) = single_axis_subpixel_mode(tile, repeat) {
        let (p0, p1, major_len) = if project_along_x {
            let y_mid = tile.y0 + h * 0.5;
            ((tile.x0, y_mid), (tile.x1, y_mid), w)
        } else {
            let x_mid = tile.x0 + w * 0.5;
            ((x_mid, tile.y0), (x_mid, tile.y1), h)
        };
        let dx0 = p0.0 - cx;
        let dy0 = p0.1 - cy;
        let dx1 = p1.0 - cx;
        let dy1 = p1.1 - cy;
        // 屏幕坐标系 `+X` 右、`+Y` 下：顺时针有向叉积。
        let cross = dx0 * dy1 - dy0 * dx1;
        if cross.abs() <= 1e-9 * major_len.max(1.0) {
            return Some(build_collinear_conic_1d(
                tile,
                project_along_x,
                seamless_major,
                &entries,
                repeating,
                cx,
                cy,
                from_deg,
                cs,
                hue,
            ));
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
        let delta_theta = cross.atan2(dot);
        let dt_turn = delta_theta / (2.0 * PI);
        let periods_on_major = if repeating && span > 1e-6 {
            dt_turn.abs() / span
        } else {
            1.0
        };

        // 计算中线实际扫过的 `[0, 1]` 归一化角度区间（跨 `0°/360°` 接缝时拆成两段）。
        let t0 = eval_t_at_u(0.0);
        let t_end_unwrapped = t0 + dt_turn;
        let lo_u = t0.min(t_end_unwrapped);
        let hi_u = t0.max(t_end_unwrapped);
        let mut intervals: Vec<(f64, f64)> = Vec::with_capacity(2);
        let crosses_seam = lo_u < 0.0 || hi_u > 1.0;
        if lo_u < 0.0 {
            if hi_u > 1e-9 {
                intervals.push((0.0, hi_u));
            }
            if lo_u + 1.0 < 1.0 - 1e-9 {
                intervals.push((lo_u + 1.0, 1.0));
            }
        } else if hi_u > 1.0 {
            if lo_u < 1.0 - 1e-9 {
                intervals.push((lo_u, 1.0));
            }
            if hi_u - 1.0 > 1e-9 {
                intervals.push((0.0, hi_u - 1.0));
            }
        } else {
            intervals.push((lo_u, hi_u));
        }

        let fallback_avg = || {
            let total_len: f64 = intervals.iter().map(|&(a, b)| (b - a).max(0.0)).sum();
            if total_len <= 1e-9 {
                return eval_wrapped_entries_at(&entries, repeating, t0, cs, hue, true)
                    .to_alpha_color::<Srgb>();
            }
            let mut pr = 0.0_f64;
            let mut pg = 0.0_f64;
            let mut pb = 0.0_f64;
            let mut pa = 0.0_f64;
            for &(a, b) in &intervals {
                let len = (b - a).max(0.0);
                if len <= 1e-9 {
                    continue;
                }
                let weight = len / total_len;
                let c = average_1d_interval(&entries, repeating, a, b, cs, hue).premultiply();
                pr += f64::from(c.components[0]) * weight;
                pg += f64::from(c.components[1]) * weight;
                pb += f64::from(c.components[2]) * weight;
                pa += f64::from(c.components[3]) * weight;
            }
            let alpha = (pa as f32).clamp(0.0, 1.0);
            if alpha <= 1e-6 {
                AlphaColor::<Srgb>::TRANSPARENT
            } else {
                AlphaColor::<Srgb>::new([
                    ((pr as f32) / alpha).clamp(0.0, 1.0),
                    ((pg as f32) / alpha).clamp(0.0, 1.0),
                    ((pb as f32) / alpha).clamp(0.0, 1.0),
                    alpha,
                ])
            }
        };

        let mut extra_knots = Vec::new();
        let mut push_angle_knot = |t_val: f64| {
            let theta = (from_deg + t_val * 360.0).to_radians();
            let dir_x = theta.sin();
            let dir_y = -theta.cos();
            if project_along_x {
                let y_mid = tile.y0 + h * 0.5;
                if dir_y.abs() > 1e-9 {
                    let s = (y_mid - cy) / dir_y;
                    if s > 0.0 {
                        extra_knots.push((cx + s * dir_x - tile.x0) / w);
                    }
                }
            } else {
                let x_mid = tile.x0 + w * 0.5;
                if dir_x.abs() > 1e-9 {
                    let s = (x_mid - cx) / dir_x;
                    if s > 0.0 {
                        extra_knots.push((cy + s * dir_y - tile.y0) / h);
                    }
                }
            }
        };
        if crosses_seam {
            push_angle_knot(0.0);
        }
        if !repeating {
            for e in &entries {
                if let Some(ha) = e.hint_before
                    && (0.0..=1.0).contains(&ha)
                {
                    push_angle_knot(ha);
                }
                if (0.0..=1.0).contains(&e.pos) {
                    push_angle_knot(e.pos);
                }
            }
        } else if periods_on_major <= MAX_NONLINEAR_PROJ_CYCLES as f64 && span > 1e-6 {
            let mut total_est = 0usize;
            for &(iv_a, iv_b) in &intervals {
                let k_lo = ((iv_a - last_t) / span).floor() as i64;
                let k_hi = ((iv_b - first_t) / span).ceil() as i64;
                let count = k_hi.saturating_sub(k_lo).saturating_add(1).max(0) as usize;
                total_est = total_est.saturating_add(count.saturating_mul(entries.len()));
                if total_est > MAX_NONLINEAR_PROJ_KNOTS && periods_on_major > 1.0 {
                    return Some(BuiltGradient::Solid(fallback_avg()));
                }
                for step in 0..count {
                    let shift = ((k_lo + step as i64) as f64) * span;
                    for e in &entries {
                        if let Some(ha) = e.hint_before {
                            let h_shifted = ha + shift;
                            if (iv_a..=iv_b).contains(&h_shifted) {
                                push_angle_knot(h_shifted);
                            }
                        }
                        let t_shifted = e.pos + shift;
                        if (iv_a..=iv_b).contains(&t_shifted) {
                            push_angle_knot(t_shifted);
                        }
                    }
                }
            }
        }
        return Some(project_nonlinear_to_1d(
            tile,
            project_along_x,
            seamless_major,
            &entries,
            repeating,
            cs,
            hue,
            fallback_avg,
            &extra_knots,
            periods_on_major,
            eval_t_at_u,
        ));
    }

    let avg_color = if w < SUBPIXEL_REPEAT_THRESHOLD && h < SUBPIXEL_REPEAT_THRESHOLD {
        let center_in_tile = cx >= tile.x0 && cx <= tile.x1 && cy >= tile.y0 && cy <= tile.y1;
        if repeating && span > 1e-6 && center_in_tile && 1.0 >= 4.0 * span {
            average_1d_interval(&entries, true, first_t, last_t, cs, hue)
        } else {
            average_2d_grid(&entries, repeating, cs, hue, |u, v| {
                let x = tile.x0 + u * w;
                let y = tile.y0 + v * h;
                ((x - cx).atan2(-(y - cy)).to_degrees() - from_deg).rem_euclid(360.0) / 360.0
            })
        }
    } else {
        AlphaColor::<Srgb>::TRANSPARENT
    };

    let (norm_stops, t0, t1, extend, g_cs, g_hue) = if repeating {
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        (stops, first_t, last_t, Extend::Repeat, g_cs, g_hue)
    } else {
        let lo = first_t.min(0.0);
        let hi = last_t.max(1.0);
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, lo, hi, cs, hue, true, true);
        (stops, lo, hi, Extend::Pad, g_cs, g_hue)
    };

    // `vello_gpu` 的 sweep 着色器把 `xy_to_unit_angle` 归一化到 `[0, 2π)`（+X 轴为 0，顺时针）。
    // 通过 `paint_transform` 绕圆心旋转 `(from_angle - 90°)` 把 CSS 12 点钟起始轴对齐到局部 `+X`，
    // 使 `start_angle`/`end_angle` 在 `[0, 2π)` 内连续求值，避免 `Extend::Pad` 跨 0 缝截断。
    let base_rad = (from_deg - 90.0).to_radians();
    let paint_transform = if base_rad.abs() <= 1e-9 {
        Affine::IDENTITY
    } else {
        Affine::translate((cx, cy)) * Affine::rotate(base_rad) * Affine::translate((-cx, -cy))
    };
    let start_angle = (t0 * 2.0 * PI) as f32;
    let end_angle = (t1 * 2.0 * PI) as f32;
    let gradient = Gradient {
        kind: GradientKind::Sweep(SweepGradientPosition::new(
            KurboPoint::new(cx, cy),
            start_angle,
            end_angle,
        )),
        extend,
        interpolation_cs: g_cs,
        hue_direction: g_hue,
        stops: norm_stops,
        ..Default::default()
    };
    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform,
        linear_fast: None,
        avg_color,
    })
}

fn norm_dir(x: f64, y: f64) -> (f64, f64) {
    let len = x.hypot(y);
    if len <= 1e-9 {
        (0.0, 1.0)
    } else {
        (x / len, y / len)
    }
}

fn last_stop_solid(raw_stops: &[GradientStopItem], opacity: f32) -> Option<BuiltGradient> {
    raw_stops.iter().rev().find_map(|item| match item {
        GradientStopItem::ColorStop { color: c, .. } => Some(BuiltGradient::Solid(
            to_dynamic_color(*c, opacity).to_alpha_color::<Srgb>(),
        )),
        GradientStopItem::Hint(_) => None,
    })
}

#[cfg(test)]
#[path = "tests/gradient_build_tests.rs"]
mod tests;
