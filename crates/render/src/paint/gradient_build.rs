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
use vello_gpu::peniko::{
    ColorStops, Extend, Gradient, GradientKind, RadialGradientPosition, SweepGradientPosition,
};
use zenui_style::cascade::{
    BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer, GradientColorInterpolation,
    GradientStopItem, LinearGradientDirection, RadialExtent, RadialShape, RadialSize,
};

use super::PaintScale;
use super::gradient::resolve_lp_f64;
use super::gradient_avg::{
    average_1d_interval, average_conic_tile_2d, average_linear_tile_2d, average_radial_tile_2d,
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

/// 亚像素单轴投影与重复周期 Nyquist 阈值（物理像素）。
pub(super) const SUBPIXEL_REPEAT_THRESHOLD: f64 = 0.5;
/// 微小角跨度重复圆锥单平面切向线性化允许的最大相位误差（周期数，`<= 2.5/255` 色差）。
pub(super) const TINY_CONIC_MAX_PHASE_ERR: f64 = 0.01;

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
    },
    /// 微小角跨度重复圆锥（`angle_span_f32 <= 1.1e-6`）在可见区或兄弟瓦片上存在显著扇区曲率，
    /// 由绘制阶段按严格相位误差上界自适应细分切向线性化。
    TinyConic,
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

enum ClampedStops {
    Solid(AlphaColor<Srgb>),
    Range(ColorStops, f64, f64, ColorSpaceTag, HueDirection),
}

