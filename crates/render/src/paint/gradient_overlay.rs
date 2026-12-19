//! 非重复径向/圆锥渐变 `lo == 0` 首段叠加层、居中超窄径向处理、全瓦片 `Extend::Repeat` LUT 判定、
//! 规则瓦片网格零接缝模棋盘格步长计算，以及居中/大范围重复圆锥零锚定旋转 `Sweep` 扇区群绘制引擎。

use std::f64::consts::{FRAC_PI_2, PI};

use vello_gpu::color::{AlphaColor, ColorSpaceTag, HueDirection, Srgb};
use vello_gpu::kurbo::{Affine, BezPath, Ellipse, Point as KurboPoint, Rect as KurboRect, Shape};
use vello_gpu::peniko::{
    BlendMode, ColorStops, Compose, Extend, Fill, Gradient, GradientKind, Mix,
    RadialGradientPosition, SweepGradientPosition,
};
use zenui_style::cascade::LengthPercentage;

use super::PaintScale;
use super::gradient_avg::{average_1d_interval, average_conic_tile_2d};
use super::gradient_bands::{
    find_lut_split_offset, is_linear_grad_lut_safe, is_linear_stops_lut_safe,
};
use super::gradient_build::BuiltGradient;
use super::gradient_stops::{
    ResolvedEntry, eval_entries_at, materialize_stops_for_range, resolve_edge_pad_color,
};
use super::gradient_subdiv::{
    LeafPaint, LeafShape, SWEEP_OCTANT_JUMP_RAD, SWEEP_OCTANT_JUMP_TURNS, SubdivLeaf,
    emit_seamless_leaves, min_feature_span_in_range,
};
use super::shape::{
    append_path, clip_poly_by_halfplane, poly_area_and_centroid, poly_bbox, poly_to_bezpath,
    rect_corners,
};

/// `BuiltGradient::Layered` 的底图与叠加层画笔（支持纯色或渐变）。
pub(super) enum OverlayPaint {
    Solid(AlphaColor<Srgb>),
    Gradient(Box<Gradient>, Affine),
}

pub(super) enum LeadingOverlay {
    RadialCore {
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
        r_split: f64,
        paint: OverlayPaint,
    },
    /// 3 片旋转 `Sweep` 凸扇区划分：右半平面旋转 `-90°`，左半平面旋转 `+90°`，
    /// 将 `Sweep` 的 `0/1` 回绕线移至距离 `from_deg` ≥ 90° 处，彻底消除接缝串色与 `EvenOdd` 暗边。
    ConicWedge {
        cx: f64,
        cy: f64,
        from_deg: f64,
        t_split: f64,
        /// `tau ∈ [0, t_split]` 的凸扇区画笔（渐变时已在 `base_xf * rotate(-90°)` 坐标系下构造）。
        wedge_paint: OverlayPaint,
        /// `tau ∈ [0.5, 1.0]` 的左半平面画笔（`hi <= 0.5` 为纯色外延，否则共享 `base_stops` 并旋转 `+90°`）。
        left_paint: OverlayPaint,
    },
}

impl LeadingOverlay {
    pub(super) const fn cost_per_tile(&self) -> usize {
        match self {
            Self::RadialCore { .. } => 2,
            Self::ConicWedge { .. } => 3,
        }
    }
}

pub(super) fn radial_f32_params(
    rx: f64,
    ry: f64,
    start_r: f64,
    end_r: f64,
) -> Option<(f64, bool, f32, f32)> {
    let dr = end_r - start_r;
    if !dr.is_finite() || dr <= 0.0 || !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0
    {
        return None;
    }
    let r_ref = rx.max(ry);
    let need_rescale = r_ref * dr < 1e-2 || r_ref * end_r > 1e30;
    let r_paint = if need_rescale { 1.0 / dr } else { r_ref };
    let sr_f32 = (start_r * r_paint) as f32;
    let er_f32 = (end_r * r_paint) as f32;
    (sr_f32.is_finite() && er_f32.is_finite() && er_f32 - sr_f32 > 1e-5).then_some((
        r_paint,
        need_rescale,
        sr_f32,
        er_f32,
    ))
}

/// 构造径向渐变并在半径过小（`< 1e-2`）、过大（`> 1e30`）、非圆或圆心远离原点时
/// 重映射至局部规范空间 + `paint_transform`；若 `f32` 起止半径退化则返回 `None`。
#[allow(clippy::too_many_arguments)]
pub(super) fn make_rescaled_radial(
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    start_r: f64,
    end_r: f64,
    stops: ColorStops,
    extend: Extend,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> Option<(Gradient, Affine)> {
    let (r_paint, need_rescale, sr_f32, er_f32) = radial_f32_params(rx, ry, start_r, end_r)?;
    let r_ref = rx.max(ry);
    let is_circle = !need_rescale
        && (rx - ry).abs() <= 1e-4 * r_ref
        && cx.abs().max(cy.abs()) <= 1e4 * (r_ref * (end_r - start_r));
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
        interpolation_cs: cs,
        hue_direction: hue,
        stops,
        ..Default::default()
    };
    Some((gradient, paint_transform))
}

/// 居中/近圆心超窄非重复径向（`start_r / dr > 1e5` 或 `f32` 退化）精确处理：
/// 物理过渡宽 `<= 0.25 px` 时直接以精确反走样椭圆内核 + 外底纯色绘制；
/// 否则在 `f32` 退化时对称扩宽域至 `mid * 1e-4` 并重新物化色标，避免坍塌为单色。
#[allow(clippy::too_many_arguments)]
pub(super) fn try_build_radial_narrow_core(
    entries: &[ResolvedEntry],
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    start_r: f64,
    end_r: f64,
    dom_hi: f64,
    f32_collapsed: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
    avg_color: Option<AlphaColor<Srgb>>,
) -> Option<BuiltGradient> {
    let dr = end_r - start_r;
    if !dr.is_finite() || dr <= 0.0 || !start_r.is_finite() || start_r <= 0.0 {
        return None;
    }
    let mid = 0.5 * (start_r + end_r);
    let dr_phys = paint_scale.ellipse_max_radius_phys(rx * dr, ry * dr);
    if !dr_phys.is_finite() || dr_phys <= 0.25 {
        let eps = (mid * 1e-12).max(1e-15);
        let inner = if start_r <= entries[0].pos + eps {
            resolve_edge_pad_color(entries, true, cs)
        } else {
            eval_entries_at(entries, start_r, cs, hue, false)
        }
        .to_alpha_color::<Srgb>();
        let outer = if end_r >= entries[entries.len() - 1].pos - eps {
            resolve_edge_pad_color(entries, false, cs)
        } else {
            eval_entries_at(entries, end_r, cs, hue, true)
        }
        .to_alpha_color::<Srgb>();
        return Some(BuiltGradient::Layered {
            base_paint: OverlayPaint::Solid(outer),
            overlay: Box::new(LeadingOverlay::RadialCore {
                cx,
                cy,
                rx,
                ry,
                r_split: mid,
                paint: OverlayPaint::Solid(inner),
            }),
            avg_color,
        });
    }
    if !f32_collapsed {
        return None;
    }
    let dr_w = (mid * 1e-4).max(dr);
    let lo_w = (mid - 0.5 * dr_w).max(0.0);
    let hi_w = lo_w + dr_w;
    let preserve_right = entries[entries.len() - 1].pos < dom_hi - dom_hi * 1e-12;
    let (stops, g_cs, g_hue) =
        materialize_stops_for_range(entries, lo_w, hi_w, cs, hue, true, preserve_right);
    let dr_phys = paint_scale.ellipse_max_radius_phys(rx * (hi_w - lo_w), ry * (hi_w - lo_w));
    if !is_linear_stops_lut_safe(&stops, g_cs, dr_phys) {
        return None;
    }
    let (gradient, paint_transform) =
        make_rescaled_radial(cx, cy, rx, ry, lo_w, hi_w, stops, Extend::Pad, g_cs, g_hue)?;
    Some(BuiltGradient::Gradient {
        gradient: Box::new(gradient),
        paint_transform,
        linear_fast: None,
        avg_color,
    })
}

