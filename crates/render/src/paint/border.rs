//! CSS 标准内缩边框环、逐边宽度/颜色/线型（`solid`/`dashed`/`dotted`/`double`/
//! `groove`/`ridge`/`inset`/`outset`）与完整外轮廓绘制原语。
//!
//! 边框严格画在边框盒内侧（`[border_box, padding_box]`），不再使用中心线描边导致
//! 0.5px 越界外溢；逐边通过四角斜切扇区裁剪无接缝拼接，无半透明重叠加深。

use vello_common::kurbo::{
    Affine, BezPath, Cap, CubicBez, Join, ParamCurve, ParamCurveArclen, PathSeg,
    Point as KurboPoint, Rect as KurboRect, Stroke,
};
use vello_common::peniko::Fill;
use zenui_style::BorderStyle;
use zenui_style::cascade::BorderStyleVal;

use crate::gpu::{RenderPalette, resolve_color};
use crate::scene::{PaintVisuals, ResolvedStyle, Visual};

use super::gradient_build::SUBPIXEL_REPEAT_THRESHOLD;
use super::shape::{CornerRadii, append_path, build_rounded_rect_path, inset_rect};
use super::sink::PaintSink;
use super::{PaintScale, color};

/// 单条边框/外轮廓允许提交给 `kurbo` 展开的最大虚线/点线周期数，防止超大盒或极细线宽引发 CPU/内存 DoS。
const MAX_BORDER_DASHES: usize = 4096;

/// 计算 `dotted` 边框与文本点线共享的虚线模式 `[on, off]`、周期与等效圆形占空比。
pub(super) fn dotted_stroke_params(w: f64) -> ([f64; 2], f64, f32) {
    let gap = (w * 2.0).max(2.0);
    let period = 0.01 + gap;
    let duty = ((0.01 + std::f64::consts::FRAC_PI_4 * w) / period).clamp(0.0, 1.0) as f32;
    ([0.01, gap], period, duty)
}

/// 解析四边有效边框宽度 `[top, right, bottom, left]`（ADR-0075 无隐式控件边框，默认 0px）。
pub(crate) fn effective_border_widths(
    _visual: Visual,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
) -> [f32; 4] {
    if style.border_style() == BorderStyle::None && visuals.and_then(|v| v.border_styles).is_none()
    {
        return [0.0; 4];
    }
    let mut widths = style.border_widths().map(|w| w.unwrap_or(0.0).max(0.0));
    if let Some(styles) = visuals.and_then(|v| v.border_styles) {
        for i in 0..4 {
            if styles[i].suppresses_border_width() {
                widths[i] = 0.0;
            }
        }
    }
    widths
}

/// 绘制元素边框：四边等宽同色实线走单次 `EvenOdd` 环带快路径，其余走逐边斜切扇区裁剪。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_border(
    target: &mut impl PaintSink,
    rect: KurboRect,
    visual: Visual,
    corners: CornerRadii,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    visible_local_clip: Option<KurboRect>,
    paint_scale: PaintScale,
    item_transform: Affine,
    palette: RenderPalette,
) {
    let widths = effective_border_widths(visual, style, visuals);
    if widths.iter().all(|w| *w <= 0.0) {
        return;
    }
    let colors: [[u8; 4]; 4] = match visuals.and_then(|v| v.border_colors) {
        Some(per_side) => [
            per_side[0].map_or(palette.border, resolve_color),
            per_side[1].map_or(palette.border, resolve_color),
            per_side[2].map_or(palette.border, resolve_color),
            per_side[3].map_or(palette.border, resolve_color),
        ],
        None => {
            let fallback_color = style.border_color().map_or(palette.border, resolve_color);
            [fallback_color; 4]
        }
    };
    let styles: [BorderStyleVal; 4] = visuals
        .and_then(|v| v.border_styles)
        .unwrap_or([BorderStyleVal::Solid; 4]);

    let uniform_width = widths[0] == widths[1] && widths[1] == widths[2] && widths[2] == widths[3];
    let uniform_color = colors[0] == colors[1] && colors[1] == colors[2] && colors[2] == colors[3];
    let all_solid = styles.iter().all(|s| *s == BorderStyleVal::Solid);

    // 快路径：四边等宽同色实线 -> 单次 EvenOdd 精确内缩边框环。
    if uniform_width && uniform_color && all_solid {
        let paint = colors[0];
        if paint[3] == 0 {
            return;
        }
        fill_border_ring(target, rect, widths, corners, item_transform, paint);
        return;
    }

    // 快路径：四边等宽同色且同非实线（dashed/dotted/double）-> 整圈统一绘制保证虚线/点线跨角连续。
    let all_same_style = styles[0] == styles[1] && styles[1] == styles[2] && styles[2] == styles[3];
    if uniform_width
        && uniform_color
        && all_same_style
        && matches!(
            styles[0],
            BorderStyleVal::Dashed | BorderStyleVal::Dotted | BorderStyleVal::Double
        )
    {
        let paint = colors[0];
        if paint[3] == 0 {
            return;
        }
        paint_styled_ring(
            target,
            rect,
            widths,
            widths[0],
            corners,
            styles[0],
            paint,
            None,
            visible_local_clip,
            paint_scale,
            item_transform,
        );
        return;
    }

    // 通用逐边路径：每边裁剪到四角斜切扇区多边形后按该边样式与颜色绘制。
    for side in 0..4 {
        let w = widths[side];
        let bs = styles[side];
        if w <= 0.0 || bs.suppresses_border_width() {
            continue;
        }
        let paint = colors[side];
        if paint[3] == 0 {
            continue;
        }
        let sector = side_miter_sector(rect, widths, side);
        target.push_clip_path(&sector);
        match bs {
            BorderStyleVal::Solid | BorderStyleVal::Auto => {
                fill_border_ring(target, rect, widths, corners, item_transform, paint);
            }
            BorderStyleVal::Double | BorderStyleVal::Dashed | BorderStyleVal::Dotted => {
                paint_styled_ring(
                    target,
                    rect,
                    widths,
                    w,
                    corners,
                    bs,
                    paint,
                    Some(side),
                    visible_local_clip,
                    paint_scale,
                    item_transform,
                );
            }
            BorderStyleVal::Inset | BorderStyleVal::Outset => {
                let top_left = matches!(side, 0 | 3);
                let light = (bs == BorderStyleVal::Outset) == top_left;
                let shaded = shade_3d_color(paint, light);
                fill_border_ring(target, rect, widths, corners, item_transform, shaded);
            }
            BorderStyleVal::Groove | BorderStyleVal::Ridge => {
                let top_left = matches!(side, 0 | 3);
                let outer_light = (bs == BorderStyleVal::Ridge) == top_left;
                let outer_color = shade_3d_color(paint, outer_light);
                let inner_color = shade_3d_color(paint, !outer_light);
                let half_w = widths.map(|v| v * 0.5);
                fill_border_ring(target, rect, half_w, corners, item_transform, outer_color);
                let mid_rect = inset_rect(
                    rect,
                    f64::from(half_w[0]),
                    f64::from(half_w[1]),
                    f64::from(half_w[2]),
                    f64::from(half_w[3]),
                );
                let (mid_corners, clip_outer) = corners.inset_clamped(
                    f64::from(half_w[0]),
                    f64::from(half_w[1]),
                    f64::from(half_w[2]),
                    f64::from(half_w[3]),
                    mid_rect.width(),
                    mid_rect.height(),
                );
                let push_outer = clip_outer && !corners.is_zero();
                if push_outer {
                    target.push_clip_path(&build_rounded_rect_path(rect, corners));
                }
                fill_border_ring(
                    target,
                    mid_rect,
                    half_w,
                    mid_corners,
                    item_transform,
                    inner_color,
                );
                if push_outer {
                    target.pop_clip();
                }
            }
            BorderStyleVal::None | BorderStyleVal::Hidden => {}
        }
        target.pop_clip();
    }
}

