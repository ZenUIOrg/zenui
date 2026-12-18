//! CSS 标准内缩边框环、逐边宽度/颜色/线型（`solid`/`dashed`/`dotted`/`double`/
//! `groove`/`ridge`/`inset`/`outset`）与完整外轮廓绘制原语。
//!
//! 边框严格画在边框盒内侧（`[border_box, padding_box]`），不再使用中心线描边导致
//! 0.5px 越界外溢；逐边通过四角斜切扇区裁剪无接缝拼接，无半透明重叠加深。

use vello_gpu::kurbo::{
    BezPath, Cap, CubicBez, ParamCurveArclen, Rect as KurboRect, Shape, Stroke,
};
use vello_gpu::peniko::Fill;
use zenui_style::BorderStyle;
use zenui_style::cascade::BorderStyleVal;

use crate::gpu::{RenderPalette, resolve_color};
use crate::scene::{PaintVisuals, ResolvedStyle, Visual};

use super::shape::{CornerRadii, append_path, build_rounded_rect_path, inset_rect};
use super::{color, with_opacity};

/// 单条边框/外轮廓允许提交给 `kurbo` 展开的最大虚线/点线周期数，防止超大盒或极细线宽引发 CPU/内存 DoS。
const MAX_BORDER_DASHES: usize = 4096;

/// 解析四边有效边框宽度 `[top, right, bottom, left]`（含内建控件默认 1px）。
pub(super) fn effective_border_widths(
    visual: Visual,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
) -> [f32; 4] {
    if style.border_style() == BorderStyle::None && visuals.and_then(|v| v.border_styles).is_none()
    {
        return [0.0; 4];
    }
    let default = match visual {
        Visual::Button { .. } | Visual::Checkbox { .. } | Visual::TextInput => 1.0,
        Visual::Container | Visual::Text | Visual::Icon | Visual::Image => 0.0,
    };
    let mut widths = style.border_widths().map(|w| w.unwrap_or(default).max(0.0));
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
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    visual: Visual,
    corners: CornerRadii,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    visible_local_clip: Option<KurboRect>,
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

    let opacity = style.opacity();
    let uniform_width = widths[0] == widths[1] && widths[1] == widths[2] && widths[2] == widths[3];
    let uniform_color = colors[0] == colors[1] && colors[1] == colors[2] && colors[2] == colors[3];
    let all_solid = styles.iter().all(|s| *s == BorderStyleVal::Solid);

    // 快路径：四边等宽同色实线 -> 单次 EvenOdd 精确内缩边框环。
    if uniform_width && uniform_color && all_solid {
        let paint = with_opacity(colors[0], opacity);
        if paint[3] == 0 {
            return;
        }
        fill_border_ring(target, rect, widths, corners, paint);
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
        let paint = with_opacity(colors[0], opacity);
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
        let paint = with_opacity(colors[side], opacity);
        if paint[3] == 0 {
            continue;
        }
        let sector = side_miter_sector(rect, widths, side);
        target.push_clip_path(&sector);
        match bs {
            BorderStyleVal::Solid | BorderStyleVal::Auto => {
                fill_border_ring(target, rect, widths, corners, paint);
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
                );
            }
            BorderStyleVal::Inset | BorderStyleVal::Outset => {
                let top_left = matches!(side, 0 | 3);
                let light = (bs == BorderStyleVal::Outset) == top_left;
                let shaded = shade_3d_color(paint, light);
                fill_border_ring(target, rect, widths, corners, shaded);
            }
            BorderStyleVal::Groove | BorderStyleVal::Ridge => {
                let top_left = matches!(side, 0 | 3);
                let outer_light = (bs == BorderStyleVal::Ridge) == top_left;
                let outer_color = shade_3d_color(paint, outer_light);
                let inner_color = shade_3d_color(paint, !outer_light);
                let half_w = widths.map(|v| v * 0.5);
                fill_border_ring(target, rect, half_w, corners, outer_color);
                let mid_rect = inset_rect(
                    rect,
                    f64::from(half_w[0]),
                    f64::from(half_w[1]),
                    f64::from(half_w[2]),
                    f64::from(half_w[3]),
                );
                let mid_corners = corners
                    .inset(
                        f64::from(half_w[0]),
                        f64::from(half_w[1]),
                        f64::from(half_w[2]),
                        f64::from(half_w[3]),
                    )
                    .clamp_overlap(mid_rect.width(), mid_rect.height());
                fill_border_ring(target, mid_rect, half_w, mid_corners, inner_color);
            }
            BorderStyleVal::None | BorderStyleVal::Hidden => {}
        }
        target.pop_clip();
    }
}

