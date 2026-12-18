//! CSS 渐变几何构建与单轴亚像素精确 1D 投影。
//!
//! 消费 [`super::gradient_stops`] 提供的宽色域无损色标物化与几何感知均色积分：
//! - 线性、径向、圆锥及其 `repeating-*` 渐变统一经无损 `(cs, HueDirection::Shorter)` 路径物化；
//! - 单轴亚像素无缝平铺时，斜向线性渐变解析投影为精确 1D 线性渐变（零重采样、保留硬切换与宽色域），
//!   径向/圆锥渐变按精确可见参数域、精确优先节点合并、共线射线快路径与区间自适应细分构造无损 1D 渐变；
//! - 双轴亚像素无缝平铺与超 Nyquist 上限的回退均色严格按真实二维/一维可见参数域积分。

use std::f64::consts::PI;

use vello_gpu::color::{AlphaColor, ColorSpaceTag, DynamicColor, HueDirection, Missing, Srgb};
use vello_gpu::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use vello_gpu::peniko::{
    ColorStop, ColorStops, Extend, Gradient, GradientKind, RadialGradientPosition,
    SweepGradientPosition,
};
use zenui_style::cascade::{
    BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer, GradientColorInterpolation,
    GradientStopItem, LinearGradientDirection, RadialExtent, RadialShape, RadialSize,
};

use super::PaintScale;
use super::gradient_avg::{
    average_1d_interval, average_conic_line_1d, average_conic_tile_2d, average_linear_tile_2d,
    average_radial_line_1d, average_radial_tile_2d,
};
#[cfg(test)]
use super::gradient_stops::MAX_NONLINEAR_PROJ_STOPS;
use super::gradient_stops::{
    MAX_NONLINEAR_PROJ_KNOTS, ResolvedEntry, blend_premul_srgb, eval_wrapped_entries_at,
    map_color_space, map_hue_direction, materialize_stops_for_range, project_nonlinear_stops_1d,
    resolve_author_entries, to_dynamic_color,
};

/// 亚像素单轴投影阈值（物理像素）：低于该阈值的无缝重复轴已超过物理像素分辨极限。
pub(super) const SUBPIXEL_REPEAT_THRESHOLD: f64 = 0.5;
/// 径向/圆锥 1D 投影节点枚举的最大候选求值次数，防止贴边圆心触发百万次空转三角函数 DoS。
const MAX_NONLINEAR_KNOT_CANDIDATES: usize = MAX_NONLINEAR_PROJ_KNOTS * 4;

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
        avg_color: Option<AlphaColor<Srgb>>,
    },
}

pub(super) fn build_gradient_paint(
    image: &BackgroundImageLayer,
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    opacity: f32,
    paint_scale: PaintScale,
    visible_local_clip: Option<KurboRect>,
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
            paint_scale,
            visible_local_clip,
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
            paint_scale,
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
            paint_scale,
        ),
    }
}

/// 判断是否属于恰好单轴无缝亚像素重复（物理尺寸 `< 0.5px`）而另一轴正常（`>= 0.5px`），
/// 返回 `Some((project_along_x, seamless_major))`。
fn single_axis_subpixel_mode(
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
    let phys_w = tile.width() * paint_scale.axis_x();
    let phys_h = tile.height() * paint_scale.axis_y();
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
    paint_scale: PaintScale,
    visible_local_clip: Option<KurboRect>,
) -> BuiltGradient {
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    let cx = (tile.x0 + tile.x1) * 0.5;
    let cy = (tile.y0 + tile.y1) * 0.5;
    let (center_major, major0, major1, s, axis, major_scale) = if project_along_x {
        (
            cx,
            tile.x0,
            tile.x1,
            dx / axis_len,
            LinearAxis::Horizontal,
            paint_scale.axis_x(),
        )
    } else {
        (
            cy,
            tile.y0,
            tile.y1,
            dy / axis_len,
            LinearAxis::Vertical,
            paint_scale.axis_y(),
        )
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
        // 若沿主轴本身的重复周期在物理像素下也低于分辨极限，则按可见参数域求均色。
        let period_log = (pos_at(last_t) - pos_at(first_t)).abs();
        let period_phys = period_log * major_scale;
        if !period_phys.is_finite() || period_phys < SUBPIXEL_REPEAT_THRESHOLD || period_log <= 1e-5
        {
            return BuiltGradient::Solid(average_1d_interval(entries, true, t_lo, t_hi, cs, hue));
        }
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(entries, first_t, last_t, cs, hue, false, false);
        let anchor_coord = visible_local_clip
            .and_then(|v| {
                let inter = v.intersect(tile);
                (inter.width() > 0.0 && inter.height() > 0.0).then_some(if project_along_x {
                    inter.center().x
                } else {
                    inter.center().y
                })
            })
            .unwrap_or(major0);
        let t_anchor = 0.5 + (anchor_coord - center_major) * s;
        let k = ((t_anchor - first_t) / span).floor();
        let t_shift = if k.is_finite() && k.abs() < 1e15 {
            first_t + k * span
        } else {
            first_t
        };
        let mut gradient =
            Gradient::new_linear(pt_for(pos_at(t_shift)), pt_for(pos_at(t_shift + span)))
                .with_stops(stops);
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
            avg_color: None,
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
        avg_color: None,
    }
}

