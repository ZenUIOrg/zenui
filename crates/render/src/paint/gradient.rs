//! CSS 背景渐变与多图层背景绘制原语（`linear-gradient`、`radial-gradient`、`conic-gradient`、
//! `repeating-*`、`background-size`、`background-position`、`background-repeat`、`background-origin`、
//! `background-clip` 含 `background-clip: text`）。

use std::f64::consts::PI;

use vello_gpu::color::{AlphaColor, ColorSpaceTag, DynamicColor, HueDirection, Srgb};
use vello_gpu::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use vello_gpu::peniko::{
    ColorStop, ColorStops, Extend, Gradient, GradientKind, RadialGradientPosition,
    SweepGradientPosition,
};
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BackgroundSizeLayer, FixedPercent, GradientColorInterpolation, GradientColorSpace,
    GradientHueDirection, GradientStopItem, GradientStopPos, LengthPercentage,
    LengthPercentageOrAuto, LinearGradientDirection, RadialExtent, RadialShape, RadialSize,
};

use crate::scene::{PaintVisuals, ResolvedStyle};

use super::shape::{CornerRadii, build_rounded_rect_path, inset_rect};
use super::{color, with_opacity};

/// 供 `background-clip: text` 使用的文本填充绘制载荷。
pub(super) enum TextClipPaint {
    Solid([u8; 4]),
    Gradient {
        gradient: Box<Gradient>,
        paint_transform: Affine,
    },
}

const MAX_REPEAT_TILES_PER_AXIS: i32 = 256;