/// 绘制元素外轮廓（支持 `solid`/`dashed`/`dotted`/`double`/`groove`/`ridge`/`inset`/`outset`/`auto`）。
pub(super) fn paint_outline(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    corners: CornerRadii,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    visible_local_clip: Option<KurboRect>,
    palette: RenderPalette,
) {
    let width = style.outline_width();
    let outline_style = visuals.map_or(BorderStyleVal::Solid, |v| v.outline_style);
    if width <= 0.0 || outline_style.suppresses_border_width() {
        return;
    }
    let paint = with_opacity(
        style.outline_color().map_or(palette.ring, resolve_color),
        style.opacity(),
    );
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
    let outer_corners = outline_outer_corners(style, rect, outer_rect, corners, offset, w);
    let widths = [width; 4];

    match outline_style {
        BorderStyleVal::Solid | BorderStyleVal::Auto => {
            // `auto` 焦点环在无显式圆角时保持清晰实心环带（圆角外扩继承元素圆角）。
            fill_border_ring(target, outer_rect, widths, outer_corners, paint);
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
                            shade_3d_color(paint, outer_light),
                        );
                        let mid = inset_rect(outer_rect, w * 0.5, w * 0.5, w * 0.5, w * 0.5);
                        let mid_c = outer_corners
                            .inset(w * 0.5, w * 0.5, w * 0.5, w * 0.5)
                            .clamp_overlap(mid.width(), mid.height());
                        fill_border_ring(
                            target,
                            mid,
                            half,
                            mid_c,
                            shade_3d_color(paint, !outer_light),
                        );
                    }
                    _ => {}
                }
                target.pop_clip();
            }
        }
        BorderStyleVal::None | BorderStyleVal::Hidden => {}
    }
}

fn outline_outer_corners(
    style: ResolvedStyle,
    border: KurboRect,
    outer: KurboRect,
    border_corners: CornerRadii,
    offset: f64,
    width: f64,
) -> CornerRadii {
    let limit_min = outer.width().min(outer.height()) * 0.5;
    if style.is_outline_radius_full() {
        return CornerRadii::uniform(limit_min, limit_min);
    }
    if let Some(center_r) = style.outline_radius() {
        let r = (f64::from(center_r) + width * 0.5).clamp(0.0, limit_min);
        return CornerRadii::uniform(r, r);
    }
    let _ = border;
    border_corners
        .expand(offset + width)
        .clamp_overlap(outer.width(), outer.height())
}

fn fill_border_ring(
    target: &mut vello_gpu::Scene,
    outer_rect: KurboRect,
    widths: [f32; 4],
    outer_corners: CornerRadii,
    paint: [u8; 4],
) {
    let inner_rect = inset_rect(
        outer_rect,
        f64::from(widths[0]),
        f64::from(widths[1]),
        f64::from(widths[2]),
        f64::from(widths[3]),
    );
    let mut ring = build_rounded_rect_path(outer_rect, outer_corners);
    if inner_rect.width() > 0.0 && inner_rect.height() > 0.0 {
        let inner_corners = outer_corners
            .inset(
                f64::from(widths[0]),
                f64::from(widths[1]),
                f64::from(widths[2]),
                f64::from(widths[3]),
            )
            .clamp_overlap(inner_rect.width(), inner_rect.height());
        let inner_path = build_rounded_rect_path(inner_rect, inner_corners);
        append_path(&mut ring, &inner_path);
    }
    target.set_paint(color(paint));
    target.set_fill_rule(Fill::EvenOdd);
    target.fill_path(&ring);
    target.set_fill_rule(Fill::NonZero);
}