/// 将非重复渐变色标范围夹紧到瓦片/可见区可达参数域 `[dom_lo, dom_hi]` 并直接物化色标列表，
/// 消除域外超远色标压垮 4096 纹素 LUT，同时无条件为域内真实外延首末色标预留 `1/256` 保护槽。
fn clamp_and_materialize_non_repeating(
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
    let (lo, hi, preserve_left, preserve_right) =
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
            (lo, hi, true, true)
        } else {
            let preserve_left = first_t > dom_lo + dom_span * 1e-12;
            let preserve_right = last_t < dom_hi - dom_span * 1e-12;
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
            (lo, hi, preserve_left, preserve_right)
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
            let cx = tile.x0 + resolve_lp_f64(center.x, w);
            let cy = tile.y0 + resolve_lp_f64(center.y, h);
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
    let cx = tile.x0 + resolve_lp_f64(center.x, w);
    let cy = tile.y0 + resolve_lp_f64(center.y, h);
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
            resolve_lp_f64(rx_lp, w).max(0.0),
            resolve_lp_f64(ry_lp, h).max(0.0),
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
    let tile_repeat_gradient = if seamless_major {
        if major_covered {
            Some(Box::new((gradient.clone(), paint_transform)))
        } else {
            let (rep_stops, r_cs, r_hue) =
                materialize_stops_for_range(entries, t_lo, t_hi, cs, hue, false, false);
            let (rep, rep_xf) =
                make_rescaled_linear(rep_p0, rep_p1, rep_stops, Extend::Repeat, r_cs, r_hue);
            Some(Box::new((rep, rep_xf)))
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
        let tile_repeat_gradient = if !repeating && seamless_varying {
            if varying_covered {
                Some(Box::new((gradient.clone(), paint_transform)))
            } else {
                let (rep_stops, r_cs, r_hue) =
                    materialize_stops_for_range(&entries, 0.0, 1.0, cs, hue, false, false);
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
    let (norm_stops, start_r, end_r, extend, g_cs, g_hue) = if repeating {
        let lo = first_t.rem_euclid(span);
        let hi = lo + span;
        let (stops, g_cs, g_hue) =
            materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
        (stops, lo, hi, Extend::Repeat, g_cs, g_hue)
    } else {
        let u0 = (eval_rect.x0 - cx) / rx;
        let u1 = (eval_rect.x1 - cx) / rx;
        let v0 = (eval_rect.y0 - cy) / ry;
        let v1 = (eval_rect.y1 - cy) / ry;
        let min_abs_crossing = |a: f64, b: f64| {
            if (a <= 0.0 && b >= 0.0) || (a >= 0.0 && b <= 0.0) {
                0.0
            } else {
                a.abs().min(b.abs())
            }
        };
        let dom_lo = min_abs_crossing(u0, u1).hypot(min_abs_crossing(v0, v1));
        let dom_hi = u0.abs().max(u1.abs()).hypot(v0.abs().max(v1.abs()));
        match clamp_and_materialize_non_repeating(&entries, dom_lo, dom_hi, cs, hue, false, 0.0) {
            ClampedStops::Solid(c) => return Some(BuiltGradient::Solid(c)),
            ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => {
                (stops, lo, hi, Extend::Pad, g_cs, g_hue)
            }
        }
    };

    let dr = end_r - start_r;
    let ec = eval_rect.center();
    let uc = (ec.x - cx) / rx;
    let vc = (ec.y - cy) / ry;
    let rc = uc.hypot(vc);
    // 远心径向（`r0 / dr` 或 `rc / dr > 1e4`）在 GPU 同心径向 `f32` 相消中损失 >13 bit 精度甚至退化为色带/纯色；
    // 当有效矩形上精确椭圆矢高误差受控时，按水平集梯度在 `f64` 局部降维为等值线线性渐变。
    let far_radial_linear = |sagitta_limit: f64| -> Option<(Gradient, Affine)> {
        if !rc.is_finite() || rc <= 0.0 || !dr.is_finite() || dr <= 0.0 {
            return None;
        }
        let nu = uc / rc;
        let nv = vc / rc;
        let hx_u = 0.5 * eval_rect.width() / rx;
        let hy_v = 0.5 * eval_rect.height() / ry;
        let h_r = hx_u * nu.abs() + hy_v * nv.abs();
        let h_t = hx_u * nv.abs() + hy_v * nu.abs();
        let r_min = rc - h_r;
        if !r_min.is_finite() || r_min <= 0.0 {
            return None;
        }
        let sagitta_phase = (h_t / r_min) * (h_t / (2.0 * dr));
        if !sagitta_phase.is_finite() || sagitta_phase > sagitta_limit {
            return None;
        }
        let gx = nu / rx;
        let gy = nv / ry;
        let g_sq = gx * gx + gy * gy;
        if !g_sq.is_finite() || g_sq <= 0.0 {
            return None;
        }
        let (dt0, dt1) = if repeating {
            let phase = (rc - start_r).rem_euclid(dr);
            (-phase, dr - phase)
        } else {
            (start_r - rc, end_r - rc)
        };
        let p0 = KurboPoint::new(ec.x + (dt0 / g_sq) * gx, ec.y + (dt0 / g_sq) * gy);
        let p1 = KurboPoint::new(ec.x + (dt1 / g_sq) * gx, ec.y + (dt1 / g_sq) * gy);
        if !p0.x.is_finite() || !p0.y.is_finite() || !p1.x.is_finite() || !p1.y.is_finite() {
            return None;
        }
        Some(make_rescaled_linear(
            p0,
            p1,
            norm_stops.clone(),
            extend,
            g_cs,
            g_hue,
        ))
    };
    let ratio_far = if repeating { rc / dr } else { start_r / dr };
    if ratio_far.is_finite()
        && ratio_far > 1e4
        && let Some((grad, xf)) = far_radial_linear(0.01)
    {
        return Some(BuiltGradient::Gradient {
            gradient: Box::new(grad),
            paint_transform: xf,
            linear_fast: None,
            avg_color,
        });
    }

    let r_ref = rx.max(ry);
    // 局部半径过小（组合大缩放下的极小逻辑瓦片）或过大时，重映射到 `dr == 1.0` 局部空间并通过 `paint_transform` 补偿。
    let need_rescale = r_ref * dr < 1e-2 || r_ref * end_r > 1e30;
    let r_paint = if need_rescale { 1.0 / dr } else { r_ref };
    let sr_f32 = (start_r * r_paint) as f32;
    let er_f32 = (end_r * r_paint) as f32;
    if !sr_f32.is_finite() || !er_f32.is_finite() || er_f32 - sr_f32 <= 1e-5 {
        if let Some((grad, xf)) = far_radial_linear(0.25) {
            return Some(BuiltGradient::Gradient {
                gradient: Box::new(grad),
                paint_transform: xf,
                linear_fast: None,
                avg_color,
            });
        }
        let t_mid = if repeating {
            first_t + (rc - first_t).rem_euclid(span)
        } else {
            rc
        };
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
    })
}

/// 精确计算将圆锥周期 `span`（圈数）在矩形 `rect` 中心切向线性化后的最大相位误差上界（周期数）。
///
/// 若圆心落入 `rect` 切向包络内（`r_min <= 0`）或输入退化，返回 `None`。
pub(super) fn tiny_conic_phase_err(rect: KurboRect, cx: f64, cy: f64, span: f64) -> Option<f64> {
    if !span.is_finite() || span <= 0.0 || rect.width() < 0.0 || rect.height() < 0.0 {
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
    let angle_err = (h_r / r_c) * (h_t / r_min) + (h_t / r_min).powi(3) / 3.0;
    let phase_err = angle_err / (2.0 * PI * span);
    phase_err.is_finite().then_some(phase_err)
}

/// 在局部参考点 `eval_center` 处将预物化色标列表的微小角跨度重复圆锥切向线性化为等周期 `Extend::Repeat` 线性渐变。
#[allow(clippy::too_many_arguments)]
pub(super) fn linearize_tiny_conic_stops(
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
    let cx = tile.x0 + resolve_lp_f64(center.x, w);
    let cy = tile.y0 + resolve_lp_f64(center.y, h);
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
            // `vello_common` 拒绝 `angle_span <= 1e-6` 且 GPU `xy_to_unit_angle` 在小跨度下误差超周期：
            // 仅当严格相位误差上界 `<= TINY_CONIC_MAX_PHASE_ERR` 时单平面切向线性化，否则交由绘制期自适应细分。
            if tiny_conic_phase_err(tile, cx, cy, span)
                .is_some_and(|e| e <= TINY_CONIC_MAX_PHASE_ERR)
            {
                let tile_c = tile.center();
                let anchor = visible_local_clip
                    .and_then(|v| {
                        let inter = v.intersect(tile);
                        (inter.width() > 0.0 && inter.height() > 0.0).then_some(inter.center())
                    })
                    .unwrap_or(tile_c);
                let (stops, g_cs, g_hue) =
                    materialize_stops_for_range(&entries, first_t, last_t, cs, hue, false, false);
                let (gradient, paint_transform) = linearize_tiny_conic_stops(
                    stops, g_cs, g_hue, first_t, span, cx, cy, from_deg, tile_c, anchor,
                );
                return Some(BuiltGradient::Gradient {
                    gradient: Box::new(gradient),
                    paint_transform,
                    linear_fast: None,
                    avg_color: None,
                });
            }
            if let Some(vc) = visible_local_clip
                && single_visible_tile_axes(tile, repeat, vc) == (true, true)
            {
                let vis = tile.intersect(vc);
                if vis.width() <= 0.0 || vis.height() <= 0.0 {
                    return Some(BuiltGradient::Solid(average_conic_tile_2d(
                        &entries, true, tile, cx, cy, from_deg, cs, hue,
                    )));
                }
                let vis_arc_phys = paint_scale.conic_max_radius_phys(vis, cx, cy) * 2.0 * PI * span;
                if !vis_arc_phys.is_finite() || vis_arc_phys < SUBPIXEL_REPEAT_THRESHOLD {
                    return Some(BuiltGradient::Solid(average_conic_tile_2d(
                        &entries, true, vis, cx, cy, from_deg, cs, hue,
                    )));
                }
                if tiny_conic_phase_err(vis, cx, cy, span)
                    .is_some_and(|e| e <= TINY_CONIC_MAX_PHASE_ERR)
                {
                    let vc_pt = vis.center();
                    let (stops, g_cs, g_hue) = materialize_stops_for_range(
                        &entries, first_t, last_t, cs, hue, false, false,
                    );
                    let (gradient, paint_transform) = linearize_tiny_conic_stops(
                        stops, g_cs, g_hue, first_t, span, cx, cy, from_deg, vc_pt, vc_pt,
                    );
                    return Some(BuiltGradient::Gradient {
                        gradient: Box::new(gradient),
                        paint_transform,
                        linear_fast: None,
                        avg_color: None,
                    });
                }
            }
            return Some(BuiltGradient::TinyConic);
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
        let eval_rect = visible_tile_eval_rect(tile, repeat, visible_local_clip);
        let corner_eps = eval_rect.width().hypot(eval_rect.height()) * 1e-12;
        let center_outside = cx < eval_rect.x0 - corner_eps
            || cx > eval_rect.x1 + corner_eps
            || cy < eval_rect.y0 - corner_eps
            || cy > eval_rect.y1 + corner_eps;
        let mut clamped_domain = (0.0_f64, 1.0_f64, 1e-4_f64);
        if center_outside {
            let ec = eval_rect.center();
            let mid_x = ec.x - cx;
            let mid_y = ec.y - cy;
            let r_c = mid_x.hypot(mid_y);
            if r_c.is_finite() && r_c > 0.0 {
                let tau_center =
                    (mid_x.atan2(-mid_y).to_degrees() - from_deg).rem_euclid(360.0) / 360.0;
                let mut d_min = f64::INFINITY;
                let mut d_max = f64::NEG_INFINITY;
                for (px, py) in [
                    (eval_rect.x0, eval_rect.y0),
                    (eval_rect.x1, eval_rect.y0),
                    (eval_rect.x0, eval_rect.y1),
                    (eval_rect.x1, eval_rect.y1),
                ] {
                    let vx = px - cx;
                    let vy = py - cy;
                    let delta =
                        (mid_x * vy - mid_y * vx).atan2(mid_x * vx + mid_y * vy) / (2.0 * PI);
                    d_min = d_min.min(delta);
                    d_max = d_max.max(delta);
                }
                let u_min = tau_center + d_min;
                let u_max = tau_center + d_max;
                if u_min.is_finite() && u_max.is_finite() && u_max > u_min {
                    let ux = mid_x / r_c;
                    let uy = mid_y / r_c;
                    let h_r =
                        0.5 * eval_rect.width() * ux.abs() + 0.5 * eval_rect.height() * uy.abs();
                    if u_min > 1e-9
                        && u_max < 1.0 - 1e-9
                        && u_max - u_min <= 1e-4
                        && h_r <= r_c * 1e-3
                    {
                        let (stops, lo, hi, g_cs, g_hue) = match clamp_and_materialize_non_repeating(
                            &entries, u_min, u_max, cs, hue, true, 0.0,
                        ) {
                            ClampedStops::Solid(c) => return Some(BuiltGradient::Solid(c)),
                            ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => {
                                (stops, lo, hi, g_cs, g_hue)
                            }
                        };
                        let nx = -uy;
                        let ny = ux;
                        let s0 = r_c * 2.0 * PI * (lo - tau_center);
                        let s1 = r_c * 2.0 * PI * (hi - tau_center);
                        let p0 = KurboPoint::new(ec.x + nx * s0, ec.y + ny * s0);
                        let p1 = KurboPoint::new(ec.x + nx * s1, ec.y + ny * s1);
                        let (gradient, paint_transform) =
                            make_rescaled_linear(p0, p1, stops, Extend::Pad, g_cs, g_hue);
                        return Some(BuiltGradient::Gradient {
                            gradient: Box::new(gradient),
                            paint_transform,
                            linear_fast: None,
                            avg_color,
                        });
                    }
                    if u_min > 1e-4 && u_max < 1.0 - 1e-4 {
                        clamped_domain = (u_min, u_max, 1e-6);
                    }
                }
            }
        }
        let (dom_lo, dom_hi, min_span) = clamped_domain;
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

fn last_stop_rgba(raw_stops: &[GradientStopItem], opacity: f32) -> AlphaColor<Srgb> {
    last_stop_color(raw_stops, opacity).unwrap_or(AlphaColor::<Srgb>::TRANSPARENT)
}

fn last_stop_solid(raw_stops: &[GradientStopItem], opacity: f32) -> Option<BuiltGradient> {
    last_stop_color(raw_stops, opacity).map(BuiltGradient::Solid)
}

#[cfg(test)]
#[path = "tests/gradient_build_tests.rs"]
mod tests;