/// 按 CSS Backgrounds 3 绘制背景底色与全部背景图像图层，并按需返回 `background-clip: text` 画笔。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_background_layers(
    target: &mut vello_gpu::Scene,
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    bg_color: Option<[u8; 4]>,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
) -> Option<TextClipPaint> {
    let opacity = style.opacity();
    let layers = visuals.and_then(|v| v.bg_layers.as_deref());
    let images = layers.and_then(|l| l.images.as_deref());

    let clip_slice = layers.and_then(|l| l.clips.as_deref());
    let fallback_clip = visuals.map_or(BackgroundBoxVal::BorderBox, |v| v.bg_clip);
    let bottom_clip = clip_slice
        .and_then(|s| s.last().copied())
        .unwrap_or(fallback_clip);

    let mut text_clip_paint: Option<TextClipPaint> = None;

    // 1. 背景底色按最底层 `background-clip` 裁剪（`text` 时移交文本字形填充）。
    if let Some(rgba) = bg_color {
        let tinted = with_opacity(rgba, opacity);
        if tinted[3] > 0 {
            if bottom_clip == BackgroundBoxVal::Text {
                text_clip_paint = Some(TextClipPaint::Solid(tinted));
            } else {
                let (clip_rect, clip_corners) = resolve_bg_box(
                    border_rect,
                    border_widths,
                    padding_widths,
                    corners,
                    bottom_clip,
                );
                fill_box(target, clip_rect, clip_corners, tinted);
            }
        }
    }

    let Some(images) = images else {
        return text_clip_paint;
    };
    if images.is_empty() {
        return text_clip_paint;
    }

    let origin_slice = layers.and_then(|l| l.origins.as_deref());
    let fallback_origin = visuals.map_or(BackgroundBoxVal::PaddingBox, |v| v.bg_origin);
    let size_slice = layers.and_then(|l| l.sizes.as_deref());
    let pos_x_slice = layers.and_then(|l| l.positions_x.as_deref());
    let pos_y_slice = layers.and_then(|l| l.positions_y.as_deref());
    let fallback_pos_x = visuals.map_or(LengthPercentage::Percent(FixedPercent::ZERO), |v| {
        v.bg_pos_x
    });
    let fallback_pos_y = visuals.map_or(LengthPercentage::Percent(FixedPercent::ZERO), |v| {
        v.bg_pos_y
    });
    let repeat_slice = layers.and_then(|l| l.repeats.as_deref());
    let fallback_repeat = BackgroundRepeatLayer::from_scalar(
        visuals.map_or(zenui_style::cascade::BackgroundRepeatVal::Repeat, |v| {
            v.bg_repeat
        }),
    );

    // 2. CSS 多图层背景按声明逆序绘制（最后一层在最底，索引 0 在最顶）。
    for (idx, image) in images.iter().enumerate().rev() {
        if matches!(image, BackgroundImageLayer::None) {
            continue;
        }
        let origin_box_kind = origin_slice
            .map(|s| s[idx % s.len()])
            .unwrap_or(fallback_origin);
        let clip_box_kind = clip_slice
            .map(|s| s[idx % s.len()])
            .unwrap_or(fallback_clip);
        let size_spec = size_slice.map(|s| s[idx % s.len()]).unwrap_or_default();
        let pos_x = pos_x_slice
            .map(|s| s[idx % s.len()])
            .unwrap_or(fallback_pos_x);
        let pos_y = pos_y_slice
            .map(|s| s[idx % s.len()])
            .unwrap_or(fallback_pos_y);
        let repeat = repeat_slice
            .map(|s| s[idx % s.len()])
            .unwrap_or(fallback_repeat);

        let (origin_rect, _) = resolve_bg_box(
            border_rect,
            border_widths,
            padding_widths,
            corners,
            origin_box_kind,
        );
        if origin_rect.width() <= 0.0 || origin_rect.height() <= 0.0 {
            continue;
        }
        let (tile_w, tile_h) = resolve_tile_size(origin_rect, size_spec);
        if tile_w <= 0.0 || tile_h <= 0.0 {
            continue;
        }
        let tile_x = origin_rect.x0 + resolve_bg_pos(pos_x, origin_rect.width() - tile_w);
        let tile_y = origin_rect.y0 + resolve_bg_pos(pos_y, origin_rect.height() - tile_h);
        let primary_tile = KurboRect::new(tile_x, tile_y, tile_x + tile_w, tile_y + tile_h);

        let Some(built) = build_gradient_paint(image, primary_tile, opacity) else {
            continue;
        };

        if clip_box_kind == BackgroundBoxVal::Text {
            // 逆序迭代最后覆盖的即最顶层可见渐变。
            text_clip_paint = Some(match built {
                BuiltGradient::Solid(rgba) => TextClipPaint::Solid(rgba),
                BuiltGradient::Gradient {
                    gradient,
                    paint_transform,
                } => TextClipPaint::Gradient {
                    gradient,
                    paint_transform,
                },
            });
            continue;
        }

        let (clip_rect, clip_corners) = resolve_bg_box(
            border_rect,
            border_widths,
            padding_widths,
            corners,
            clip_box_kind,
        );
        if clip_rect.width() <= 0.0 || clip_rect.height() <= 0.0 {
            continue;
        }
        let has_clip_radius = !clip_corners.is_zero();
        if has_clip_radius {
            target.push_clip_path(&build_rounded_rect_path(clip_rect, clip_corners));
        } else {
            target.push_clip_rect(&clip_rect);
        }

        let xs = tile_positions(
            primary_tile.x0,
            tile_w,
            clip_rect.x0,
            clip_rect.x1,
            repeat.x,
        );
        let ys = tile_positions(
            primary_tile.y0,
            tile_h,
            clip_rect.y0,
            clip_rect.y1,
            repeat.y,
        );

        for &(tx, tw) in &xs {
            for &(ty, th) in &ys {
                let tile = KurboRect::new(tx, ty, tx + tw, ty + th);
                let step_x = tx - primary_tile.x0;
                let step_y = ty - primary_tile.y0;
                let scale_x = tw / tile_w;
                let scale_y = th / tile_h;
                match &built {
                    BuiltGradient::Solid(rgba) => {
                        target.set_paint(color(*rgba));
                        target.fill_rect(&tile);
                    }
                    BuiltGradient::Gradient {
                        gradient,
                        paint_transform,
                    } => {
                        let tile_xf = if step_x.abs() <= 1e-6
                            && step_y.abs() <= 1e-6
                            && (scale_x - 1.0).abs() <= 1e-6
                            && (scale_y - 1.0).abs() <= 1e-6
                        {
                            *paint_transform
                        } else {
                            Affine::translate((tx, ty))
                                * Affine::scale_non_uniform(scale_x, scale_y)
                                * Affine::translate((-primary_tile.x0, -primary_tile.y0))
                                * *paint_transform
                        };
                        if tile_xf != Affine::IDENTITY {
                            target.set_paint_transform(tile_xf);
                        }
                        target.set_paint((**gradient).clone());
                        target.fill_rect(&tile);
                        if tile_xf != Affine::IDENTITY {
                            target.reset_paint_transform();
                        }
                    }
                }
            }
        }
        target.pop_clip();
    }

    text_clip_paint
}