/// 在 `lo == 0` 首段窄于 `1/2048` 时为非重复径向渐变构造 `(OverlayPaint, LeadingOverlay::RadialCore)`。
#[allow(clippy::too_many_arguments)]
pub(super) fn try_build_radial_leading_overlay(
    entries: &[ResolvedEntry],
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    end_r: f64,
    dom_hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
) -> Option<(OverlayPaint, LeadingOverlay)> {
    if !end_r.is_finite() || end_r <= 0.0 {
        return None;
    }
    let trigger_lim = end_r / 2048.0;
    let mut min_crushed = f64::INFINITY;
    for e in entries {
        for pos in std::iter::once(e.pos).chain(e.hint_before) {
            if pos > 0.0
                && pos <= trigger_lim
                && paint_scale.ellipse_max_radius_phys(rx * pos, ry * pos) >= 0.25
            {
                min_crushed = min_crushed.min(pos);
            }
        }
    }
    if !min_crushed.is_finite() {
        return None;
    }
    let eps = (end_r * 1e-12).max(1e-15);
    let max_split = (end_r / 256.0).min(min_crushed * 1024.0);
    let r_split = entries
        .iter()
        .flat_map(|e| std::iter::once(e.pos).chain(e.hint_before))
        .filter(|&pos| pos > eps && pos <= max_split && pos < end_r - eps)
        .fold(0.0_f64, f64::max);
    if r_split <= eps || r_split >= end_r - eps {
        return None;
    }
    let preserve_right = entries[entries.len() - 1].pos < dom_hi - dom_hi * 1e-12;
    let (base_stops, b_cs, b_hue) =
        materialize_stops_for_range(entries, r_split, end_r, cs, hue, false, preserve_right);
    let base_phys =
        paint_scale.ellipse_max_radius_phys(rx * (end_r - r_split), ry * (end_r - r_split));
    if !is_linear_stops_lut_safe(&base_stops, b_cs, base_phys) {
        return None;
    }
    let (base_grad, base_xf) = make_rescaled_radial(
        cx,
        cy,
        rx,
        ry,
        r_split,
        end_r,
        base_stops,
        Extend::Pad,
        b_cs,
        b_hue,
    )?;
    let first_t = entries[0].pos;
    let core_paint = if first_t >= r_split - eps {
        OverlayPaint::Solid(resolve_edge_pad_color(entries, true, cs).to_alpha_color::<Srgb>())
    } else {
        let (core_stops, c_cs, c_hue) =
            materialize_stops_for_range(entries, 0.0, r_split, cs, hue, false, false);
        let core_phys = paint_scale.ellipse_max_radius_phys(rx * r_split, ry * r_split);
        if !is_linear_stops_lut_safe(&core_stops, c_cs, core_phys) {
            return None;
        }
        let (core_grad, core_xf) = make_rescaled_radial(
            cx,
            cy,
            rx,
            ry,
            0.0,
            r_split,
            core_stops,
            Extend::Pad,
            c_cs,
            c_hue,
        )?;
        OverlayPaint::Gradient(Box::new(core_grad), core_xf)
    };
    Some((
        OverlayPaint::Gradient(Box::new(base_grad), base_xf),
        LeadingOverlay::RadialCore {
            cx,
            cy,
            rx,
            ry,
            r_split,
            paint: core_paint,
        },
    ))
}

