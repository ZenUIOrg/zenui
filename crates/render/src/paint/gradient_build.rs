//! CSS 渐变几何构建、色标解析、宽色域无损插值与单轴亚像素 1D 投影。
//!
//! 从 [`super::gradient`] 拆出纯渐变几何与色标计算，保持平铺编排与几何求值职责清晰分离：
//! - 保留未展开的作者色标段（[`ResolvedEntry`]），使 `HueDirection::Longer` 在极坐标色空间
//!   （`hsl`/`hwb`/`lch`/`oklch`）下经裁剪、过渡提示与 `[0, 1]` 外延填充时不再反转圆弧或产生 360° 彩虹；
//! - 单轴亚像素无缝平铺时，斜向线性渐变解析投影为精确 1D 线性渐变（零重采样、保留硬切换与宽色域），
//!   径向/圆锥渐变按显式硬切换与周期节点构造无损 `DynamicColor` 1D 渐变；
//! - 双轴亚像素重复渐变的均色回退严格在单 tile 域 `[0, 1]` 内按重复周期积分。

use std::f64::consts::PI;

use vello_gpu::color::{
    AlphaColor, ColorSpaceTag, DynamicColor, Flags, HueDirection, Missing, Srgb,
};
use vello_gpu::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use vello_gpu::peniko::{
    ColorStop, ColorStops, Extend, Gradient, GradientKind, RadialGradientPosition,
    SweepGradientPosition,
};
use zenui_style::cascade::{
    BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer, GradientColorInterpolation,
    GradientColorSpace, GradientHueDirection, GradientStopColor, GradientStopItem, GradientStopPos,
    LinearGradientDirection, RadialExtent, RadialShape, RadialSize,
};

use super::{color, with_opacity};

/// 亚像素单轴投影阈值（像素）：低于该阈值的无缝重复轴已超过物理像素分辨极限。
pub(super) const SUBPIXEL_REPEAT_THRESHOLD: f64 = 0.5;
const MAX_NONLINEAR_PROJ_CYCLES: usize = 64;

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

/// 经 CSS Images 4 默认首末补齐、前向单调夹紧与线性补齐后的作者色标项（未预展开过渡提示）。
#[derive(Clone, Copy)]
struct ResolvedEntry {
    pos: f64,
    color: DynamicColor,
    /// 位于上一色标与本色标之间的规范化过渡提示绝对位置（已夹紧至 `[prev.pos, self.pos]`）。
    hint_before: Option<f64>,
}

fn map_color_space(cs: GradientColorSpace) -> ColorSpaceTag {
    match cs {
        GradientColorSpace::Default | GradientColorSpace::Srgb => ColorSpaceTag::Srgb,
        GradientColorSpace::SrgbLinear => ColorSpaceTag::LinearSrgb,
        GradientColorSpace::DisplayP3 => ColorSpaceTag::DisplayP3,
        GradientColorSpace::A98Rgb => ColorSpaceTag::A98Rgb,
        GradientColorSpace::ProphotoRgb => ColorSpaceTag::ProphotoRgb,
        GradientColorSpace::Rec2020 => ColorSpaceTag::Rec2020,
        GradientColorSpace::Lab => ColorSpaceTag::Lab,
        GradientColorSpace::Oklab => ColorSpaceTag::Oklab,
        GradientColorSpace::XyzD50 => ColorSpaceTag::XyzD50,
        GradientColorSpace::XyzD65 => ColorSpaceTag::XyzD65,
        GradientColorSpace::Hsl => ColorSpaceTag::Hsl,
        GradientColorSpace::Hwb => ColorSpaceTag::Hwb,
        GradientColorSpace::Lch => ColorSpaceTag::Lch,
        GradientColorSpace::Oklch => ColorSpaceTag::Oklch,
    }
}

fn map_hue_direction(dir: GradientHueDirection) -> HueDirection {
    match dir {
        GradientHueDirection::Shorter => HueDirection::Shorter,
        GradientHueDirection::Longer => HueDirection::Longer,
        GradientHueDirection::Increasing => HueDirection::Increasing,
        GradientHueDirection::Decreasing => HueDirection::Decreasing,
    }
}