fn fill_box(target: &mut vello_gpu::Scene, rect: KurboRect, corners: CornerRadii, rgba: [u8; 4]) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    target.set_paint(color(rgba));
    if corners.is_zero() {
        target.fill_rect(&rect);
    } else {
        target.fill_path(&build_rounded_rect_path(rect, corners));
    }
}

fn resolve_bg_box(
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    box_kind: BackgroundBoxVal,
) -> (KurboRect, CornerRadii) {
    match box_kind {
        BackgroundBoxVal::BorderBox
        | BackgroundBoxVal::Text
        | BackgroundBoxVal::BorderArea
        | BackgroundBoxVal::BorderAreaText => (border_rect, corners),
        BackgroundBoxVal::PaddingBox => {
            let r = inset_rect(
                border_rect,
                f64::from(border_widths[0]),
                f64::from(border_widths[1]),
                f64::from(border_widths[2]),
                f64::from(border_widths[3]),
            );
            let c = corners
                .inset(
                    f64::from(border_widths[0]),
                    f64::from(border_widths[1]),
                    f64::from(border_widths[2]),
                    f64::from(border_widths[3]),
                )
                .clamp_overlap(r.width(), r.height());
            (r, c)
        }
        BackgroundBoxVal::ContentBox => {
            let top = f64::from(border_widths[0]) + f64::from(padding_widths[0]);
            let right = f64::from(border_widths[1]) + f64::from(padding_widths[1]);
            let bottom = f64::from(border_widths[2]) + f64::from(padding_widths[2]);
            let left = f64::from(border_widths[3]) + f64::from(padding_widths[3]);
            let r = inset_rect(border_rect, top, right, bottom, left);
            let c = corners
                .inset(top, right, bottom, left)
                .clamp_overlap(r.width(), r.height());
            (r, c)
        }
    }
}

fn resolve_tile_size(origin: KurboRect, size: BackgroundSizeLayer) -> (f64, f64) {
    let w = origin.width();
    let h = origin.height();
    match size {
        // CSS 渐变无固有宽高比，cover/contain/auto 均占满定位盒。
        BackgroundSizeLayer::Cover | BackgroundSizeLayer::Contain => (w, h),
        BackgroundSizeLayer::Explicit(sx, sy) => {
            let tw = match sx {
                LengthPercentageOrAuto::Auto => w,
                LengthPercentageOrAuto::Value(lp) => f64::from(lp.resolve_px(w as f32)).max(0.0),
            };
            let th = match sy {
                LengthPercentageOrAuto::Auto => h,
                LengthPercentageOrAuto::Value(lp) => f64::from(lp.resolve_px(h as f32)).max(0.0),
            };
            (tw, th)
        }
    }
}

fn resolve_bg_pos(lp: LengthPercentage, free_space: f64) -> f64 {
    f64::from(lp.resolve_px(free_space as f32))
}

fn tile_positions(
    origin: f64,
    tile_size: f64,
    clip_min: f64,
    clip_max: f64,
    axis: BackgroundRepeatAxis,
) -> Vec<(f64, f64)> {
    if tile_size <= 0.0 || clip_max <= clip_min {
        return Vec::new();
    }
    match axis {
        BackgroundRepeatAxis::NoRepeat => vec![(origin, tile_size)],
        BackgroundRepeatAxis::Repeat => {
            let first = ((clip_min - origin) / tile_size).floor() as i32;
            let last = ((clip_max - origin) / tile_size).ceil() as i32;
            let count = (last - first + 1).clamp(1, MAX_REPEAT_TILES_PER_AXIS);
            (0..count)
                .map(|i| (origin + f64::from(first + i) * tile_size, tile_size))
                .collect()
        }
        BackgroundRepeatAxis::Round => {
            let span = clip_max - clip_min;
            let n = ((span / tile_size).round() as i32).clamp(1, MAX_REPEAT_TILES_PER_AXIS);
            let adj = span / f64::from(n);
            (0..n)
                .map(|i| (clip_min + f64::from(i) * adj, adj))
                .collect()
        }
        BackgroundRepeatAxis::Space => {
            let span = clip_max - clip_min;
            let n = ((span / tile_size).floor() as i32).clamp(0, MAX_REPEAT_TILES_PER_AXIS);
            if n <= 1 {
                vec![(origin, tile_size)]
            } else {
                let gap = (span - f64::from(n) * tile_size) / f64::from(n - 1);
                (0..n)
                    .map(|i| (clip_min + f64::from(i) * (tile_size + gap), tile_size))
                    .collect()
            }
        }
    }
}