/// 在 `lo == 0` 首段窄于 `1/2048` 时为非重复圆锥渐变构造 3 片旋转 `Sweep` 凸扇区划分。
#[allow(clippy::too_many_arguments)]
pub(super) fn try_build_conic_leading_overlay(
    entries: &[ResolvedEntry],
    cx: f64,
    cy: f64,
    from_deg: f64,
    hi: f64,
    dom_hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    eval_r_phys: f64,
    sweep_xf: Affine,
) -> Option<(OverlayPaint, LeadingOverlay)> {
    if !hi.is_finite() || hi <= 1e-6 {
        return None;
    }
    let trigger_lim = hi / 2048.0;
    let mut min_crushed = f64::INFINITY;
    for e in entries {
        for pos in std::iter::once(e.pos).chain(e.hint_before) {
            if pos > 0.0 && pos <= trigger_lim && eval_r_phys * 2.0 * PI * pos >= 0.25 {
                min_crushed = min_crushed.min(pos);
            }
        }
    }
    if !min_crushed.is_finite() {
        return None;
    }
    let eps = (hi * 1e-12).max(1e-15);
    let max_split = (hi / 256.0).min(0.25).min(min_crushed * 1024.0);
    let mut t_split = entries
        .iter()
        .flat_map(|e| std::iter::once(e.pos).chain(e.hint_before))
        .filter(|&pos| pos > eps && pos <= max_split && pos < hi - eps)
        .fold(0.0_f64, f64::max);
    if t_split <= eps || t_split >= hi - eps {
        return None;
    }
    let first_t = entries[0].pos;
    let is_const_wedge = first_t >= t_split - eps;
    if !is_const_wedge && t_split < 2e-6 && hi > 4e-6 {
        t_split = 2e-6;
    }
    let preserve_right = entries[entries.len() - 1].pos < dom_hi - dom_hi * 1e-12;
    let (base_stops, b_cs, b_hue) =
        materialize_stops_for_range(entries, t_split, hi, cs, hue, false, preserve_right);
    let base_ms = min_feature_span_in_range(entries, t_split, hi).unwrap_or(hi - t_split);
    if !is_linear_stops_lut_safe(&base_stops, b_cs, eval_r_phys * 2.0 * PI * (hi - t_split))
        || (eval_r_phys * SWEEP_OCTANT_JUMP_RAD >= 0.5 && SWEEP_OCTANT_JUMP_TURNS > 0.01 * base_ms)
    {
        return None;
    }
    let xf_right = sweep_xf * Affine::rotate(-FRAC_PI_2);
    let xf_left = sweep_xf * Affine::rotate(FRAC_PI_2);

    // 右半段 B_R: tau ∈ [t_split, 0.5] -> phi = tau + 0.25 ∈ [0.25 + t_split, 0.75]
    let br_start = ((0.25 + t_split) * 2.0 * PI) as f32;
    let br_end = ((0.25 + hi) * 2.0 * PI) as f32;
    if br_end - br_start <= 1.1e-6 {
        return None;
    }
    let base_right_grad = Gradient {
        kind: GradientKind::Sweep(SweepGradientPosition::new(
            KurboPoint::ZERO,
            br_start,
            br_end,
        )),
        extend: Extend::Pad,
        interpolation_cs: b_cs,
        hue_direction: b_hue,
        stops: base_stops.clone(),
        ..Default::default()
    };
    let base_paint = OverlayPaint::Gradient(Box::new(base_right_grad), xf_right);

    // 左半段 B_L: tau ∈ [0.5, 1.0] -> phi = tau - 0.25 ∈ [0.25, 0.75]（与右半段共享 LUT）
    let left_paint = if hi <= 0.5 + eps {
        OverlayPaint::Solid(resolve_edge_pad_color(entries, false, cs).to_alpha_color::<Srgb>())
    } else {
        let bl_start = ((t_split - 0.25) * 2.0 * PI) as f32;
        let bl_end = ((hi - 0.25) * 2.0 * PI) as f32;
        let base_left_grad = Gradient {
            kind: GradientKind::Sweep(SweepGradientPosition::new(
                KurboPoint::ZERO,
                bl_start,
                bl_end,
            )),
            extend: Extend::Pad,
            interpolation_cs: b_cs,
            hue_direction: b_hue,
            stops: base_stops,
            ..Default::default()
        };
        OverlayPaint::Gradient(Box::new(base_left_grad), xf_left)
    };

    // 首扇区 W: tau ∈ [0, t_split] -> phi = tau + 0.25 ∈ [0.25, 0.25 + t_split]
    let wedge_paint = if is_const_wedge {
        OverlayPaint::Solid(resolve_edge_pad_color(entries, true, cs).to_alpha_color::<Srgb>())
    } else {
        let (w_stops, w_cs, w_hue) =
            materialize_stops_for_range(entries, 0.0, t_split, cs, hue, false, false);
        let w_ms = min_feature_span_in_range(entries, 0.0, t_split).unwrap_or(t_split);
        // 首扇区经 `xf_right` 旋转至 `+Y` (`phi ∈ [0.25, 0.25 + t_split]`)，在 `t_split < 0.124` 时不跨越任何八分象限跳变点，
        // 仅存在 `xy_to_unit_angle` 在 `+Y` 附近的光滑多项式斜率误差 `<= 3.5e-5 * tan(2π * t_split)`。
        let wedge_err_turns = if t_split < 0.124 {
            (3.5e-5 * (2.0 * PI * t_split).tan()).min(SWEEP_OCTANT_JUMP_TURNS)
        } else {
            SWEEP_OCTANT_JUMP_TURNS
        };
        if !is_linear_stops_lut_safe(&w_stops, w_cs, eval_r_phys * 2.0 * PI * t_split)
            || (eval_r_phys * 2.0 * PI * wedge_err_turns >= 0.5 && wedge_err_turns > 0.01 * w_ms)
        {
            return None;
        }
        let w_start = (0.25 * 2.0 * PI) as f32;
        let w_end = ((0.25 + t_split) * 2.0 * PI) as f32;
        if w_end - w_start <= 1.1e-6 {
            return None;
        }
        let w_grad = Gradient {
            kind: GradientKind::Sweep(SweepGradientPosition::new(KurboPoint::ZERO, w_start, w_end)),
            extend: Extend::Pad,
            interpolation_cs: w_cs,
            hue_direction: w_hue,
            stops: w_stops,
            ..Default::default()
        };
        OverlayPaint::Gradient(Box::new(w_grad), xf_right)
    };

    Some((
        base_paint,
        LeadingOverlay::ConicWedge {
            cx,
            cy,
            from_deg,
            t_split,
            wedge_paint,
            left_paint,
        },
    ))
}

fn gradient_all_opaque(grad: &Gradient) -> bool {
    grad.stops
        .iter()
        .all(|s| s.color.components[3] >= 1.0 - 1e-4 && s.color.flags.missing().is_empty())
}

fn overlay_paint_opaque(paint: &OverlayPaint) -> bool {
    match paint {
        OverlayPaint::Solid(c) => c.components[3] >= 1.0 - 1e-4,
        OverlayPaint::Gradient(g, _) => gradient_all_opaque(g),
    }
}

