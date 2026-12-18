//! 非重复径向/圆锥渐变 `lo == 0` 首段精确叠加层（保护 `vello_common` 4096-LUT `lut[0]`）。
//!
//! 当非重复径向（无法向负半径外延保护槽）或圆锥（`first_t <= 0`）存在窄于 `1/2048` 且物理可见（`>= 0.25 px`）
//! 的首段色标/提示时，将渐变拆分为：
//! - 外段主渐变 `[split, hi]`（由 `Extend::Pad` 填充外域）；
//! - 精确几何首段叠加层（径向为 `Ellipse`，圆锥为半平面裁剪的凸首扇区），不透明径向内核直接叠加，
//!   半透明径向内核与圆锥首扇区经单层隔离 `EvenOdd` 补集 + `Compose::Plus` 精确合成（零暗边、零双倍透明）。

use std::f64::consts::PI;

use vello_gpu::color::{AlphaColor, ColorSpaceTag, HueDirection, Srgb};
use vello_gpu::kurbo::{Affine, BezPath, Ellipse, Point as KurboPoint, Rect as KurboRect, Shape};
use vello_gpu::peniko::{
    BlendMode, Compose, Extend, Fill, Gradient, GradientKind, Mix, SweepGradientPosition,
};

use super::PaintScale;
use super::gradient::MAX_LAYER_BG_TILES;
use super::gradient_build::make_rescaled_radial;
use super::gradient_stops::{ResolvedEntry, materialize_stops_for_range, resolve_edge_pad_color};
use super::gradient_subdiv::{
    clip_poly_by_halfplane, poly_area_and_centroid, poly_to_bezpath, rect_corners,
};
use super::shape::append_path;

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
    ConicWedge {
        cx: f64,
        cy: f64,
        from_deg: f64,
        t_split: f64,
        paint: OverlayPaint,
    },
}

