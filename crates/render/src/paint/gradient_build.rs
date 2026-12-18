//! CSS 渐变几何构建、色标解析、宽色域无损插值与单轴亚像素 1D 投影。
//!
//! 从 [`super::gradient`] 拆出纯渐变几何与色标计算，保持平铺编排与几何求值职责清晰分离。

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

/// 当二维渐变恰好在一条无缝重复轴上低于像素分辨极限（`< 0.5px`）而另一轴正常（`>= 0.5px`）时，
/// 沿亚像素轴做 4 点预乘均值投影，生成等价的 1D 轴对齐线性渐变，既保留大轴视觉渐变又消除无界平铺截断。
#[allow(clippy::too_many_arguments)]
fn try_subpixel_1d_projection(
    tile: KurboRect,
    repeat: BackgroundRepeatLayer,
    resolved: &[(f64, DynamicColor)],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    avg_color: AlphaColor<Srgb>,
    eval_t: impl Fn(f64, f64) -> f64,
) -> Option<BuiltGradient> {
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
    let (project_along_x, seamless_major) =
        if seamless_y && h < SUBPIXEL_REPEAT_THRESHOLD && w >= SUBPIXEL_REPEAT_THRESHOLD {
            (true, seamless_x)
        } else if seamless_x && w < SUBPIXEL_REPEAT_THRESHOLD && h >= SUBPIXEL_REPEAT_THRESHOLD {
            (false, seamless_y)
        } else {
            return None;
        };

    const MAJOR_SAMPLES: usize = 32;
    const MINOR_SAMPLES: usize = 4;
    let first_t = resolved.first()?.0;
    let last_t = resolved.last()?.0;
    let span = last_t - first_t;
    let mut stops = Vec::with_capacity(MAJOR_SAMPLES + 1);
    for k in 0..=MAJOR_SAMPLES {
        let offset = (k as f64) / (MAJOR_SAMPLES as f64);
        let prefer_right = k < MAJOR_SAMPLES;
        let mut pr = 0.0_f32;
        let mut pg = 0.0_f32;
        let mut pb = 0.0_f32;
        let mut pa = 0.0_f32;
        for j in 0..MINOR_SAMPLES {
            let sub = (j as f64 + 0.5) / (MINOR_SAMPLES as f64);
            let (x, y) = if project_along_x {
                (tile.x0 + offset * w, tile.y0 + sub * h)
            } else {
                (tile.x0 + sub * w, tile.y0 + offset * h)
            };
            let mut t = eval_t(x, y);
            if repeating && span > 1e-6 {
                t = first_t + (t - first_t).rem_euclid(span);
            }
            let c = eval_stop_list_at(resolved, t, cs, hue, prefer_right)
                .to_alpha_color::<Srgb>()
                .premultiply();
            pr += c.components[0];
            pg += c.components[1];
            pb += c.components[2];
            pa += c.components[3];
        }
        let inv = 1.0 / (MINOR_SAMPLES as f32);
        let a = (pa * inv).clamp(0.0, 1.0);
        let srgb = if a <= 1e-6 {
            AlphaColor::<Srgb>::TRANSPARENT
        } else {
            AlphaColor::<Srgb>::new([
                (pr * inv / a).clamp(0.0, 1.0),
                (pg * inv / a).clamp(0.0, 1.0),
                (pb * inv / a).clamp(0.0, 1.0),
                a,
            ])
        };
        stops.push(ColorStop {
            offset: offset as f32,
            color: DynamicColor::from_alpha_color(srgb),
        });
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
    grad.interpolation_cs = ColorSpaceTag::Srgb;
    let tile_repeat_gradient = seamless_major.then(|| Box::new(grad.clone()));
    Some(BuiltGradient::Gradient {
        gradient: Box::new(grad),
        paint_transform: Affine::IDENTITY,
        linear_fast: Some(LinearFastPath {
            axis,
            tile_repeat_gradient,
        }),
        avg_color,
    })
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
    let resolved = resolve_stops(raw_stops, axis_len, false, cs, hue, opacity)?;
    if resolved.len() == 1 {
        return Some(BuiltGradient::Solid(resolved[0].1.to_alpha_color::<Srgb>()));
    }
    let first_t = resolved.first()?.0;
    let last_t = resolved.last()?.0;
    if repeating && last_t - first_t <= 1e-6 {
        return Some(BuiltGradient::Solid(
            resolved.last()?.1.to_alpha_color::<Srgb>(),
        ));
    }
    let avg_color = average_stop_color(&resolved, repeating, cs, hue);
    let cx = (tile.x0 + tile.x1) * 0.5;
    let cy = (tile.y0 + tile.y1) * 0.5;
    let axis = if dy.abs() <= 1e-9 {
        Some(LinearAxis::Horizontal)
    } else if dx.abs() <= 1e-9 {
        Some(LinearAxis::Vertical)
    } else {
        None
    };

    // 斜向线性渐变若恰好在单轴上亚像素无缝平铺，将其投影到另一大轴以保留大轴色彩过渡。
    if axis.is_none()
        && let Some(projected) = try_subpixel_1d_projection(
            tile,
            repeat,
            &resolved,
            repeating,
            cs,
            hue,
            avg_color,
            |x, y| ((x - cx) * dx + (y - cy) * dy) / axis_len + 0.5,
        )
    {
        return Some(projected);
    }

    let (norm_stops, t0, t1, extend) = if repeating {
        (
            renormalize_stops(&resolved, first_t, last_t),
            first_t,
            last_t,
            Extend::Repeat,
        )
    } else if first_t < 0.0 || last_t > 1.0 {
        let lo = first_t.min(0.0);
        let hi = last_t.max(1.0);
        (renormalize_stops(&resolved, lo, hi), lo, hi, Extend::Pad)
    } else {
        (to_color_stops(&resolved), 0.0, 1.0, Extend::Pad)
    };

    let base_sx = cx - dx * axis_len * 0.5;
    let base_sy = cy - dy * axis_len * 0.5;
    let start = KurboPoint::new(base_sx + dx * axis_len * t0, base_sy + dy * axis_len * t0);
    let end = KurboPoint::new(base_sx + dx * axis_len * t1, base_sy + dy * axis_len * t1);

    let mut gradient = Gradient::new_linear(start, end).with_stops(norm_stops);
    gradient.extend = extend;
    gradient.interpolation_cs = cs;
    gradient.hue_direction = hue;

    let linear_fast = axis.map(|axis| {
        let tile_repeat_gradient = if !repeating {
            let unit_stops = clip_stops_to_range(&resolved, 0.0, 1.0, cs, hue);
            let unit_start = KurboPoint::new(base_sx, base_sy);
            let unit_end = KurboPoint::new(base_sx + dx * axis_len, base_sy + dy * axis_len);
            let mut rep =
                Gradient::new_linear(unit_start, unit_end).with_stops(to_color_stops(&unit_stops));
            rep.extend = Extend::Repeat;
            rep.interpolation_cs = cs;
            rep.hue_direction = hue;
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
    let resolved = resolve_stops(raw_stops, rx, false, cs, hue, opacity)?;
    if resolved.len() == 1 {
        return Some(BuiltGradient::Solid(resolved[0].1.to_alpha_color::<Srgb>()));
    }
    let first_t = resolved.first()?.0;
    let last_t = resolved.last()?.0;
    let mut clipped_non_neg: Option<Vec<(f64, DynamicColor)>> = None;
    let (norm_stops, start_r, end_r, extend) = if repeating {
        let span = last_t - first_t;
        if span <= 1e-6 {
            return Some(BuiltGradient::Solid(
                resolved.last()?.1.to_alpha_color::<Srgb>(),
            ));
        }
        let mut lo = first_t;
        let mut hi = last_t;
        if lo < 0.0 {
            let shift = (-lo / span).ceil() * span;
            lo += shift;
            hi += shift;
        }
        (
            renormalize_stops(&resolved, first_t, last_t),
            lo,
            hi,
            Extend::Repeat,
        )
    } else {
        // CSS Images 3：径向渐变负半径色标本身不绘制，但参与 `r = 0` 处跨越段的颜色插值；
        // 仅裁剪左端 `< 0` 区域，完整保留 `hi` 处硬切换色标供 `Extend::Pad` 外延。
        if last_t <= 1e-9 {
            return Some(BuiltGradient::Solid(
                resolved.last()?.1.to_alpha_color::<Srgb>(),
            ));
        }
        let hi = last_t.max(1.0);
        if first_t < 0.0 {
            let mut clipped = Vec::with_capacity(resolved.len() + 1);
            clipped.push((0.0, eval_stop_list_at(&resolved, 0.0, cs, hue, true)));
            for &(t, c) in &resolved {
                if t > 1e-9 {
                    clipped.push((t, c));
                }
            }
            let stops = renormalize_stops(&clipped, 0.0, hi);
            clipped_non_neg = Some(clipped);
            (stops, 0.0, hi, Extend::Pad)
        } else {
            (renormalize_stops(&resolved, 0.0, hi), 0.0, hi, Extend::Pad)
        }
    };
    let eval_stops = clipped_non_neg.as_deref().unwrap_or(&resolved);
    let avg_color = average_stop_color(eval_stops, repeating, cs, hue);

    if let Some(projected) = try_subpixel_1d_projection(
        tile,
        repeat,
        eval_stops,
        repeating,
        cs,
        hue,
        avg_color,
        |x, y| ((x - cx) / rx).hypot((y - cy) / ry),
    ) {
        return Some(projected);
    }

    // 用单位圆径向渐变 + 仿射缩放实现精确椭圆径向渐变（正圆时直接写圆心与半径，无需仿射变换）。
    let mut gradient = Gradient {
        kind: GradientKind::Radial(RadialGradientPosition::new_two_point(
            KurboPoint::ZERO,
            start_r as f32,
            KurboPoint::ZERO,
            end_r as f32,
        )),
        extend,
        interpolation_cs: cs,
        hue_direction: hue,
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
    let resolved = resolve_stops(raw_stops, 1.0, true, cs, hue, opacity)?;
    if resolved.len() == 1 {
        return Some(BuiltGradient::Solid(resolved[0].1.to_alpha_color::<Srgb>()));
    }
    let first_t = resolved.first()?.0;
    let last_t = resolved.last()?.0;
    let (norm_stops, t0, t1, extend) = if repeating {
        let span = last_t - first_t;
        if span <= 1e-6 {
            return Some(BuiltGradient::Solid(
                resolved.last()?.1.to_alpha_color::<Srgb>(),
            ));
        }
        (
            renormalize_stops(&resolved, first_t, last_t),
            first_t,
            last_t,
            Extend::Repeat,
        )
    } else if first_t < 0.0 || last_t > 1.0 {
        let lo = first_t.min(0.0);
        let hi = last_t.max(1.0);
        (renormalize_stops(&resolved, lo, hi), lo, hi, Extend::Pad)
    } else {
        (to_color_stops(&resolved), 0.0, 1.0, Extend::Pad)
    };
    let avg_color = average_stop_color(&resolved, repeating, cs, hue);
    let from_deg = from_angle.to_f64_deg();

    if let Some(projected) = try_subpixel_1d_projection(
        tile,
        repeat,
        &resolved,
        repeating,
        cs,
        hue,
        avg_color,
        |x, y| ((x - cx).atan2(-(y - cy)).to_degrees() - from_deg).rem_euclid(360.0) / 360.0,
    ) {
        return Some(projected);
    }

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
        interpolation_cs: cs,
        hue_direction: hue,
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

/// 按 CSS Images 4 解析色标与过渡提示位置：补齐首末默认值、对色标与过渡提示统一执行
/// 单调夹紧（提示同时抬高 `max_pos`）、线性补齐中间未定位色标，并展开过渡提示为分段色标。
fn resolve_stops(
    raw: &[GradientStopItem],
    axis_len: f64,
    is_conic: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    opacity: f32,
) -> Option<Vec<(f64, DynamicColor)>> {
    struct Entry {
        pos: Option<f64>,
        color: DynamicColor,
        hint_before: Option<f64>,
    }
    let mut entries: Vec<Entry> = Vec::with_capacity(raw.len());
    let mut pending_hint: Option<f64> = None;
    for item in raw {
        match *item {
            GradientStopItem::ColorStop { color: c, position } => {
                entries.push(Entry {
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
        return Some(vec![(p, entries[0].color)]);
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
    // Step 3：线性补齐中间未定位色标。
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

    // 展开颜色过渡提示（color hint）为 7 段分段近似曲线，全程保持无损 `DynamicColor`。
    let mut out: Vec<(f64, DynamicColor)> = Vec::with_capacity(entries.len());
    for (idx, e) in entries.iter().enumerate() {
        let p1 = e.pos.unwrap_or(1.0);
        if idx > 0
            && let Some(hint_abs) = e.hint_before
        {
            let (p0, c0) = *out.last().expect("previous stop");
            let span = p1 - p0;
            if span > 1e-6 {
                let h = ((hint_abs - p0) / span).clamp(0.0, 1.0);
                if h <= 1e-4 {
                    out.push((p0, e.color));
                } else if h >= 1.0 - 1e-4 {
                    out.push((p1, c0));
                } else if (h - 0.5).abs() > 1e-3 {
                    let exp = (0.5_f64).ln() / h.ln();
                    let interp = c0.interpolate(e.color, cs, hue);
                    for s in 1..=7 {
                        let x = f64::from(s) / 8.0;
                        let t = x.powf(exp) as f32;
                        out.push((p0 + span * x, interp.eval(t)));
                    }
                }
            }
        }
        out.push((p1, e.color));
    }
    Some(out)
}

/// 在已单调色标列中求值任意位置 `t` 处的无损插值色（`t < first` 取首色，`t > last` 取末色；
/// 命中任意重合色标簇时按 `prefer_right_on_tie` 取整簇最右或最左侧极限色）。
fn eval_stop_list_at(
    stops: &[(f64, DynamicColor)],
    t: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    prefer_right_on_tie: bool,
) -> DynamicColor {
    if stops.len() == 1 || t < stops[0].0 - 1e-9 {
        return stops[0].1;
    }
    let last = stops.len() - 1;
    if t > stops[last].0 + 1e-9 {
        return stops[last].1;
    }
    let mut tie_first = None;
    let mut tie_last = None;
    for (idx, &(pos, _)) in stops.iter().enumerate() {
        if (pos - t).abs() <= 1e-9 {
            tie_first.get_or_insert(idx);
            tie_last = Some(idx);
        }
    }
    if let (Some(first_idx), Some(last_idx)) = (tie_first, tie_last) {
        return stops[if prefer_right_on_tie {
            last_idx
        } else {
            first_idx
        }]
        .1;
    }
    for win in stops.windows(2) {
        let (t0, c0) = win[0];
        let (t1, c1) = win[1];
        if t >= t0 && t <= t1 {
            let span = t1 - t0;
            if span <= 1e-9 {
                return if prefer_right_on_tie { c1 } else { c0 };
            }
            let frac = ((t - t0) / span).clamp(0.0, 1.0) as f32;
            return c0.interpolate(c1, cs, hue).eval(frac);
        }
    }
    stops[last].1
}

/// 将色标列表精确裁剪到闭区间 `[lo, hi]`，在端点处按目标色彩空间求值边界插值色。
fn clip_stops_to_range(
    resolved: &[(f64, DynamicColor)],
    lo: f64,
    hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> Vec<(f64, DynamicColor)> {
    let mut out = Vec::with_capacity(resolved.len() + 2);
    let c_lo = eval_stop_list_at(resolved, lo, cs, hue, true);
    out.push((lo, c_lo));
    for &(t, c) in resolved {
        if t > lo + 1e-9 && t < hi - 1e-9 {
            out.push((t, c));
        }
    }
    let c_hi = eval_stop_list_at(resolved, hi, cs, hue, false);
    out.push((hi, c_hi));
    out
}

/// 对有效周期（`repeating-*` 取 `[first_t, last_t]`，否则取 `[0, 1]`）做 8 点预乘均色采样，
/// 供亚像素无缝平铺回退使用。
fn average_stop_color(
    resolved: &[(f64, DynamicColor)],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    let first_t = resolved.first().map_or(0.0, |s| s.0);
    let last_t = resolved.last().map_or(1.0, |s| s.0);
    let (lo, hi) = if repeating && last_t - first_t > 1e-6 {
        (first_t, last_t)
    } else {
        (0.0, 1.0)
    };
    const N: usize = 8;
    let mut pr = 0.0_f32;
    let mut pg = 0.0_f32;
    let mut pb = 0.0_f32;
    let mut pa = 0.0_f32;
    for i in 0..N {
        let t = lo + (hi - lo) * ((i as f64 + 0.5) / (N as f64));
        let c = eval_stop_list_at(resolved, t, cs, hue, true)
            .to_alpha_color::<Srgb>()
            .premultiply();
        pr += c.components[0];
        pg += c.components[1];
        pb += c.components[2];
        pa += c.components[3];
    }
    let inv = 1.0 / (N as f32);
    let a = (pa * inv).clamp(0.0, 1.0);
    if a <= 1e-6 {
        AlphaColor::<Srgb>::TRANSPARENT
    } else {
        AlphaColor::<Srgb>::new([
            (pr * inv / a).clamp(0.0, 1.0),
            (pg * inv / a).clamp(0.0, 1.0),
            (pb * inv / a).clamp(0.0, 1.0),
            a,
        ])
    }
}

fn to_color_stops(stops: &[(f64, DynamicColor)]) -> ColorStops {
    let list: Vec<ColorStop> = stops
        .iter()
        .map(|&(t, c)| ColorStop {
            offset: t.clamp(0.0, 1.0) as f32,
            color: c,
        })
        .collect();
    ColorStops::from(list.as_slice())
}

fn renormalize_stops(stops: &[(f64, DynamicColor)], lo: f64, hi: f64) -> ColorStops {
    let span = (hi - lo).max(1e-6);
    let list: Vec<ColorStop> = stops
        .iter()
        .map(|&(t, c)| ColorStop {
            offset: ((t - lo) / span).clamp(0.0, 1.0) as f32,
            color: c,
        })
        .collect();
    ColorStops::from(list.as_slice())
}