enum BuiltGradient {
    Solid([u8; 4]),
    Gradient {
        gradient: Box<Gradient>,
        paint_transform: Affine,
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

fn build_gradient_paint(
    layer: &BackgroundImageLayer,
    tile: KurboRect,
    opacity: f32,
) -> Option<BuiltGradient> {
    match layer {
        BackgroundImageLayer::None => None,
        BackgroundImageLayer::LinearGradient {
            repeating,
            direction,
            interpolation,
            stops,
        } => build_linear(*repeating, *direction, *interpolation, stops, tile, opacity),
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
            opacity,
        ),
    }
}

fn build_linear(
    repeating: bool,
    direction: LinearGradientDirection,
    interpolation: GradientColorInterpolation,
    raw_stops: &[GradientStopItem],
    tile: KurboRect,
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
        return Some(BuiltGradient::Solid(resolved[0].1));
    }
    let first_t = resolved.first()?.0;
    let last_t = resolved.last()?.0;
    let (norm_stops, t0, t1, extend) = if repeating {
        let span = last_t - first_t;
        if span <= 1e-6 {
            return Some(BuiltGradient::Solid(resolved.last()?.1));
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

    let cx = (tile.x0 + tile.x1) * 0.5;
    let cy = (tile.y0 + tile.y1) * 0.5;
    let base_sx = cx - dx * axis_len * 0.5;
    let base_sy = cy - dy * axis_len * 0.5;
    let start = KurboPoint::new(base_sx + dx * axis_len * t0, base_sy + dy * axis_len * t0);
    let end = KurboPoint::new(base_sx + dx * axis_len * t1, base_sy + dy * axis_len * t1);

    let mut gradient = Gradient::new_linear(start, end).with_stops(norm_stops);
    gradient.extend = extend;
    gradient.interpolation_cs = cs;
    gradient.hue_direction = hue;
    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform: Affine::IDENTITY,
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
        return Some(BuiltGradient::Solid(resolved[0].1));
    }
    let first_t = resolved.first()?.0;
    let last_t = resolved.last()?.0;
    let (norm_stops, start_r, end_r, extend) = if repeating {
        let span = last_t - first_t;
        if span <= 1e-6 {
            return Some(BuiltGradient::Solid(resolved.last()?.1));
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
        let clamped: Vec<(f64, [u8; 4])> =
            resolved.into_iter().map(|(t, c)| (t.max(0.0), c)).collect();
        let hi = clamped.last().map_or(1.0, |s| s.0).max(1.0);
        (renormalize_stops(&clamped, 0.0, hi), 0.0, hi, Extend::Pad)
    };

    // 用单位圆径向渐变 + 仿射缩放实现精确椭圆径向渐变（正圆时缩放等比）。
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
        });
    }
    let paint_transform = Affine::translate((cx, cy)) * Affine::scale_non_uniform(rx, ry);
    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform,
    })
}