/// 绘制元素外轮廓（支持 `solid`/`dashed`/`dotted`/`double`/`groove`/`ridge`/`inset`/`outset`/`auto`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_outline(
    target: &mut impl PaintSink,
    rect: KurboRect,
    corners: CornerRadii,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    visible_local_clip: Option<KurboRect>,
    paint_scale: PaintScale,
    item_transform: Affine,
    palette: RenderPalette,
) {
    let width = style.outline_width();
    let outline_style = visuals.map_or(BorderStyleVal::Solid, |v| v.outline_style);
    if width <= 0.0 || outline_style.suppresses_border_width() {
        return;
    }
    let paint = style.outline_color().map_or(palette.ring, resolve_color);
    if paint[3] == 0 {
        return;
    }
    let offset = f64::from(style.outline_offset());
    let w = f64::from(width);
    let outer_rect = KurboRect::new(
        rect.x0 - offset - w,
        rect.y0 - offset - w,
        rect.x1 + offset + w,
        rect.y1 + offset + w,
    );
    if outer_rect.width() <= 0.0 || outer_rect.height() <= 0.0 {
        return;
    }
    let outer_corners = outline_outer_corners(outer_rect, corners, offset, w);
    let widths = [width; 4];

    match outline_style {
        BorderStyleVal::Solid | BorderStyleVal::Auto => {
            // `auto` 焦点环在无显式圆角时保持清晰实心环带（圆角外扩继承元素圆角）。
            fill_border_ring(
                target,
                outer_rect,
                widths,
                outer_corners,
                item_transform,
                paint,
            );
        }
        BorderStyleVal::Double | BorderStyleVal::Dashed | BorderStyleVal::Dotted => {
            paint_styled_ring(
                target,
                outer_rect,
                widths,
                width,
                outer_corners,
                outline_style,
                paint,
                None,
                visible_local_clip,
                paint_scale,
                item_transform,
            );
        }
        BorderStyleVal::Groove
        | BorderStyleVal::Ridge
        | BorderStyleVal::Inset
        | BorderStyleVal::Outset => {
            for side in 0..4 {
                let sector = side_miter_sector(outer_rect, widths, side);
                target.push_clip_path(&sector);
                let top_left = matches!(side, 0 | 3);
                match outline_style {
                    BorderStyleVal::Inset | BorderStyleVal::Outset => {
                        let light = (outline_style == BorderStyleVal::Outset) == top_left;
                        fill_border_ring(
                            target,
                            outer_rect,
                            widths,
                            outer_corners,
                            item_transform,
                            shade_3d_color(paint, light),
                        );
                    }
                    BorderStyleVal::Groove | BorderStyleVal::Ridge => {
                        let outer_light = (outline_style == BorderStyleVal::Ridge) == top_left;
                        let half = [width * 0.5; 4];
                        fill_border_ring(
                            target,
                            outer_rect,
                            half,
                            outer_corners,
                            item_transform,
                            shade_3d_color(paint, outer_light),
                        );
                        let mid = inset_rect(outer_rect, w * 0.5, w * 0.5, w * 0.5, w * 0.5);
                        let (mid_c, clip_outer) = outer_corners.inset_clamped(
                            w * 0.5,
                            w * 0.5,
                            w * 0.5,
                            w * 0.5,
                            mid.width(),
                            mid.height(),
                        );
                        let push_outer = clip_outer && !outer_corners.is_zero();
                        if push_outer {
                            target.push_clip_path(&build_rounded_rect_path(
                                outer_rect,
                                outer_corners,
                            ));
                        }
                        fill_border_ring(
                            target,
                            mid,
                            half,
                            mid_c,
                            item_transform,
                            shade_3d_color(paint, !outer_light),
                        );
                        if push_outer {
                            target.pop_clip();
                        }
                    }
                    _ => {}
                }
                target.pop_clip();
            }
        }
        BorderStyleVal::None | BorderStyleVal::Hidden => {}
    }
}

pub(crate) fn outline_outer_corners(
    outer: KurboRect,
    border_corners: CornerRadii,
    offset: f64,
    width: f64,
) -> CornerRadii {
    border_corners
        .expand(offset + width)
        .clamp_overlap(outer.width(), outer.height())
}