/// 绘制带首段精确叠加层的径向/圆锥瓦片：
/// - `ConicWedge` 全瓦片 3 片凸扇区经单次 `emit_seamless_leaves` 零接缝输出（无 `EvenOdd`、无外缘 `c^2` 损失）；
/// - `RadialCore` 仅在单/整像素网格且内核严格内含于缩进 `2/perp` 的可见盒时走零层快路径，
///   其余情形统一使用外扩 `2/perp` 的 `EvenOdd(outer, ellipse)` + `Compose::Plus(ellipse)` 精确合成。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_overlay_tiles(
    target: &mut vello_gpu::Scene,
    base_paint: &OverlayPaint,
    overlay: &LeadingOverlay,
    primary_tile: KurboRect,
    cull_rect: KurboRect,
    paint_scale: PaintScale,
    strides: (usize, usize),
    xs: &[(f64, f64)],
    ys: &[(f64, f64)],
    tile_budget: &mut usize,
) {
    let shift_paint = |p: &OverlayPaint, dx: f64, dy: f64| -> LeafPaint {
        match p {
            OverlayPaint::Solid(c) => LeafPaint::Solid(*c),
            OverlayPaint::Gradient(g, xf) => {
                let sxf = if dx == 0.0 && dy == 0.0 {
                    *xf
                } else {
                    Affine::translate((dx, dy)) * *xf
                };
                LeafPaint::Gradient((**g).clone(), sxf)
            }
        }
    };

    if let LeadingOverlay::ConicWedge {
        cx,
        cy,
        from_deg,
        t_split,
        wedge_paint,
        left_paint,
    } = overlay
    {
        let th0 = from_deg.to_radians();
        let th1 = (from_deg + t_split * 360.0).to_radians();
        let (n0x, n0y) = (th0.cos(), th0.sin());
        let (n1x, n1y) = (th1.cos(), th1.sin());
        let mut leaves: Vec<SubdivLeaf> = Vec::with_capacity(xs.len() * ys.len() * 3);
        let push_poly = |leaves: &mut Vec<SubdivLeaf>, poly: &[(f64, f64)], paint: LeafPaint| {
            let (area, _) = poly_area_and_centroid(poly);
            if area > 1e-12 {
                leaves.push(SubdivLeaf {
                    shape: LeafShape::Poly(poly_to_bezpath(poly)),
                    bbox: poly_bbox(poly),
                    paint,
                });
            }
        };
        for &(tx, tw) in xs {
            for &(ty, th) in ys {
                let vis = KurboRect::new(tx, ty, tx + tw, ty + th).intersect(cull_rect);
                if vis.width() <= 0.0 || vis.height() <= 0.0 {
                    continue;
                }
                let (dx, dy) = (tx - primary_tile.x0, ty - primary_tile.y0);
                let (tcx, tcy) = (cx + dx, cy + dy);
                let corners = rect_corners(vis);
                let right_half = clip_poly_by_halfplane(&corners, tcx, tcy, n0x, n0y, true);
                let left_half = clip_poly_by_halfplane(&corners, tcx, tcy, n0x, n0y, false);
                let wedge = clip_poly_by_halfplane(&right_half, tcx, tcy, n1x, n1y, false);
                let base_right = clip_poly_by_halfplane(&right_half, tcx, tcy, n1x, n1y, true);
                push_poly(&mut leaves, &wedge, shift_paint(wedge_paint, dx, dy));
                push_poly(&mut leaves, &base_right, shift_paint(base_paint, dx, dy));
                push_poly(&mut leaves, &left_half, shift_paint(left_paint, dx, dy));
            }
        }
        *tile_budget = tile_budget.saturating_sub(leaves.len());
        emit_seamless_leaves(target, &leaves, paint_scale);
        return;
    }

    let LeadingOverlay::RadialCore {
        cx,
        cy,
        rx,
        ry,
        r_split,
        paint: core_paint,
    } = overlay
    else {
        return;
    };
    let perp_x = paint_scale.perp_scale_x().max(1e-9);
    let perp_y = paint_scale.perp_scale_y().max(1e-9);
    let pad_x = 2.0 / perp_x;
    let pad_y = 2.0 / perp_y;
    let curve_tol = (0.1 / paint_scale.max_scale().max(1.0)).clamp(1e-6, 0.1);
    let both_opaque = overlay_paint_opaque(base_paint) && overlay_paint_opaque(core_paint);
    let (s_x, s_y) = strides;
    let need_tile_iso = strides != (1, 1);

    let mut emitted = 0usize;
    if need_tile_iso {
        target.push_layer(None, None, None, None, None);
    }
    let mut first_batch = true;
    for bx in 0..s_x {
        for by in 0..s_y {
            let mut batch_tiles = Vec::new();
            for &(tx, tw) in xs.iter().skip(bx).step_by(s_x) {
                for &(ty, th) in ys.iter().skip(by).step_by(s_y) {
                    let vis = KurboRect::new(tx, ty, tx + tw, ty + th).intersect(cull_rect);
                    if vis.width() <= 0.0 || vis.height() <= 0.0 {
                        continue;
                    }
                    let (dx, dy) = (tx - primary_tile.x0, ty - primary_tile.y0);
                    let (tcx, tcy) = (cx + dx, cy + dy);
                    let (erx, ery) = (rx * r_split, ry * r_split);
                    let core_box = KurboRect::new(tcx - erx, tcy - ery, tcx + erx, tcy + ery);
                    let hits_core = {
                        let inter = core_box.intersect(vis);
                        inter.width() > 0.0 && inter.height() > 0.0
                    };
                    let core_strictly_inside = hits_core
                        && core_box.x0 >= vis.x0 + pad_x
                        && core_box.x1 <= vis.x1 - pad_x
                        && core_box.y0 >= vis.y0 + pad_y
                        && core_box.y1 <= vis.y1 - pad_y;
                    batch_tiles.push((
                        vis,
                        dx,
                        dy,
                        tcx,
                        tcy,
                        erx,
                        ery,
                        hits_core,
                        core_strictly_inside,
                    ));
                }
            }
            if batch_tiles.is_empty() {
                continue;
            }
            if need_tile_iso {
                let pushed_blend = !first_batch;
                first_batch = false;
                if pushed_blend {
                    target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::Plus));
                }
                let mut batch_cores = Vec::new();
                for &(vis, dx, dy, tcx, tcy, erx, ery, hits_core, _) in &batch_tiles {
                    emitted += 1;
                    if hits_core {
                        let ov_path = Ellipse::new((tcx, tcy), (erx, ery), 0.0).to_path(curve_tol);
                        let mut complement = vis.inflate(pad_x, pad_y).to_path(0.1);
                        append_path(&mut complement, &ov_path);
                        target.push_clip_rect(&vis);
                        target.set_fill_rule(Fill::EvenOdd);
                        draw_overlay_paint(target, base_paint, &complement, dx, dy);
                        target.set_fill_rule(Fill::NonZero);
                        target.pop_clip();
                        batch_cores.push((vis, ov_path, dx, dy));
                    } else {
                        draw_overlay_rect(target, base_paint, vis, dx, dy);
                    }
                }
                if pushed_blend {
                    target.pop_layer();
                }
                if !batch_cores.is_empty() {
                    target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::Plus));
                    for (vis, ov_path, dx, dy) in &batch_cores {
                        emitted += 1;
                        target.push_clip_rect(vis);
                        draw_overlay_paint(target, core_paint, ov_path, *dx, *dy);
                        target.pop_clip();
                    }
                    target.pop_layer();
                }
            } else {
                for &(vis, dx, dy, tcx, tcy, erx, ery, hits_core, core_strictly_inside) in
                    &batch_tiles
                {
                    if !hits_core {
                        emitted += 1;
                        draw_overlay_rect(target, base_paint, vis, dx, dy);
                        continue;
                    }
                    let ov_path = Ellipse::new((tcx, tcy), (erx, ery), 0.0).to_path(curve_tol);
                    emitted += 2;
                    if both_opaque && core_strictly_inside {
                        draw_overlay_rect(target, base_paint, vis, dx, dy);
                        draw_overlay_paint(target, core_paint, &ov_path, dx, dy);
                    } else {
                        let mut complement = vis.inflate(pad_x, pad_y).to_path(0.1);
                        append_path(&mut complement, &ov_path);
                        target.push_clip_rect(&vis);
                        target.push_layer(None, None, None, None, None);
                        target.set_fill_rule(Fill::EvenOdd);
                        draw_overlay_paint(target, base_paint, &complement, dx, dy);
                        target.set_fill_rule(Fill::NonZero);
                        target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::Plus));
                        draw_overlay_paint(target, core_paint, &ov_path, dx, dy);
                        target.pop_layer();
                        target.pop_layer();
                        target.pop_clip();
                    }
                }
            }
        }
    }
    if need_tile_iso {
        target.pop_layer();
    }
    *tile_budget = tile_budget.saturating_sub(emitted);
}