fn build_conic(
    repeating: bool,
    from_angle: zenui_style::cascade::FixedDeg,
    center: zenui_style::cascade::ObjectPositionVal,
    interpolation: GradientColorInterpolation,
    raw_stops: &[GradientStopItem],
    tile: KurboRect,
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
        return Some(BuiltGradient::Solid(resolved[0].1));
    }
    let first_t = resolved.first()?.0;
    let last_t = resolved.last()?.0;
    let (norm_stops, t0, t1, extend) = if repeating {
        let span = last_t - first_t;
        if span <= 1e-6 {
            return Some(BuiltGradient::Solid(resolved.last()?.1));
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

    // `vello_gpu` 的 sweep 着色器把 `xy_to_unit_angle` 归一化到 `[0, 2π)`（+X 轴为 0，顺时针）。
    // 通过 `paint_transform` 绕圆心旋转 `(from_angle - 90°)` 把 CSS 12 点钟起始轴对齐到局部 `+X`，
    // 使 `start_angle`/`end_angle` 在 `[0, 2π)` 内连续求值，避免 `Extend::Pad` 跨 0 缝截断。
    let base_rad = (from_angle.to_f64_deg() - 90.0).to_radians();
    let paint_transform = if base_rad.abs() <= 1e-9 {
        Affine::IDENTITY
    } else {
        Affine::translate((cx, cy)) * Affine::rotate(base_rad) * Affine::translate((-cx, -cy))
    };
    let start_angle = (t0 * 2.0 * PI) as f32;
    let end_angle = (t1 * 2.0 * PI) as f32;
    let mut gradient = Gradient {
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
    gradient.extend = extend;
    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform,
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
        GradientStopItem::ColorStop { color: c, .. } => {
            Some(BuiltGradient::Solid(with_opacity(c.0, opacity)))
        }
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

/// 解析色标位置、补齐缺失定位、单调夹紧并采样过渡提示（hint）。
fn resolve_stops(
    raw: &[GradientStopItem],
    axis_len: f64,
    is_conic: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    opacity: f32,
) -> Option<Vec<(f64, [u8; 4])>> {
    struct Entry {
        pos: Option<f64>,
        color: [u8; 4],
        hint_before: Option<f64>,
    }
    let mut entries: Vec<Entry> = Vec::with_capacity(raw.len());
    let mut pending_hint: Option<f64> = None;
    for item in raw {
        match *item {
            GradientStopItem::ColorStop { color: c, position } => {
                entries.push(Entry {
                    pos: position.map(|p| eval_stop_pos(p, axis_len, is_conic)),
                    color: with_opacity(c.0, opacity),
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
    if entries[0].pos.is_none() {
        entries[0].pos = Some(0.0);
    }
    if entries.last().is_some_and(|e| e.pos.is_none()) {
        let max_so_far = entries.iter().filter_map(|e| e.pos).fold(1.0_f64, f64::max);
        if let Some(last) = entries.last_mut() {
            last.pos = Some(max_so_far);
        }
    }
    // 单调夹紧已定位色标，再线性补齐中间未定位色标。
    let mut max_pos = entries[0].pos.unwrap_or(0.0);
    for e in &mut entries[1..] {
        if let Some(p) = e.pos {
            let clamped = p.max(max_pos);
            e.pos = Some(clamped);
            max_pos = clamped;
        }
    }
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

    // 展开颜色过渡提示（color hint）为 7 段分段近似曲线。
    let mut out: Vec<(f64, [u8; 4])> = Vec::with_capacity(entries.len());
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
                    let d0 = DynamicColor::from_alpha_color(AlphaColor::<Srgb>::from_rgba8(
                        c0[0], c0[1], c0[2], c0[3],
                    ));
                    let d1 = DynamicColor::from_alpha_color(AlphaColor::<Srgb>::from_rgba8(
                        e.color[0], e.color[1], e.color[2], e.color[3],
                    ));
                    let interp = d0.interpolate(d1, cs, hue);
                    for s in 1..=7 {
                        let x = f64::from(s) / 8.0;
                        let t = x.powf(exp) as f32;
                        let rgba = interp
                            .eval(t)
                            .to_alpha_color::<Srgb>()
                            .to_rgba8()
                            .to_u8_array();
                        out.push((p0 + span * x, rgba));
                    }
                }
            }
        }
        out.push((p1, e.color));
    }
    Some(out)
}

fn to_color_stops(stops: &[(f64, [u8; 4])]) -> ColorStops {
    let list: Vec<ColorStop> = stops
        .iter()
        .map(|&(t, c)| ColorStop::from((t.clamp(0.0, 1.0) as f32, color(c))))
        .collect();
    ColorStops::from(list.as_slice())
}

fn renormalize_stops(stops: &[(f64, [u8; 4])], lo: f64, hi: f64) -> ColorStops {
    let span = (hi - lo).max(1e-6);
    let list: Vec<ColorStop> = stops
        .iter()
        .map(|&(t, c)| ColorStop::from((((t - lo) / span).clamp(0.0, 1.0) as f32, color(c))))
        .collect();
    ColorStops::from(list.as_slice())
}
