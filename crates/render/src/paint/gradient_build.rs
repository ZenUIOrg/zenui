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

use vello_gpu::color::{AlphaColor, ColorSpaceTag, HueDirection, Srgb};
use vello_gpu::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use vello_gpu::peniko::{ColorStops, Extend, Gradient, GradientKind, SweepGradientPosition};
use zenui_style::cascade::{
    BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer, GradientColorInterpolation,
    GradientStopItem, LinearGradientDirection, RadialExtent, RadialShape, RadialSize,
};

use super::PaintScale;
use super::gradient_avg::{
    average_1d_interval, average_conic_tile_2d, average_linear_tile_2d, average_radial_tile_2d,
};
use super::gradient_bands::{
    is_linear_grad_lut_safe, is_linear_stops_lut_safe, is_tile_repeat_lut_safe,
};
use super::gradient_overlay::{
    LeadingOverlay, OverlayPaint, conic_sweep_xf, fan_sector_count, make_rescaled_radial,
    radial_f32_params, try_build_conic_leading_overlay, try_build_radial_leading_overlay,
    try_build_radial_narrow_core,
};
use super::gradient_project::{
    project_conic_1d, project_diagonal_linear_averaged, project_radial_1d,
    single_axis_subpixel_mode,
};
#[cfg(test)]
use super::gradient_stops::MAX_NONLINEAR_PROJ_STOPS;
use super::gradient_stops::{
    ResolvedEntry, eval_entries_at, map_color_space, map_hue_direction,
    materialize_stops_for_range, resolve_author_entries, resolve_edge_pad_color, to_dynamic_color,
};
use super::gradient_subdiv::{
    AdaptivePlan, SWEEP_ANGLE_ULP_TURNS, SWEEP_OCTANT_JUMP_RAD, SWEEP_OCTANT_JUMP_TURNS,
    TINY_CONIC_MAX_PHASE_ERR, conic_angle_err_rad, conic_non_rep_angle_ok, conic_rect_angle_range,
    far_radial_sagitta, far_radial_sagitta_ok, linearize_far_radial, linearize_non_repeating_conic,
    linearize_repeating_conic_stops, min_feature_span_in_range, min_repeating_feature_span,
    radial_domain_on_rect, rect_crosses_conic_seam, tiny_conic_phase_err,
};

