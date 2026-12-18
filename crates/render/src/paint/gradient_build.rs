//! CSS 渐变几何构建与 `vello_gpu` 局部坐标无损缩放。
//!
//! 消费 [`super::gradient_stops`] 的无损色标物化、[`super::gradient_avg`] 的几何感知均色积分
//! 以及 [`super::gradient_project`] 的单轴亚像素精确 1D 投影：
//! - 线性、径向、圆锥及其 `repeating-*` 渐变统一经尺度无关局部坐标缩放规避 `vello_common` `f32`
//!   最小跨度拒绝与 `NEARLY_ZERO_TOLERANCE` 截断；
//! - 非重复径向渐变末尾硬色标/缺失分量/退化 `100%` 提示按精确 `256/255` 扩展上界确保 `Extend::Pad`
//!   末纹素完整；
//! - 重复线性渐变沿等值线正交投影至可见区锚点，消除超大盒对角/滚动 `f32` 相位漂移。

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

use super::PaintScale;
use super::gradient_avg::{
    average_1d_interval, average_conic_tile_2d, average_linear_tile_2d, average_radial_tile_2d,
};
use super::gradient_project::{
    build_minor_averaged_1d_gradient, project_conic_1d, project_radial_1d,
    single_axis_subpixel_mode,
};
#[cfg(test)]
use super::gradient_stops::MAX_NONLINEAR_PROJ_STOPS;
use super::gradient_stops::{
    ResolvedEntry, eval_entries_at, map_color_space, map_hue_direction,
    materialize_stops_for_range, resolve_author_entries, resolve_edge_pad_color, to_dynamic_color,
};

/// 亚像素单轴投影与重复周期 Nyquist 阈值（物理像素）。
pub(super) const SUBPIXEL_REPEAT_THRESHOLD: f64 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LinearAxis {
    /// 沿 X 变化、沿 Y 恒定（如 `90deg` / `270deg` / `to right` / `to left`）。
    Horizontal,
    /// 沿 Y 变化、沿 X 恒定（如 `0deg` / `180deg` / `to top` / `to bottom`）。
    Vertical,
}

pub(super) struct LinearFastPath {
    pub(super) axis: LinearAxis,
    /// 非重复轴对齐线性渐变（或单轴亚像素投影渐变）规范化后的 `Extend::Repeat` 渐变及局部缩放变换，
    /// 用于单次绘制整条重复轴。
    pub(super) tile_repeat_gradient: Option<Box<(Gradient, Affine)>>,
}

pub(super) enum BuiltGradient {
    Solid(AlphaColor<Srgb>),
    Gradient {
        gradient: Box<Gradient>,
        paint_transform: Affine,
        linear_fast: Option<LinearFastPath>,
        avg_color: Option<AlphaColor<Srgb>>,
        /// 微小角跨度重复圆锥按可见交集切线线性化时，多瓦片场景须逐瓦片按各自中心重算切向。
        per_tile_conic_linear: bool,
    },
}