#[allow(clippy::too_many_arguments)]
fn paint_styled_ring(
    target: &mut vello_gpu::Scene,
    outer_rect: KurboRect,
    widths: [f32; 4],
    side_width: f32,
    outer_corners: CornerRadii,
    bs: BorderStyleVal,
    paint: [u8; 4],
    only_side: Option<usize>,
    visible_local_clip: Option<KurboRect>,
) {
    if side_width <= 0.0 || outer_rect.width() <= 0.0 || outer_rect.height() <= 0.0 {
        return;
    }
    match bs {
        BorderStyleVal::Double => {
            if side_width < 3.0 {
                fill_border_ring(target, outer_rect, widths, outer_corners, paint);
                return;
            }
            let third = widths.map(|v| {
                if v > 0.0 {
                    (v / 3.0).max(1.0).min(v)
                } else {
                    0.0
                }
            });
            fill_border_ring(target, outer_rect, third, outer_corners, paint);
            let inner_outer = inset_rect(
                outer_rect,
                f64::from((widths[0] - third[0]).max(0.0)),
                f64::from((widths[1] - third[1]).max(0.0)),
                f64::from((widths[2] - third[2]).max(0.0)),
                f64::from((widths[3] - third[3]).max(0.0)),
            );
            let inner_outer_c = outer_corners
                .inset(
                    f64::from((widths[0] - third[0]).max(0.0)),
                    f64::from((widths[1] - third[1]).max(0.0)),
                    f64::from((widths[2] - third[2]).max(0.0)),
                    f64::from((widths[3] - third[3]).max(0.0)),
                )
                .clamp_overlap(inner_outer.width(), inner_outer.height());
            fill_border_ring(target, inner_outer, third, inner_outer_c, paint);
        }
        BorderStyleVal::Dashed | BorderStyleVal::Dotted => {
            let outer_clamped =
                outer_corners.clamp_overlap(outer_rect.width(), outer_rect.height());
            let inner_rect = inset_rect(
                outer_rect,
                f64::from(widths[0]),
                f64::from(widths[1]),
                f64::from(widths[2]),
                f64::from(widths[3]),
            );
            let inner_corners = if inner_rect.width() > 0.0 && inner_rect.height() > 0.0 {
                outer_clamped
                    .inset(
                        f64::from(widths[0]),
                        f64::from(widths[1]),
                        f64::from(widths[2]),
                        f64::from(widths[3]),
                    )
                    .clamp_overlap(inner_rect.width(), inner_rect.height())
            } else {
                CornerRadii::ZERO
            };
            let mut ring_clip = build_rounded_rect_path(outer_rect, outer_clamped);
            if inner_rect.width() > 0.0 && inner_rect.height() > 0.0 {
                append_path(
                    &mut ring_clip,
                    &build_rounded_rect_path(inner_rect, inner_corners),
                );
            }

            let w = f64::from(side_width);
            let (dash_pattern, dash_period, duty, cap) = if bs == BorderStyleVal::Dashed {
                ([w * 3.0, w * 2.0], w * 5.0, 0.6_f32, Cap::Butt)
            } else {
                let gap = (w * 2.0).max(2.0);
                let duty = ((std::f64::consts::FRAC_PI_4 * w) / gap).clamp(0.15, 1.0) as f32;
                ([0.01, gap], 0.01 + gap, duty, Cap::Round)
            };

            let fill_ring_duty = |target: &mut vello_gpu::Scene, factor: f32| {
                let mut avg = paint;
                avg[3] = (f32::from(paint[3]) * factor).round().clamp(0.0, 255.0) as u8;
                if avg[3] == 0 {
                    return;
                }
                target.set_paint(color(avg));
                target.set_fill_rule(Fill::EvenOdd);
                target.fill_path(&ring_clip);
                target.set_fill_rule(Fill::NonZero);
            };

            // 亚像素虚线周期直接按占空比均值单次填充，避免 `kurbo` 展开百万级不可分辨短段。
            if dash_period < 0.5 {
                fill_ring_duty(target, duty);
                return;
            }

            // 异宽逐边虚/点线：垂直邻边按 `min(widths[i], side_width) * 0.5` 内缩，确保描边直达外角斜切区而不留缺口。
            let half_insets = widths.map(|v| f64::from(v.min(side_width)) * 0.5);
            let mid_rect = inset_rect(
                outer_rect,
                half_insets[0],
                half_insets[1],
                half_insets[2],
                half_insets[3],
            );
            let mid_corners = outer_clamped
                .inset(
                    half_insets[0],
                    half_insets[1],
                    half_insets[2],
                    half_insets[3],
                )
                .clamp_overlap(mid_rect.width(), mid_rect.height());

            // 统一环（如四边等宽边框与 `outline`）双轴均被线宽完全吞没时，直接实心填满 `ring_clip`。
            if only_side.is_none() && mid_rect.width() <= 0.0 && mid_rect.height() <= 0.0 {
                fill_ring_duty(target, 1.0);
                return;
            }

            let pieces = match only_side {
                Some(side) => build_side_centerline_pieces(
                    outer_rect,
                    mid_rect,
                    mid_corners,
                    inner_corners,
                    half_insets,
                    side,
                ),
                None => build_uniform_centerline_pieces(outer_rect, mid_rect, mid_corners),
            };
            if pieces.is_empty() {
                return;
            }

            let max_total_len = (MAX_BORDER_DASHES as f64) * dash_period;
            let total_len: f64 = pieces.iter().map(CenterPiece::length).sum();

            // 正常尺寸快路径：总虚线周期数在预算内，沿用完整闭合/单边连续路径保证跨角连续。
            if total_len <= max_total_len {
                let mid_path = match only_side {
                    None if mid_rect.width() > 0.0 && mid_rect.height() > 0.0 => {
                        build_rounded_rect_path(mid_rect, mid_corners)
                    }
                    _ => pieces_to_path(&pieces),
                };
                target.set_fill_rule(Fill::EvenOdd);
                target.push_clip_path(&ring_clip);
                target.set_fill_rule(Fill::NonZero);
                target.set_paint(color(paint));
                target.set_stroke(Stroke::new(w).with_caps(cap).with_dashes(0.0, dash_pattern));
                target.stroke_path(&mid_path);
                target.pop_clip();
                return;
            }

            // 超大几何（如 `33,554,432px` 宽盒）按局部可见裁剪窗先裁再描并保持精确虚线相位；
            // 若裁剪后仍超预算（如超大视口或超大圆弧），退化为占空比均值单次填充杜绝 CPU/内存 DoS。
            let clipped = clip_center_pieces_with_phase(
                &pieces,
                visible_local_clip.map(|r| r.inflate(w * 2.0, w * 2.0)),
                dash_period,
            );
            let vis_len: f64 = clipped.iter().map(|(_, _, len)| *len).sum();
            if vis_len <= 0.0 {
                return;
            }
            if vis_len > max_total_len {
                fill_ring_duty(target, duty);
                return;
            }
            target.set_fill_rule(Fill::EvenOdd);
            target.push_clip_path(&ring_clip);
            target.set_fill_rule(Fill::NonZero);
            target.set_paint(color(paint));
            for (sub_path, phase, _) in clipped {
                target.set_stroke(
                    Stroke::new(w)
                        .with_caps(cap)
                        .with_dashes(phase, dash_pattern),
                );
                target.stroke_path(&sub_path);
            }
            target.pop_clip();
        }
        _ => fill_border_ring(target, outer_rect, widths, outer_corners, paint),
    }
}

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
    fn length(&self) -> f64 {
        match *self {
            Self::HLine { x0, x1, .. } => (x1 - x0).abs(),
            Self::VLine { y0, y1, .. } => (y1 - y0).abs(),
            Self::Arc { p0, c1, c2, p1 } => CubicBez::new(p0, c1, c2, p1).arclen(0.1),
        }
    }
}