/// 径向/圆锥渐变在单轴无缝亚像素重复时的精确优先节点保真无损 1D 投影：
/// 仅按真实物理 Nyquist 阈值（`period_phys < 0.5px`）塌缩为均色，其余交由
/// [`project_nonlinear_stops_1d`] 完整覆盖 `[0.0, 1.0]` 且无 sRGB 烘焙裁切。
#[allow(clippy::too_many_arguments)]
fn project_nonlinear_to_1d(
    tile: KurboRect,
    project_along_x: bool,
    seamless_major: bool,
    entries: &[ResolvedEntry],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
    fallback_avg: impl FnOnce() -> AlphaColor<Srgb>,
    extra_knots: &[f64],
    exact_overflow: bool,
    wraps_unit_circle: bool,
    periods_on_major: f64,
    eval_t_at_u: impl Fn(f64) -> f64,
) -> BuiltGradient {
    let major_phys = if project_along_x {
        tile.width() * paint_scale.axis_x()
    } else {
        tile.height() * paint_scale.axis_y()
    };
    if repeating
        && periods_on_major > 1e-6
        && (!major_phys.is_finite() || major_phys / periods_on_major < SUBPIXEL_REPEAT_THRESHOLD)
    {
        return BuiltGradient::Solid(fallback_avg());
    }
    let Some(stops) = project_nonlinear_stops_1d(
        entries,
        repeating,
        cs,
        hue,
        extra_knots,
        exact_overflow,
        wraps_unit_circle,
        periods_on_major,
        eval_t_at_u,
    ) else {
        return BuiltGradient::Solid(fallback_avg());
    };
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
        avg_color: None,
    }
}

/// 按给定渐变与 tile 尺寸惰性计算 tile 真实面积均值（供平铺预算溢出与 2D 亚像素回退共享同一实现）。
pub(super) fn compute_tile_average(
    image: &BackgroundImageLayer,
    tile: KurboRect,
    opacity: f32,
) -> AlphaColor<Srgb> {
    let w = tile.width();
    let h = tile.height();
    match image {
        BackgroundImageLayer::None => AlphaColor::<Srgb>::TRANSPARENT,
        BackgroundImageLayer::LinearGradient {
            repeating,
            direction,
            interpolation,
            stops,
        } => {
            let (dx, dy) = resolve_linear_dir(*direction, w, h);
            let axis_len = (w * dx).abs() + (h * dy).abs();
            if axis_len <= 1e-6 {
                return last_stop_rgba(stops, opacity);
            }
            let cs = map_color_space(interpolation.color_space);
            let hue = map_hue_direction(interpolation.hue_direction);
            let entries = match resolve_author_entries(stops, axis_len, false, opacity) {
                Some(e) => e,
                None => return AlphaColor::<Srgb>::TRANSPARENT,
            };
            average_linear_tile_2d(&entries, *repeating, w, h, dx, dy, axis_len, cs, hue)
        }
        BackgroundImageLayer::RadialGradient {
            repeating,
            shape,
            size,
            center,
            interpolation,
            stops,
        } => {
            let (cx, cy, rx, ry) = resolve_radial_geom(*shape, *size, *center, tile);
            if rx <= 1e-6 || ry <= 1e-6 {
                return last_stop_rgba(stops, opacity);
            }
            let cs = map_color_space(interpolation.color_space);
            let hue = map_hue_direction(interpolation.hue_direction);
            let Some(entries) = resolve_author_entries(stops, rx, false, opacity) else {
                return AlphaColor::<Srgb>::TRANSPARENT;
            };
            average_radial_tile_2d(&entries, *repeating, tile, cx, cy, rx, ry, cs, hue)
        }
        BackgroundImageLayer::ConicGradient {
            repeating,
            from_angle,
            center,
            interpolation,
            stops,
        } => {
            let cx = tile.x0 + f64::from(center.x.resolve_px(w as f32));
            let cy = tile.y0 + f64::from(center.y.resolve_px(h as f32));
            let cs = map_color_space(interpolation.color_space);
            let hue = map_hue_direction(interpolation.hue_direction);
            let Some(entries) = resolve_author_entries(stops, 1.0, true, opacity) else {
                return AlphaColor::<Srgb>::TRANSPARENT;
            };
            average_conic_tile_2d(
                &entries,
                *repeating,
                tile,
                cx,
                cy,
                from_angle.to_f64_deg(),
                cs,
                hue,
            )
        }
    }
}