fn draw_overlay_rect(
    target: &mut vello_gpu::Scene,
    paint: &OverlayPaint,
    rect: KurboRect,
    dx: f64,
    dy: f64,
) {
    match paint {
        OverlayPaint::Solid(c) => {
            target.set_paint(*c);
            target.fill_rect(&rect);
        }
        OverlayPaint::Gradient(g, xf) => {
            let shifted = if dx == 0.0 && dy == 0.0 {
                *xf
            } else {
                Affine::translate((dx, dy)) * *xf
            };
            if shifted != Affine::IDENTITY {
                target.set_paint_transform(shifted);
            }
            target.set_paint((**g).clone());
            target.fill_rect(&rect);
            if shifted != Affine::IDENTITY {
                target.reset_paint_transform();
            }
        }
    }
}

fn draw_overlay_paint(
    target: &mut vello_gpu::Scene,
    paint: &OverlayPaint,
    path: &BezPath,
    dx: f64,
    dy: f64,
) {
    match paint {
        OverlayPaint::Solid(c) => {
            target.set_paint(*c);
            target.fill_path(path);
        }
        OverlayPaint::Gradient(g, xf) => {
            let shifted = if dx == 0.0 && dy == 0.0 {
                *xf
            } else {
                Affine::translate((dx, dy)) * *xf
            };
            if shifted != Affine::IDENTITY {
                target.set_paint_transform(shifted);
            }
            target.set_paint((**g).clone());
            target.fill_path(path);
            if shifted != Affine::IDENTITY {
                target.reset_paint_transform();
            }
        }
    }
}

/// 计算圆锥 `Sweep` 局部坐标无损缩放因子，规避 `vello_gpu` 着色器 `abs(sample_xy) < 1/4096` 截断。
pub(super) fn conic_s_scale(tile: KurboRect, cx: f64, cy: f64, paint_scale: PaintScale) -> f64 {
    let tile_min = tile.width().min(tile.height());
    let max_s = paint_scale.max_scale();
    let eff_min = if max_s.is_finite() && max_s > 1.0 {
        tile_min.min(1.0 / max_s)
    } else {
        tile_min
    };
    let r_max_log = rect_corners(tile)
        .into_iter()
        .map(|(x, y)| (x - cx).hypot(y - cy))
        .fold(0.0_f64, f64::max);
    if eff_min > 0.0 && eff_min < 1.0 {
        (eff_min / 100.0).max(r_max_log / 1e30)
    } else {
        1.0
    }
}

/// 将 `Sweep` 圆心置于局部原点并通过 `f64` `paint_transform` 平移/旋转/均匀缩放。
pub(super) fn conic_sweep_xf(
    tile: KurboRect,
    cx: f64,
    cy: f64,
    from_deg: f64,
    paint_scale: PaintScale,
) -> Affine {
    let base_rad = (from_deg - 90.0).to_radians();
    let s_conic = conic_s_scale(tile, cx, cy, paint_scale);
    let mut xf = Affine::translate((cx, cy));
    if base_rad.abs() > 1e-9 {
        xf *= Affine::rotate(base_rad);
    }
    if (s_conic - 1.0).abs() > 1e-12 {
        xf *= Affine::scale(s_conic);
    }
    xf
}

/// 计算 `vello_gpu_shaders::xy_to_unit_angle` 在 `+Y` 邻域 `[-delta, +delta]` 端点处的弦长比 `k_chord`。
/// 使用 `span_eff = span * k_chord` 补偿一次项斜率偏差（`-2.12e-4`），使扇区边界相位跳变归零、内部残差降为 `O(delta^3)`。
pub(super) fn sweep_poly_chord_scale(delta: f64) -> f64 {
    if !delta.is_finite() || delta <= 1e-12 || delta >= std::f64::consts::FRAC_PI_4 {
        return 1.0;
    }
    let slope = delta.tan();
    let s = slope * slope;
    let p = slope
        * (0.159_121_170_639_991_76
            + s * (-5.185_396_969_318_39e-2
                + s * (2.476_101_927_459_24e-2 + s * (-7.054_738_234_728_575e-3))));
    let k = p / (delta / (2.0 * PI));
    if k.is_finite() && (0.99..=1.01).contains(&k) {
        k
    } else {
        1.0
    }
}

/// 根据周期 `span`、最小子特征跨度 `ms` 与最大物理半径 `eval_r_phys` 计算弦补偿旋转 `Sweep` 扇区数 `K ∈ [6, 128]`，
/// 使全 `[7.59e-6, 1]` 周期域的 `f32` 最大相位误差严格 `<= 0.008` 周期且物理偏移 `<= 0.15px`。
pub(super) fn fan_sector_count(span: f64, ms: f64, eval_r_phys: f64) -> u16 {
    let ms_pos = if ms.is_finite() && ms > 0.0 { ms } else { span };
    let target_phase = (0.002 * ms_pos).max(1e-12);
    let target_phys = if eval_r_phys.is_finite() && eval_r_phys > 0.0 {
        0.15 / (2.0 * PI * eval_r_phys)
    } else {
        f64::INFINITY
    };
    let target = if ms <= 0.0 {
        target_phase.min(target_phys)
    } else {
        target_phase
    }
    .max(1e-12);
    let delta_max = (target / 5.0e-4).cbrt();
    let mut k = ((PI / delta_max).ceil() as usize).max(6);
    if !k.is_multiple_of(2) {
        k += 1;
    }
    k.min(128) as u16
}