fn pieces_to_path(pieces: &[CenterPiece]) -> BezPath {
    let mut path = BezPath::new();
    let mut started = false;
    for piece in pieces {
        match *piece {
            CenterPiece::HLine { y, x0, x1 } => {
                if !started {
                    path.move_to((x0, y));
                    started = true;
                }
                path.line_to((x1, y));
            }
            CenterPiece::VLine { x, y0, y1 } => {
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
    path
}

fn clip_center_pieces_with_phase(
    pieces: &[CenterPiece],
    vis: Option<KurboRect>,
    dash_period: f64,
) -> Vec<(BezPath, f64, f64)> {
    let mut out = Vec::new();
    let mut phase = 0.0_f64;
    for &piece in pieces {
        let len = piece.length();
        match piece {
            CenterPiece::HLine { y, x0, x1 } => {
                if len <= 1e-9 {
                    continue;
                }
                if let Some(v) = vis {
                    if y < v.y0 || y > v.y1 {
                        phase += len;
                        continue;
                    }
                    let lo = x0.min(x1).max(v.x0);
                    let hi = x0.max(x1).min(v.x1);
                    if hi > lo {
                        let (sx, ex, start_dist) = if x1 >= x0 {
                            (lo, hi, lo - x0)
                        } else {
                            (hi, lo, x0 - hi)
                        };
                        let mut p = BezPath::new();
                        p.move_to((sx, y));
                        p.line_to((ex, y));
                        out.push((p, (phase + start_dist).rem_euclid(dash_period), hi - lo));
                    }
                } else {
                    let mut p = BezPath::new();
                    p.move_to((x0, y));
                    p.line_to((x1, y));
                    out.push((p, phase.rem_euclid(dash_period), len));
                }
                phase += len;
            }
            CenterPiece::VLine { x, y0, y1 } => {
                if len <= 1e-9 {
                    continue;
                }
                if let Some(v) = vis {
                    if x < v.x0 || x > v.x1 {
                        phase += len;
                        continue;
                    }
                    let lo = y0.min(y1).max(v.y0);
                    let hi = y0.max(y1).min(v.y1);
                    if hi > lo {
                        let (sy, ey, start_dist) = if y1 >= y0 {
                            (lo, hi, lo - y0)
                        } else {
                            (hi, lo, y0 - hi)
                        };
                        let mut p = BezPath::new();
                        p.move_to((x, sy));
                        p.line_to((x, ey));
                        out.push((p, (phase + start_dist).rem_euclid(dash_period), hi - lo));
                    }
                } else {
                    let mut p = BezPath::new();
                    p.move_to((x, y0));
                    p.line_to((x, y1));
                    out.push((p, phase.rem_euclid(dash_period), len));
                }
                phase += len;
            }
            CenterPiece::Arc { p0, c1, c2, p1 } => {
                let mut p = BezPath::new();
                p.move_to(p0);
                p.curve_to(c1, c2, p1);
                let visible = vis.is_none_or(|v| !p.bounding_box().intersect(v).is_zero_area());
                if visible && len > 1e-9 {
                    out.push((p, phase.rem_euclid(dash_period), len));
                }
                phase += len;
            }
        }
    }
    out
}

/// 构造统一四边（或塌缩单轴）虚线/点线中心线段序列（用于超大盒可见裁剪与塌缩 `outline` 降级）。
fn build_uniform_centerline_pieces(
    outer: KurboRect,
    mid: KurboRect,
    mid_corners: CornerRadii,
) -> Vec<CenterPiece> {
    if mid.height() <= 0.0 && mid.width() > 0.0 {
        let y = (outer.y0 + outer.y1) * 0.5;
        return vec![CenterPiece::HLine {
            y,
            x0: outer.x0,
            x1: outer.x1,
        }];
    }
    if mid.width() <= 0.0 && mid.height() > 0.0 {
        let x = (outer.x0 + outer.x1) * 0.5;
        return vec![CenterPiece::VLine {
            x,
            y0: outer.y0,
            y1: outer.y1,
        }];
    }
    if mid.width() <= 0.0 || mid.height() <= 0.0 {
        return Vec::new();
    }
    const KAPPA: f64 = 0.552_284_749_830_793_6;
    let c = mid_corners.clamp_overlap(mid.width(), mid.height());
    let (mx0, my0, mx1, my1) = (mid.x0, mid.y0, mid.x1, mid.y1);
    let mut pieces = Vec::with_capacity(8);
    pieces.push(CenterPiece::HLine {
        y: my0,
        x0: mx0 + c.tl.0,
        x1: mx1 - c.tr.0,
    });
    if c.tr.0 > 0.0 && c.tr.1 > 0.0 {
        pieces.push(CenterPiece::Arc {
            p0: (mx1 - c.tr.0, my0),
            c1: (mx1 - c.tr.0 + c.tr.0 * KAPPA, my0),
            c2: (mx1, my0 + c.tr.1 - c.tr.1 * KAPPA),
            p1: (mx1, my0 + c.tr.1),
        });
    }
    pieces.push(CenterPiece::VLine {
        x: mx1,
        y0: my0 + c.tr.1,
        y1: my1 - c.br.1,
    });
    if c.br.0 > 0.0 && c.br.1 > 0.0 {
        pieces.push(CenterPiece::Arc {
            p0: (mx1, my1 - c.br.1),
            c1: (mx1, my1 - c.br.1 + c.br.1 * KAPPA),
            c2: (mx1 - c.br.0 + c.br.0 * KAPPA, my1),
            p1: (mx1 - c.br.0, my1),
        });
    }
    pieces.push(CenterPiece::HLine {
        y: my1,
        x0: mx1 - c.br.0,
        x1: mx0 + c.bl.0,
    });
    if c.bl.0 > 0.0 && c.bl.1 > 0.0 {
        pieces.push(CenterPiece::Arc {
            p0: (mx0 + c.bl.0, my1),
            c1: (mx0 + c.bl.0 - c.bl.0 * KAPPA, my1),
            c2: (mx0, my1 - c.bl.1 + c.bl.1 * KAPPA),
            p1: (mx0, my1 - c.bl.1),
        });
    }
    pieces.push(CenterPiece::VLine {
        x: mx0,
        y0: my1 - c.bl.1,
        y1: my0 + c.tl.1,
    });
    if c.tl.0 > 0.0 && c.tl.1 > 0.0 {
        pieces.push(CenterPiece::Arc {
            p0: (mx0, my0 + c.tl.1),
            c1: (mx0, my0 + c.tl.1 - c.tl.1 * KAPPA),
            c2: (mx0 + c.tl.0 - c.tl.0 * KAPPA, my0),
            p1: (mx0 + c.tl.0, my0),
        });
    }
    pieces
}

/// 构造单边开放中心线段序列（仅含当前 `side` 直线段及内角真正圆润的相邻圆角四分之一弧，不含其余三边）：
/// - 仅当对应内角 `inner_corners` 非零（即 `r > w`）时才弯入圆角弧，防止 `w/2 < r <= w` 粗圆角边
///   被 `Cap::Butt` 在角壁处咬出未绘制三角缺口；
/// - 杜绝逐边 `dashed`/`dotted` 描边时零宽或异宽邻边落入斜切扇区污染虚线间隙。
fn build_side_centerline_pieces(
    outer: KurboRect,
    mid: KurboRect,
    mid_corners: CornerRadii,
    inner_corners: CornerRadii,
    half_insets: [f64; 4],
    side: usize,
) -> Vec<CenterPiece> {
    if outer.width() <= 0.0 || outer.height() <= 0.0 {
        return Vec::new();
    }
    const KAPPA: f64 = 0.552_284_749_830_793_6;
    let c = if mid.width() > 0.0 && mid.height() > 0.0 {
        mid_corners.clamp_overlap(mid.width(), mid.height())
    } else {
        CornerRadii::ZERO
    };
    let use_tl =
        inner_corners.tl.0 > 0.0 && inner_corners.tl.1 > 0.0 && c.tl.0 > 0.0 && c.tl.1 > 0.0;
    let use_tr =
        inner_corners.tr.0 > 0.0 && inner_corners.tr.1 > 0.0 && c.tr.0 > 0.0 && c.tr.1 > 0.0;
    let use_br =
        inner_corners.br.0 > 0.0 && inner_corners.br.1 > 0.0 && c.br.0 > 0.0 && c.br.1 > 0.0;
    let use_bl =
        inner_corners.bl.0 > 0.0 && inner_corners.bl.1 > 0.0 && c.bl.0 > 0.0 && c.bl.1 > 0.0;
    let (mx0, my0, mx1, my1) = (mid.x0, mid.y0, mid.x1, mid.y1);
    let mut pieces = Vec::with_capacity(3);
    match side {
        0 => {
            let y = outer.y0 + half_insets[0];
            let x_start = if use_tl {
                pieces.push(CenterPiece::Arc {
                    p0: (mx0, my0 + c.tl.1),
                    c1: (mx0, my0 + c.tl.1 - c.tl.1 * KAPPA),
                    c2: (mx0 + c.tl.0 - c.tl.0 * KAPPA, my0),
                    p1: (mx0 + c.tl.0, my0),
                });
                mx0 + c.tl.0
            } else {
                outer.x0
            };
            let x_end = if use_tr { mx1 - c.tr.0 } else { outer.x1 };
            pieces.push(CenterPiece::HLine {
                y: if use_tl || use_tr { my0 } else { y },
                x0: x_start,
                x1: x_end,
            });
            if use_tr {
                pieces.push(CenterPiece::Arc {
                    p0: (mx1 - c.tr.0, my0),
                    c1: (mx1 - c.tr.0 + c.tr.0 * KAPPA, my0),
                    c2: (mx1, my0 + c.tr.1 - c.tr.1 * KAPPA),
                    p1: (mx1, my0 + c.tr.1),
                });
            }
        }
        1 => {
            let x = outer.x1 - half_insets[1];
            let y_start = if use_tr {
                pieces.push(CenterPiece::Arc {
                    p0: (mx1 - c.tr.0, my0),
                    c1: (mx1 - c.tr.0 + c.tr.0 * KAPPA, my0),
                    c2: (mx1, my0 + c.tr.1 - c.tr.1 * KAPPA),
                    p1: (mx1, my0 + c.tr.1),
                });
                my0 + c.tr.1
            } else {
                outer.y0
            };
            let y_end = if use_br { my1 - c.br.1 } else { outer.y1 };
            pieces.push(CenterPiece::VLine {
                x: if use_tr || use_br { mx1 } else { x },
                y0: y_start,
                y1: y_end,
            });
            if use_br {
                pieces.push(CenterPiece::Arc {
                    p0: (mx1, my1 - c.br.1),
                    c1: (mx1, my1 - c.br.1 + c.br.1 * KAPPA),
                    c2: (mx1 - c.br.0 + c.br.0 * KAPPA, my1),
                    p1: (mx1 - c.br.0, my1),
                });
            }
        }
        2 => {
            let y = outer.y1 - half_insets[2];
            let x_start = if use_br {
                pieces.push(CenterPiece::Arc {
                    p0: (mx1, my1 - c.br.1),
                    c1: (mx1, my1 - c.br.1 + c.br.1 * KAPPA),
                    c2: (mx1 - c.br.0 + c.br.0 * KAPPA, my1),
                    p1: (mx1 - c.br.0, my1),
                });
                mx1 - c.br.0
            } else {
                outer.x1
            };
            let x_end = if use_bl { mx0 + c.bl.0 } else { outer.x0 };
            pieces.push(CenterPiece::HLine {
                y: if use_br || use_bl { my1 } else { y },
                x0: x_start,
                x1: x_end,
            });
            if use_bl {
                pieces.push(CenterPiece::Arc {
                    p0: (mx0 + c.bl.0, my1),
                    c1: (mx0 + c.bl.0 - c.bl.0 * KAPPA, my1),
                    c2: (mx0, my1 - c.bl.1 + c.bl.1 * KAPPA),
                    p1: (mx0, my1 - c.bl.1),
                });
            }
        }
        _ => {
            let x = outer.x0 + half_insets[3];
            let y_start = if use_bl {
                pieces.push(CenterPiece::Arc {
                    p0: (mx0 + c.bl.0, my1),
                    c1: (mx0 + c.bl.0 - c.bl.0 * KAPPA, my1),
                    c2: (mx0, my1 - c.bl.1 + c.bl.1 * KAPPA),
                    p1: (mx0, my1 - c.bl.1),
                });
                my1 - c.bl.1
            } else {
                outer.y1
            };
            let y_end = if use_tl { my0 + c.tl.1 } else { outer.y0 };
            pieces.push(CenterPiece::VLine {
                x: if use_bl || use_tl { mx0 } else { x },
                y0: y_start,
                y1: y_end,
            });
            if use_tl {
                pieces.push(CenterPiece::Arc {
                    p0: (mx0, my0 + c.tl.1),
                    c1: (mx0, my0 + c.tl.1 - c.tl.1 * KAPPA),
                    c2: (mx0 + c.tl.0 - c.tl.0 * KAPPA, my0),
                    p1: (mx0 + c.tl.0, my0),
                });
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
mod tests {
    use super::*;
    use vello_gpu::kurbo::Shape;

    #[test]
    fn side_miter_sector_handles_thick_single_asymmetric_and_css_triangle_borders() {
        let outer = KurboRect::new(0.0, 0.0, 100.0, 40.0);

        // Single thick top border (30px in 40px box): must cover full box, never clipped at y=20.
        let top_single = side_miter_sector(outer, [30.0, 0.0, 0.0, 0.0], 0).bounding_box();
        assert!((top_single.y0 - 0.0).abs() < 1e-6);
        assert!((top_single.y1 - 40.0).abs() < 1e-6);

        // Asymmetric opposing borders (30px top, 10px bottom): exact split at y=30.
        let top_asym = side_miter_sector(outer, [30.0, 0.0, 10.0, 0.0], 0).bounding_box();
        let bot_asym = side_miter_sector(outer, [30.0, 0.0, 10.0, 0.0], 2).bounding_box();
        assert!((top_asym.y1 - 30.0).abs() < 1e-6);
        assert!((bot_asym.y0 - 30.0).abs() < 1e-6);
        assert!((bot_asym.y1 - 40.0).abs() < 1e-6);

        // Overlapping borders (60px top, 20px bottom in 40px box): proportional 3:1 split at y=30.
        let top_ov = side_miter_sector(outer, [60.0, 0.0, 20.0, 0.0], 0).bounding_box();
        assert!((top_ov.y1 - 30.0).abs() < 1e-6);

        // CSS triangle (40x40, bottom=40, left=20, right=20): bottom sector reaches apex (20, 0).
        let tri_box = KurboRect::new(0.0, 0.0, 40.0, 40.0);
        let tri_bot = side_miter_sector(tri_box, [0.0, 20.0, 40.0, 20.0], 2).bounding_box();
        assert!((tri_bot.y0 - 0.0).abs() < 1e-6);
        assert!((tri_bot.y1 - 40.0).abs() < 1e-6);

        // Single-side top dashed border centerline must only span the top edge (no bottom/side bleed).
        let thin_box = KurboRect::new(0.0, 0.0, 100.0, 24.0);
        let half_insets = [10.0, 0.0, 0.0, 0.0];
        let mid = inset_rect(thin_box, 10.0, 0.0, 0.0, 0.0);
        let top_pieces = build_side_centerline_pieces(
            thin_box,
            mid,
            CornerRadii::ZERO,
            CornerRadii::ZERO,
            half_insets,
            0,
        );
        let bb = pieces_to_path(&top_pieces).bounding_box();
        assert!((bb.x0 - 0.0).abs() < 1e-6 && (bb.x1 - 100.0).abs() < 1e-6);
        assert!((bb.y0 - 10.0).abs() < 1e-6 && (bb.y1 - 10.0).abs() < 1e-6);

        // Thick rounded border (`w/2 < r <= w`): inner corner is sharp, so centerline stays straight [0, 100] at y=15.
        let sq_box = KurboRect::new(0.0, 0.0, 100.0, 100.0);
        let outer_c = CornerRadii::uniform(20.0, 20.0);
        let mid_c = outer_c.inset(15.0, 0.0, 0.0, 0.0);
        let inner_c = outer_c.inset(30.0, 0.0, 0.0, 0.0);
        let thick_pieces = build_side_centerline_pieces(
            sq_box,
            inset_rect(sq_box, 15.0, 0.0, 0.0, 0.0),
            mid_c,
            inner_c,
            [15.0, 0.0, 0.0, 0.0],
            0,
        );
        assert_eq!(thick_pieces.len(), 1);
        let thick_bb = pieces_to_path(&thick_pieces).bounding_box();
        assert!((thick_bb.x0 - 0.0).abs() < 1e-6 && (thick_bb.x1 - 100.0).abs() < 1e-6);
        assert!((thick_bb.y0 - 15.0).abs() < 1e-6 && (thick_bb.y1 - 15.0).abs() < 1e-6);

        // Collapsed uniform outline (`100x4` with `4px` dashed outline) yields a surviving horizontal centerline.
        let flat_box = KurboRect::new(0.0, 0.0, 100.0, 4.0);
        let flat_pieces = build_uniform_centerline_pieces(
            flat_box,
            inset_rect(flat_box, 2.0, 2.0, 2.0, 2.0),
            CornerRadii::ZERO,
        );
        assert_eq!(flat_pieces.len(), 1);
        let flat_bb = pieces_to_path(&flat_pieces).bounding_box();
        assert!((flat_bb.x0 - 0.0).abs() < 1e-6 && (flat_bb.x1 - 100.0).abs() < 1e-6);
        assert!((flat_bb.y0 - 2.0).abs() < 1e-6 && (flat_bb.y1 - 2.0).abs() < 1e-6);

        // Huge 33,554,432px dashed top border clipped to 800px viewport emits <= 1 bounded segment with exact phase.
        let huge_pieces = [CenterPiece::HLine {
            y: 0.5,
            x0: 0.0,
            x1: 33_554_432.0,
        }];
        let clipped = clip_center_pieces_with_phase(
            &huge_pieces,
            Some(KurboRect::new(1000.0, -2.0, 1800.0, 600.0)),
            5.0,
        );
        assert_eq!(clipped.len(), 1);
        assert!((clipped[0].1 - 0.0).abs() < 1e-9);
        assert!((clipped[0].2 - 800.0).abs() < 1e-6);
        let clipped_offset = clip_center_pieces_with_phase(
            &huge_pieces,
            Some(KurboRect::new(1002.0, -2.0, 1800.0, 600.0)),
            5.0,
        );
        assert!((clipped_offset[0].1 - 2.0).abs() < 1e-9);
    }
}