fn resolve_linear_dir(direction: LinearGradientDirection, w: f64, h: f64) -> (f64, f64) {
    match direction {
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
    }
}

/// 收集重复渐变单周期内的去重作者断点（位置与过渡提示，排除周期末端点避免与下一周期首端重合）。
fn unique_period_positions(entries: &[ResolvedEntry], first_t: f64, last_t: f64) -> Vec<f64> {
    let mut pts = Vec::with_capacity(entries.len() * 2);
    let span = last_t - first_t;
    let eps = (span * 1e-7).min(1e-9);
    for e in entries {
        if let Some(ha) = e.hint_before
            && ha >= first_t
            && ha < last_t - eps
        {
            pts.push(ha);
        }
        if e.pos >= first_t && e.pos < last_t - eps {
            pts.push(e.pos);
        }
    }
    pts.sort_by(|a, b| a.total_cmp(b));
    let mut dedup: Vec<f64> = Vec::with_capacity(pts.len());
    for v in pts {
        if dedup.last().is_none_or(|&prev| (v - prev).abs() > eps) {
            dedup.push(v);
        }
    }
    dedup
}

fn resolve_radial_geom(
    shape: RadialShape,
    size: RadialSize,
    center: zenui_style::cascade::ObjectPositionVal,
    tile: KurboRect,
) -> (f64, f64, f64, f64) {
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
    (cx, cy, rx, ry)
}