/// 极坐标色空间的 `longer hue` 在细分、裁剪与同色外延填充下不满足局部不变性，需按作者原段烘焙。
const fn needs_polar_longer_bake(cs: ColorSpaceTag, hue: HueDirection) -> bool {
    matches!(hue, HueDirection::Longer)
        && matches!(
            cs,
            ColorSpaceTag::Hsl | ColorSpaceTag::Hwb | ColorSpaceTag::Lch | ColorSpaceTag::Oklch
        )
}

/// 将类型化渐变色标转为无损 `DynamicColor`（保留宽色域空间与 CSS Color 4 `none` 缺失分量）。
fn to_dynamic_color(c: GradientStopColor, opacity: f32) -> DynamicColor {
    if let Some((space, ch, alpha)) = c.wide_components() {
        let cs = map_color_space(space);
        let mut missing = Missing::EMPTY;
        if ch[0].is_none() {
            missing.insert(0);
        }
        if ch[1].is_none() {
            missing.insert(1);
        }
        if ch[2].is_none() {
            missing.insert(2);
        }
        let a = match alpha {
            Some(v) => (v * opacity).clamp(0.0, 1.0),
            None => {
                missing.insert(3);
                0.0
            }
        };
        DynamicColor {
            cs,
            flags: Flags::from_missing(missing),
            components: [
                ch[0].unwrap_or(0.0),
                ch[1].unwrap_or(0.0),
                ch[2].unwrap_or(0.0),
                a,
            ],
        }
    } else {
        let rgba = with_opacity(c.to_rgba8().0, opacity);
        DynamicColor::from_alpha_color(color(rgba))
    }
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
    avg_color: AlphaColor<Srgb>,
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

    if repeating {
        // 若沿主轴本身的重复周期也低于物理像素分辨极限，则整条主轴呈均色。
        let period_px = (pos_at(last_t) - pos_at(first_t)).abs();
        if period_px < SUBPIXEL_REPEAT_THRESHOLD {
            return BuiltGradient::Solid(avg_color);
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
            avg_color,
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

    // 针对无缝重复主轴构建按单 tile `[major0, major1]` 精确裁剪的 `Extend::Repeat` 渐变。
    let t_at_0 = 0.5 + (major0 - center_major) * s;
    let t_at_1 = 0.5 + (major1 - center_major) * s;
    let (t_lo, t_hi, rep_p0, rep_p1) = if t_at_0 <= t_at_1 {
        (t_at_0, t_at_1, pt_for(major0), pt_for(major1))
    } else {
        (t_at_1, t_at_0, pt_for(major1), pt_for(major0))
    };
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
        avg_color,
    }
}

/// 径向/圆锥渐变在单轴无缝亚像素重复时的节点保真无损 1D 投影：
/// 保留所有精确反求的硬切换/周期边界节点与原始宽色域插值空间；若主轴周期超过 Nyquist 上限则回退均色。
#[allow(clippy::too_many_arguments)]
fn project_nonlinear_to_1d(
    tile: KurboRect,
    project_along_x: bool,
    seamless_major: bool,
    entries: &[ResolvedEntry],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    avg_color: AlphaColor<Srgb>,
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
        return BuiltGradient::Solid(avg_color);
    }

    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    let bake_longer = needs_polar_longer_bake(cs, hue);
    let base_steps = if repeating {
        ((periods_on_major.ceil() as usize).saturating_mul(16)).clamp(32, 256)
    } else if bake_longer {
        64
    } else {
        32
    };

    let mut knots = Vec::with_capacity(base_steps + 1 + extra_knots.len());
    for k in 0..=base_steps {
        knots.push((k as f64) / (base_steps as f64));
    }
    for &u in extra_knots {
        if u.is_finite() && u > 1e-7 && u < 1.0 - 1e-7 {
            knots.push(u);
        }
    }
    knots.sort_by(|a, b| a.total_cmp(b));
    let mut deduped: Vec<f64> = Vec::with_capacity(knots.len());
    for u in knots {
        if deduped.last().is_none_or(|&prev| (u - prev).abs() > 1e-6) {
            deduped.push(u);
        }
    }
    if let Some(first) = deduped.first_mut() {
        *first = 0.0;
    }
    if let Some(last) = deduped.last_mut() {
        *last = 1.0;
    }

    let eval_side = |t_raw: f64, approaching_from_above: bool| -> DynamicColor {
        let color = if repeating && span > 1e-6 {
            let rem = (t_raw - first_t).rem_euclid(span);
            if rem <= 1e-7 || (span - rem).abs() <= 1e-7 {
                if approaching_from_above {
                    eval_entries_at(entries, first_t, cs, hue, true)
                } else {
                    eval_entries_at(entries, last_t, cs, hue, false)
                }
            } else {
                eval_entries_at(entries, first_t + rem, cs, hue, approaching_from_above)
            }
        } else {
            eval_entries_at(entries, t_raw, cs, hue, approaching_from_above)
        };
        if bake_longer {
            DynamicColor::from_alpha_color(color.to_alpha_color::<Srgb>())
        } else {
            color
        }
    };

    let mut stops = Vec::with_capacity(deduped.len() * 2);
    let eps = 1e-7;
    for (idx, &u) in deduped.iter().enumerate() {
        let t_curr = eval_t_at_u(u);
        if idx == 0 {
            let t_next = eval_t_at_u((u + eps).min(1.0));
            let c_right = if (t_next - t_curr).abs() > 1e-3 {
                eval_side(t_next, true)
            } else {
                eval_side(t_curr, t_next >= t_curr)
            };
            stops.push(ColorStop {
                offset: 0.0,
                color: c_right,
            });
        } else if idx + 1 == deduped.len() {
            let t_prev = eval_t_at_u((u - eps).max(0.0));
            let c_left = if (t_curr - t_prev).abs() > 1e-3 {
                eval_side(t_prev, false)
            } else {
                eval_side(t_curr, t_prev > t_curr)
            };
            stops.push(ColorStop {
                offset: 1.0,
                color: c_left,
            });
        } else {
            let t_prev = eval_t_at_u((u - eps).max(0.0));
            let t_next = eval_t_at_u((u + eps).min(1.0));
            // 若中点 `t_curr` 相对左右邻点存在跳变（如圆锥中心奇点或 `360° -> 0°` 接缝），直接取左右邻点极限。
            let c_left = if (t_curr - t_prev).abs() > 1e-3 {
                eval_side(t_prev, false)
            } else {
                eval_side(t_curr, t_prev > t_curr)
            };
            let c_right = if (t_next - t_curr).abs() > 1e-3 {
                eval_side(t_next, true)
            } else {
                eval_side(t_curr, t_next >= t_curr)
            };
            stops.push(ColorStop {
                offset: u as f32,
                color: c_left,
            });
            if c_left.components != c_right.components || c_left.cs != c_right.cs {
                stops.push(ColorStop {
                    offset: u as f32,
                    color: c_right,
                });
            }
        }
    }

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
    grad.interpolation_cs = if bake_longer { ColorSpaceTag::Srgb } else { cs };
    grad.hue_direction = if bake_longer {
        HueDirection::Shorter
    } else {
        hue
    };
    let tile_repeat_gradient = seamless_major.then(|| Box::new(grad.clone()));
    BuiltGradient::Gradient {
        gradient: Box::new(grad),
        paint_transform: Affine::IDENTITY,
        linear_fast: Some(LinearFastPath {
            axis,
            tile_repeat_gradient,
        }),
        avg_color,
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
    let avg_color = average_stop_color(&entries, repeating, cs, hue);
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
            avg_color,
        ));
    }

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
    if repeating {
        if last_t - first_t <= 1e-6 {
            return Some(BuiltGradient::Solid(
                entries.last()?.color.to_alpha_color::<Srgb>(),
            ));
        }
    } else if last_t <= 1e-9 {
        return Some(BuiltGradient::Solid(
            entries.last()?.color.to_alpha_color::<Srgb>(),
        ));
    }

    let avg_color = average_stop_color(&entries, repeating, cs, hue);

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
        let t_min = a.abs();
        let t_max = eval_t_at_u(0.0).max(eval_t_at_u(1.0));
        let span = last_t - first_t;
        let periods_on_major = if repeating && span > 1e-6 {
            (t_max - t_min).max(0.0) / span
        } else {
            1.0
        };
        let mut extra_knots = Vec::new();
        let u_center = (c_major - major0) / major_len;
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
                if e.pos >= 0.0 {
                    push_t_knots(e.pos);
                }
            }
        } else if periods_on_major <= MAX_NONLINEAR_PROJ_CYCLES as f64 && span > 1e-6 {
            let k_lo = ((t_min - last_t) / span).floor() as i64;
            let k_hi = ((t_max - first_t) / span).ceil() as i64;
            let count = k_hi
                .saturating_sub(k_lo)
                .saturating_add(1)
                .min(MAX_NONLINEAR_PROJ_CYCLES as i64 + 2);
            for step in 0..count {
                let shift = ((k_lo + step) as f64) * span;
                for e in &entries {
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
            avg_color,
            &extra_knots,
            periods_on_major,
            eval_t_at_u,
        ));
    }

    let (norm_stops, start_r, end_r, extend, g_cs, g_hue) = if repeating {
        let span = last_t - first_t;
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
    if repeating && last_t - first_t <= 1e-6 {
        return Some(BuiltGradient::Solid(
            entries.last()?.color.to_alpha_color::<Srgb>(),
        ));
    }
    let avg_color = average_stop_color(&entries, repeating, cs, hue);
    let from_deg = from_angle.to_f64_deg();

    if let Some((project_along_x, seamless_major)) = single_axis_subpixel_mode(tile, repeat) {
        let eval_t_at_u = |u: f64| {
            let (x, y) = if project_along_x {
                (tile.x0 + u * w, tile.y0 + h * 0.5)
            } else {
                (tile.x0 + w * 0.5, tile.y0 + u * h)
            };
            ((x - cx).atan2(-(y - cy)).to_degrees() - from_deg).rem_euclid(360.0) / 360.0
        };
        let span = last_t - first_t;
        let periods_on_major = if repeating && span > 1e-6 {
            1.0 / span
        } else {
            1.0
        };
        let mut extra_knots = Vec::new();
        let u_center = if project_along_x {
            (cx - tile.x0) / w
        } else {
            (cy - tile.y0) / h
        };
        if u_center > 1e-7 && u_center < 1.0 - 1e-7 {
            extra_knots.push(u_center);
        }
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
        // 包含 `0deg`（`t = 0`）圆锥接缝与全部作者/重复周期节点。
        push_angle_knot(0.0);
        if !repeating {
            for e in &entries {
                if (0.0..=1.0).contains(&e.pos) {
                    push_angle_knot(e.pos);
                }
            }
        } else if periods_on_major <= MAX_NONLINEAR_PROJ_CYCLES as f64 && span > 1e-6 {
            let k_lo = (-last_t / span).floor() as i64;
            let k_hi = ((1.0 - first_t) / span).ceil() as i64;
            let count = k_hi
                .saturating_sub(k_lo)
                .saturating_add(1)
                .min(MAX_NONLINEAR_PROJ_CYCLES as i64 + 2);
            for step in 0..count {
                let shift = ((k_lo + step) as f64) * span;
                for e in &entries {
                    let t_shifted = e.pos + shift;
                    if (0.0..=1.0).contains(&t_shifted) {
                        push_angle_knot(t_shifted);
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
            avg_color,
            &extra_knots,
            periods_on_major,
            eval_t_at_u,
        ));
    }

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

fn eval_stop_pos(pos: GradientStopPos, axis_len: f64, is_conic: bool) -> f64 {
    match pos {
        GradientStopPos::Length(lp) => {
            if is_conic {
                f64::from(lp.resolve_px(1.0))
            } else {
                f64::from(lp.resolve_px(axis_len as f32)) / axis_len
            }
        }
        GradientStopPos::Percent(pct) => pct.to_f64_percent() / 100.0,
        GradientStopPos::Angle(deg) => deg.to_f64_deg() / 360.0,
    }
}

/// 按 CSS Images 4 解析作者色标与过渡提示位置：补齐首末默认值、对色标与过渡提示统一执行
/// 单调夹紧（提示同时抬高 `max_pos`）并线性补齐中间未定位色标，保留原始段结构供后续无损求值。
fn resolve_author_entries(
    raw: &[GradientStopItem],
    axis_len: f64,
    is_conic: bool,
    opacity: f32,
) -> Option<Vec<ResolvedEntry>> {
    struct Pending {
        pos: Option<f64>,
        color: DynamicColor,
        hint_before: Option<f64>,
    }
    let mut entries: Vec<Pending> = Vec::with_capacity(raw.len());
    let mut pending_hint: Option<f64> = None;
    for item in raw {
        match *item {
            GradientStopItem::ColorStop { color: c, position } => {
                entries.push(Pending {
                    pos: position.map(|p| eval_stop_pos(p, axis_len, is_conic)),
                    color: to_dynamic_color(c, opacity),
                    hint_before: pending_hint.take(),
                });
            }
            GradientStopItem::Hint(h) => {
                pending_hint = Some(eval_stop_pos(h, axis_len, is_conic));
            }
        }
    }
    if entries.is_empty() {
        return None;
    }
    if entries.len() == 1 {
        let p = entries[0].pos.unwrap_or(0.0);
        return Some(vec![ResolvedEntry {
            pos: p,
            color: entries[0].color,
            hint_before: None,
        }]);
    }
    entries[0].pos.get_or_insert(0.0);
    if let Some(last) = entries.last_mut() {
        last.pos.get_or_insert(1.0);
    }
    // CSS Images 4：过渡提示与显式色标位置共同参与前向单调夹紧，
    // 例如 `red 20%, 80%, blue 50%` 中 `80%` 提示将后续 `50%` 抬升至 `80%`。
    let mut max_pos = entries[0].pos.unwrap_or(0.0);
    for e in &mut entries[1..] {
        if let Some(h) = e.hint_before {
            let clamped = h.max(max_pos);
            e.hint_before = Some(clamped);
            max_pos = clamped;
        }
        if let Some(p) = e.pos {
            let clamped = p.max(max_pos);
            e.pos = Some(clamped);
            max_pos = clamped;
        }
    }
    // 线性补齐中间未定位色标。
    let mut i = 0usize;
    while i < entries.len() {
        if entries[i].pos.is_some() {
            i += 1;
            continue;
        }
        let start_idx = i - 1;
        let mut end_idx = i;
        while end_idx < entries.len() && entries[end_idx].pos.is_none() {
            end_idx += 1;
        }
        let p0 = entries[start_idx].pos.unwrap_or(0.0);
        let p1 = entries[end_idx].pos.unwrap_or(1.0);
        let steps = (end_idx - start_idx) as f64;
        for (k, entry) in entries[(start_idx + 1)..end_idx].iter_mut().enumerate() {
            entry.pos = Some(p0 + (p1 - p0) * ((k + 1) as f64 / steps));
        }
        i = end_idx + 1;
    }
    Some(
        entries
            .into_iter()
            .map(|e| ResolvedEntry {
                pos: e.pos.unwrap_or(1.0),
                color: e.color,
                hint_before: e.hint_before,
            })
            .collect(),
    )
}

/// 按 CSS Images 4 过渡提示曲线在单个作者色标段 `[p0, p1]` 内求值 `t` 处的无损色。
#[allow(clippy::too_many_arguments)]
fn eval_segment_at(
    p0: f64,
    c0: DynamicColor,
    p1: f64,
    c1: DynamicColor,
    hint_abs: Option<f64>,
    t: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> DynamicColor {
    let span = p1 - p0;
    if span <= 1e-9 {
        return c1;
    }
    let x = ((t - p0) / span).clamp(0.0, 1.0);
    let u = if let Some(ha) = hint_abs {
        let h = ((ha - p0) / span).clamp(0.0, 1.0);
        if h <= 1e-4 {
            return c1;
        }
        if h >= 1.0 - 1e-4 {
            return c0;
        }
        if (h - 0.5).abs() > 1e-3 {
            let exp = (0.5_f64).ln() / h.ln();
            x.powf(exp)
        } else {
            x
        }
    } else {
        x
    };
    c0.interpolate(c1, cs, hue).eval(u as f32)
}

/// 在未展开的作者色标列中求值任意位置 `t` 处的无损插值色（`t < first` 取首色，`t > last` 取末色；
/// 命中重合色标簇时按 `prefer_right_on_tie` 取整簇最右或最左侧极限色，同时考虑紧邻退化 0%/100% 过渡提示）。
fn eval_entries_at(
    entries: &[ResolvedEntry],
    t: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    prefer_right_on_tie: bool,
) -> DynamicColor {
    if entries.len() == 1 || t < entries[0].pos - 1e-9 {
        return entries[0].color;
    }
    let last = entries.len() - 1;
    if t > entries[last].pos + 1e-9 {
        return entries[last].color;
    }
    let mut tie_first = None;
    let mut tie_last = None;
    for (idx, e) in entries.iter().enumerate() {
        if (e.pos - t).abs() <= 1e-9 {
            tie_first.get_or_insert(idx);
            tie_last = Some(idx);
        }
    }
    if let (Some(first_idx), Some(last_idx)) = (tie_first, tie_last) {
        if prefer_right_on_tie {
            if last_idx + 1 < entries.len() {
                let next = entries[last_idx + 1];
                let span = next.pos - entries[last_idx].pos;
                if span > 1e-9
                    && let Some(ha) = next.hint_before
                    && ((ha - entries[last_idx].pos) / span).clamp(0.0, 1.0) <= 1e-4
                {
                    return next.color;
                }
            }
            return entries[last_idx].color;
        }
        if first_idx > 0 {
            let prev = entries[first_idx - 1];
            let span = entries[first_idx].pos - prev.pos;
            if span > 1e-9
                && let Some(ha) = entries[first_idx].hint_before
                && ((ha - prev.pos) / span).clamp(0.0, 1.0) >= 1.0 - 1e-4
            {
                return prev.color;
            }
        }
        return entries[first_idx].color;
    }
    for win in entries.windows(2) {
        let e0 = win[0];
        let e1 = win[1];
        if t >= e0.pos && t <= e1.pos {
            if e1.pos - e0.pos <= 1e-9 {
                return if prefer_right_on_tie {
                    e1.color
                } else {
                    e0.color
                };
            }
            return eval_segment_at(
                e0.pos,
                e0.color,
                e1.pos,
                e1.color,
                e1.hint_before,
                t,
                cs,
                hue,
            );
        }
    }
    entries[last].color
}

/// 将作者色标列物化到区间 `[lo, hi]` 并归一化为 `[0.0, 1.0]` 的 `ColorStops`。
///
/// - 当 `hue == HueDirection::Longer` 且 `cs` 为极坐标空间时，按作者原段逐段烘焙至 `Srgb + Shorter`，
///   彻底避免上游 `vello_common` 在细分、裁剪与同色外延填充处产生反向圆弧或 360° 彩虹；
/// - 其他所有色空间与色相方向完整保留无损 `DynamicColor` 与声明的 `(cs, hue)`。
fn materialize_stops_for_range(
    entries: &[ResolvedEntry],
    lo: f64,
    hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    preserve_left_outer: bool,
    preserve_right_outer: bool,
) -> (ColorStops, ColorSpaceTag, HueDirection) {
    let span_all = (hi - lo).max(1e-9);
    let bake = needs_polar_longer_bake(cs, hue);
    let mut out: Vec<ColorStop> = Vec::with_capacity(entries.len() * 2 + 4);
    let push_stop = |out: &mut Vec<ColorStop>, t: f64, c: DynamicColor| {
        let color = if bake {
            DynamicColor::from_alpha_color(c.to_alpha_color::<Srgb>())
        } else {
            c
        };
        out.push(ColorStop {
            offset: ((t - lo) / span_all).clamp(0.0, 1.0) as f32,
            color,
        });
    };

    let first = entries[0];
    let last = entries[entries.len() - 1];

    if bake {
        // 极坐标 `longer hue` 烘焙路径：先输出左外延纯色段，再逐作者原段采样，最后输出右外延纯色段。
        if first.pos > lo + 1e-9 {
            push_stop(&mut out, lo, first.color);
            push_stop(&mut out, first.pos.min(hi), first.color);
        } else if preserve_left_outer && (first.pos - lo).abs() <= 1e-9 {
            push_stop(&mut out, lo, first.color);
        }
        for win in entries.windows(2) {
            let e0 = win[0];
            let e1 = win[1];
            if e1.pos < lo - 1e-9 || e0.pos > hi + 1e-9 {
                continue;
            }
            let seg_span = e1.pos - e0.pos;
            if seg_span <= 1e-9 {
                let p = e0.pos;
                if (p > lo + 1e-9 && p < hi - 1e-9)
                    || (preserve_left_outer && (p - lo).abs() <= 1e-9)
                    || (preserve_right_outer && (p - hi).abs() <= 1e-9)
                {
                    push_stop(&mut out, p, e0.color);
                    push_stop(&mut out, p, e1.color);
                }
                continue;
            }
            let a = e0.pos.max(lo);
            let b = e1.pos.min(hi);
            if b <= a + 1e-12 {
                continue;
            }
            if let Some(ha) = e1.hint_before {
                let h = ((ha - e0.pos) / seg_span).clamp(0.0, 1.0);
                if h <= 1e-4 {
                    push_stop(&mut out, a, e1.color);
                    push_stop(&mut out, b, e1.color);
                    continue;
                }
                if h >= 1.0 - 1e-4 {
                    push_stop(&mut out, a, e0.color);
                    push_stop(&mut out, b, e0.color);
                    continue;
                }
            }
            const STEPS: usize = 24;
            for s in 0..=STEPS {
                let t = a + (b - a) * (s as f64 / STEPS as f64);
                let c = eval_segment_at(
                    e0.pos,
                    e0.color,
                    e1.pos,
                    e1.color,
                    e1.hint_before,
                    t,
                    cs,
                    hue,
                );
                push_stop(&mut out, t, c);
            }
        }
        if last.pos < hi - 1e-9 {
            push_stop(&mut out, last.pos.max(lo), last.color);
            push_stop(&mut out, hi, last.color);
        } else if preserve_right_outer && (last.pos - hi).abs() <= 1e-9 {
            push_stop(&mut out, hi, last.color);
        }
        if out.is_empty() {
            push_stop(&mut out, lo, eval_entries_at(entries, lo, cs, hue, true));
            push_stop(&mut out, hi, eval_entries_at(entries, hi, cs, hue, false));
        }
        return (
            ColorStops::from(out.as_slice()),
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
        );
    }

    // 无损宽色域路径：保留原始 `(cs, hue)`，仅在裁剪端点与非中点过渡提示处补充无损色标。
    if first.pos < lo - 1e-9 || (!preserve_left_outer && (first.pos - lo).abs() <= 1e-9) {
        push_stop(&mut out, lo, eval_entries_at(entries, lo, cs, hue, true));
    } else if first.pos <= hi + 1e-9
        && (preserve_left_outer || (first.pos - lo).abs() > 1e-9)
        && (preserve_right_outer || first.pos < hi - 1e-9)
    {
        push_stop(&mut out, first.pos, first.color);
    }

    for win in entries.windows(2) {
        let e0 = win[0];
        let e1 = win[1];
        if e1.pos < lo - 1e-9 || e0.pos > hi + 1e-9 {
            continue;
        }
        let seg_span = e1.pos - e0.pos;
        if seg_span > 1e-9
            && let Some(ha) = e1.hint_before
        {
            let h = ((ha - e0.pos) / seg_span).clamp(0.0, 1.0);
            if h <= 1e-4 {
                if e0.pos >= lo - 1e-9 && e0.pos < hi - 1e-9 {
                    push_stop(&mut out, e0.pos.max(lo), e1.color);
                }
            } else if h >= 1.0 - 1e-4 {
                if e1.pos > lo + 1e-9 && e1.pos <= hi + 1e-9 {
                    push_stop(&mut out, e1.pos.min(hi), e0.color);
                }
            } else if (h - 0.5).abs() > 1e-3 {
                for s in 1..=7 {
                    let t = e0.pos + seg_span * (f64::from(s) / 8.0);
                    if t > lo + 1e-9 && t < hi - 1e-9 {
                        let c = eval_segment_at(
                            e0.pos,
                            e0.color,
                            e1.pos,
                            e1.color,
                            e1.hint_before,
                            t,
                            cs,
                            hue,
                        );
                        push_stop(&mut out, t, c);
                    }
                }
            }
        }
        if (e1.pos > lo + 1e-9 && e1.pos < hi - 1e-9)
            || (preserve_left_outer && (e1.pos - lo).abs() <= 1e-9)
            || (preserve_right_outer && (e1.pos - hi).abs() <= 1e-9)
        {
            push_stop(&mut out, e1.pos, e1.color);
        }
    }

    if last.pos > hi + 1e-9 || (!preserve_right_outer && (last.pos - hi).abs() <= 1e-9) {
        push_stop(&mut out, hi, eval_entries_at(entries, hi, cs, hue, false));
    }
    if out.is_empty() {
        push_stop(&mut out, lo, eval_entries_at(entries, lo, cs, hue, true));
        push_stop(&mut out, hi, eval_entries_at(entries, hi, cs, hue, false));
    }
    (ColorStops::from(out.as_slice()), cs, hue)
}

/// 在单 tile 域 `[0, 1]` 内做预乘均色积分，供亚像素无缝平铺回退使用：
/// `repeating-*` 按完整周期数 `floor(1 / span)` 与尾段余量加权合成，确保周期大于 `1.0` 时
/// 只采样 tile 可见域 `[0, 1]`、周期远小于 `1.0` 时按整周期无混叠求平均。
fn average_stop_color(
    entries: &[ResolvedEntry],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    const N: usize = 8;
    let first_t = entries.first().map_or(0.0, |e| e.pos);
    let last_t = entries.last().map_or(1.0, |e| e.pos);
    let span = last_t - first_t;

    let mut pr = 0.0_f64;
    let mut pg = 0.0_f64;
    let mut pb = 0.0_f64;
    let mut pa = 0.0_f64;

    let mut sample_interval = |weight: f64, sample_t: &dyn Fn(usize) -> f64| {
        if weight <= 1e-9 {
            return;
        }
        let step_w = weight / (N as f64);
        for i in 0..N {
            let t = sample_t(i);
            let c = eval_entries_at(entries, t, cs, hue, true)
                .to_alpha_color::<Srgb>()
                .premultiply();
            pr += f64::from(c.components[0]) * step_w;
            pg += f64::from(c.components[1]) * step_w;
            pb += f64::from(c.components[2]) * step_w;
            pa += f64::from(c.components[3]) * step_w;
        }
    };

    if repeating && span > 1e-6 {
        let full = (1.0 / span).floor();
        let w_full = (full * span).clamp(0.0, 1.0);
        let rem = (1.0 - w_full).max(0.0);
        sample_interval(w_full, &|i| {
            first_t + span * ((i as f64 + 0.5) / (N as f64))
        });
        sample_interval(rem, &|i| {
            let t = w_full + rem * ((i as f64 + 0.5) / (N as f64));
            first_t + (t - first_t).rem_euclid(span)
        });
    } else {
        sample_interval(1.0, &|i| (i as f64 + 0.5) / (N as f64));
    }

    let a = (pa as f32).clamp(0.0, 1.0);
    if a <= 1e-6 {
        AlphaColor::<Srgb>::TRANSPARENT
    } else {
        AlphaColor::<Srgb>::new([
            ((pr as f32) / a).clamp(0.0, 1.0),
            ((pg as f32) / a).clamp(0.0, 1.0),
            ((pb as f32) / a).clamp(0.0, 1.0),
            a,
        ])
    }
}