fn fill_border_ring(
    target: &mut impl PaintSink,
    outer_rect: KurboRect,
    widths: [f32; 4],
    outer_corners: CornerRadii,
    item_transform: Affine,
    paint: [u8; 4],
) {
    let inner_rect = inset_rect(
        outer_rect,
        f64::from(widths[0]),
        f64::from(widths[1]),
        f64::from(widths[2]),
        f64::from(widths[3]),
    );
    // 无圆角矩形边框分解为互不重叠的 `fill_rect` 直通 `vello_gpu` 零条带矩形快路径。
    // 仅在退化为实心矩形、单轴平行边无接缝、或轴对齐且水平/垂直拼接线严格落于整数物理 Y 像素时启用，
    // 杜绝旋转/斜切/小数 DPI 亚像素接缝。
    if outer_corners.is_zero() {
        if inner_rect.width() <= 0.0 || inner_rect.height() <= 0.0 {
            target.set_paint(color(paint));
            target.fill_rect(&outer_rect);
            return;
        }
        let has_h = widths[0] > 0.0 || widths[2] > 0.0;
        let has_v = widths[1] > 0.0 || widths[3] > 0.0;
        let seam_free = if !has_h || !has_v {
            true
        } else {
            let [_, b, c, d, _, ty] = item_transform.as_coeffs();
            let axis_aligned =
                b.abs() <= 1e-4 && c.abs() <= 1e-4 && d.is_finite() && ty.is_finite();
            let y_top_ok = widths[0] <= 0.0 || {
                let y = d * inner_rect.y0 + ty;
                (y - y.round()).abs() <= 1e-4
            };
            let y_bot_ok = widths[2] <= 0.0 || {
                let y = d * inner_rect.y1 + ty;
                (y - y.round()).abs() <= 1e-4
            };
            axis_aligned && y_top_ok && y_bot_ok
        };
        if seam_free {
            target.set_paint(color(paint));
            if widths[0] > 0.0 {
                target.fill_rect(&KurboRect::new(
                    outer_rect.x0,
                    outer_rect.y0,
                    outer_rect.x1,
                    inner_rect.y0,
                ));
            }
            if widths[2] > 0.0 {
                target.fill_rect(&KurboRect::new(
                    outer_rect.x0,
                    inner_rect.y1,
                    outer_rect.x1,
                    outer_rect.y1,
                ));
            }
            if widths[3] > 0.0 {
                target.fill_rect(&KurboRect::new(
                    outer_rect.x0,
                    inner_rect.y0,
                    inner_rect.x0,
                    inner_rect.y1,
                ));
            }
            if widths[1] > 0.0 {
                target.fill_rect(&KurboRect::new(
                    inner_rect.x1,
                    inner_rect.y0,
                    outer_rect.x1,
                    inner_rect.y1,
                ));
            }
            return;
        }
    }
    let mut ring = build_rounded_rect_path(outer_rect, outer_corners);
    let mut needs_outer_clip = false;
    if inner_rect.width() > 0.0 && inner_rect.height() > 0.0 {
        let (inner_corners, was_clamped) = outer_corners.inset_clamped(
            f64::from(widths[0]),
            f64::from(widths[1]),
            f64::from(widths[2]),
            f64::from(widths[3]),
            inner_rect.width(),
            inner_rect.height(),
        );
        // 叠角缩减可能导致内弧半径压小后凸出外框；补外框裁剪使 EvenOdd 严格等于 `outer \ inner`。
        needs_outer_clip = was_clamped && !outer_corners.is_zero();
        let inner_path = build_rounded_rect_path(inner_rect, inner_corners);
        append_path(&mut ring, &inner_path);
    }
    if needs_outer_clip {
        let outer_clip = build_rounded_rect_path(outer_rect, outer_corners);
        target.push_clip_path(&outer_clip);
    }
    target.set_paint(color(paint));
    target.set_fill_rule(Fill::EvenOdd);
    target.fill_path(&ring);
    target.set_fill_rule(Fill::NonZero);
    if needs_outer_clip {
        target.pop_clip();
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_styled_ring<S: PaintSink>(
    target: &mut S,
    outer_rect: KurboRect,
    widths: [f32; 4],
    side_width: f32,
    outer_corners: CornerRadii,
    bs: BorderStyleVal,
    paint: [u8; 4],
    only_side: Option<usize>,
    visible_local_clip: Option<KurboRect>,
    paint_scale: PaintScale,
    item_transform: Affine,
) {
    if side_width <= 0.0 || outer_rect.width() <= 0.0 || outer_rect.height() <= 0.0 {
        return;
    }
    let outer_clamped = outer_corners.clamp_overlap(outer_rect.width(), outer_rect.height());
    match bs {
        BorderStyleVal::Double => {
            if side_width < 3.0 {
                fill_border_ring(
                    target,
                    outer_rect,
                    widths,
                    outer_clamped,
                    item_transform,
                    paint,
                );
                return;
            }
            let third = widths.map(|v| {
                if v > 0.0 {
                    (v / 3.0).max(1.0).min(v)
                } else {
                    0.0
                }
            });
            fill_border_ring(
                target,
                outer_rect,
                third,
                outer_clamped,
                item_transform,
                paint,
            );
            let inner_outer = inset_rect(
                outer_rect,
                f64::from((widths[0] - third[0]).max(0.0)),
                f64::from((widths[1] - third[1]).max(0.0)),
                f64::from((widths[2] - third[2]).max(0.0)),
                f64::from((widths[3] - third[3]).max(0.0)),
            );
            let (inner_outer_c, clip_outer) = outer_clamped.inset_clamped(
                f64::from((widths[0] - third[0]).max(0.0)),
                f64::from((widths[1] - third[1]).max(0.0)),
                f64::from((widths[2] - third[2]).max(0.0)),
                f64::from((widths[3] - third[3]).max(0.0)),
                inner_outer.width(),
                inner_outer.height(),
            );
            let push_outer = clip_outer && !outer_clamped.is_zero();
            if push_outer {
                target.push_clip_path(&build_rounded_rect_path(outer_rect, outer_clamped));
            }
            fill_border_ring(
                target,
                inner_outer,
                third,
                inner_outer_c,
                item_transform,
                paint,
            );
            if push_outer {
                target.pop_clip();
            }
        }
        BorderStyleVal::Dashed | BorderStyleVal::Dotted => {
            let inner_rect = inset_rect(
                outer_rect,
                f64::from(widths[0]),
                f64::from(widths[1]),
                f64::from(widths[2]),
                f64::from(widths[3]),
            );
            let (inner_corners, inner_clamped) =
                if inner_rect.width() > 0.0 && inner_rect.height() > 0.0 {
                    outer_clamped.inset_clamped(
                        f64::from(widths[0]),
                        f64::from(widths[1]),
                        f64::from(widths[2]),
                        f64::from(widths[3]),
                        inner_rect.width(),
                        inner_rect.height(),
                    )
                } else {
                    (CornerRadii::ZERO, false)
                };
            let needs_outer_clip = inner_clamped && !outer_clamped.is_zero();
            let outer_path = build_rounded_rect_path(outer_rect, outer_clamped);
            let mut ring_clip = outer_path.clone();
            if inner_rect.width() > 0.0 && inner_rect.height() > 0.0 {
                append_path(
                    &mut ring_clip,
                    &build_rounded_rect_path(inner_rect, inner_corners),
                );
            }

            let w = f64::from(side_width);
            let (dash_pattern, dash_period, duty, cap, join) = if bs == BorderStyleVal::Dashed {
                ([w * 3.0, w * 2.0], w * 5.0, 0.6_f32, Cap::Butt, Join::Miter)
            } else {
                let (pattern, period, duty) = dotted_stroke_params(w);
                (pattern, period, duty, Cap::Round, Join::Round)
            };

            let fill_ring_duty = |target: &mut S, factor: f32| {
                let mut avg = paint;
                avg[3] = (f32::from(paint[3]) * factor).round().clamp(0.0, 255.0) as u8;
                if avg[3] == 0 {
                    return;
                }
                if needs_outer_clip {
                    target.push_clip_path(&outer_path);
                }
                target.set_paint(color(avg));
                target.set_fill_rule(Fill::EvenOdd);
                target.fill_path(&ring_clip);
                target.set_fill_rule(Fill::NonZero);
                if needs_outer_clip {
                    target.pop_clip();
                }
            };

            // 物理像素下亚像素虚线周期直接按占空比均值单次填充，避免 `kurbo` 展开百万级不可分辨短段。
            let dash_scale = match only_side {
                Some(0 | 2) => paint_scale.axis_x(),
                Some(1 | 3) => paint_scale.axis_y(),
                _ => paint_scale.max_scale(),
            };
            if !dash_period.is_finite()
                || !dash_scale.is_finite()
                || dash_period * dash_scale < SUBPIXEL_REPEAT_THRESHOLD
            {
                fill_ring_duty(target, duty);
                return;
            }

            let (pieces, stroke_w, is_closed) = match only_side {
                Some(side) => {
                    let pieces = build_side_centerline_pieces(
                        outer_rect,
                        outer_clamped,
                        inner_rect,
                        inner_corners,
                        widths,
                        side,
                    );
                    // `Dotted` 使用 `Cap::Round` 以 `stroke_w` 作为圆点直径：若按不对称圆角加粗描边，
                    // 会把直边圆点压成胶囊并与相邻点融成实线，因此刻意保持 `stroke_w = w`。
                    let stroke_w = if bs == BorderStyleVal::Dashed {
                        compute_side_dash_stroke_width(
                            outer_rect,
                            outer_clamped,
                            inner_rect,
                            inner_corners,
                            widths,
                            side,
                        )
                    } else {
                        w
                    };
                    (pieces, stroke_w, false)
                }
                None => {
                    let half = w * 0.5;
                    let mid_rect = inset_rect(outer_rect, half, half, half, half);
                    // 统一环（如四边等宽边框与 `outline`）双轴均被线宽完全吞没时，直接实心填满 `ring_clip`。
                    if mid_rect.width() <= 0.0 && mid_rect.height() <= 0.0 {
                        fill_ring_duty(target, 1.0);
                        return;
                    }
                    let mid_corners = outer_clamped
                        .inset(half, half, half, half)
                        .clamp_overlap(mid_rect.width(), mid_rect.height());
                    let is_closed = mid_rect.width() > 0.0 && mid_rect.height() > 0.0;
                    // 凸超椭圆（`K > 1` 有限）拐角法向环厚 `w * 2^(1/2 - 1/p) > w`：
                    // 保留完整闭合宽 `w` 基底路径并叠加精确顺时针外/内超椭圆双带，单次 `Fill::NonZero` 绘制，
                    // 同时守住角环满覆、零跨窄孔渗色、半透明零双倍混合、锐角 `Join::Miter` 与小数 DPI 零裂缝。
                    if bs == BorderStyleVal::Dashed && is_closed {
                        let needs_supplement = [
                            border_dash::corner_needs_superellipse_supplement(
                                outer_clamped,
                                mid_corners,
                                0,
                            ),
                            border_dash::corner_needs_superellipse_supplement(
                                outer_clamped,
                                mid_corners,
                                1,
                            ),
                            border_dash::corner_needs_superellipse_supplement(
                                outer_clamped,
                                mid_corners,
                                2,
                            ),
                            border_dash::corner_needs_superellipse_supplement(
                                outer_clamped,
                                mid_corners,
                                3,
                            ),
                        ];
                        if needs_supplement.iter().any(|&v| v) {
                            let (pieces, corner_ranges) =
                                build_uniform_centerline_pieces_with_corners(
                                    outer_rect,
                                    mid_rect,
                                    mid_corners,
                                );
                            border_dash::paint_uniform_dashed_with_superellipse_corners(
                                target,
                                outer_rect,
                                outer_clamped,
                                mid_rect,
                                mid_corners,
                                inner_corners,
                                &pieces,
                                &corner_ranges,
                                &needs_supplement,
                                &outer_path,
                                &ring_clip,
                                needs_outer_clip,
                                w,
                                paint,
                                dash_pattern,
                                dash_period,
                                duty,
                                cap,
                                join,
                                paint_scale,
                                visible_local_clip,
                                &fill_ring_duty,
                            );
                            return;
                        }
                    }
                    let pieces = build_uniform_centerline_pieces(outer_rect, mid_rect, mid_corners);
                    (pieces, w, is_closed)
                }
            };
            if pieces.is_empty() {
                return;
            }

            let max_total_len = (MAX_BORDER_DASHES as f64) * dash_period;
            let total_len: f64 = pieces.iter().map(CenterPiece::length).sum();

            // 正常尺寸快路径：总虚线周期数在预算内，沿用统一 `pieces_to_path` 保证与裁剪路径起点完全一致。
            if total_len.is_finite() && total_len <= max_total_len {
                let mid_path = pieces_to_path(&pieces, is_closed);
                if needs_outer_clip {
                    target.push_clip_path(&outer_path);
                }
                target.set_fill_rule(Fill::EvenOdd);
                target.push_clip_path(&ring_clip);
                target.set_fill_rule(Fill::NonZero);
                target.set_paint(color(paint));
                target.set_stroke(
                    Stroke::new(stroke_w)
                        .with_caps(cap)
                        .with_join(join)
                        .with_dashes(0.0, dash_pattern),
                );
                target.stroke_path(&mid_path);
                target.pop_clip();
                if needs_outer_clip {
                    target.pop_clip();
                }
                return;
            }

            // 超大几何（如 `33,554,432px` 宽盒或超大圆角弧）按局部可见裁剪窗精确裁段并保持精确弧长相位；
            // 若裁剪后仍超预算或非有限，退化为占空比均值单次填充杜绝 CPU/内存 DoS。
            let clipped = clip_center_pieces_with_phase(
                &pieces,
                visible_local_clip.map(|r| r.inflate(stroke_w * 2.0, stroke_w * 2.0)),
                dash_pattern[0],
                dash_period,
                is_closed,
            );
            let vis_len: f64 = clipped.iter().map(|(_, _, len)| *len).sum();
            if !vis_len.is_finite() || vis_len > max_total_len {
                fill_ring_duty(target, duty);
                return;
            }
            if vis_len <= 0.0 {
                return;
            }
            if needs_outer_clip {
                target.push_clip_path(&outer_path);
            }
            target.set_fill_rule(Fill::EvenOdd);
            target.push_clip_path(&ring_clip);
            target.set_fill_rule(Fill::NonZero);
            target.set_paint(color(paint));
            for (sub_path, phase_opt, _) in clipped {
                let stroke = match phase_opt {
                    Some(phase) => Stroke::new(stroke_w)
                        .with_caps(cap)
                        .with_join(join)
                        .with_dashes(phase, dash_pattern),
                    None => Stroke::new(stroke_w).with_caps(cap).with_join(join),
                };
                target.set_stroke(stroke);
                target.stroke_path(&sub_path);
            }
            target.pop_clip();
            if needs_outer_clip {
                target.pop_clip();
            }
        }
        _ => fill_border_ring(
            target,
            outer_rect,
            widths,
            outer_clamped,
            item_transform,
            paint,
        ),
    }
}

#[inline]
fn midpoint_cubic(o: CubicBez, i: CubicBez) -> CubicBez {
    let mid = |a: KurboPoint, b: KurboPoint| ((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
    CubicBez::new(
        mid(o.p0, i.p0),
        mid(o.p1, i.p1),
        mid(o.p2, i.p2),
        mid(o.p3, i.p3),
    )
}

/// 计算单边 `Dashed` 在异宽圆角/超椭圆斜切扇区内的精确最大径向环厚上界（利用贝塞尔凸包性质）：
/// 仅当邻边更宽且内角非零时适度放大 `stroke_w`，配合 `ring_clip ∩ side_miter_sector` 彻底消除角环未绘月牙缝。
fn compute_side_dash_stroke_width(
    outer: KurboRect,
    outer_clamped: CornerRadii,
    inner: KurboRect,
    inner_corners: CornerRadii,
    widths: [f32; 4],
    side: usize,
) -> f64 {
    let [wt, wr, wb, wl] = widths.map(f64::from);
    let mut stroke_w = f64::from(widths[side]);
    let corners_for_side = match side {
        0 => [(0usize, true), (1usize, false)],
        1 => [(1, true), (2, false)],
        2 => [(2, true), (3, false)],
        _ => [(3, true), (0, false)],
    };
    let solve_miter_root = |cb: CubicBez, f: &dyn Fn(KurboPoint) -> f64| -> f64 {
        if f(cb.p0) >= 0.0 {
            return 0.0;
        }
        if f(cb.p3) <= 0.0 {
            return 1.0;
        }
        let mut lo = 0.0_f64;
        let mut hi = 1.0_f64;
        for _ in 0..24 {
            let mid = 0.5 * (lo + hi);
            if f(cb.eval(mid)) < 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        0.5 * (lo + hi)
    };
    for (k, is_start) in corners_for_side {
        let o_list = super::superellipse::corner_shape_cubics(outer, outer_clamped, k);
        let i_list = super::superellipse::corner_shape_cubics(inner, inner_corners, k);
        if o_list.is_empty() || o_list.len() != i_list.len() {
            continue;
        }
        let miter_f = |p: KurboPoint| -> f64 {
            match k {
                0 => wt * (p.x - outer.x0) - wl * (p.y - outer.y0),
                1 => wr * (p.y - outer.y0) - wt * (outer.x1 - p.x),
                2 => wb * (outer.x1 - p.x) - wr * (outer.y1 - p.y),
                _ => wl * (outer.y1 - p.y) - wb * (p.x - outer.x0),
            }
        };
        for (o, i) in o_list.into_iter().zip(i_list) {
            let range = if is_start {
                if miter_f(o.p3) <= 0.0 && miter_f(i.p3) <= 0.0 {
                    continue;
                }
                let t_out = solve_miter_root(o, &miter_f);
                let t_in = solve_miter_root(i, &miter_f);
                t_out.min(t_in)..1.0
            } else {
                if miter_f(o.p0) >= 0.0 && miter_f(i.p0) >= 0.0 {
                    continue;
                }
                let t_out = solve_miter_root(o, &miter_f);
                let t_in = solve_miter_root(i, &miter_f);
                0.0..t_out.max(t_in)
            };
            let o_sub = o.subsegment(range.clone());
            let i_sub = i.subsegment(range);
            let d_corner = [
                (o_sub.p0, i_sub.p0),
                (o_sub.p1, i_sub.p1),
                (o_sub.p2, i_sub.p2),
                (o_sub.p3, i_sub.p3),
            ]
            .into_iter()
            .map(|(a, b)| a.distance(b))
            .fold(0.0_f64, f64::max);
            if d_corner.is_finite() {
                stroke_w = stroke_w.max(d_corner * 1.02);
            }
        }
    }
    stroke_w
}

#[path = "border_dash.rs"]
mod border_dash;

#[derive(Clone, Copy, Debug)]
enum CenterPiece {
    HLine {
        y: f64,
        x0: f64,
        x1: f64,
    },
    VLine {
        x: f64,
        y0: f64,
        y1: f64,
    },
    Arc {
        p0: (f64, f64),
        c1: (f64, f64),
        c2: (f64, f64),
        p1: (f64, f64),
    },
}

impl CenterPiece {
    fn from_cubic(cb: CubicBez) -> Self {
        Self::Arc {
            p0: (cb.p0.x, cb.p0.y),
            c1: (cb.p1.x, cb.p1.y),
            c2: (cb.p2.x, cb.p2.y),
            p1: (cb.p3.x, cb.p3.y),
        }
    }

    fn length(&self) -> f64 {
        match *self {
            Self::HLine { x0, x1, .. } => (x1 - x0).abs(),
            Self::VLine { y0, y1, .. } => (y1 - y0).abs(),
            Self::Arc { p0, c1, c2, p1 } => {
                let cb = CubicBez::new(p0, c1, c2, p1);
                cb.arclen(cubic_arc_acc(cb))
            }
        }
    }
}

#[inline]
fn cubic_arc_acc(cb: CubicBez) -> f64 {
    (cb.p0.distance(cb.p3) * 1e-6).clamp(1e-12, 1e-6)
}

#[inline]
fn seg_arc_acc(seg: PathSeg) -> f64 {
    (seg.start().distance(seg.end()) * 1e-6).clamp(1e-12, 1e-6)
}

fn path_arclen(path: &BezPath) -> f64 {
    path.segments().map(|s| s.arclen(seg_arc_acc(s))).sum()
}

fn pieces_to_path(pieces: &[CenterPiece], close: bool) -> BezPath {
    let mut path = BezPath::new();
    let mut started = false;
    for piece in pieces {
        match *piece {
            CenterPiece::HLine { y, x0, x1 } => {
                if (x1 - x0).abs() <= x0.abs().max(x1.abs()) * 1e-12 {
                    continue;
                }
                if !started {
                    path.move_to((x0, y));
                    started = true;
                }
                path.line_to((x1, y));
            }
            CenterPiece::VLine { x, y0, y1 } => {
                if (y1 - y0).abs() <= y0.abs().max(y1.abs()) * 1e-12 {
                    continue;
                }
                if !started {
                    path.move_to((x, y0));
                    started = true;
                }
                path.line_to((x, y1));
            }
            CenterPiece::Arc { p0, c1, c2, p1 } => {
                if !started {
                    path.move_to(p0);
                    started = true;
                }
                path.curve_to(c1, c2, p1);
            }
        }
    }
    if close && started {
        path.close_path();
    }
    path
}

/// 单调标量三次多项式 `g(t) ∈ [lo, hi]` 的精确参数区间 `[t0, t1] ⊆ [0, 1]`（53 位二分，零数值相消）。
fn monotonic_cubic_interval_1d(
    p0: f64,
    p1: f64,
    p2: f64,
    p3: f64,
    lo: f64,
    hi: f64,
) -> Option<(f64, f64)> {
    let inc = p3 >= p0;
    let (g_min, g_max) = if inc { (p0, p3) } else { (p3, p0) };
    if g_max < lo || g_min > hi {
        return None;
    }
    if g_min >= lo && g_max <= hi {
        return Some((0.0, 1.0));
    }
    let eval = |t: f64| -> f64 {
        let u = 1.0 - t;
        u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
    };
    let solve = |target: f64| -> f64 {
        if inc {
            if target <= p0 {
                return 0.0;
            }
            if target >= p3 {
                return 1.0;
            }
            let (mut a, mut b) = (0.0_f64, 1.0_f64);
            for _ in 0..53 {
                let m = 0.5 * (a + b);
                if eval(m) < target {
                    a = m;
                } else {
                    b = m;
                }
            }
            0.5 * (a + b)
        } else {
            if target >= p0 {
                return 0.0;
            }
            if target <= p3 {
                return 1.0;
            }
            let (mut a, mut b) = (0.0_f64, 1.0_f64);
            for _ in 0..53 {
                let m = 0.5 * (a + b);
                if eval(m) > target {
                    a = m;
                } else {
                    b = m;
                }
            }
            0.5 * (a + b)
        }
    };
    let (t0, t1) = if inc {
        (solve(lo), solve(hi))
    } else {
        (solve(hi), solve(lo))
    };
    Some((t0.min(t1), t0.max(t1)))
}

fn append_run_tail(dst: &mut BezPath, src: &BezPath) {
    if dst.elements().is_empty() {
        for el in src.elements() {
            dst.push(*el);
        }
        return;
    }
    for el in src.elements().iter().skip(1) {
        dst.push(*el);
    }
}

fn push_path_seg(dst: &mut BezPath, seg: PathSeg, need_move: &mut bool) {
    if *need_move {
        dst.move_to(seg.start());
        *need_move = false;
    }
    match seg {
        PathSeg::Line(l) => dst.line_to(l.p1),
        PathSeg::Quad(q) => dst.quad_to(q.p1, q.p2),
        PathSeg::Cubic(c) => dst.curve_to(c.p1, c.p2, c.p3),
    }
}

/// 按弧长 `dist` 将单条开路径切分为前后两段 `(left, right)`（用于闭合环首尾斜切拐角实线融合）。
fn split_bezpath_at_arclen(path: &BezPath, dist: f64, eps: f64) -> (BezPath, BezPath) {
    let mut left = BezPath::new();
    let mut right = BezPath::new();
    let mut left_move = true;
    let mut right_move = true;
    let mut rem = dist.max(0.0);
    let mut in_right = rem <= eps;

    for seg in path.segments() {
        if in_right {
            push_path_seg(&mut right, seg, &mut right_move);
            continue;
        }
        let acc = seg_arc_acc(seg);
        let seg_len = seg.arclen(acc);
        if seg_len <= rem + eps {
            push_path_seg(&mut left, seg, &mut left_move);
            rem = (rem - seg_len).max(0.0);
            if rem <= eps {
                in_right = true;
            }
        } else {
            let right_rem = (seg_len - rem).max(0.0);
            let t = match seg {
                PathSeg::Line(_) => (rem / seg_len).clamp(0.0, 1.0),
                _ if rem > 0.5 * seg_len => {
                    (1.0 - seg.reverse().inv_arclen(right_rem, acc)).clamp(0.0, 1.0)
                }
                _ => seg.inv_arclen(rem, acc).clamp(0.0, 1.0),
            };
            if rem > eps && t > 0.0 {
                push_path_seg(&mut left, seg.subsegment(0.0..t), &mut left_move);
            }
            if right_rem > eps && t < 1.0 {
                push_path_seg(&mut right, seg.subsegment(t..1.0), &mut right_move);
            }
            in_right = true;
        }
    }
    (left, right)
}

/// 裁剪中心线段并输出 `(path, dash_phase_opt, len)`：`Some(phase)` 按虚线模式描边，`None` 表示
/// 闭合环首尾活动段融合形成的连续斜切拐角实线，确保零重叠绘制且不偏移顶边 `phase = 0.0`。
fn clip_center_pieces_with_phase(
    pieces: &[CenterPiece],
    vis: Option<KurboRect>,
    dash_on: f64,
    dash_period: f64,
    is_closed: bool,
) -> Vec<(BezPath, Option<f64>, f64)> {
    struct ClippedRun {
        path: BezPath,
        start_pt: (f64, f64),
        end_pt: (f64, f64),
        clipped_start: bool,
        clipped_end: bool,
        phase: f64,
        len: f64,
    }

    let ring_scale = pieces
        .iter()
        .map(CenterPiece::length)
        .fold(0.0_f64, f64::max);
    let geom_eps = (ring_scale * 1e-12).max(f64::MIN_POSITIVE);
    let join_eps = (ring_scale * 1e-9).min(1e-6).max(geom_eps);

    let mut runs: Vec<ClippedRun> = Vec::new();
    let push_run = |runs: &mut Vec<ClippedRun>, curr: ClippedRun| {
        if let Some(prev) = runs.last_mut()
            && !prev.clipped_end
            && !curr.clipped_start
            && (prev.end_pt.0 - curr.start_pt.0).hypot(prev.end_pt.1 - curr.start_pt.1) <= join_eps
        {
            append_run_tail(&mut prev.path, &curr.path);
            prev.end_pt = curr.end_pt;
            prev.clipped_end = curr.clipped_end;
            prev.len += curr.len;
            return;
        }
        runs.push(curr);
    };

    let mut phase = 0.0_f64;
    let emit_axis_line = |len: f64,
                          fixed: f64,
                          a0: f64,
                          a1: f64,
                          horiz: bool,
                          phase: &mut f64,
                          runs: &mut Vec<ClippedRun>| {
        if len <= geom_eps {
            return;
        }
        let mk_pt = |c: f64| if horiz { (c, fixed) } else { (fixed, c) };
        let (s, e, start_dist, seg_len, cs, ce) = if let Some(v) = vis {
            let (f0, f1, v0, v1) = if horiz {
                (v.y0, v.y1, v.x0, v.x1)
            } else {
                (v.x0, v.x1, v.y0, v.y1)
            };
            if fixed < f0 || fixed > f1 {
                *phase += len;
                return;
            }
            let lo = a0.min(a1).max(v0);
            let hi = a0.max(a1).min(v1);
            if hi <= lo {
                *phase += len;
                return;
            }
            let (sa, ea, sd) = if a1 >= a0 {
                (lo, hi, lo - a0)
            } else {
                (hi, lo, a0 - hi)
            };
            let sl = hi - lo;
            (
                mk_pt(sa),
                mk_pt(ea),
                sd,
                sl,
                sd > geom_eps,
                (len - (sd + sl)) > geom_eps,
            )
        } else {
            (mk_pt(a0), mk_pt(a1), 0.0, len, false, false)
        };
        let mut p = BezPath::new();
        p.move_to(s);
        p.line_to(e);
        push_run(
            runs,
            ClippedRun {
                path: p,
                start_pt: s,
                end_pt: e,
                clipped_start: cs,
                clipped_end: ce,
                phase: (*phase + start_dist).rem_euclid(dash_period),
                len: seg_len,
            },
        );
        *phase += len;
    };
    for &piece in pieces {
        let len = piece.length();
        if !len.is_finite() {
            return vec![(BezPath::new(), Some(0.0), f64::INFINITY)];
        }
        match piece {
            CenterPiece::HLine { y, x0, x1 } => {
                emit_axis_line(len, y, x0, x1, true, &mut phase, &mut runs);
            }
            CenterPiece::VLine { x, y0, y1 } => {
                emit_axis_line(len, x, y0, y1, false, &mut phase, &mut runs);
            }
            CenterPiece::Arc { p0, c1, c2, p1 } => {
                if len <= geom_eps {
                    continue;
                }
                let cb = CubicBez::new(p0, c1, c2, p1);
                let (sub, clipped_start, clipped_end, start_dist, sub_len) = if let Some(v) = vis {
                    let Some((tx0, tx1)) =
                        monotonic_cubic_interval_1d(p0.0, c1.0, c2.0, p1.0, v.x0, v.x1)
                    else {
                        phase += len;
                        continue;
                    };
                    let Some((ty0, ty1)) =
                        monotonic_cubic_interval_1d(p0.1, c1.1, c2.1, p1.1, v.y0, v.y1)
                    else {
                        phase += len;
                        continue;
                    };
                    let ta = tx0.max(ty0);
                    let tb = tx1.min(ty1);
                    if tb <= ta + 1e-12 {
                        phase += len;
                        continue;
                    }
                    let cs = ta > 1e-12;
                    let ce = tb < 1.0 - 1e-12;
                    let sub = if cs || ce { cb.subsegment(ta..tb) } else { cb };
                    let sd = if cs {
                        let pre = cb.subsegment(0.0..ta);
                        pre.arclen(cubic_arc_acc(pre))
                    } else {
                        0.0
                    };
                    let sl = if cs || ce {
                        sub.arclen(cubic_arc_acc(sub))
                    } else {
                        len
                    };
                    (sub, cs, ce, sd, sl)
                } else {
                    (cb, false, false, 0.0, len)
                };
                if sub_len.is_finite() && start_dist.is_finite() && sub_len > geom_eps {
                    let mut p = BezPath::new();
                    p.move_to(sub.p0);
                    p.curve_to(sub.p1, sub.p2, sub.p3);
                    push_run(
                        &mut runs,
                        ClippedRun {
                            path: p,
                            start_pt: (sub.p0.x, sub.p0.y),
                            end_pt: (sub.p3.x, sub.p3.y),
                            clipped_start,
                            clipped_end,
                            phase: (phase + start_dist).rem_euclid(dash_period),
                            len: sub_len,
                        },
                    );
                }
                phase += len;
            }
        }
    }

    if is_closed {
        if runs.len() == 1 {
            let r = &mut runs[0];
            if !r.clipped_start
                && !r.clipped_end
                && (r.end_pt.0 - r.start_pt.0).hypot(r.end_pt.1 - r.start_pt.1) <= join_eps
            {
                r.path.close_path();
            }
        } else if runs.len() >= 2 {
            let dash_off = (dash_period - dash_on).max(0.0);
            let phase_tol = (phase.abs() * 1e-12)
                .max(dash_period * 1e-6)
                .min(if dash_off > 0.0 {
                    0.25 * dash_off
                } else {
                    dash_period * 1e-6
                });
            let can_wrap = {
                let first = &runs[0];
                let last = &runs[runs.len() - 1];
                !last.clipped_end
                    && !first.clipped_start
                    && first.phase <= phase_tol
                    && (last.end_pt.0 - first.start_pt.0).hypot(last.end_pt.1 - first.start_pt.1)
                        <= join_eps
            };
            if can_wrap {
                // 对齐 `kurbo::dash` 的 `ClosePath` 语义：末相位 `phi_end ∈ (phase_tol, dash_on + phase_tol]` 时
                // 融合首尾活动段为单一连续实线拐角（含 `phi_end == dash_on` 零重叠合并）；
                // 若 `phi_end` 落在整数倍周期双侧容差内（`<= phase_tol` 或 `>= dash_period - phase_tol`，含 `0.0`），
                // 将尾段回退至前一个空隙中点，杜绝 `kurbo::dash` 弧长舍入触发的幽灵圆帽重叠。
                let phi_end = phase.rem_euclid(dash_period);
                if phi_end > phase_tol && phi_end <= dash_on + phase_tol {
                    let first = runs.remove(0);
                    let last = runs.pop().expect("runs had >= 2 items");
                    let mut out: Vec<(BezPath, Option<f64>, f64)> = runs
                        .into_iter()
                        .map(|r| (r.path, Some(r.phase), r.len))
                        .collect();
                    let last_len = path_arclen(&last.path);
                    let first_len = path_arclen(&first.path);
                    let split_eps = (last_len.max(first_len) * 1e-14).max(f64::MIN_POSITIVE);
                    let d_tail = phi_end.min(dash_on).min(last_len);
                    let (_, tail_seg) = split_bezpath_at_arclen(
                        &last.path,
                        (last_len - d_tail).max(0.0),
                        split_eps,
                    );
                    let body_end = last_len - phi_end - 0.5 * dash_off;
                    if body_end > split_eps {
                        let (last_body, _) =
                            split_bezpath_at_arclen(&last.path, body_end, split_eps);
                        if !last_body.elements().is_empty() {
                            out.push((last_body, Some(last.phase), body_end));
                        }
                    }
                    let d_head = dash_on.min(first_len);
                    let (head_seg, _) = split_bezpath_at_arclen(&first.path, d_head, split_eps);
                    let mut corner_dash = tail_seg;
                    append_run_tail(&mut corner_dash, &head_seg);
                    if !corner_dash.elements().is_empty() {
                        out.push((corner_dash, None, d_tail + d_head));
                    }
                    if first_len > dash_period + split_eps {
                        let (_, first_body) =
                            split_bezpath_at_arclen(&first.path, dash_period, split_eps);
                        if !first_body.elements().is_empty() {
                            out.push((first_body, Some(0.0), first_len - dash_period));
                        }
                    }
                    return out;
                }
                if dash_off > 0.0 && (phi_end <= phase_tol || phi_end >= dash_period - phase_tol) {
                    let overshoot = if phi_end <= phase_tol {
                        phi_end
                    } else {
                        phi_end - dash_period
                    };
                    let last_idx = runs.len() - 1;
                    let last_len = path_arclen(&runs[last_idx].path);
                    let split_eps = (last_len * 1e-14).max(f64::MIN_POSITIVE);
                    let body_end = last_len - overshoot - 0.5 * dash_off;
                    if body_end > split_eps {
                        let (trimmed, _) =
                            split_bezpath_at_arclen(&runs[last_idx].path, body_end, split_eps);
                        if !trimmed.elements().is_empty() {
                            runs[last_idx].path = trimmed;
                            runs[last_idx].len = body_end;
                        } else {
                            runs.pop();
                        }
                    } else {
                        runs.pop();
                    }
                }
            }
        }
    }

    runs.into_iter()
        .map(|r| (r.path, Some(r.phase), r.len))
        .collect()
}

/// 构造统一四边（或塌缩单轴）虚线/点线中心线段序列（用于超大盒可见裁剪与塌缩 `outline` 降级）。
fn build_uniform_centerline_pieces(
    outer: KurboRect,
    mid: KurboRect,
    mid_corners: CornerRadii,
) -> Vec<CenterPiece> {
    build_uniform_centerline_pieces_with_corners(outer, mid, mid_corners).0
}

/// 构造统一中心线段序列并同步返回四角（`0=TL, 1=TR, 2=BR, 3=BL`）对应弧段在序列中的精确下标区间，
/// 供 `border_dash` 与 `Part A` 共享同一段序列与累计弧长起点。
fn build_uniform_centerline_pieces_with_corners(
    outer: KurboRect,
    mid: KurboRect,
    mid_corners: CornerRadii,
) -> (Vec<CenterPiece>, [std::ops::Range<usize>; 4]) {
    let empty_ranges = [0..0, 0..0, 0..0, 0..0];
    if mid.height() <= 0.0 && mid.width() > 0.0 {
        let y = (outer.y0 + outer.y1) * 0.5;
        return (
            vec![CenterPiece::HLine {
                y,
                x0: outer.x0,
                x1: outer.x1,
            }],
            empty_ranges,
        );
    }
    if mid.width() <= 0.0 && mid.height() > 0.0 {
        let x = (outer.x0 + outer.x1) * 0.5;
        return (
            vec![CenterPiece::VLine {
                x,
                y0: outer.y0,
                y1: outer.y1,
            }],
            empty_ranges,
        );
    }
    if mid.width() <= 0.0 || mid.height() <= 0.0 {
        return (Vec::new(), empty_ranges);
    }
    let c = mid_corners.clamp_overlap(mid.width(), mid.height());
    let (mx0, my0, mx1, my1) = (mid.x0, mid.y0, mid.x1, mid.y1);
    let mut pieces = Vec::with_capacity(16);
    let mut ranges = empty_ranges;
    pieces.push(CenterPiece::HLine {
        y: my0,
        x0: mx0 + c.tl.0,
        x1: mx1 - c.tr.0,
    });
    let s1 = pieces.len();
    for cb in super::superellipse::corner_shape_cubics(mid, c, 1) {
        pieces.push(CenterPiece::from_cubic(cb));
    }
    ranges[1] = s1..pieces.len();
    pieces.push(CenterPiece::VLine {
        x: mx1,
        y0: my0 + c.tr.1,
        y1: my1 - c.br.1,
    });
    let s2 = pieces.len();
    for cb in super::superellipse::corner_shape_cubics(mid, c, 2) {
        pieces.push(CenterPiece::from_cubic(cb));
    }
    ranges[2] = s2..pieces.len();
    pieces.push(CenterPiece::HLine {
        y: my1,
        x0: mx1 - c.br.0,
        x1: mx0 + c.bl.0,
    });
    let s3 = pieces.len();
    for cb in super::superellipse::corner_shape_cubics(mid, c, 3) {
        pieces.push(CenterPiece::from_cubic(cb));
    }
    ranges[3] = s3..pieces.len();
    pieces.push(CenterPiece::VLine {
        x: mx0,
        y0: my1 - c.bl.1,
        y1: my0 + c.tl.1,
    });
    let s0 = pieces.len();
    for cb in super::superellipse::corner_shape_cubics(mid, c, 0) {
        pieces.push(CenterPiece::from_cubic(cb));
    }
    ranges[0] = s0..pieces.len();
    (pieces, ranges)
}

/// 构造单边开放中心线段序列（仅含当前 `side` 直线段及内外 `corner-shape` 精确逐点中线弧，不含其余三边）：
/// - 仅当对应内角 `inner_corners` 与外角 `outer_clamped` 均非零时才弯入精确中线弧 `0.5 * (outer + inner)`，
///   既确保 `w/2 < r <= w` 粗圆角边不咬出未绘缺口，又保证异宽圆角与邻边共享同一条中线弧且 $C^0/G^1$ 连续。
fn build_side_centerline_pieces(
    outer: KurboRect,
    outer_clamped: CornerRadii,
    inner: KurboRect,
    inner_corners: CornerRadii,
    widths: [f32; 4],
    side: usize,
) -> Vec<CenterPiece> {
    if outer.width() <= 0.0 || outer.height() <= 0.0 {
        return Vec::new();
    }
    let mid_arc = |k: usize| -> Vec<CubicBez> {
        let o = super::superellipse::corner_shape_cubics(outer, outer_clamped, k);
        let i = super::superellipse::corner_shape_cubics(inner, inner_corners, k);
        if o.is_empty() || o.len() != i.len() {
            return Vec::new();
        }
        o.into_iter()
            .zip(i)
            .map(|(oc, ic)| midpoint_cubic(oc, ic))
            .collect()
    };
    let [wt, wr, wb, wl] = widths.map(f64::from);
    let mut pieces = Vec::with_capacity(8);
    match side {
        0 => {
            let y = outer.y0 + wt * 0.5;
            let tl = mid_arc(0);
            let tr = mid_arc(1);
            let x_start = if let Some(last) = tl.last() {
                for cb in &tl {
                    pieces.push(CenterPiece::from_cubic(*cb));
                }
                last.p3.x
            } else {
                outer.x0
            };
            let x_end = tr.first().map_or(outer.x1, |cb| cb.p0.x);
            pieces.push(CenterPiece::HLine {
                y,
                x0: x_start,
                x1: x_end,
            });
            for cb in tr {
                pieces.push(CenterPiece::from_cubic(cb));
            }
        }
        1 => {
            let x = outer.x1 - wr * 0.5;
            let tr = mid_arc(1);
            let br = mid_arc(2);
            let y_start = if let Some(last) = tr.last() {
                for cb in &tr {
                    pieces.push(CenterPiece::from_cubic(*cb));
                }
                last.p3.y
            } else {
                outer.y0
            };
            let y_end = br.first().map_or(outer.y1, |cb| cb.p0.y);
            pieces.push(CenterPiece::VLine {
                x,
                y0: y_start,
                y1: y_end,
            });
            for cb in br {
                pieces.push(CenterPiece::from_cubic(cb));
            }
        }
        2 => {
            let y = outer.y1 - wb * 0.5;
            let br = mid_arc(2);
            let bl = mid_arc(3);
            let x_start = if let Some(last) = br.last() {
                for cb in &br {
                    pieces.push(CenterPiece::from_cubic(*cb));
                }
                last.p3.x
            } else {
                outer.x1
            };
            let x_end = bl.first().map_or(outer.x0, |cb| cb.p0.x);
            pieces.push(CenterPiece::HLine {
                y,
                x0: x_start,
                x1: x_end,
            });
            for cb in bl {
                pieces.push(CenterPiece::from_cubic(cb));
            }
        }
        _ => {
            let x = outer.x0 + wl * 0.5;
            let bl = mid_arc(3);
            let tl = mid_arc(0);
            let y_start = if let Some(last) = bl.last() {
                for cb in &bl {
                    pieces.push(CenterPiece::from_cubic(*cb));
                }
                last.p3.y
            } else {
                outer.y1
            };
            let y_end = tl.first().map_or(outer.y0, |cb| cb.p0.y);
            pieces.push(CenterPiece::VLine {
                x,
                y0: y_start,
                y1: y_end,
            });
            for cb in tl {
                pieces.push(CenterPiece::from_cubic(cb));
            }
        }
    }
    pieces
}

/// 构造第 `side`（0=上, 1=右, 2=下, 3=左）的四角按厚度加权斜切扇区裁剪区。
///
/// 四条斜切射线从外角沿真实厚度比 `(±w_horiz, ±w_vert)` 以统一标量 `s = min(W/(wl+wr), H/(wt+wb))`
/// 推进，在非重叠时精确穿过真实内角、在单边超半盒或不对称对边满盒时按厚度比例完整切分整盒，
/// 同时完整覆盖 CSS 边框三角形与圆角半径大于边框厚度的整段圆角弧。
fn side_miter_sector(outer: KurboRect, widths: [f32; 4], side: usize) -> BezPath {
    let [wt, wr, wb, wl] = widths.map(f64::from);
    let w = outer.width();
    let h = outer.height();
    let tx = if wl + wr > 1e-9 {
        w / (wl + wr)
    } else {
        f64::INFINITY
    };
    let ty = if wt + wb > 1e-9 {
        h / (wt + wb)
    } else {
        f64::INFINITY
    };
    let s = tx.min(ty);
    if !s.is_finite() || s <= 0.0 {
        return BezPath::new();
    }
    let mtl = (outer.x0 + s * wl, outer.y0 + s * wt);
    let mtr = (outer.x1 - s * wr, outer.y0 + s * wt);
    let mbr = (outer.x1 - s * wr, outer.y1 - s * wb);
    let mbl = (outer.x0 + s * wl, outer.y1 - s * wb);
    let mut p = BezPath::new();
    match side {
        0 => {
            p.move_to((outer.x0, outer.y0));
            p.line_to((outer.x1, outer.y0));
            p.line_to(mtr);
            p.line_to(mtl);
        }
        1 => {
            p.move_to((outer.x1, outer.y0));
            p.line_to((outer.x1, outer.y1));
            p.line_to(mbr);
            p.line_to(mtr);
        }
        2 => {
            p.move_to((outer.x1, outer.y1));
            p.line_to((outer.x0, outer.y1));
            p.line_to(mbl);
            p.line_to(mbr);
        }
        _ => {
            p.move_to((outer.x0, outer.y1));
            p.line_to((outer.x0, outer.y0));
            p.line_to(mtl);
            p.line_to(mbl);
        }
    }
    p.close_path();
    p
}

/// 为 `groove`/`ridge`/`inset`/`outset` 计算经典 CSS 3D 明暗配色。
fn shade_3d_color(rgba: [u8; 4], lighter: bool) -> [u8; 4] {
    let adjust = |c: u8| -> u8 {
        if lighter {
            (f32::from(c) + (255.0 - f32::from(c)) * 0.35).round() as u8
        } else {
            (f32::from(c) * 0.65).round() as u8
        }
    };
    [adjust(rgba[0]), adjust(rgba[1]), adjust(rgba[2]), rgba[3]]
}

#[cfg(test)]
#[path = "tests/border_tests.rs"]
mod tests;