#[allow(clippy::too_many_arguments)]
fn build_linear(
    repeating: bool,
    direction: LinearGradientDirection,
    interpolation: GradientColorInterpolation,
    raw_stops: &[GradientStopItem],
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    opacity: f32,
    paint_scale: PaintScale,
    visible_local_clip: Option<KurboRect>,
) -> Option<BuiltGradient> {
    let w = tile.width();
    let h = tile.height();
    let (dx, dy) = resolve_linear_dir(direction, w, h);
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
    let span = last_t - first_t;
    if repeating {
        if !span.is_finite() || span <= 0.0 {
            return Some(BuiltGradient::Solid(
                entries.last()?.color.to_alpha_color::<Srgb>(),
            ));
        }
        let period_log = axis_len * span;
        let period_phys = paint_scale.linear_period_phys(dx, dy, period_log);
        if !period_phys.is_finite() || period_phys < SUBPIXEL_REPEAT_THRESHOLD || period_log <= 1e-5
        {
            return Some(BuiltGradient::Solid(average_linear_tile_2d(
                &entries, true, w, h, dx, dy, axis_len, cs, hue,
            )));
        }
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
        && let Some((project_along_x, _)) = single_axis_subpixel_mode(tile, repeat, paint_scale)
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
            paint_scale,
            visible_local_clip,
        ));
    }

    let avg_color = (w * paint_scale.axis_x() < SUBPIXEL_REPEAT_THRESHOLD
        || h * paint_scale.axis_y() < SUBPIXEL_REPEAT_THRESHOLD)
        .then(|| average_linear_tile_2d(&entries, repeating, w, h, dx, dy, axis_len, cs, hue));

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
    // 重复线性渐变将起点整数周期锚移至可见区中心，避免超大盒反向/滚动下 GPU `f32` 相位精度漂移。
    let (start, end) = if repeating {
        let anchor = visible_local_clip
            .and_then(|v| {
                let inter = v.intersect(tile);
                (inter.width() > 0.0 && inter.height() > 0.0).then_some(inter.center())
            })
            .unwrap_or_else(|| tile.origin());
        let t_anchor = ((anchor.x - cx) * dx + (anchor.y - cy) * dy) / axis_len + 0.5;
        let k = ((t_anchor - first_t) / span).floor();
        let t_shift = if k.is_finite() && k.abs() < 1e15 {
            first_t + k * span
        } else {
            first_t
        };
        let period_log = axis_len * span;
        let sx = cx + dx * axis_len * (t_shift - 0.5);
        let sy = cy + dy * axis_len * (t_shift - 0.5);
        (
            KurboPoint::new(sx, sy),
            KurboPoint::new(sx + dx * period_log, sy + dy * period_log),
        )
    } else {
        (
            KurboPoint::new(base_sx + dx * axis_len * t0, base_sy + dy * axis_len * t0),
            KurboPoint::new(base_sx + dx * axis_len * t1, base_sy + dy * axis_len * t1),
        )
    };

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
    paint_scale: PaintScale,
) -> Option<BuiltGradient> {
    let w = tile.width();
    let h = tile.height();
    let (cx, cy, rx, ry) = resolve_radial_geom(shape, size, center, tile);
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
    let r_ref = rx.max(ry);
    if repeating {
        if !span.is_finite() || span <= 0.0 {
            return Some(BuiltGradient::Solid(
                entries.last()?.color.to_alpha_color::<Srgb>(),
            ));
        }
        let r_max_phys = paint_scale.ellipse_max_radius_phys(rx, ry);
        if !r_max_phys.is_finite()
            || r_max_phys * span < SUBPIXEL_REPEAT_THRESHOLD
            || (r_ref * span) as f32 <= 1e-5
        {
            return Some(BuiltGradient::Solid(average_radial_tile_2d(
                &entries, true, tile, cx, cy, rx, ry, cs, hue,
            )));
        }
    } else if !last_t.is_finite() || last_t <= 0.0 || (last_t * r_ref) as f32 <= 1e-5 {
        return Some(BuiltGradient::Solid(
            entries.last()?.color.to_alpha_color::<Srgb>(),
        ));
    }

    if let Some((project_along_x, seamless_major)) =
        single_axis_subpixel_mode(tile, repeat, paint_scale)
    {
        let (major0, major_len, c_major, r_major, a, major_scale) = if project_along_x {
            let y_mid = tile.y0 + h * 0.5;
            (tile.x0, w, cx, rx, (y_mid - cy) / ry, paint_scale.axis_x())
        } else {
            let x_mid = tile.x0 + w * 0.5;
            (tile.y0, h, cy, ry, (x_mid - cx) / rx, paint_scale.axis_y())
        };
        let s0 = (major0 - c_major) / r_major;
        let ds = major_len / r_major;
        let eval_t_at_u = |u: f64| a.hypot(s0 + u * ds);
        let u_center = (c_major - major0) / major_len;
        let t0 = eval_t_at_u(0.0);
        let t1 = eval_t_at_u(1.0);
        let t_min = eval_t_at_u(u_center.clamp(0.0, 1.0));
        // 统一同时覆盖“圆心在 tile 外（单调区间 `[t_min, t_max]`）”与“圆心在 tile 内（往返 `t0 -> t_min -> t1`）”。
        let total_t_variation = (t0 - t_min) + (t1 - t_min);
        let periods_on_major = if repeating && span > 0.0 && span.is_finite() {
            total_t_variation / span
        } else {
            1.0
        };
        let fallback_avg = || average_radial_line_1d(&entries, repeating, a, s0, ds, cs, hue);
        let mut extra_knots = Vec::new();
        if u_center > 1e-7 && u_center < 1.0 - 1e-7 {
            extra_knots.push(u_center);
        }
        let t_a_in = eval_t_at_u(1e-7);
        let t_b_in = eval_t_at_u(1.0 - 1e-7);
        let t_min_in = eval_t_at_u(u_center.clamp(1e-7, 1.0 - 1e-7));
        let t_max_in = t_a_in.max(t_b_in);
        let mut exact_overflow = false;
        let mut candidates = 0usize;
        let mut push_t_knots = |t_val: f64| -> bool {
            candidates += 1;
            if candidates > MAX_NONLINEAR_KNOT_CANDIDATES {
                exact_overflow = true;
                return false;
            }
            if t_val >= t_min_in - 1e-9 && t_val <= t_max_in + 1e-9 {
                let d = ((t_val - a.abs()).max(0.0) * (t_val + a.abs())).sqrt() * r_major;
                for coord in [c_major - d, c_major + d] {
                    let u = (coord - major0) / major_len;
                    if u.is_finite() && u > 1e-7 && u < 1.0 - 1e-7 {
                        if extra_knots.len() >= MAX_NONLINEAR_PROJ_KNOTS {
                            exact_overflow = true;
                            return false;
                        }
                        extra_knots.push(u);
                    }
                    if d <= 1e-9 {
                        break;
                    }
                }
            }
            true
        };
        if !repeating {
            for e in &entries {
                if let Some(ha) = e.hint_before
                    && ha >= 0.0
                    && !push_t_knots(ha)
                {
                    break;
                }
                if e.pos >= 0.0 && !push_t_knots(e.pos) {
                    break;
                }
            }
        } else if span > 0.0 && span.is_finite() {
            let major_phys = major_len * major_scale;
            if periods_on_major > 1e-6
                && (!major_phys.is_finite()
                    || major_phys / periods_on_major < SUBPIXEL_REPEAT_THRESHOLD)
            {
                return Some(BuiltGradient::Solid(fallback_avg()));
            }
            let period_pts = unique_period_positions(&entries, first_t, last_t);
            let k_lo_f = ((t_min_in - last_t) / span).ceil();
            let k_hi_f = ((t_max_in - first_t) / span).floor();
            let interior_periods = (k_hi_f - k_lo_f - 1.0).max(0.0);
            if !k_lo_f.is_finite()
                || !k_hi_f.is_finite()
                || k_lo_f.abs() >= 1e15
                || k_hi_f.abs() >= 1e15
                || interior_periods * (period_pts.len() as f64) > MAX_NONLINEAR_PROJ_KNOTS as f64
            {
                exact_overflow = true;
            } else if k_hi_f >= k_lo_f {
                let k_lo = k_lo_f as i64;
                let k_hi = k_hi_f as i64;
                let count = k_hi.saturating_sub(k_lo).saturating_add(1).max(0) as usize;
                'radial_periods: for step in 0..count {
                    let shift = ((k_lo + step as i64) as f64) * span;
                    for &pt in &period_pts {
                        if !push_t_knots(pt + shift) {
                            break 'radial_periods;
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
            paint_scale,
            fallback_avg,
            &extra_knots,
            exact_overflow,
            false,
            periods_on_major,
            eval_t_at_u,
        ));
    }

    let avg_color = (w * paint_scale.axis_x() < SUBPIXEL_REPEAT_THRESHOLD
        && h * paint_scale.axis_y() < SUBPIXEL_REPEAT_THRESHOLD)
        .then(|| average_radial_tile_2d(&entries, repeating, tile, cx, cy, rx, ry, cs, hue));

    let (norm_stops, start_r, end_r, extend, g_cs, g_hue) = if repeating {
        // 统一将重复径向起点归约至 `[0, span)`，兼顾负起点与极大正起点下 GPU `f32` 精度。
        let lo = first_t.rem_euclid(span);
        let hi = lo + span;
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        (stops, lo, hi, Extend::Repeat, g_cs, g_hue)
    } else {
        // CSS Images 3：径向渐变负半径色标本身不绘制，但参与 `r = 0` 处跨越段的颜色插值；
        // 当 `last_t < 1.0` 时将 `end_r` 贴合 `last_t` 避免大半径小像素色标在 LUT 中被压进第 0 纹素，
        // 末位存在硬切换/缺失分量/退化 `100%` 提示时外延至 `min(2 * last_t, 1.0)` 保证 `Extend::Pad` 末色完整。
        let has_trailing_hard_stop = entries.len() >= 2 && {
            let prev = entries[entries.len() - 2];
            let last_e = entries[entries.len() - 1];
            let seg_s = last_e.pos - prev.pos;
            seg_s <= last_t.abs().max(1.0) * 1e-9
                || last_e.color.flags.missing() != Missing::EMPTY
                || last_e.hint_before.is_some_and(|ha| {
                    seg_s > 0.0 && ((ha - prev.pos) / seg_s).clamp(0.0, 1.0) >= 1.0 - 1e-4
                })
        };
        let hi = if last_t > 0.0 && last_t < 1.0 {
            if has_trailing_hard_stop {
                (last_t * 2.0).min(1.0)
            } else {
                last_t
            }
        } else {
            last_t.max(1.0)
        };
        if (hi * r_ref) as f32 <= 1e-5 {
            return Some(BuiltGradient::Solid(
                entries.last()?.color.to_alpha_color::<Srgb>(),
            ));
        }
        let preserve_left = first_t >= 0.0;
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, 0.0, hi, cs, hue, preserve_left, true);
        (stops, 0.0, hi, Extend::Pad, g_cs, g_hue)
    };

    // 正圆与椭圆统一以主半轴 `r_ref = max(rx, ry)` 缩放半径至像素量级，避免 `vello_common` 校验拒绝微小归一化 `span`。
    let is_circle = (rx - ry).abs() <= 1e-4 * r_ref.max(1.0);
    let (center_pt, paint_transform) = if is_circle {
        (KurboPoint::new(cx, cy), Affine::IDENTITY)
    } else {
        (
            KurboPoint::ZERO,
            Affine::translate((cx, cy)) * Affine::scale_non_uniform(rx / r_ref, ry / r_ref),
        )
    };
    let gradient = Gradient {
        kind: GradientKind::Radial(RadialGradientPosition::new_two_point(
            center_pt,
            (start_r * r_ref) as f32,
            center_pt,
            (end_r * r_ref) as f32,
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
        // `0°/360°` 接缝处下极限取 `1.0⁻`、上极限取 `0.0⁺`（兼顾非重复与周期不整除 `360°` 的重复圆锥）。
        let at_seam = t_ray <= 1e-7 || t_ray >= 1.0 - 1e-7;
        let t_below = if at_seam { 1.0 } else { t_ray };
        let t_above = if at_seam { 0.0 } else { t_ray };
        let c_below = eval_wrapped_entries_at(entries, repeating, t_below, cs, hue, false);
        let c_above = eval_wrapped_entries_at(entries, repeating, t_above, cs, hue, true);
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
    paint_scale: PaintScale,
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
    let from_deg = from_angle.to_f64_deg();
    if repeating {
        if !span.is_finite() || span <= 0.0 {
            return Some(BuiltGradient::Solid(
                entries.last()?.color.to_alpha_color::<Srgb>(),
            ));
        }
        let max_r_phys = paint_scale.conic_max_radius_phys(tile, cx, cy);
        let max_arc_period_phys = max_r_phys * 2.0 * PI * span;
        let angle_span_f32 = (span * 2.0 * PI) as f32;
        if !max_arc_period_phys.is_finite()
            || max_arc_period_phys < SUBPIXEL_REPEAT_THRESHOLD
            || angle_span_f32 <= 1.1e-6
        {
            return Some(BuiltGradient::Solid(average_conic_tile_2d(
                &entries, true, tile, cx, cy, from_deg, cs, hue,
            )));
        }
    }

    if let Some((project_along_x, seamless_major)) =
        single_axis_subpixel_mode(tile, repeat, paint_scale)
    {
        let (p0, p1, major_len, major_scale) = if project_along_x {
            let y_mid = tile.y0 + h * 0.5;
            ((tile.x0, y_mid), (tile.x1, y_mid), w, paint_scale.axis_x())
        } else {
            let x_mid = tile.x0 + w * 0.5;
            ((x_mid, tile.y0), (x_mid, tile.y1), h, paint_scale.axis_y())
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
        let periods_on_major = if repeating && span > 0.0 && span.is_finite() {
            dt_turn.abs() / span
        } else {
            1.0
        };

        let fallback_avg = || {
            average_conic_line_1d(
                &entries,
                repeating,
                tile,
                project_along_x,
                cx,
                cy,
                from_deg,
                dt_turn,
                cs,
                hue,
            )
        };

        // 仅在有效内部域 `u ∈ [1e-7, 1 - 1e-7]` 上计算扫过的角度区间，消除贴边奇点处百万次无效周期枚举。
        let (pin0, pin1) = if project_along_x {
            let y_mid = tile.y0 + h * 0.5;
            (
                (tile.x0 + 1e-7 * w, y_mid),
                (tile.x0 + (1.0 - 1e-7) * w, y_mid),
            )
        } else {
            let x_mid = tile.x0 + w * 0.5;
            (
                (x_mid, tile.y0 + 1e-7 * h),
                (x_mid, tile.y0 + (1.0 - 1e-7) * h),
            )
        };
        let idx0 = pin0.0 - cx;
        let idy0 = pin0.1 - cy;
        let idx1 = pin1.0 - cx;
        let idy1 = pin1.1 - cy;
        let dt_turn_in = (idx0 * idy1 - idy0 * idx1).atan2(idx0 * idx1 + idy0 * idy1) / (2.0 * PI);
        let t_in_0 = eval_t_at_u(1e-7);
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

        let mut extra_knots = Vec::new();
        let mut exact_overflow = false;
        let mut candidates = 0usize;
        let (u_foot, h_off) = if project_along_x {
            ((cx - tile.x0) / w, (tile.y0 + h * 0.5 - cy).abs())
        } else {
            ((cy - tile.y0) / h, (tile.x0 + w * 0.5 - cx).abs())
        };
        if u_foot > 1e-7 && u_foot < 1.0 - 1e-7 {
            extra_knots.push(u_foot);
        }
        // 近中线非共线圆锥在垂足附近以 `h_off` 为特征尺度发生急剧角跃变，显式锚定垂足与对数尺度节点消除涂抹。
        if h_off > 1e-9 && h_off < major_len * 0.25 {
            for mult in [0.5_f64, 1.0, 2.0, 4.0, 8.0, 16.0] {
                let du = (h_off * mult) / major_len;
                if u_foot - du > 1e-7 && u_foot - du < 1.0 - 1e-7 {
                    extra_knots.push(u_foot - du);
                }
                if u_foot + du > 1e-7 && u_foot + du < 1.0 - 1e-7 {
                    extra_knots.push(u_foot + du);
                }
            }
        }
        let mut push_angle_knot = |t_val: f64| -> bool {
            candidates += 1;
            if candidates > MAX_NONLINEAR_KNOT_CANDIDATES {
                exact_overflow = true;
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
            if u.is_finite() && u > 1e-7 && u < 1.0 - 1e-7 {
                if extra_knots.len() >= MAX_NONLINEAR_PROJ_KNOTS {
                    exact_overflow = true;
                    return false;
                }
                extra_knots.push(u);
            }
            true
        };
        if crosses_seam {
            push_angle_knot(0.0);
        }
        if !repeating {
            for e in &entries {
                if let Some(ha) = e.hint_before
                    && (0.0..=1.0).contains(&ha)
                    && !push_angle_knot(ha)
                {
                    break;
                }
                if (0.0..=1.0).contains(&e.pos) && !push_angle_knot(e.pos) {
                    break;
                }
            }
        } else if span > 0.0 && span.is_finite() {
            let major_phys = major_len * major_scale;
            if periods_on_major > 1e-6
                && (!major_phys.is_finite()
                    || major_phys / periods_on_major < SUBPIXEL_REPEAT_THRESHOLD)
            {
                return Some(BuiltGradient::Solid(fallback_avg()));
            }
            let period_pts = unique_period_positions(&entries, first_t, last_t);
            'conic_periods: for &(iv_a, iv_b) in &intervals_inner {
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
                    break 'conic_periods;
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
                            break 'conic_periods;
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
            paint_scale,
            fallback_avg,
            &extra_knots,
            exact_overflow,
            true,
            periods_on_major,
            eval_t_at_u,
        ));
    }

    let avg_color = (w * paint_scale.axis_x() < SUBPIXEL_REPEAT_THRESHOLD
        && h * paint_scale.axis_y() < SUBPIXEL_REPEAT_THRESHOLD)
        .then(|| average_conic_tile_2d(&entries, repeating, tile, cx, cy, from_deg, cs, hue));

    let (norm_stops, t0, t1, extend, g_cs, g_hue) = if repeating {
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        let lo = first_t.rem_euclid(span);
        (stops, lo, lo + span, Extend::Repeat, g_cs, g_hue)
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
    let base_rad = (from_deg.rem_euclid(360.0) - 90.0).to_radians();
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

fn last_stop_rgba(raw_stops: &[GradientStopItem], opacity: f32) -> AlphaColor<Srgb> {
    raw_stops
        .iter()
        .rev()
        .find_map(|item| match item {
            GradientStopItem::ColorStop { color: c, .. } => {
                Some(to_dynamic_color(*c, opacity).to_alpha_color::<Srgb>())
            }
            GradientStopItem::Hint(_) => None,
        })
        .unwrap_or(AlphaColor::<Srgb>::TRANSPARENT)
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