/// 亚像素单轴投影与重复周期 Nyquist 阈值（物理像素）。
pub(super) const SUBPIXEL_REPEAT_THRESHOLD: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    },
    /// 超出 GPU 单原语精度（微小角跨度/45° 跳变圆锥、远心径向）时交由 `gradient_subdiv`
    /// 执行有界 BFS 自适应细分与分批 `Compose::Plus` 零接缝合成。
    AdaptiveSubdiv(AdaptivePlan),
    /// `lo == 0` 首段窄于 `1/2048` 或居中超窄非重复径向/圆锥渐变：主画笔绘制外段，精确叠加层绘制内段。
    Layered {
        base_paint: OverlayPaint,
        overlay: Box<LeadingOverlay>,
        avg_color: Option<AlphaColor<Srgb>>,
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

pub(super) enum ClampedStops {
    Solid(AlphaColor<Srgb>),
    Range(ColorStops, f64, f64, ColorSpaceTag, HueDirection),
}

/// 将非重复渐变色标范围夹紧到瓦片/可见区可达参数域 `[dom_lo, dom_hi]` 并直接物化色标列表，
/// 消除域外超远色标压垮 4096 纹素 LUT，同时无条件为域内真实外延首末色标预留 `1/256` 保护槽。
pub(super) fn clamp_and_materialize_non_repeating(
    entries: &[ResolvedEntry],
    dom_lo: f64,
    dom_hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    allow_below_zero: bool,
    min_span: f64,
) -> ClampedStops {
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    if last_t <= dom_lo {
        return ClampedStops::Solid(
            resolve_edge_pad_color(entries, false, cs).to_alpha_color::<Srgb>(),
        );
    }
    if first_t >= dom_hi {
        return ClampedStops::Solid(
            resolve_edge_pad_color(entries, true, cs).to_alpha_color::<Srgb>(),
        );
    }
    let dom_span = (dom_hi - dom_lo).max(0.0);
    let lo_raw = first_t.max(dom_lo);
    let hi_raw = last_t.min(dom_hi);
    let preserve_left = first_t > dom_lo + dom_span * 1e-12;
    let preserve_right = last_t < dom_hi - dom_span * 1e-12;
    let (lo, hi) = if hi_raw - lo_raw <= (dom_span * 1e-12).max(min_span) {
        let step = min_span.max(dom_span * 1e-12);
        if !preserve_left && preserve_right {
            let hi = (hi_raw + step).max(dom_lo + step).min(dom_hi);
            let hi = if hi - dom_lo < step {
                dom_lo + step
            } else {
                hi
            };
            (dom_lo, hi)
        } else if preserve_left && !preserve_right {
            let lo = (lo_raw - step).min(dom_hi - step).max(dom_lo);
            let lo = if dom_hi - lo < step {
                if allow_below_zero {
                    dom_hi - step
                } else {
                    (dom_hi - step).max(0.0)
                }
            } else {
                lo
            };
            (lo, dom_hi)
        } else {
            let mid = 0.5 * (lo_raw + hi_raw);
            let half = (mid - dom_lo).min(dom_hi - mid).max(0.5 * min_span);
            if half <= dom_span * 1e-12 || half >= 0.5 * dom_span {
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
            }
        }
    } else {
        let span = hi_raw - lo_raw;
        // 无条件为域内真实外延首末色标预留 `1/256` 保护槽，确保 `vello_common` 任意 LUT 尺寸（>= 512）
        // 下 `lut[0]` 与 `lut[n - 1]` 永不被窄首段、陡峭过渡提示或极坐标细分覆盖。
        let pad_denom = if preserve_left && preserve_right {
            254.0
        } else {
            255.0
        };
        let lo = if preserve_left {
            let l = lo_raw - span / pad_denom;
            if allow_below_zero { l } else { l.max(0.0) }
        } else {
            lo_raw
        };
        let hi = if preserve_right {
            hi_raw + span / pad_denom
        } else {
            hi_raw
        };
        (lo, hi)
    };
    let (stops, g_cs, g_hue) =
        materialize_stops_for_range(entries, lo, hi, cs, hue, preserve_left, preserve_right);
    ClampedStops::Range(stops, lo, hi, g_cs, g_hue)
}

/// 逐轴判断 `primary_tile` 是否在可见裁剪区 `v` 内唯一生效（不出现其他兄弟瓦片）。
///
/// `Space` 在 `n >= 2` 时按 `origin_rect` 均匀锚定而非 `primary_tile`，故严格排除。
fn single_visible_tile_axes(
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
fn visible_tile_eval_rect(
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

pub(super) fn resolve_linear_dir(direction: LinearGradientDirection, w: f64, h: f64) -> (f64, f64) {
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

pub(super) fn resolve_radial_geom(
    shape: RadialShape,
    size: RadialSize,
    center: zenui_style::cascade::ObjectPositionVal,
    tile: KurboRect,
) -> (f64, f64, f64, f64) {
    let w = tile.width();
    let h = tile.height();
    let cx = tile.x0 + center.x.resolve_px_f64(w);
    let cy = tile.y0 + center.y.resolve_px_f64(h);
    let dx_min = (cx - tile.x0).abs().min((tile.x1 - cx).abs());
    let dx_max = (cx - tile.x0).abs().max((tile.x1 - cx).abs());
    let dy_min = (cy - tile.y0).abs().min((tile.y1 - cy).abs());
    let dy_max = (cy - tile.y0).abs().max((tile.y1 - cy).abs());

    let (rx, ry) = match size {
        RadialSize::CircleRadius(r) => {
            let v = r.to_f64_px().max(0.0);
            (v, v)
        }
        RadialSize::EllipseRadii(rx_lp, ry_lp) => (
            rx_lp.resolve_px_f64(w).max(0.0),
            ry_lp.resolve_px_f64(h).max(0.0),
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
    repeat: BackgroundRepeatLayer,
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
    let major_repeat = if project_along_x { repeat.x } else { repeat.y };
    let seamless_major = matches!(
        major_repeat,
        BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
    );
    let (center_major, major0, major1, minor_len, d_major, d_minor, axis, major_scale) =
        if project_along_x {
            (
                cx,
                tile.x0,
                tile.x1,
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
        return project_diagonal_linear_averaged(
            tile,
            project_along_x,
            seamless_major,
            entries,
            repeating,
            dx,
            dy,
            axis_len,
            cs,
            hue,
            paint_scale,
            visible_local_clip,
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
        };
    }

    let eval_rect = visible_tile_eval_rect(tile, repeat, visible_local_clip);
    let (eval_m0, eval_m1) = if project_along_x {
        (eval_rect.x0, eval_rect.x1)
    } else {
        (eval_rect.y0, eval_rect.y1)
    };
    let et0 = 0.5 + (eval_m0 - center_major) * s;
    let et1 = 0.5 + (eval_m1 - center_major) * s;
    let (dom_lo, dom_hi) = if et0 <= et1 { (et0, et1) } else { (et1, et0) };
    let (norm_stops, lo, hi, g_cs, g_hue) =
        match clamp_and_materialize_non_repeating(entries, dom_lo, dom_hi, cs, hue, true, 0.0) {
            ClampedStops::Solid(c) => return BuiltGradient::Solid(c),
            ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => (stops, lo, hi, g_cs, g_hue),
        };
    let (gradient, paint_transform) = make_rescaled_linear(
        pt_for(pos_at(lo)),
        pt_for(pos_at(hi)),
        norm_stops,
        Extend::Pad,
        g_cs,
        g_hue,
    );

    let major_covered = visible_local_clip.is_some_and(|v| {
        let (cx_ok, cy_ok) = single_visible_tile_axes(tile, repeat, v);
        if project_along_x { cx_ok } else { cy_ok }
    });
    let major_tile_phys = (major1 - major0) * major_scale;
    let tile_repeat_gradient = if seamless_major {
        if major_covered {
            Some(Box::new((gradient.clone(), paint_transform)))
        } else {
            let (rep_stops, r_cs, r_hue) =
                materialize_stops_for_range(entries, t_lo, t_hi, cs, hue, false, false);
            if is_tile_repeat_lut_safe(&rep_stops, r_cs, t_lo, t_hi, lo, hi, major_tile_phys) {
                let (rep, rep_xf) =
                    make_rescaled_linear(rep_p0, rep_p1, rep_stops, Extend::Repeat, r_cs, r_hue);
                Some(Box::new((rep, rep_xf)))
            } else {
                None
            }
        }
    } else {
        None
    };

    BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform,
        linear_fast: Some(LinearFastPath {
            axis,
            tile_repeat_gradient,
        }),
        avg_color: None,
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
        && let Some((project_along_x, _)) = single_axis_subpixel_mode(tile, repeat, paint_scale)
    {
        return Some(project_diagonal_linear(
            tile,
            project_along_x,
            repeat,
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
        let eval_rect = visible_tile_eval_rect(tile, repeat, visible_local_clip);
        let corner_t = |x: f64, y: f64| 0.5 + ((x - cx) * dx + (y - cy) * dy) / axis_len;
        let ts = [
            corner_t(eval_rect.x0, eval_rect.y0),
            corner_t(eval_rect.x1, eval_rect.y0),
            corner_t(eval_rect.x0, eval_rect.y1),
            corner_t(eval_rect.x1, eval_rect.y1),
        ];
        let dom_lo = ts.into_iter().fold(f64::INFINITY, f64::min);
        let dom_hi = ts.into_iter().fold(f64::NEG_INFINITY, f64::max);
        match clamp_and_materialize_non_repeating(&entries, dom_lo, dom_hi, cs, hue, true, 0.0) {
            ClampedStops::Solid(c) => return Some(BuiltGradient::Solid(c)),
            ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => {
                (stops, lo, hi, Extend::Pad, g_cs, g_hue)
            }
        }
    };

    let seg_phys = paint_scale.linear_period_phys(dx, dy, axis_len * (t1 - t0));
    if !is_linear_stops_lut_safe(&norm_stops, g_cs, seg_phys) {
        return Some(BuiltGradient::AdaptiveSubdiv(AdaptivePlan::LinearBands {
            axis,
        }));
    }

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
        let varying_repeat = match axis {
            LinearAxis::Horizontal => repeat.x,
            LinearAxis::Vertical => repeat.y,
        };
        let seamless_varying = matches!(
            varying_repeat,
            BackgroundRepeatAxis::Repeat | BackgroundRepeatAxis::Round
        );
        let varying_covered = visible_local_clip.is_some_and(|v| {
            let (cx_ok, cy_ok) = single_visible_tile_axes(tile, repeat, v);
            match axis {
                LinearAxis::Horizontal => cx_ok,
                LinearAxis::Vertical => cy_ok,
            }
        });
        let varying_tile_phys = match axis {
            LinearAxis::Horizontal => w * paint_scale.perp_scale_x(),
            LinearAxis::Vertical => h * paint_scale.perp_scale_y(),
        };
        let tile_repeat_gradient = if !repeating && seamless_varying {
            if varying_covered {
                Some(Box::new((gradient.clone(), paint_transform)))
            } else {
                let (rep_stops, r_cs, r_hue) =
                    materialize_stops_for_range(&entries, 0.0, 1.0, cs, hue, false, false);
                if is_tile_repeat_lut_safe(&rep_stops, r_cs, 0.0, 1.0, t0, t1, varying_tile_phys) {
                    let (unit_start, unit_end) = match axis {
                        LinearAxis::Horizontal if dx >= 0.0 => {
                            (KurboPoint::new(tile.x0, 0.0), KurboPoint::new(tile.x1, 0.0))
                        }
                        LinearAxis::Horizontal => {
                            (KurboPoint::new(tile.x1, 0.0), KurboPoint::new(tile.x0, 0.0))
                        }
                        LinearAxis::Vertical if dy >= 0.0 => {
                            (KurboPoint::new(0.0, tile.y0), KurboPoint::new(0.0, tile.y1))
                        }
                        LinearAxis::Vertical => {
                            (KurboPoint::new(0.0, tile.y1), KurboPoint::new(0.0, tile.y0))
                        }
                    };
                    let (rep, rep_xf) = make_rescaled_linear(
                        unit_start,
                        unit_end,
                        rep_stops,
                        Extend::Repeat,
                        r_cs,
                        r_hue,
                    );
                    Some(Box::new((rep, rep_xf)))
                } else {
                    None
                }
            }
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

    let eval_rect = visible_tile_eval_rect(tile, repeat, visible_local_clip);
    let mut dom_lo_non_rep = 0.0_f64;
    let mut dom_hi_non_rep = 1.0_f64;
    let (norm_stops, start_r, end_r, extend, g_cs, g_hue) = if repeating {
        let lo = first_t.rem_euclid(span);
        let hi = lo + span;
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        (stops, lo, hi, Extend::Repeat, g_cs, g_hue)
    } else {
        let (dom_lo, dom_hi) = radial_domain_on_rect(eval_rect, cx, cy, rx, ry);
        dom_lo_non_rep = dom_lo;
        dom_hi_non_rep = dom_hi;
        match clamp_and_materialize_non_repeating(&entries, dom_lo, dom_hi, cs, hue, false, 0.0) {
            ClampedStops::Solid(c) => return Some(BuiltGradient::Solid(c)),
            ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => {
                (stops, lo, hi, Extend::Pad, g_cs, g_hue)
            }
        }
    };

    let dr = end_r - start_r;
    let ec = eval_rect.center();
    let rc = ((ec.x - cx) / rx).hypot((ec.y - cy) / ry);
    let sag = far_radial_sagitta(eval_rect, cx, cy, rx, ry, dr);
    let ratio_far = if repeating { rc / dr } else { start_r / dr };
    let f32_collapsed = radial_f32_params(rx, ry, start_r, end_r).is_none();
    // 远心径向（`r0 / dr` 或 `rc / dr > 1e4`）或 `f32` 起止半径塌缩时：
    // 相位误差与硬切物理矢高均受控则直接降维为单平面线性渐变，否则转交切向优先自适应细分。
    let needs_far = (ratio_far.is_finite() && ratio_far > 1e4) || f32_collapsed;
    if needs_far {
        if let Some((sagitta, _, _, sag_rc, nu, nv)) = sag {
            // 仅当整个有效求值矩形的最大局部物理周期低于 Nyquist 阈值时才整盒折叠为面积均值纯色。
            if repeating {
                let max_period_phys =
                    paint_scale.radial_max_period_phys(eval_rect, cx, cy, rx, ry, dr);
                if !max_period_phys.is_finite() || max_period_phys < SUBPIXEL_REPEAT_THRESHOLD {
                    return Some(BuiltGradient::Solid(average_radial_tile_2d(
                        &entries, true, eval_rect, cx, cy, rx, ry, cs, hue,
                    )));
                }
            }
            if far_radial_sagitta_ok(
                sagitta,
                dr,
                rx,
                ry,
                nu,
                nv,
                repeating,
                &entries,
                dom_lo_non_rep,
                dom_hi_non_rep,
                paint_scale,
            ) && let Some((grad, xf)) = linearize_far_radial(
                eval_rect,
                rx,
                ry,
                sag_rc,
                nu,
                nv,
                start_r,
                end_r,
                repeating,
                norm_stops.clone(),
                extend,
                g_cs,
                g_hue,
            ) {
                return Some(BuiltGradient::Gradient {
                    gradient: Box::new(grad),
                    paint_transform: xf,
                    linear_fast: None,
                    avg_color,
                });
            }
            return Some(BuiltGradient::AdaptiveSubdiv(AdaptivePlan::FarRadial));
        }
        if !repeating
            && (f32_collapsed || (start_r > 0.0 && start_r / dr > 1e5))
            && let Some(built) = try_build_radial_narrow_core(
                &entries,
                cx,
                cy,
                rx,
                ry,
                start_r,
                end_r,
                dom_hi_non_rep,
                f32_collapsed,
                cs,
                hue,
                paint_scale,
                avg_color,
            )
        {
            return Some(built);
        }
        if f32_collapsed {
            let t_mid = if repeating {
                first_t + (rc - first_t).rem_euclid(span)
            } else {
                rc
            };
            return Some(BuiltGradient::Solid(
                eval_entries_at(&entries, t_mid, cs, hue, true).to_alpha_color::<Srgb>(),
            ));
        }
    }

    // 非重复径向在 `start_r == 0` 处无法向左外延负半径保护槽；若首段窄于 `1/2048` 且物理可见，
    // 拆分为外段主径向 + 精确椭圆内核叠加层，避免 `vello_common` 4096-LUT 覆盖 `lut[0]`。
    if !repeating
        && start_r <= 1e-12
        && let Some((base_paint, overlay)) = try_build_radial_leading_overlay(
            &entries,
            cx,
            cy,
            rx,
            ry,
            end_r,
            dom_hi_non_rep,
            cs,
            hue,
            paint_scale,
        )
    {
        return Some(BuiltGradient::Layered {
            base_paint,
            overlay: Box::new(overlay),
            avg_color,
        });
    }

    let Some((gradient, paint_transform)) = make_rescaled_radial(
        cx, cy, rx, ry, start_r, end_r, norm_stops, extend, g_cs, g_hue,
    ) else {
        let t_mid = if repeating {
            first_t + (rc - first_t).rem_euclid(span)
        } else {
            rc
        };
        return Some(BuiltGradient::Solid(
            eval_entries_at(&entries, t_mid, cs, hue, true).to_alpha_color::<Srgb>(),
        ));
    };
    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform,
        linear_fast: None,
        avg_color,
    })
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
    let cx = tile.x0 + center.x.resolve_px_f64(w);
    let cy = tile.y0 + center.y.resolve_px_f64(h);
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

    let eval_rect = visible_tile_eval_rect(tile, repeat, visible_local_clip);
    let eval_r_phys = paint_scale.conic_max_radius_phys(eval_rect, cx, cy);

    if repeating {
        let max_r_phys = paint_scale.conic_max_radius_phys(tile, cx, cy);
        let max_arc_period_phys = max_r_phys * 2.0 * PI * span;
        if !max_arc_period_phys.is_finite() || max_arc_period_phys < SUBPIXEL_REPEAT_THRESHOLD {
            return Some(BuiltGradient::Solid(average_conic_tile_2d(
                &entries, true, tile, cx, cy, from_deg, cs, hue,
            )));
        }
        let single_vis = visible_local_clip
            .is_some_and(|vc| single_visible_tile_axes(tile, repeat, vc) == (true, true));
        if single_vis {
            let vis_arc_phys = eval_r_phys * 2.0 * PI * span;
            if !vis_arc_phys.is_finite() || vis_arc_phys < SUBPIXEL_REPEAT_THRESHOLD {
                return Some(BuiltGradient::Solid(average_conic_tile_2d(
                    &entries, true, eval_rect, cx, cy, from_deg, cs, hue,
                )));
            }
        }
        let ms_rep = min_repeating_feature_span(&entries, span);
        let cycles = 1.0 / span;
        let has_seam_disc = !cycles.is_finite() || (cycles - cycles.round()).abs() > 1e-4;
        let angle_span_f32 = (span * 2.0 * PI) as f32;
        let sweep_rejected_or_ulp = angle_span_f32 <= 1.1e-6 || SWEEP_ANGLE_ULP_TURNS > 0.01 * span;
        let sweep_octant_bad =
            SWEEP_OCTANT_JUMP_TURNS > 0.01 * ms_rep && eval_r_phys * SWEEP_OCTANT_JUMP_RAD >= 0.5;
        if sweep_rejected_or_ulp || sweep_octant_bad {
            let try_plane = |rect: KurboRect, anchor: KurboPoint| -> Option<BuiltGradient> {
                if has_seam_disc && rect_crosses_conic_seam(rect, cx, cy, from_deg) {
                    return None;
                }
                if !tiny_conic_phase_err(rect, cx, cy, span)
                    .is_some_and(|e| e <= TINY_CONIC_MAX_PHASE_ERR)
                {
                    return None;
                }
                let (stops, g_cs, g_hue) =
                    materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
                let (gradient, paint_transform) = linearize_repeating_conic_stops(
                    stops,
                    g_cs,
                    g_hue,
                    first_t,
                    span,
                    cx,
                    cy,
                    from_deg,
                    rect.center(),
                    anchor,
                    0,
                );
                Some(BuiltGradient::Gradient {
                    gradient: Box::new(gradient),
                    paint_transform,
                    linear_fast: None,
                    avg_color: None,
                })
            };
            let tile_anchor = visible_local_clip
                .and_then(|v| {
                    let inter = v.intersect(tile);
                    (inter.width() > 0.0 && inter.height() > 0.0).then_some(inter.center())
                })
                .unwrap_or_else(|| tile.center());
            if let Some(built) = try_plane(tile, tile_anchor) {
                return Some(built);
            }
            if single_vis && let Some(built) = try_plane(eval_rect, eval_rect.center()) {
                return Some(built);
            }
            if sweep_rejected_or_ulp
                || tiny_conic_phase_err(eval_rect, cx, cy, span).is_some_and(|e| e <= 40.0)
            {
                return Some(BuiltGradient::AdaptiveSubdiv(AdaptivePlan::RepeatingConic));
            }
            return Some(BuiltGradient::AdaptiveSubdiv(
                AdaptivePlan::RepeatingConicSweepFan {
                    sectors: fan_sector_count(span, ms_rep, eval_r_phys),
                },
            ));
        }
    }

    let avg_color = (w * paint_scale.perp_scale_x() < SUBPIXEL_REPEAT_THRESHOLD
        && h * paint_scale.perp_scale_y() < SUBPIXEL_REPEAT_THRESHOLD)
        .then(|| average_conic_tile_2d(&entries, repeating, tile, cx, cy, from_deg, cs, hue));

    let mut dom_hi_non_rep = 1.0_f64;
    let (norm_stops, t0, t1, extend, g_cs, g_hue) = if repeating {
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        let lo = first_t.rem_euclid(span);
        (stops, lo, lo + span, Extend::Repeat, g_cs, g_hue)
    } else {
        let mut clamped_domain = (0.0_f64, 1.0_f64, 1e-4_f64);
        let range_inaccurate = |lo: f64, hi: f64, check_lut: bool| -> Option<(f64, bool)> {
            let ms = min_feature_span_in_range(&entries, lo, hi)?;
            let dom_w = (hi - lo).max(0.0);
            let bad = (dom_w <= 1e-4)
                || (eval_r_phys * SWEEP_OCTANT_JUMP_RAD >= 0.5
                    && SWEEP_OCTANT_JUMP_TURNS > 0.01 * ms)
                || SWEEP_ANGLE_ULP_TURNS > 0.01 * ms.max(dom_w)
                || (check_lut && ms < dom_w / 2048.0 && eval_r_phys * 2.0 * PI * ms >= 0.25);
            Some((ms, bad))
        };
        if let Some((tau_c, u_min, u_max, r_c)) =
            conic_rect_angle_range(eval_rect, cx, cy, from_deg)
        {
            if rect_crosses_conic_seam(eval_rect, cx, cy, from_deg) {
                let (pos_hi, neg_lo) = if u_min < 0.0 {
                    (u_max.clamp(0.0, 1.0), (1.0 + u_min).clamp(0.0, 1.0))
                } else if u_max > 1.0 {
                    ((u_max - 1.0).clamp(0.0, 1.0), u_min.clamp(0.0, 1.0))
                } else {
                    (u_max.clamp(0.0, 1.0), u_min.clamp(0.0, 1.0))
                };
                if (pos_hi > 1e-12 && range_inaccurate(0.0, pos_hi, true).is_some_and(|(_, b)| b))
                    || (neg_lo < 1.0 - 1e-12
                        && range_inaccurate(neg_lo, 1.0, true).is_some_and(|(_, b)| b))
                {
                    return Some(BuiltGradient::AdaptiveSubdiv(
                        AdaptivePlan::NonRepeatingConic,
                    ));
                }
            } else {
                let lo = u_min.clamp(0.0, 1.0);
                let hi = u_max.clamp(0.0, 1.0);
                let Some((ms, sweep_inaccurate)) = range_inaccurate(lo, hi, true) else {
                    return Some(BuiltGradient::Solid(
                        eval_entries_at(&entries, tau_c, cs, hue, true).to_alpha_color::<Srgb>(),
                    ));
                };
                if sweep_inaccurate {
                    let err_rad = conic_angle_err_rad(eval_rect, cx, cy);
                    if err_rad.is_some_and(|er| conic_non_rep_angle_ok(er, eval_r_phys, ms)) {
                        match linearize_non_repeating_conic(
                            &entries,
                            eval_rect.center(),
                            cx,
                            cy,
                            lo,
                            hi,
                            tau_c,
                            r_c,
                            cs,
                            hue,
                        ) {
                            Ok((gradient, paint_transform))
                                if is_linear_grad_lut_safe(
                                    &gradient,
                                    paint_transform,
                                    paint_scale,
                                ) =>
                            {
                                return Some(BuiltGradient::Gradient {
                                    gradient: Box::new(gradient),
                                    paint_transform,
                                    linear_fast: None,
                                    avg_color,
                                });
                            }
                            Err(c) => return Some(BuiltGradient::Solid(c)),
                            Ok(_) => {}
                        }
                    }
                    return Some(BuiltGradient::AdaptiveSubdiv(
                        AdaptivePlan::NonRepeatingConic,
                    ));
                }
                if lo > 1e-4 && hi < 1.0 - 1e-4 {
                    clamped_domain = (lo, hi, 1e-6);
                }
            }
        } else {
            let Some(ms) = min_feature_span_in_range(&entries, 0.0, 1.0) else {
                return Some(BuiltGradient::Solid(
                    eval_entries_at(&entries, 0.5, cs, hue, true).to_alpha_color::<Srgb>(),
                ));
            };
            let active_span = (last_t.min(1.0) - first_t.max(0.0)).max(0.0);
            let centered_bad = (active_span <= 1e-4
                && eval_r_phys * 2.0 * PI * active_span.max(1e-4) >= 0.5)
                || (active_span <= 1e-4 && eval_r_phys * 2.0 * PI * active_span >= 0.25)
                || (eval_r_phys * SWEEP_OCTANT_JUMP_RAD >= 0.5
                    && SWEEP_OCTANT_JUMP_TURNS > 0.01 * ms)
                || SWEEP_ANGLE_ULP_TURNS > 0.01 * ms.max(active_span)
                || (ms < 1.0 / 2048.0 && eval_r_phys * 2.0 * PI * ms >= 0.25);
            if centered_bad {
                // 优先保留 `lo == 0` 3 片旋转 `ConicWedge` 快路径（仅当外段 `[t_split, hi]` 自身无八分跳变/LUT 压垮）。
                if first_t <= 1e-12 {
                    let paint_transform = conic_sweep_xf(tile, cx, cy, from_deg, paint_scale);
                    if let ClampedStops::Range(_, lo, hi, _, _) =
                        clamp_and_materialize_non_repeating(&entries, 0.0, 1.0, cs, hue, true, 1e-4)
                        && lo <= 1e-12
                        && let Some((base_paint, overlay)) = try_build_conic_leading_overlay(
                            &entries,
                            cx,
                            cy,
                            from_deg,
                            hi,
                            1.0,
                            cs,
                            hue,
                            eval_r_phys,
                            paint_transform,
                        )
                        && let LeadingOverlay::ConicWedge { t_split, .. } = &overlay
                        && range_inaccurate(*t_split, hi, true).is_none_or(|(_, b)| !b)
                    {
                        return Some(BuiltGradient::Layered {
                            base_paint,
                            overlay: Box::new(overlay),
                            avg_color,
                        });
                    }
                }
                return Some(BuiltGradient::AdaptiveSubdiv(
                    AdaptivePlan::NonRepeatingConic,
                ));
            }
        }
        let (dom_lo, dom_hi, min_span) = clamped_domain;
        dom_hi_non_rep = dom_hi;
        match clamp_and_materialize_non_repeating(&entries, dom_lo, dom_hi, cs, hue, true, min_span)
        {
            ClampedStops::Solid(c) => return Some(BuiltGradient::Solid(c)),
            ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => {
                (stops, lo, hi, Extend::Pad, g_cs, g_hue)
            }
        }
    };

    // 始终将 Sweep 圆心置于局部原点并通过 `f64` `paint_transform` 平移/旋转/均匀缩放，
    // 彻底消除 `vello_common` `-center as f32` 截断与着色器 `abs(sample_xy) < 1/4096` 分量清零陷阱。
    let paint_transform = conic_sweep_xf(tile, cx, cy, from_deg, paint_scale);

    if !repeating
        && t0 <= 1e-12
        && let Some((base_paint, overlay)) = try_build_conic_leading_overlay(
            &entries,
            cx,
            cy,
            from_deg,
            t1,
            dom_hi_non_rep,
            cs,
            hue,
            eval_r_phys,
            paint_transform,
        )
    {
        return Some(BuiltGradient::Layered {
            base_paint,
            overlay: Box::new(overlay),
            avg_color,
        });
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

fn last_stop_color(raw_stops: &[GradientStopItem], opacity: f32) -> Option<AlphaColor<Srgb>> {
    raw_stops.iter().rev().find_map(|item| match item {
        GradientStopItem::ColorStop { color: c, .. } => {
            Some(to_dynamic_color(*c, opacity).to_alpha_color::<Srgb>())
        }
        GradientStopItem::Hint(_) => None,
    })
}

pub(super) fn last_stop_rgba(raw_stops: &[GradientStopItem], opacity: f32) -> AlphaColor<Srgb> {
    last_stop_color(raw_stops, opacity).unwrap_or(AlphaColor::<Srgb>::TRANSPARENT)
}

fn last_stop_solid(raw_stops: &[GradientStopItem], opacity: f32) -> Option<BuiltGradient> {
    last_stop_color(raw_stops, opacity).map(BuiltGradient::Solid)
}

#[cfg(test)]
#[path = "tests/gradient_build_tests.rs"]
mod tests;