/// 构造线性渐变并在段长极小（`< 1e-2`）、极大（`> 1e30`）或起点远离原点（`> 1e4 * len`）时
/// 缩放至单位长度局部空间 + 补偿 `paint_transform`，确保 `f64` 平移先相消再转 `f32`。
pub(super) fn make_rescaled_linear(
    p0: KurboPoint,
    p1: KurboPoint,
    stops: ColorStops,
    extend: Extend,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> (Gradient, Affine) {
    let vx = p1.x - p0.x;
    let vy = p1.y - p0.y;
    let len = vx.hypot(vy);
    let origin_far = p0.x.abs().max(p0.y.abs()) > 1e4 * len;
    let (start, end, paint_transform) =
        if len.is_finite() && len > 0.0 && (len < 1e-2 || len > 1e30 || origin_far) {
            (
                KurboPoint::ZERO,
                KurboPoint::new(vx / len, vy / len),
                Affine::translate((p0.x, p0.y)) * Affine::scale(len),
            )
        } else {
            (p0, p1, Affine::IDENTITY)
        };
    let mut grad = Gradient::new_linear(start, end).with_stops(stops);
    grad.extend = extend;
    grad.interpolation_cs = cs;
    grad.hue_direction = hue;
    (grad, paint_transform)
}

enum ClampedRange {
    Solid(AlphaColor<Srgb>),
    Span {
        lo: f64,
        hi: f64,
        preserve_left: bool,
        preserve_right: bool,
    },
}

/// 将非重复渐变色标范围夹紧到瓦片/可见区可达参数域 `[dom_lo, dom_hi]`，
/// 消除域外超远色标压垮 4096 纹素 LUT，同时为紧贴域内首末硬切/退化提示预留 `1/256` 外延保护纹素。
fn clamp_non_repeating_range(
    entries: &[ResolvedEntry],
    dom_lo: f64,
    dom_hi: f64,
    cs: ColorSpaceTag,
    allow_below_zero: bool,
    min_span: f64,
) -> ClampedRange {
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    if last_t <= dom_lo {
        return ClampedRange::Solid(
            resolve_edge_pad_color(entries, false, cs).to_alpha_color::<Srgb>(),
        );
    }
    if first_t >= dom_hi {
        return ClampedRange::Solid(
            resolve_edge_pad_color(entries, true, cs).to_alpha_color::<Srgb>(),
        );
    }
    let dom_span = (dom_hi - dom_lo).max(0.0);
    let lo_raw = first_t.max(dom_lo);
    let hi_raw = last_t.min(dom_hi);
    if hi_raw - lo_raw <= (dom_span * 1e-12).max(min_span) {
        let mid = 0.5 * (lo_raw + hi_raw);
        let half = (mid - dom_lo).min(dom_hi - mid).max(0.5 * min_span);
        let (lo, hi) = if half <= dom_span * 1e-12 || half >= 0.5 * dom_span {
            if dom_span >= min_span {
                (dom_lo, dom_hi)
            } else {
                let lo_c = if allow_below_zero {
                    mid - 0.5 * min_span
                } else {
                    (mid - 0.5 * min_span).max(0.0)
                };
                (lo_c, lo_c + min_span)
            }
        } else {
            let lo_c = mid - half;
            if !allow_below_zero && lo_c < 0.0 {
                (0.0, (2.0 * mid).max(min_span))
            } else {
                (lo_c, mid + half)
            }
        };
        return ClampedRange::Span {
            lo,
            hi,
            preserve_left: true,
            preserve_right: true,
        };
    }
    let preserve_left = first_t > dom_lo + dom_span * 1e-12;
    let preserve_right = last_t < dom_hi - dom_span * 1e-12;
    let span = hi_raw - lo_raw;
    let leading_hazard = preserve_left && entries.len() >= 2 && {
        let s = entries[1].pos - first_t;
        s <= span * 1e-5
            || entries[1]
                .hint_before
                .is_some_and(|ha| s > 0.0 && ((ha - first_t) / s).clamp(0.0, 1.0) <= 1e-4)
    };
    let trailing_hazard = preserve_right && entries.len() >= 2 && {
        let prev = entries[entries.len() - 2];
        let s = last_t - prev.pos;
        s <= span * 1e-5
            || entries[entries.len() - 1]
                .hint_before
                .is_some_and(|ha| s > 0.0 && ((ha - prev.pos) / s).clamp(0.0, 1.0) >= 1.0 - 1e-4)
    };
    let pad_denom = if leading_hazard && trailing_hazard {
        254.0
    } else {
        255.0
    };
    let lo = if leading_hazard {
        let l = lo_raw - span / pad_denom;
        if allow_below_zero { l } else { l.max(0.0) }
    } else {
        lo_raw
    };
    let hi = if trailing_hazard {
        hi_raw + span / pad_denom
    } else {
        hi_raw
    };
    ClampedRange::Span {
        lo,
        hi,
        preserve_left,
        preserve_right,
    }
}

fn non_repeating_eval_rect(
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    visible_local_clip: Option<KurboRect>,
) -> KurboRect {
    if repeat.x == BackgroundRepeatAxis::NoRepeat && repeat.y == BackgroundRepeatAxis::NoRepeat {
        visible_local_clip
            .map(|v| tile.intersect(v))
            .filter(|r| r.width() > 0.0 && r.height() > 0.0)
            .unwrap_or(tile)
    } else {
        tile
    }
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

/// 收集重复渐变单周期内的去重作者断点（位置与过渡提示，排除周期末端点避免与下一周期首端重合）。
pub(super) fn unique_period_positions(
    entries: &[ResolvedEntry],
    first_t: f64,
    last_t: f64,
) -> Vec<f64> {
    let mut pts = Vec::with_capacity(entries.len() * 2);
    let span = last_t - first_t;
    let ulp_floor = (first_t.abs().max(last_t.abs()) * 1e-13).max(1e-15);
    let eps = (span * 1e-7).min(1e-9).max(ulp_floor);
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
            visible_local_clip,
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
            visible_local_clip,
        ),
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
            if !axis_len.is_finite() || axis_len <= 0.0 {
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
            if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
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
            let d = deg.to_f64_deg().rem_euclid(360.0);
            if d == 0.0 {
                (0.0, -1.0)
            } else if d == 90.0 {
                (1.0, 0.0)
            } else if d == 180.0 {
                (0.0, 1.0)
            } else if d == 270.0 {
                (-1.0, 0.0)
            } else {
                let rad = d.to_radians();
                (rad.sin(), -rad.cos())
            }
        }
        LinearGradientDirection::ToTop => (0.0, -1.0),
        LinearGradientDirection::ToBottom => (0.0, 1.0),
        LinearGradientDirection::ToLeft => (-1.0, 0.0),
        LinearGradientDirection::ToRight => (1.0, 0.0),
        // CSS Images 3 magic corners：对角关键词的梯度线须垂直于邻角连线 `(w, ±h)`，
        // 故指向右上角 `( +x, -y )` 的单位法向为 `norm(h, -w)`，其余三角同理。
        LinearGradientDirection::ToTopRight => norm_dir(h, -w),
        LinearGradientDirection::ToTopLeft => norm_dir(-h, -w),
        LinearGradientDirection::ToBottomRight => norm_dir(h, w),
        LinearGradientDirection::ToBottomLeft => norm_dir(-h, w),
    }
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

/// 斜向线性渐变在单轴无缝亚像素重复时的精确 1D 投影（低次轴变化走解析无损中线，高次轴变化走精确次轴均值卷积）。
#[allow(clippy::too_many_arguments)]
fn project_diagonal_linear(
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
    let (center_major, major0, major1, major_len, minor_len, d_major, d_minor, axis, major_scale) =
        if project_along_x {
            (
                cx,
                tile.x0,
                tile.x1,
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
                tile.y1,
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
    let dx_blur_phys = if d_major.abs() > 0.0 {
        (minor_len * d_minor / d_major).abs() * major_scale
    } else {
        f64::INFINITY
    };
    let span_ref = if repeating {
        span
    } else {
        (last_t - first_t).abs().max(1.0)
    };
    let minor_negligible = dx_blur_phys < SUBPIXEL_REPEAT_THRESHOLD
        && dt_minor < (if repeating { 0.05 } else { 0.01 }) * span_ref;

    let pt_for = |coord: f64| {
        if project_along_x {
            KurboPoint::new(coord, 0.0)
        } else {
            KurboPoint::new(0.0, coord)
        }
    };

    if !minor_negligible {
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
                t_seeds.sort_by(|a, b| a.total_cmp(b));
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
                let (grad, paint_transform) = make_rescaled_linear(
                    p0,
                    p1,
                    ColorStops::from(stops.as_slice()),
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
                    per_tile_conic_linear: false,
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
        return build_minor_averaged_1d_gradient(
            tile,
            project_along_x,
            seamless_major,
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
        );
    }

    // 解析无损中线 1D 投影（零重采样，完整保留硬切换与宽色域）。
    let pos_at = |t: f64| center_major + (t - 0.5) / s;
    let t_at_0 = 0.5 + (major0 - center_major) * s;
    let t_at_1 = 0.5 + (major1 - center_major) * s;
    let (t_lo, t_hi, rep_p0, rep_p1) = if t_at_0 <= t_at_1 {
        (t_at_0, t_at_1, pt_for(major0), pt_for(major1))
    } else {
        (t_at_1, t_at_0, pt_for(major1), pt_for(major0))
    };

    if repeating {
        let period_log = (pos_at(last_t) - pos_at(first_t)).abs();
        let period_phys = period_log * major_scale;
        if !period_phys.is_finite() || period_phys < SUBPIXEL_REPEAT_THRESHOLD || period_log <= 0.0
        {
            return BuiltGradient::Solid(average_1d_interval(entries, true, t_lo, t_hi, cs, hue));
        }
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(entries, first_t, last_t, cs, hue, false, false);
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
            period_log,
            visible_local_clip,
        );
        let (gradient, paint_transform) =
            make_rescaled_linear(p0, p1, stops, Extend::Repeat, g_cs, g_hue);
        return BuiltGradient::Gradient {
            gradient: Box::new(gradient),
            paint_transform,
            linear_fast: Some(LinearFastPath {
                axis,
                tile_repeat_gradient: None,
            }),
            avg_color: None,
            per_tile_conic_linear: false,
        };
    }

    let (lo, hi, preserve_left, preserve_right) =
        match clamp_non_repeating_range(entries, t_lo, t_hi, cs, true, 0.0) {
            ClampedRange::Solid(c) => return BuiltGradient::Solid(c),
            ClampedRange::Span {
                lo,
                hi,
                preserve_left,
                preserve_right,
            } => (lo, hi, preserve_left, preserve_right),
        };
    let (norm_stops, g_cs, g_hue) =
        materialize_stops_for_range(entries, lo, hi, cs, hue, preserve_left, preserve_right);
    let (gradient, paint_transform) = make_rescaled_linear(
        pt_for(pos_at(lo)),
        pt_for(pos_at(hi)),
        norm_stops,
        Extend::Pad,
        g_cs,
        g_hue,
    );

    let (rep_stops, r_cs, r_hue) =
        materialize_stops_for_range(entries, t_lo, t_hi, cs, hue, false, false);
    let (rep, rep_xf) =
        make_rescaled_linear(rep_p0, rep_p1, rep_stops, Extend::Repeat, r_cs, r_hue);

    BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform,
        linear_fast: Some(LinearFastPath {
            axis,
            tile_repeat_gradient: Some(Box::new((rep, rep_xf))),
        }),
        avg_color: None,
        per_tile_conic_linear: false,
    }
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
    if !axis_len.is_finite() || axis_len <= 0.0 {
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
    if repeating && (!span.is_finite() || span <= 0.0) {
        return Some(BuiltGradient::Solid(
            entries.last()?.color.to_alpha_color::<Srgb>(),
        ));
    }
    let cx = (tile.x0 + tile.x1) * 0.5;
    let cy = (tile.y0 + tile.y1) * 0.5;
    let axis = if dy == 0.0 {
        Some(LinearAxis::Horizontal)
    } else if dx == 0.0 {
        Some(LinearAxis::Vertical)
    } else {
        None
    };

    // 单轴亚像素无缝平铺的斜向线性渐变先交由 1D 投影按主轴周期与次轴卷积判定，避免被 2D Nyquist 提前误折。
    if axis.is_none()
        && let Some((project_along_x, seamless_major)) =
            single_axis_subpixel_mode(tile, repeat, paint_scale)
    {
        return Some(project_diagonal_linear(
            tile,
            project_along_x,
            seamless_major,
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

    if repeating {
        let period_log = axis_len * span;
        let period_phys = paint_scale.linear_period_phys(dx, dy, period_log);
        if !period_phys.is_finite() || period_phys < SUBPIXEL_REPEAT_THRESHOLD || period_log <= 0.0
        {
            return Some(BuiltGradient::Solid(average_linear_tile_2d(
                &entries, true, w, h, dx, dy, axis_len, cs, hue,
            )));
        }
    }

    let avg_color = (w * paint_scale.perp_scale_x() < SUBPIXEL_REPEAT_THRESHOLD
        || h * paint_scale.perp_scale_y() < SUBPIXEL_REPEAT_THRESHOLD)
        .then(|| average_linear_tile_2d(&entries, repeating, w, h, dx, dy, axis_len, cs, hue));

    let (norm_stops, t0, t1, extend, g_cs, g_hue) = if repeating {
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        (stops, first_t, last_t, Extend::Repeat, g_cs, g_hue)
    } else {
        let eval_rect = non_repeating_eval_rect(tile, repeat, visible_local_clip);
        let corner_t = |x: f64, y: f64| 0.5 + ((x - cx) * dx + (y - cy) * dy) / axis_len;
        let ts = [
            corner_t(eval_rect.x0, eval_rect.y0),
            corner_t(eval_rect.x1, eval_rect.y0),
            corner_t(eval_rect.x0, eval_rect.y1),
            corner_t(eval_rect.x1, eval_rect.y1),
        ];
        let dom_lo = ts.into_iter().fold(f64::INFINITY, f64::min);
        let dom_hi = ts.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let (lo, hi, preserve_left, preserve_right) =
            match clamp_non_repeating_range(&entries, dom_lo, dom_hi, cs, true, 0.0) {
                ClampedRange::Solid(c) => return Some(BuiltGradient::Solid(c)),
                ClampedRange::Span {
                    lo,
                    hi,
                    preserve_left,
                    preserve_right,
                } => (lo, hi, preserve_left, preserve_right),
            };
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, lo, hi, cs, hue, preserve_left, preserve_right);
        (stops, lo, hi, Extend::Pad, g_cs, g_hue)
    };

    let base_sx = cx - dx * axis_len * 0.5;
    let base_sy = cy - dy * axis_len * 0.5;
    let (start, end) = if repeating {
        anchor_repeating_linear_segment(
            tile,
            cx,
            cy,
            dx,
            dy,
            axis_len,
            first_t,
            axis_len * span,
            visible_local_clip,
        )
    } else {
        (
            KurboPoint::new(base_sx + dx * axis_len * t0, base_sy + dy * axis_len * t0),
            KurboPoint::new(base_sx + dx * axis_len * t1, base_sy + dy * axis_len * t1),
        )
    };

    let (gradient, paint_transform) =
        make_rescaled_linear(start, end, norm_stops, extend, g_cs, g_hue);

    let linear_fast = axis.map(|axis| {
        let tile_repeat_gradient = if !repeating {
            let (rep_stops, r_cs, r_hue) =
                materialize_stops_for_range(&entries, 0.0, 1.0, cs, hue, false, false);
            let (unit_start, unit_end) = match axis {
                LinearAxis::Horizontal => {
                    if dx >= 0.0 {
                        (KurboPoint::new(tile.x0, 0.0), KurboPoint::new(tile.x1, 0.0))
                    } else {
                        (KurboPoint::new(tile.x1, 0.0), KurboPoint::new(tile.x0, 0.0))
                    }
                }
                LinearAxis::Vertical => {
                    if dy >= 0.0 {
                        (KurboPoint::new(0.0, tile.y0), KurboPoint::new(0.0, tile.y1))
                    } else {
                        (KurboPoint::new(0.0, tile.y1), KurboPoint::new(0.0, tile.y0))
                    }
                }
            };
            let (rep, rep_xf) =
                make_rescaled_linear(unit_start, unit_end, rep_stops, Extend::Repeat, r_cs, r_hue);
            Some(Box::new((rep, rep_xf)))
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
        paint_transform,
        linear_fast,
        avg_color,
        per_tile_conic_linear: false,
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
    visible_local_clip: Option<KurboRect>,
) -> Option<BuiltGradient> {
    let w = tile.width();
    let h = tile.height();
    let (cx, cy, rx, ry) = resolve_radial_geom(shape, size, center, tile);
    if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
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
        if !span.is_finite() || span <= 0.0 {
            return Some(BuiltGradient::Solid(
                entries.last()?.color.to_alpha_color::<Srgb>(),
            ));
        }
    } else if !last_t.is_finite() || last_t <= 0.0 {
        return Some(BuiltGradient::Solid(
            resolve_edge_pad_color(&entries, false, cs).to_alpha_color::<Srgb>(),
        ));
    }

    if let Some((project_along_x, seamless_major)) =
        single_axis_subpixel_mode(tile, repeat, paint_scale)
    {
        return Some(project_radial_1d(
            tile,
            project_along_x,
            seamless_major,
            &entries,
            repeating,
            cx,
            cy,
            rx,
            ry,
            cs,
            hue,
            paint_scale,
        ));
    }

    if repeating {
        let r_max_phys = paint_scale.ellipse_max_radius_phys(rx, ry);
        if !r_max_phys.is_finite() || r_max_phys * span < SUBPIXEL_REPEAT_THRESHOLD {
            return Some(BuiltGradient::Solid(average_radial_tile_2d(
                &entries, true, tile, cx, cy, rx, ry, cs, hue,
            )));
        }
    }

    let avg_color = (w * paint_scale.perp_scale_x() < SUBPIXEL_REPEAT_THRESHOLD
        && h * paint_scale.perp_scale_y() < SUBPIXEL_REPEAT_THRESHOLD)
        .then(|| average_radial_tile_2d(&entries, repeating, tile, cx, cy, rx, ry, cs, hue));

    let (norm_stops, start_r, end_r, extend, g_cs, g_hue) = if repeating {
        let lo = first_t.rem_euclid(span);
        let hi = lo + span;
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        (stops, lo, hi, Extend::Repeat, g_cs, g_hue)
    } else {
        let eval_rect = non_repeating_eval_rect(tile, repeat, visible_local_clip);
        let u0 = (eval_rect.x0 - cx) / rx;
        let u1 = (eval_rect.x1 - cx) / rx;
        let v0 = (eval_rect.y0 - cy) / ry;
        let v1 = (eval_rect.y1 - cy) / ry;
        let u_min = if (u0 <= 0.0 && u1 >= 0.0) || (u0 >= 0.0 && u1 <= 0.0) {
            0.0
        } else {
            u0.abs().min(u1.abs())
        };
        let v_min = if (v0 <= 0.0 && v1 >= 0.0) || (v0 >= 0.0 && v1 <= 0.0) {
            0.0
        } else {
            v0.abs().min(v1.abs())
        };
        let dom_lo = u_min.hypot(v_min);
        let dom_hi = u0.abs().max(u1.abs()).hypot(v0.abs().max(v1.abs()));
        let (lo, hi, preserve_left, preserve_right) =
            match clamp_non_repeating_range(&entries, dom_lo, dom_hi, cs, false, 0.0) {
                ClampedRange::Solid(c) => return Some(BuiltGradient::Solid(c)),
                ClampedRange::Span {
                    lo,
                    hi,
                    preserve_left,
                    preserve_right,
                } => (lo, hi, preserve_left, preserve_right),
            };
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, lo, hi, cs, hue, preserve_left, preserve_right);
        (stops, lo, hi, Extend::Pad, g_cs, g_hue)
    };

    let r_ref = rx.max(ry);
    let dr = end_r - start_r;
    // 局部半径过小（组合大缩放下的极小逻辑瓦片）或过大时，重映射到 `dr == 1.0` 局部空间并通过 `paint_transform` 补偿。
    let need_rescale = r_ref * dr < 1e-2 || r_ref * end_r > 1e30;
    let r_paint = if need_rescale { 1.0 / dr } else { r_ref };
    let sr_f32 = (start_r * r_paint) as f32;
    let er_f32 = (end_r * r_paint) as f32;
    if !sr_f32.is_finite() || !er_f32.is_finite() || er_f32 - sr_f32 <= 1e-5 {
        let eval_rect = non_repeating_eval_rect(tile, repeat, visible_local_clip);
        let mc = eval_rect.center();
        let t_mid = ((mc.x - cx) / rx).hypot((mc.y - cy) / ry);
        return Some(BuiltGradient::Solid(
            eval_entries_at(&entries, t_mid, cs, hue, true).to_alpha_color::<Srgb>(),
        ));
    }
    let is_circle = !need_rescale
        && (rx - ry).abs() <= 1e-4 * r_ref
        && cx.abs().max(cy.abs()) <= 1e4 * (r_ref * dr);
    let (center_pt, paint_transform) = if is_circle {
        (KurboPoint::new(cx, cy), Affine::IDENTITY)
    } else {
        (
            KurboPoint::ZERO,
            Affine::translate((cx, cy)) * Affine::scale_non_uniform(rx / r_paint, ry / r_paint),
        )
    };
    let gradient = Gradient {
        kind: GradientKind::Radial(RadialGradientPosition::new_two_point(
            center_pt, sr_f32, center_pt, er_f32,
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
        per_tile_conic_linear: false,
    })
}

/// 在局部参考点 `eval_center` 处将微小角跨度重复圆锥切向线性化为等周期 `Extend::Repeat` 线性渐变。
#[allow(clippy::too_many_arguments)]
fn linearize_tiny_conic_at(
    entries: &[ResolvedEntry],
    first_t: f64,
    last_t: f64,
    span: f64,
    cx: f64,
    cy: f64,
    from_deg: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    eval_center: KurboPoint,
    anchor: KurboPoint,
) -> (Gradient, Affine) {
    let dx_c = eval_center.x - cx;
    let dy_c = eval_center.y - cy;
    let r_center = dx_c.hypot(dy_c);
    let nx = -dy_c / r_center;
    let ny = dx_c / r_center;
    let period_log = r_center * 2.0 * PI * span;
    let t_center = (dx_c.atan2(-dy_c).to_degrees() - from_deg).rem_euclid(360.0) / 360.0;
    let phase_dist = ((t_center - first_t).rem_euclid(span) / span) * period_log;
    let delta_proj = (anchor.x - eval_center.x) * nx + (anchor.y - eval_center.y) * ny;
    let shift = (phase_dist + delta_proj).rem_euclid(period_log);
    let p0 = KurboPoint::new(anchor.x - nx * shift, anchor.y - ny * shift);
    let p1 = KurboPoint::new(p0.x + nx * period_log, p0.y + ny * period_log);
    let (stops, g_cs, g_hue) =
        materialize_stops_for_range(entries, first_t, last_t, cs, hue, false, false);
    make_rescaled_linear(p0, p1, stops, Extend::Repeat, g_cs, g_hue)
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
    visible_local_clip: Option<KurboRect>,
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
    let from_deg = from_angle.to_f64_deg().rem_euclid(360.0);
    if repeating && (!span.is_finite() || span <= 0.0) {
        return Some(BuiltGradient::Solid(
            entries.last()?.color.to_alpha_color::<Srgb>(),
        ));
    }

    if let Some((project_along_x, seamless_major)) =
        single_axis_subpixel_mode(tile, repeat, paint_scale)
    {
        return Some(project_conic_1d(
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
            paint_scale,
        ));
    }

    if repeating {
        let max_r_phys = paint_scale.conic_max_radius_phys(tile, cx, cy);
        let max_arc_period_phys = max_r_phys * 2.0 * PI * span;
        let angle_span_f32 = (span * 2.0 * PI) as f32;
        if !max_arc_period_phys.is_finite() || max_arc_period_phys < SUBPIXEL_REPEAT_THRESHOLD {
            return Some(BuiltGradient::Solid(average_conic_tile_2d(
                &entries, true, tile, cx, cy, from_deg, cs, hue,
            )));
        }
        if angle_span_f32 <= 1.1e-6 {
            // `vello_common` 拒绝 `angle_span <= 1e-6` 的 Sweep：圆心远离 tile 或远离可见交集时，
            // 扇区曲率误差可忽略，精确降维为等周期重复线性渐变。
            let tile_c = tile.center();
            let r_center = (tile_c.x - cx).hypot(tile_c.y - cy);
            let tile_diag = w.hypot(h);
            if r_center.is_finite() && r_center > 1000.0 * tile_diag && r_center > 0.0 {
                let anchor = visible_local_clip
                    .and_then(|v| {
                        let inter = v.intersect(tile);
                        (inter.width() > 0.0 && inter.height() > 0.0).then_some(inter.center())
                    })
                    .unwrap_or(tile_c);
                let (gradient, paint_transform) = linearize_tiny_conic_at(
                    &entries, first_t, last_t, span, cx, cy, from_deg, cs, hue, tile_c, anchor,
                );
                return Some(BuiltGradient::Gradient {
                    gradient: Box::new(gradient),
                    paint_transform,
                    linear_fast: None,
                    avg_color: None,
                    per_tile_conic_linear: false,
                });
            }
            if let Some(vc) = visible_local_clip {
                let is_tiled = repeat.x != BackgroundRepeatAxis::NoRepeat
                    || repeat.y != BackgroundRepeatAxis::NoRepeat;
                let single_visible_tile = !is_tiled
                    || (tile.x0 <= vc.x0
                        && tile.x1 >= vc.x1
                        && tile.y0 <= vc.y0
                        && tile.y1 >= vc.y1);
                let vis = tile.intersect(vc);
                if vis.width() > 0.0 && vis.height() > 0.0 {
                    let vis_arc_phys =
                        paint_scale.conic_max_radius_phys(vis, cx, cy) * 2.0 * PI * span;
                    let vc_pt = vis.center();
                    let r_v = (vc_pt.x - cx).hypot(vc_pt.y - cy);
                    let v_diag = vis.width().hypot(vis.height());
                    if vis_arc_phys >= SUBPIXEL_REPEAT_THRESHOLD
                        && r_v.is_finite()
                        && r_v > 100.0 * v_diag
                        && r_v > 0.0
                    {
                        let (gradient, paint_transform) = linearize_tiny_conic_at(
                            &entries, first_t, last_t, span, cx, cy, from_deg, cs, hue, vc_pt,
                            vc_pt,
                        );
                        return Some(BuiltGradient::Gradient {
                            gradient: Box::new(gradient),
                            paint_transform,
                            linear_fast: None,
                            avg_color: None,
                            per_tile_conic_linear: !single_visible_tile,
                        });
                    }
                }
                if !single_visible_tile {
                    // 主瓦片落在视口外或邻近圆心但兄弟瓦片可见且可能处于远圆心可分辨区：交由 `emit_gradient_tiles` 逐瓦片重算。
                    let avg =
                        average_conic_tile_2d(&entries, true, tile, cx, cy, from_deg, cs, hue);
                    let c = DynamicColor::from_alpha_color(avg);
                    let placeholder =
                        Gradient::new_linear(KurboPoint::ZERO, KurboPoint::new(1.0, 0.0))
                            .with_stops([
                                ColorStop {
                                    offset: 0.0,
                                    color: c,
                                },
                                ColorStop {
                                    offset: 1.0,
                                    color: c,
                                },
                            ]);
                    return Some(BuiltGradient::Gradient {
                        gradient: Box::new(placeholder),
                        paint_transform: Affine::IDENTITY,
                        linear_fast: None,
                        avg_color: Some(avg),
                        per_tile_conic_linear: true,
                    });
                }
            }
            return Some(BuiltGradient::Solid(average_conic_tile_2d(
                &entries, true, tile, cx, cy, from_deg, cs, hue,
            )));
        }
    }

    let avg_color = (w * paint_scale.perp_scale_x() < SUBPIXEL_REPEAT_THRESHOLD
        && h * paint_scale.perp_scale_y() < SUBPIXEL_REPEAT_THRESHOLD)
        .then(|| average_conic_tile_2d(&entries, repeating, tile, cx, cy, from_deg, cs, hue));

    let (norm_stops, t0, t1, extend, g_cs, g_hue) = if repeating {
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        let lo = first_t.rem_euclid(span);
        (stops, lo, lo + span, Extend::Repeat, g_cs, g_hue)
    } else {
        let (lo, hi, preserve_left, preserve_right) =
            match clamp_non_repeating_range(&entries, 0.0, 1.0, cs, true, 1e-4) {
                ClampedRange::Solid(c) => return Some(BuiltGradient::Solid(c)),
                ClampedRange::Span {
                    lo,
                    hi,
                    preserve_left,
                    preserve_right,
                } => (lo, hi, preserve_left, preserve_right),
            };
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, lo, hi, cs, hue, preserve_left, preserve_right);
        (stops, lo, hi, Extend::Pad, g_cs, g_hue)
    };

    // 始终将 Sweep 圆心置于局部原点并通过 `f64` `paint_transform` 平移/旋转/均匀缩放，
    // 彻底消除 `vello_common` `-center as f32` 截断与着色器 `abs(sample_xy) < 1/4096` 分量清零陷阱。
    let base_rad = (from_deg - 90.0).to_radians();
    let tile_min = w.min(h);
    let max_s = paint_scale.max_scale();
    let eff_min = if max_s.is_finite() && max_s > 1.0 {
        tile_min.min(1.0 / max_s)
    } else {
        tile_min
    };
    let r_max_log = [
        (tile.x0 - cx).hypot(tile.y0 - cy),
        (tile.x1 - cx).hypot(tile.y0 - cy),
        (tile.x0 - cx).hypot(tile.y1 - cy),
        (tile.x1 - cx).hypot(tile.y1 - cy),
    ]
    .into_iter()
    .fold(0.0_f64, f64::max);
    let s_conic = if eff_min > 0.0 && eff_min < 1.0 {
        (eff_min / 100.0).max(r_max_log / 1e30)
    } else {
        1.0
    };
    let mut paint_transform = Affine::translate((cx, cy));
    if base_rad.abs() > 1e-9 {
        paint_transform *= Affine::rotate(base_rad);
    }
    if (s_conic - 1.0).abs() > 1e-12 {
        paint_transform *= Affine::scale(s_conic);
    }

    let start_angle = (t0 * 2.0 * PI) as f32;
    let end_angle = (t1 * 2.0 * PI) as f32;
    let gradient = Gradient {
        kind: GradientKind::Sweep(SweepGradientPosition::new(
            KurboPoint::ZERO,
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
        per_tile_conic_linear: false,
    })
}

fn norm_dir(x: f64, y: f64) -> (f64, f64) {
    let len = x.hypot(y);
    if !len.is_finite() || len <= 0.0 {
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