/// 在 `lo == 0` 首段窄于 `1/2048` 时为非重复径向渐变构造 `(base_grad, base_xf, LeadingOverlay::RadialCore)`。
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
) -> Option<(Gradient, Affine, LeadingOverlay)> {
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
        base_grad,
        base_xf,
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

/// 在 `lo == 0` 首段窄于 `1/2048` 时为非重复圆锥渐变构造 `(base_grad, LeadingOverlay::ConicWedge)`。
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
) -> Option<(Gradient, LeadingOverlay)> {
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
    let base_start = (t_split * 2.0 * PI) as f32;
    let base_end = (hi * 2.0 * PI) as f32;
    if base_end - base_start <= 1.1e-6 {
        return None;
    }
    let base_grad = Gradient {
        kind: GradientKind::Sweep(SweepGradientPosition::new(
            KurboPoint::ZERO,
            base_start,
            base_end,
        )),
        extend: Extend::Pad,
        interpolation_cs: b_cs,
        hue_direction: b_hue,
        stops: base_stops,
        ..Default::default()
    };
    let wedge_paint = if is_const_wedge {
        OverlayPaint::Solid(resolve_edge_pad_color(entries, true, cs).to_alpha_color::<Srgb>())
    } else {
        let (w_stops, w_cs, w_hue) =
            materialize_stops_for_range(entries, 0.0, t_split, cs, hue, false, false);
        let w_end = (t_split * 2.0 * PI) as f32;
        if w_end <= 1.1e-6 {
            return None;
        }
        let w_grad = Gradient {
            kind: GradientKind::Sweep(SweepGradientPosition::new(KurboPoint::ZERO, 0.0, w_end)),
            extend: Extend::Pad,
            interpolation_cs: w_cs,
            hue_direction: w_hue,
            stops: w_stops,
            ..Default::default()
        };
        OverlayPaint::Gradient(Box::new(w_grad), sweep_xf)
    };
    Some((
        base_grad,
        LeadingOverlay::ConicWedge {
            cx,
            cy,
            from_deg,
            t_split,
            paint: wedge_paint,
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

/// 绘制带首段精确叠加层的径向/圆锥瓦片：不透明径向内核直接叠加，半透明与圆锥首扇区通过
/// `EvenOdd` 补集 + `Compose::Plus` 在单层隔离中精确合成（零暗边、零双倍透明）。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_overlay_tiles(
    target: &mut vello_gpu::Scene,
    base_grad: &Gradient,
    base_xf: Affine,
    overlay: &LeadingOverlay,
    primary_tile: KurboRect,
    cull_rect: KurboRect,
    paint_scale: PaintScale,
    xs: &[(f64, f64)],
    ys: &[(f64, f64)],
    tile_budget: &mut usize,
) {
    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let mut emitted = 0usize;
    let base_opaque = gradient_all_opaque(base_grad);
    let curve_tol = (0.1 / paint_scale.max_scale().max(1.0)).clamp(1e-6, 0.1);

    let shift_xf = |xf: Affine, dx: f64, dy: f64| {
        if dx == 0.0 && dy == 0.0 {
            xf
        } else {
            Affine::translate((dx, dy)) * xf
        }
    };

    'tiles: for &(tx, tw) in xs {
        for &(ty, th) in ys {
            if emitted >= limit {
                break 'tiles;
            }
            let tile = KurboRect::new(tx, ty, tx + tw, ty + th);
            let vis = tile.intersect(cull_rect);
            if vis.width() <= 0.0 || vis.height() <= 0.0 {
                continue;
            }
            let dx = tx - primary_tile.x0;
            let dy = ty - primary_tile.y0;
            let tile_base_xf = shift_xf(base_xf, dx, dy);

            let (ov_path, ov_paint, needs_evenodd_plus) = match overlay {
                LeadingOverlay::RadialCore {
                    cx,
                    cy,
                    rx,
                    ry,
                    r_split,
                    paint,
                } => {
                    let tcx = cx + dx;
                    let tcy = cy + dy;
                    let erx = rx * r_split;
                    let ery = ry * r_split;
                    let core_box = KurboRect::new(tcx - erx, tcy - ery, tcx + erx, tcy + ery);
                    let inter = core_box.intersect(vis);
                    let path = (inter.width() > 0.0 && inter.height() > 0.0)
                        .then(|| Ellipse::new((tcx, tcy), (erx, ery), 0.0).to_path(curve_tol));
                    let need_iso = !(base_opaque && overlay_paint_opaque(paint));
                    (path, paint, need_iso)
                }
                LeadingOverlay::ConicWedge {
                    cx,
                    cy,
                    from_deg,
                    t_split,
                    paint,
                } => {
                    let tcx = cx + dx;
                    let tcy = cy + dy;
                    let th0 = from_deg.to_radians();
                    let th1 = (from_deg + t_split * 360.0).to_radians();
                    let corners = rect_corners(vis);
                    let half0 =
                        clip_poly_by_halfplane(&corners, tcx, tcy, th0.cos(), th0.sin(), true);
                    let wedge =
                        clip_poly_by_halfplane(&half0, tcx, tcy, th1.cos(), th1.sin(), false);
                    let (area, _) = poly_area_and_centroid(&wedge);
                    let path = (area > 1e-12).then(|| poly_to_bezpath(&wedge));
                    (path, paint, true)
                }
            };

            let Some(ov_path) = ov_path else {
                emitted += 1;
                if tile_base_xf != Affine::IDENTITY {
                    target.set_paint_transform(tile_base_xf);
                }
                target.set_paint(base_grad.clone());
                target.fill_rect(&vis);
                if tile_base_xf != Affine::IDENTITY {
                    target.reset_paint_transform();
                }
                continue;
            };

            emitted += 2;
            target.push_clip_rect(&vis);
            if needs_evenodd_plus {
                let mut complement = vis.to_path(0.1);
                append_path(&mut complement, &ov_path);
                target.push_layer(None, None, None, None, None);
                if tile_base_xf != Affine::IDENTITY {
                    target.set_paint_transform(tile_base_xf);
                }
                target.set_fill_rule(Fill::EvenOdd);
                target.set_paint(base_grad.clone());
                target.fill_path(&complement);
                target.set_fill_rule(Fill::NonZero);
                if tile_base_xf != Affine::IDENTITY {
                    target.reset_paint_transform();
                }
                target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::Plus));
                draw_overlay_paint(target, ov_paint, &ov_path, dx, dy);
                target.pop_layer();
                target.pop_layer();
            } else {
                if tile_base_xf != Affine::IDENTITY {
                    target.set_paint_transform(tile_base_xf);
                }
                target.set_paint(base_grad.clone());
                target.fill_rect(&vis);
                if tile_base_xf != Affine::IDENTITY {
                    target.reset_paint_transform();
                }
                draw_overlay_paint(target, ov_paint, &ov_path, dx, dy);
            }
            target.pop_clip();
        }
    }
    *tile_budget = tile_budget.saturating_sub(emitted);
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