/// 零锚定弦补偿旋转 `Sweep` 扇区群绘制居中/大范围 `repeating-conic-gradient`：
/// 每个扇区中轴对齐 `+Y`（`φ = 0.25`，绕过 45° 八分跳转与 `0°/360°` 回绕），
/// 亚像素中心正 K 边形折叠为单纯色凸多边形，按精确极坐标模步长 `s` 以 `Compose::Plus` 合批（常规仅 3 批）。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_repeating_conic_fan_tiles(
    target: &mut vello_gpu::Scene,
    sectors: u16,
    cx_spec: LengthPercentage,
    cy_spec: LengthPercentage,
    from_deg: f64,
    entries: &[ResolvedEntry],
    first_t: f64,
    span: f64,
    norm_stops: &ColorStops,
    cs: ColorSpaceTag,
    hue: HueDirection,
    g_cs: ColorSpaceTag,
    g_hue: HueDirection,
    paint_scale: PaintScale,
    strides: (usize, usize),
    cull_rect: KurboRect,
    xs: &[(f64, f64)],
    ys: &[(f64, f64)],
    tile_budget: &mut usize,
) {
    if !paint_scale.is_invertible() {
        return;
    }
    let k = usize::from(sectors.max(6));
    let alpha = (2.0 * PI) / (k as f64);
    let delta = 0.5 * alpha;
    let span_eff = span * sweep_poly_chord_scale(delta);
    let from_rad = from_deg.to_radians();
    let base_rad = (from_deg - 90.0).to_radians();
    let sigma_max = paint_scale.max_scale().max(1e-9);
    let sigma_min = paint_scale.min_scale();
    let r_sub = 0.5 / (2.0 * PI * span * sigma_max);
    let r_a = r_sub * delta.cos();
    let normals: Vec<(f64, f64)> = (0..k)
        .map(|idx| {
            let th = from_rad + (idx as f64) * alpha;
            (th.cos(), th.sin())
        })
        .collect();

    let (s_x, s_y) = strides;
    let mut emitted = 0usize;
    let mut opened_iso = false;
    let mut first_pass = true;
    let mut emit_pass = |target: &mut vello_gpu::Scene, items: &[(BezPath, LeafPaint)]| {
        if items.is_empty() {
            return;
        }
        if !opened_iso {
            target.push_layer(None, None, None, None, None);
            opened_iso = true;
        }
        let use_plus = !first_pass;
        first_pass = false;
        if use_plus {
            target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::Plus));
        }
        for (path, paint) in items {
            match paint {
                LeafPaint::Solid(c) => {
                    target.set_paint(*c);
                    target.fill_path(path);
                }
                LeafPaint::Gradient(g, xf) => {
                    if *xf != Affine::IDENTITY {
                        target.set_paint_transform(*xf);
                    }
                    target.set_paint(g.clone());
                    target.fill_path(path);
                    if *xf != Affine::IDENTITY {
                        target.reset_paint_transform();
                    }
                }
            }
        }
        if use_plus {
            target.pop_layer();
        }
    };

    for bx in 0..s_x {
        for by in 0..s_y {
            let mut tile_list = Vec::new();
            let mut min_r_eff = f64::INFINITY;
            for &(tx, tw) in xs.iter().skip(bx).step_by(s_x) {
                for &(ty, th) in ys.iter().skip(by).step_by(s_y) {
                    let tile = KurboRect::new(tx, ty, tx + tw, ty + th);
                    let vis = tile.intersect(cull_rect);
                    if vis.width() <= 0.0 || vis.height() <= 0.0 {
                        continue;
                    }
                    let cx = tx + cx_spec.resolve_px_f64(tw);
                    let cy = ty + cy_spec.resolve_px_f64(th);
                    let dx_c = if cx < vis.x0 {
                        vis.x0 - cx
                    } else if cx > vis.x1 {
                        cx - vis.x1
                    } else {
                        0.0
                    };
                    let dy_c = if cy < vis.y0 {
                        vis.y0 - cy
                    } else if cy > vis.y1 {
                        cy - vis.y1
                    } else {
                        0.0
                    };
                    let dist_c = dx_c.hypot(dy_c);
                    let use_center_poly = r_a > 0.0 && dist_c < r_sub;
                    let r_eff = if use_center_poly { r_a } else { dist_c };
                    min_r_eff = min_r_eff.min(r_eff);
                    tile_list.push((tile, vis, cx, cy, use_center_poly));
                }
            }
            if tile_list.is_empty() {
                continue;
            }
            let s_fan = if sigma_min > 0.0 && min_r_eff.is_finite() && min_r_eff > 0.0 {
                (2..=k)
                    .find(|&s| {
                        let half_gap = (0.5 * ((s - 1) as f64) * alpha).min(FRAC_PI_2);
                        sigma_min * 2.0 * min_r_eff * half_gap.sin() >= 1.5
                    })
                    .unwrap_or(k)
            } else {
                k
            };
            let q = if s_fan < k { k / s_fan } else { 1 };
            let group_count = if s_fan > k / 2 {
                k
            } else {
                s_fan + (k - q * s_fan)
            };
            let mut wedge_groups: Vec<Vec<(BezPath, LeafPaint)>> =
                (0..group_count).map(|_| Vec::new()).collect();
            let mut center_polys: Vec<(BezPath, LeafPaint)> = Vec::new();

            for &(tile, vis, cx, cy, use_center_poly) in &tile_list {
                let s_conic = conic_s_scale(tile, cx, cy, paint_scale);
                let corners = rect_corners(vis);
                let mut center_poly = if use_center_poly {
                    corners.to_vec()
                } else {
                    Vec::new()
                };

                for idx in 0..k {
                    let (n0x, n0y) = normals[idx];
                    let (n1x, n1y) = normals[(idx + 1) % k];
                    let th_m = from_rad + (idx as f64 + 0.5) * alpha;
                    let (ux, uy) = (th_m.sin(), -th_m.cos());
                    if use_center_poly {
                        center_poly = clip_poly_by_halfplane(
                            &center_poly,
                            cx + r_a * ux,
                            cy + r_a * uy,
                            ux,
                            uy,
                            false,
                        );
                    }
                    let mut poly = clip_poly_by_halfplane(&corners, cx, cy, n0x, n0y, true);
                    poly = clip_poly_by_halfplane(&poly, cx, cy, n1x, n1y, false);
                    if use_center_poly {
                        poly = clip_poly_by_halfplane(
                            &poly,
                            cx + r_a * ux,
                            cy + r_a * uy,
                            ux,
                            uy,
                            true,
                        );
                    }
                    let (area, _) = poly_area_and_centroid(&poly);
                    if area <= 1e-12 {
                        continue;
                    }
                    let tau_m = (idx as f64 + 0.5) / (k as f64);
                    // 弦补偿 `span_eff` + 锚定 `t0 ∈ [0, span_eff)`，消除扇区边界跳变与 `f32` 相消。
                    let phase_m = ((tau_m - first_t) / span).rem_euclid(1.0);
                    let t0 = (0.25 - phase_m * span_eff).rem_euclid(span_eff);
                    let t1 = t0 + span_eff;
                    let r_sector_phys = poly
                        .iter()
                        .map(|&(px, py)| (px - cx).hypot(py - cy))
                        .fold(0.0_f64, f64::max)
                        * sigma_max;
                    let period_arc_phys = r_sector_phys * 2.0 * PI * span_eff;
                    let paint = if period_arc_phys.is_finite()
                        && is_linear_stops_lut_safe(norm_stops, g_cs, period_arc_phys)
                    {
                        let mut sector_xf = Affine::translate((cx, cy))
                            * Affine::rotate(base_rad + tau_m * 2.0 * PI - FRAC_PI_2);
                        if (s_conic - 1.0).abs() > 1e-12 {
                            sector_xf *= Affine::scale(s_conic);
                        }
                        let grad = Gradient {
                            kind: GradientKind::Sweep(SweepGradientPosition::new(
                                KurboPoint::ZERO,
                                (t0 * 2.0 * PI) as f32,
                                (t1 * 2.0 * PI) as f32,
                            )),
                            extend: Extend::Repeat,
                            interpolation_cs: g_cs,
                            hue_direction: g_hue,
                            stops: norm_stops.clone(),
                            ..Default::default()
                        };
                        LeafPaint::Gradient(grad, sector_xf)
                    } else {
                        LeafPaint::Solid(average_conic_tile_2d(
                            entries,
                            true,
                            poly_bbox(&poly),
                            cx,
                            cy,
                            from_deg,
                            cs,
                            hue,
                        ))
                    };
                    let g_idx = if s_fan > k / 2 {
                        idx
                    } else if idx < q * s_fan {
                        idx % s_fan
                    } else {
                        s_fan + (idx - q * s_fan)
                    };
                    wedge_groups[g_idx].push((poly_to_bezpath(&poly), paint));
                    emitted += 1;
                }
                if use_center_poly {
                    let (c_area, _) = poly_area_and_centroid(&center_poly);
                    if c_area > 1e-12 {
                        let avg = average_conic_tile_2d(
                            entries,
                            true,
                            poly_bbox(&center_poly),
                            cx,
                            cy,
                            from_deg,
                            cs,
                            hue,
                        );
                        center_polys.push((poly_to_bezpath(&center_poly), LeafPaint::Solid(avg)));
                        emitted += 1;
                    }
                }
            }
            for grp in &wedge_groups {
                emit_pass(target, grp);
            }
            emit_pass(target, &center_polys);
        }
    }
    if opened_iso {
        target.pop_layer();
    }
    *tile_budget = tile_budget.saturating_sub(emitted);
}

/// 当非重复圆锥的圆心落在可见瓦片 `vis` 内部时，按 `+Y` 对齐的弦补偿凸扇区精确拆分：
/// 规避 45° 八分跳转、0/1 接缝回绕、4096-LUT 压垮与 `f32` `Sweep` 最小跨度截断，常规定为 6–12 片。
#[allow(clippy::too_many_arguments)]
pub(super) fn collect_centered_non_repeating_conic_wedges(
    tile: KurboRect,
    vis: KurboRect,
    cx: f64,
    cy: f64,
    from_deg: f64,
    entries: &[ResolvedEntry],
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
    tile_cap: usize,
) -> Vec<SubdivLeaf> {
    if !paint_scale.is_invertible() || tile_cap == 0 || entries.is_empty() {
        return Vec::new();
    }
    let from_rad = from_deg.to_radians();
    let base_rad = (from_deg - 90.0).to_radians();
    let sigma_max = paint_scale.max_scale().max(1e-9);
    let s_conic = conic_s_scale(tile, cx, cy, paint_scale);
    let corners = rect_corners(vis);
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let cap = tile_cap.min(256);

    // 预裁剪初始 6 个 60° 扇区；若非空扇区数超过 `cap`，直接退化为单叶精确 2D 均色，严格守住 `len <= tile_cap`。
    let mut initial: Vec<(f64, f64)> = Vec::with_capacity(6);
    for i in 0..6 {
        let a = i as f64 / 6.0;
        let b = (i + 1) as f64 / 6.0;
        let th_a = from_rad + a * 2.0 * PI;
        let th_b = from_rad + b * 2.0 * PI;
        let poly = clip_poly_by_halfplane(&corners, cx, cy, th_a.cos(), th_a.sin(), true);
        let poly = clip_poly_by_halfplane(&poly, cx, cy, th_b.cos(), th_b.sin(), false);
        let (area, _) = poly_area_and_centroid(&poly);
        if area > 1e-12 {
            initial.push((a, b));
        }
    }
    if initial.is_empty() {
        return Vec::new();
    }
    if initial.len() > cap {
        return vec![SubdivLeaf {
            shape: LeafShape::Rect(vis),
            bbox: vis,
            paint: LeafPaint::Solid(average_conic_tile_2d(
                entries, false, vis, cx, cy, from_deg, cs, hue,
            )),
        }];
    }

    let mut queue: std::collections::VecDeque<(f64, f64, u8)> =
        initial.into_iter().map(|(a, b)| (a, b, 0)).collect();
    let mut leaves = Vec::new();

    while let Some((a, b, depth)) = queue.pop_front() {
        let th_a = from_rad + a * 2.0 * PI;
        let th_b = from_rad + b * 2.0 * PI;
        let poly = clip_poly_by_halfplane(&corners, cx, cy, th_a.cos(), th_a.sin(), true);
        let poly = clip_poly_by_halfplane(&poly, cx, cy, th_b.cos(), th_b.sin(), false);
        let (area, _) = poly_area_and_centroid(&poly);
        if area <= 1e-12 {
            continue;
        }
        let bbox = poly_bbox(&poly);
        let r_poly = paint_scale.conic_max_radius_phys(bbox, cx, cy);
        let eps = ((b - a) * 1e-9).max(1e-15);

        match super::gradient_build::clamp_and_materialize_non_repeating(
            entries,
            a,
            b,
            cs,
            hue,
            f64::NEG_INFINITY,
            0.0,
        ) {
            super::gradient_build::ClampedStops::Solid(c) => {
                leaves.push(SubdivLeaf {
                    shape: LeafShape::Poly(poly_to_bezpath(&poly)),
                    bbox,
                    paint: LeafPaint::Solid(c),
                });
            }
            super::gradient_build::ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => {
                let lo_raw = first_t.max(a);
                let hi_raw = last_t.min(b);
                let span_w = hi - lo;
                let arc_phys = r_poly * 2.0 * PI * span_w;
                let delta = PI * (b - a);
                let ms = min_feature_span_in_range(entries, a, b).unwrap_or(b - a);
                let poly_err = 5.0e-4 * delta.powi(3);
                let poly_ok =
                    (ms <= 0.0 || poly_err <= 0.002 * ms) && r_poly * 2.0 * PI * poly_err <= 0.15;
                let lut_split = find_lut_split_offset(&stops, g_cs, arc_phys);
                let pure_hard = hi_raw - lo_raw <= eps;
                let has_unisolated_pad = lo_raw > a + eps || hi_raw < b - eps;
                let can_split = depth < 16 && leaves.len() + queue.len() + 2 <= cap;

                if can_split && (pure_hard || lut_split.is_some() || !poly_ok || span_w < 2e-6) {
                    let prioritize_pad =
                        pure_hard || span_w < 2e-6 || (has_unisolated_pad && lut_split.is_some());
                    let split = if prioritize_pad && lo_raw > a + eps && lo_raw < b - eps {
                        Some(lo_raw)
                    } else if prioritize_pad && hi_raw < b - eps && hi_raw > a + eps {
                        Some(hi_raw)
                    } else if let Some((u_s, _)) = lut_split {
                        let t_s = lo + u_s * span_w;
                        if t_s > a + eps && t_s < b - eps {
                            Some(t_s)
                        } else {
                            Some(0.5 * (a + b))
                        }
                    } else if lo_raw > a + eps {
                        Some(lo_raw)
                    } else if hi_raw < b - eps {
                        Some(hi_raw)
                    } else if !poly_ok {
                        Some(0.5 * (a + b))
                    } else {
                        None
                    };
                    if let Some(t_s) = split
                        && t_s > a + eps
                        && t_s < b - eps
                    {
                        queue.push_back((a, t_s, depth + 1));
                        queue.push_back((t_s, b, depth + 1));
                        continue;
                    }
                }

                // 极窄扇区（`< 2e-6` 圈 ≈ `0.0007°`）：未隔离外延区或物理宽 <= 0.25px 走精确区间均色；
                // 否则在剩余预算 `rad_budget` 内按紧比值 `γ <= 1.08` 径向对数分段切向线性化（严格守住 `<= cap`）。
                let tau_m = 0.5 * (a + b);
                let k_chord = sweep_poly_chord_scale(delta);
                let sa = ((0.25 + (lo - tau_m) * k_chord) * 2.0 * PI) as f32;
                let ea = ((0.25 + (hi - tau_m) * k_chord) * 2.0 * PI) as f32;
                if span_w < 2e-6 || ea - sa <= 1.1e-6 {
                    let rad_budget = cap.saturating_sub(leaves.len() + queue.len()).max(1);
                    if has_unisolated_pad || arc_phys <= 0.25 || !r_poly.is_finite() {
                        leaves.push(SubdivLeaf {
                            shape: LeafShape::Poly(poly_to_bezpath(&poly)),
                            bbox,
                            paint: LeafPaint::Solid(average_1d_interval(
                                entries, false, a, b, cs, hue,
                            )),
                        });
                    } else {
                        let th_m = from_rad + tau_m * 2.0 * PI;
                        let (ux, uy) = (th_m.sin(), -th_m.cos());
                        let r_max_w = poly
                            .iter()
                            .map(|&(px, py)| (px - cx) * ux + (py - cy) * uy)
                            .fold(0.0_f64, f64::max);
                        if rad_budget == 1 || r_max_w <= 1e-12 {
                            let r_mid = 0.5 * r_max_w;
                            let anchor = KurboPoint::new(cx + r_mid * ux, cy + r_mid * uy);
                            let paint = if r_mid > 1e-12 {
                                match super::gradient_subdiv::linearize_non_repeating_conic(
                                    entries, anchor, cx, cy, a, b, tau_m, r_mid, cs, hue,
                                ) {
                                    Ok((g, xf)) if is_linear_grad_lut_safe(&g, xf, paint_scale) => {
                                        LeafPaint::Gradient(g, xf)
                                    }
                                    Ok(_) => LeafPaint::Solid(average_1d_interval(
                                        entries, false, a, b, cs, hue,
                                    )),
                                    Err(c) => LeafPaint::Solid(c),
                                }
                            } else {
                                LeafPaint::Solid(average_1d_interval(entries, false, a, b, cs, hue))
                            };
                            leaves.push(SubdivLeaf {
                                shape: LeafShape::Poly(poly_to_bezpath(&poly)),
                                bbox,
                                paint,
                            });
                            continue;
                        }
                        let r_sub = (0.25 / (2.0 * PI * span_w.max(1e-12) * sigma_max))
                            .clamp(r_max_w * 1e-6, r_max_w * 0.99);
                        let outer_budget = (rad_budget - 1).min(32);
                        let ratio = (r_max_w / r_sub).max(1.0);
                        let n_outer = ((ratio.ln() / 1.08_f64.ln()).ceil().max(1.0) as usize)
                            .min(outer_budget)
                            .max(1);
                        let mut push_band = |r_lo: f64, r_top: f64, is_tip: bool| {
                            let mut band = poly.clone();
                            if r_lo > 0.0 {
                                band = clip_poly_by_halfplane(
                                    &band,
                                    cx + r_lo * ux,
                                    cy + r_lo * uy,
                                    ux,
                                    uy,
                                    true,
                                );
                            }
                            if r_top < r_max_w {
                                band = clip_poly_by_halfplane(
                                    &band,
                                    cx + r_top * ux,
                                    cy + r_top * uy,
                                    ux,
                                    uy,
                                    false,
                                );
                            }
                            let (band_area, _) = poly_area_and_centroid(&band);
                            if band_area > 1e-12 {
                                let paint = if is_tip {
                                    LeafPaint::Solid(average_1d_interval(
                                        entries, false, a, b, cs, hue,
                                    ))
                                } else {
                                    // 调和中点 `2 r_lo r_hi / (r_lo + r_hi)` 使两端角跨度拉伸对称且 `<= 3.8%`。
                                    let r_mid = (2.0 * r_lo * r_top) / (r_lo + r_top);
                                    let anchor = KurboPoint::new(cx + r_mid * ux, cy + r_mid * uy);
                                    match super::gradient_subdiv::linearize_non_repeating_conic(
                                        entries, anchor, cx, cy, a, b, tau_m, r_mid, cs, hue,
                                    ) {
                                        Ok((g, xf))
                                            if is_linear_grad_lut_safe(&g, xf, paint_scale) =>
                                        {
                                            LeafPaint::Gradient(g, xf)
                                        }
                                        Ok(_) => LeafPaint::Solid(average_1d_interval(
                                            entries, false, a, b, cs, hue,
                                        )),
                                        Err(c) => LeafPaint::Solid(c),
                                    }
                                };
                                leaves.push(SubdivLeaf {
                                    shape: LeafShape::Poly(poly_to_bezpath(&band)),
                                    bbox: poly_bbox(&band),
                                    paint,
                                });
                            }
                        };
                        push_band(0.0, r_sub, true);
                        for step in 0..n_outer {
                            let r_lo = r_sub * ratio.powf(step as f64 / n_outer as f64);
                            let r_top = if step + 1 == n_outer {
                                r_max_w
                            } else {
                                r_sub * ratio.powf((step + 1) as f64 / n_outer as f64)
                            };
                            push_band(r_lo, r_top, false);
                        }
                    }
                    continue;
                }

                let paint = if lut_split.is_none() && arc_phys.is_finite() {
                    let mut sector_xf = Affine::translate((cx, cy))
                        * Affine::rotate(base_rad + tau_m * 2.0 * PI - FRAC_PI_2);
                    if (s_conic - 1.0).abs() > 1e-12 {
                        sector_xf *= Affine::scale(s_conic);
                    }
                    let grad = Gradient {
                        kind: GradientKind::Sweep(SweepGradientPosition::new(
                            KurboPoint::ZERO,
                            sa,
                            ea,
                        )),
                        extend: Extend::Pad,
                        interpolation_cs: g_cs,
                        hue_direction: g_hue,
                        stops,
                        ..Default::default()
                    };
                    LeafPaint::Gradient(grad, sector_xf)
                } else {
                    LeafPaint::Solid(average_1d_interval(entries, false, a, b, cs, hue))
                };
                leaves.push(SubdivLeaf {
                    shape: LeafShape::Poly(poly_to_bezpath(&poly)),
                    bbox,
                    paint,
                });
            }
        }
    }
    leaves
}
