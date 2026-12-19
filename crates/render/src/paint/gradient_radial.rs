//! 径向渐变几何解析、远心径向矢高切分与居中同心椭圆环带无接缝合成引擎。
//!
//! 职责：
//! - 解析 CSS 径向渐变中心与半轴 `(cx, cy, rx, ry)` 及矩形上的径向域 `[dom_lo, dom_hi]`；
//! - 为远心径向提供矢高相位/物理容差判定、单平面线性化与切向/径向自适应细分（含单周期夹紧与 LUT 校验）；
//! - 为居中/近心 LUT 超限径向提供有界同心椭圆环带切分与模瓦片 + 物理分离 `Compose::Plus` 合成。

use std::collections::VecDeque;

use vello_gpu::color::{ColorSpaceTag, HueDirection, Srgb};
use vello_gpu::kurbo::{Affine, BezPath, Ellipse, Point as KurboPoint, Rect as KurboRect, Shape};
use vello_gpu::peniko::{
    BlendMode, ColorStops, Compose, Extend, Fill, Gradient, GradientKind, Mix,
};
use zenui_style::cascade::{ObjectPositionVal, RadialExtent, RadialShape, RadialSize};

use super::PaintScale;
use super::gradient::MAX_LAYER_BG_TILES;
use super::gradient_avg::{average_1d_interval, average_radial_tile_2d};
use super::gradient_bands::{
    find_lut_split_offset, is_linear_grad_lut_safe, is_linear_stops_lut_safe,
};
use super::gradient_build::{
    ClampedStops, SUBPIXEL_REPEAT_THRESHOLD, clamp_and_materialize_non_repeating,
    make_rescaled_linear,
};
use super::gradient_overlay::{OverlayPaint, make_rescaled_radial, radial_f32_params};
use super::gradient_stops::{ResolvedEntry, eval_entries_at, materialize_stops_for_range};
use super::gradient_subdiv::{
    FAR_RADIAL_MAX_SAGITTA, LeafPaint, LeafShape, MAX_SUBDIV_DEPTH, SubdivLeaf,
    min_feature_span_in_range, min_repeating_feature_span, push_split_quad, push_split_x,
    push_split_y,
};
use super::shape::append_path;

/// 单个居中同心椭圆环带瓦片组允许推送的最大串行 `Compose::Plus` 混合批次上限。
pub(super) const MAX_RADIAL_RING_BATCHES: usize = 32;

/// 单源验证已构造径向渐变在设备像素跨度下是否满足 4096-LUT 精度上限。
pub(super) fn is_radial_grad_lut_safe(
    grad: &Gradient,
    xf: Affine,
    paint_scale: PaintScale,
) -> bool {
    let GradientKind::Radial(pos) = grad.kind else {
        return true;
    };
    let dr_local = (f64::from(pos.end_radius) - f64::from(pos.start_radius)).abs();
    if !dr_local.is_finite() || dr_local <= 0.0 {
        return true;
    }
    let [a, b, c, d, _, _] = xf.as_coeffs();
    let rx_local = a.hypot(b) * dr_local;
    let ry_local = c.hypot(d) * dr_local;
    let span_phys = paint_scale.ellipse_max_radius_phys(rx_local, ry_local);
    span_phys.is_finite() && is_linear_stops_lut_safe(&grad.stops, grad.interpolation_cs, span_phys)
}

pub(super) fn resolve_radial_geom(
    shape: RadialShape,
    size: RadialSize,
    center: ObjectPositionVal,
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

pub(super) fn radial_domain_on_rect(
    rect: KurboRect,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
) -> (f64, f64) {
    let u0 = (rect.x0 - cx) / rx;
    let u1 = (rect.x1 - cx) / rx;
    let v0 = (rect.y0 - cy) / ry;
    let v1 = (rect.y1 - cy) / ry;
    let min_abs = |a: f64, b: f64| {
        if (a <= 0.0 && b >= 0.0) || (a >= 0.0 && b <= 0.0) {
            0.0
        } else {
            a.abs().min(b.abs())
        }
    };
    (
        min_abs(u0, u1).hypot(min_abs(v0, v1)),
        u0.abs().max(u1.abs()).hypot(v0.abs().max(v1.abs())),
    )
}

/// 计算远心径向在 `rect` 上的精确椭圆矢高相位误差与切向分量：
/// 返回 `Some((sagitta_phase, tx, ty, rc, nu, nv))`，圆心落入径向包络内时返回 `None`。
pub(super) fn far_radial_sagitta(
    rect: KurboRect,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    dr: f64,
) -> Option<(f64, f64, f64, f64, f64, f64)> {
    if !dr.is_finite() || dr <= 0.0 || !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0
    {
        return None;
    }
    let ec = rect.center();
    let uc = (ec.x - cx) / rx;
    let vc = (ec.y - cy) / ry;
    let rc = uc.hypot(vc);
    if !rc.is_finite() || rc <= 0.0 {
        return None;
    }
    let nu = uc / rc;
    let nv = vc / rc;
    let hx_u = 0.5 * rect.width() / rx;
    let hy_v = 0.5 * rect.height() / ry;
    let h_r = hx_u * nu.abs() + hy_v * nv.abs();
    let tx = hx_u * nv.abs();
    let ty = hy_v * nu.abs();
    let h_t = tx + ty;
    let r_min = rc - h_r;
    if !r_min.is_finite() || r_min <= 0.0 {
        return None;
    }
    let sagitta = (h_t / r_min) * (h_t / (2.0 * dr));
    sagitta.is_finite().then_some((sagitta, tx, ty, rc, nu, nv))
}

/// 判断远心径向单平面切向线性化是否同时满足相位误差（`<= 0.01`）与硬切/窄特征物理矢高（`<= 0.5 px`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn far_radial_sagitta_ok(
    sagitta_phase: f64,
    dr: f64,
    rx: f64,
    ry: f64,
    nu: f64,
    nv: f64,
    repeating: bool,
    entries: &[ResolvedEntry],
    dom_lo: f64,
    dom_hi: f64,
    paint_scale: PaintScale,
) -> bool {
    if !sagitta_phase.is_finite() || sagitta_phase > FAR_RADIAL_MAX_SAGITTA {
        return false;
    }
    let delta_r = sagitta_phase * dr;
    let gx = nu / rx;
    let gy = nv / ry;
    let g_len = gx.hypot(gy);
    let sag_phys = if g_len.is_finite() && g_len > 0.0 {
        paint_scale.linear_period_phys(gx / g_len, gy / g_len, delta_r / g_len)
    } else {
        0.0
    };
    let ms = if repeating {
        min_repeating_feature_span(entries, dr)
    } else {
        min_feature_span_in_range(entries, dom_lo, dom_hi).unwrap_or(dr)
    };
    if ms <= 0.0 {
        sag_phys.is_finite() && sag_phys <= 0.5
    } else {
        delta_r / ms <= FAR_RADIAL_MAX_SAGITTA || (sag_phys.is_finite() && sag_phys <= 0.5)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn linearize_far_radial(
    rect: KurboRect,
    rx: f64,
    ry: f64,
    rc: f64,
    nu: f64,
    nv: f64,
    start_r: f64,
    end_r: f64,
    repeating: bool,
    stops: ColorStops,
    extend: Extend,
    g_cs: ColorSpaceTag,
    g_hue: HueDirection,
) -> Option<(Gradient, Affine)> {
    let dr = end_r - start_r;
    let gx = nu / rx;
    let gy = nv / ry;
    let g_sq = gx * gx + gy * gy;
    if !g_sq.is_finite() || g_sq <= 0.0 || !dr.is_finite() || dr <= 0.0 {
        return None;
    }
    let ec = rect.center();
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
    Some(make_rescaled_linear(p0, p1, stops, extend, g_cs, g_hue))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_far_radial_leaves(
    vis: KurboRect,
    repeating: bool,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    entries: &[ResolvedEntry],
    rep_stops: Option<&(ColorStops, f64, f64, ColorSpaceTag, HueDirection)>,
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
    tile_cap: usize,
) -> Vec<SubdivLeaf> {
    if !paint_scale.is_invertible() || tile_cap == 0 {
        return Vec::new();
    }
    let sx = paint_scale.axis_x();
    let sy = paint_scale.axis_y();
    let mut queue: VecDeque<(KurboRect, u8)> = VecDeque::new();
    queue.push_back((vis, 0));
    let mut leaves: Vec<SubdivLeaf> = Vec::new();
    while let Some((sub, depth)) = queue.pop_front() {
        let (sub_lo, sub_hi) = radial_domain_on_rect(sub, cx, cy, rx, ry);
        let (stops, lo, hi, extend, g_cs, g_hue, dom_lo, dom_hi, eff_rep) = if repeating {
            let first_t = entries[0].pos;
            let last_t = entries[entries.len() - 1].pos;
            let span = last_t - first_t;
            let k0 = ((sub_lo - first_t) / span).floor();
            let k1 = (((sub_hi - first_t) / span).ceil() - 1.0).max(k0);
            if k0 == k1 && k0.is_finite() && k0.abs() <= 9e15 {
                let shift = k0 * span;
                let local_lo = sub_lo - shift;
                let local_hi = sub_hi - shift;
                match clamp_and_materialize_non_repeating(
                    entries,
                    local_lo,
                    local_hi,
                    cs,
                    hue,
                    f64::NEG_INFINITY,
                    0.0,
                ) {
                    ClampedStops::Solid(c) => {
                        leaves.push(SubdivLeaf {
                            shape: LeafShape::Rect(sub),
                            bbox: sub,
                            paint: LeafPaint::Solid(c),
                        });
                        continue;
                    }
                    ClampedStops::Range(st, s_lo, s_hi, s_cs, s_hue) => (
                        st,
                        s_lo + shift,
                        s_hi + shift,
                        Extend::Pad,
                        s_cs,
                        s_hue,
                        local_lo,
                        local_hi,
                        false,
                    ),
                }
            } else {
                let Some((st, s_lo, s_hi, s_cs, s_hue)) = rep_stops else {
                    break;
                };
                (
                    st.clone(),
                    *s_lo,
                    *s_hi,
                    Extend::Repeat,
                    *s_cs,
                    *s_hue,
                    *s_lo,
                    *s_hi,
                    true,
                )
            }
        } else {
            match clamp_and_materialize_non_repeating(
                entries,
                sub_lo,
                sub_hi,
                cs,
                hue,
                f64::NEG_INFINITY,
                0.0,
            ) {
                ClampedStops::Solid(c) => {
                    leaves.push(SubdivLeaf {
                        shape: LeafShape::Rect(sub),
                        bbox: sub,
                        paint: LeafPaint::Solid(c),
                    });
                    continue;
                }
                ClampedStops::Range(st, s_lo, s_hi, s_cs, s_hue) => (
                    st,
                    s_lo,
                    s_hi,
                    Extend::Pad,
                    s_cs,
                    s_hue,
                    sub_lo,
                    sub_hi,
                    false,
                ),
            }
        };
        let dr = hi - lo;
        let sag_info = far_radial_sagitta(sub, cx, cy, rx, ry, dr);
        let pw = sub.width() * sx;
        let ph = sub.height() * sy;
        let can_depth = depth < MAX_SUBDIV_DEPTH && pw.max(ph) >= 1.5;
        let can_2 = can_depth && leaves.len() + queue.len() + 2 <= tile_cap;
        let can_4 = can_depth && leaves.len() + queue.len() + 4 <= tile_cap;

        let Some((sag, tx, ty, rc, nu, nv)) = sag_info else {
            leaves.push(SubdivLeaf {
                shape: LeafShape::Rect(sub),
                bbox: sub,
                paint: LeafPaint::Solid(average_radial_tile_2d(
                    entries, repeating, sub, cx, cy, rx, ry, cs, hue,
                )),
            });
            continue;
        };

        if eff_rep {
            let max_period_phys = paint_scale.radial_max_period_phys(sub, cx, cy, rx, ry, dr);
            if !max_period_phys.is_finite() || max_period_phys < SUBPIXEL_REPEAT_THRESHOLD {
                leaves.push(SubdivLeaf {
                    shape: LeafShape::Rect(sub),
                    bbox: sub,
                    paint: LeafPaint::Solid(average_radial_tile_2d(
                        entries, true, sub, cx, cy, rx, ry, cs, hue,
                    )),
                });
                continue;
            }
        }

        let sag_ok = far_radial_sagitta_ok(
            sag,
            dr,
            rx,
            ry,
            nu,
            nv,
            eff_rep,
            entries,
            dom_lo,
            dom_hi,
            paint_scale,
        );
        if sag_ok || !can_2 {
            let lin = linearize_far_radial(
                sub, rx, ry, rc, nu, nv, lo, hi, eff_rep, stops, extend, g_cs, g_hue,
            );
            if sag_ok
                && can_2
                && let Some((g, xf)) = &lin
                && !is_linear_grad_lut_safe(g, *xf, paint_scale)
            {
                // 矢高已合格仅 LUT 超限时，沿径向主分量半切直接压缩 `[sub_lo, sub_hi]` 物理跨度。
                if ((nu / rx).abs() >= (nv / ry).abs() && pw >= 1.5) || ph < 1.5 {
                    push_split_x(&mut queue, sub, 0.5 * (sub.x0 + sub.x1), depth);
                } else {
                    push_split_y(&mut queue, sub, 0.5 * (sub.y0 + sub.y1), depth);
                }
                continue;
            }
            let paint = if let Some((g, xf)) = lin
                && is_linear_grad_lut_safe(&g, xf, paint_scale)
            {
                LeafPaint::Gradient(g, xf)
            } else {
                LeafPaint::Solid(average_radial_tile_2d(
                    entries, repeating, sub, cx, cy, rx, ry, cs, hue,
                ))
            };
            leaves.push(SubdivLeaf {
                shape: LeafShape::Rect(sub),
                bbox: sub,
                paint,
            });
            continue;
        }
        // 优先沿对 `h_t` 贡献更大的切向轴切分：半切切向宽度可将椭圆矢高误差压至 1/4。
        if tx > 2.0 * ty && pw >= 1.5 {
            push_split_x(&mut queue, sub, 0.5 * (sub.x0 + sub.x1), depth);
        } else if ty > 2.0 * tx && ph >= 1.5 {
            push_split_y(&mut queue, sub, 0.5 * (sub.y0 + sub.y1), depth);
        } else if can_4 && pw >= 1.5 && ph >= 1.5 {
            push_split_quad(&mut queue, sub, depth);
        } else if (tx >= ty && pw >= 1.5) || ph < 1.5 {
            push_split_x(&mut queue, sub, 0.5 * (sub.x0 + sub.x1), depth);
        } else {
            push_split_y(&mut queue, sub, 0.5 * (sub.y0 + sub.y1), depth);
        }
    }
    leaves
}

/// 居中/近心 LUT 超限径向渐变的单条同心椭圆环带叶子。
pub(super) struct RadialRingLeaf {
    pub(super) r_lo: f64,
    pub(super) r_hi: f64,
    pub(super) paint: OverlayPaint,
}

/// 按单源 `find_lut_split_offset` 将居中/近心径向渐变有界切分为同心椭圆环带（严格满足 `len <= tile_cap`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn collect_radial_ring_leaves(
    vis: KurboRect,
    repeating: bool,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    entries: &[ResolvedEntry],
    cs: ColorSpaceTag,
    hue: HueDirection,
    paint_scale: PaintScale,
    tile_cap: usize,
) -> Vec<RadialRingLeaf> {
    if !paint_scale.is_invertible() || tile_cap == 0 || entries.is_empty() {
        return Vec::new();
    }
    let (dom_lo, dom_hi) = radial_domain_on_rect(vis, cx, cy, rx, ry);
    if !dom_lo.is_finite() || !dom_hi.is_finite() || dom_hi <= dom_lo {
        let eval_t = if repeating && entries.len() >= 2 {
            let first_t = entries[0].pos;
            let span = entries[entries.len() - 1].pos - first_t;
            if span.is_finite() && span > 0.0 {
                first_t + (dom_lo.clamp(0.0, 1e15) - first_t).rem_euclid(span)
            } else {
                dom_lo.clamp(0.0, 1e15)
            }
        } else {
            dom_lo.clamp(0.0, 1e15)
        };
        return vec![RadialRingLeaf {
            r_lo: 0.0,
            r_hi: dom_hi.max(1.0),
            paint: OverlayPaint::Solid(
                eval_entries_at(entries, eval_t, cs, hue, true).to_alpha_color::<Srgb>(),
            ),
        }];
    }
    let px_per_r = paint_scale.ellipse_max_radius_phys(rx, ry);
    if !px_per_r.is_finite() || px_per_r <= 0.0 {
        return Vec::new();
    }
    let min_r_phys = paint_scale.ellipse_min_radius_phys(rx, ry);
    // 极端扁平椭圆（短轴总跨度 < 4px）收紧单瓦片环带上限，避免串行 `Compose::Plus` 混合层数膨胀。
    let ring_cap =
        if min_r_phys.is_finite() && min_r_phys > 0.0 && (dom_hi - dom_lo) * min_r_phys < 4.0 {
            tile_cap.min(64)
        } else {
            tile_cap.min(256)
        };

    let mut queue: VecDeque<(f64, f64, f64, u8)> = VecDeque::new();
    if repeating {
        let first_t = entries[0].pos;
        let last_t = entries[entries.len() - 1].pos;
        let span = last_t - first_t;
        let k0 = ((dom_lo - first_t) / span).floor();
        let k1 = (((dom_hi - first_t) / span).ceil() - 1.0).max(k0);
        let k_count = k1 - k0 + 1.0;
        // 扁平椭圆短轴单周期低于 Nyquist 极限且周期数或估算 `Compose::Plus` 批次数超限时，
        // 直接以 2D 面积均色折叠，避免耗尽环带预算或产生过深的串行离屏混合层。
        let minor_subpixel =
            !min_r_phys.is_finite() || min_r_phys * span < SUBPIXEL_REPEAT_THRESHOLD;
        let est_batches = if min_r_phys.is_finite() && min_r_phys > 0.0 && span > 0.0 {
            ((1.5 / (min_r_phys * span)).ceil() + 1.0).min(k_count)
        } else {
            k_count
        };
        if minor_subpixel
            && (k_count > ring_cap as f64
                || k_count > 16.0
                || est_batches > MAX_RADIAL_RING_BATCHES as f64)
        {
            return vec![RadialRingLeaf {
                r_lo: dom_lo,
                r_hi: dom_hi,
                paint: OverlayPaint::Solid(average_radial_tile_2d(
                    entries, true, vis, cx, cy, rx, ry, cs, hue,
                )),
            }];
        }
        if !k_count.is_finite()
            || k_count < 1.0
            || k_count > ring_cap as f64
            || k0.abs() > 9e15
            || k1.abs() > 9e15
        {
            let lo = first_t.rem_euclid(span);
            let (stops, g_cs, g_hue) =
                materialize_stops_for_range(entries, first_t, last_t, cs, hue, false, false);
            let period_phys = span * px_per_r;
            let paint = if period_phys.is_finite()
                && is_linear_stops_lut_safe(&stops, g_cs, period_phys)
                && let Some((grad, xf)) = make_rescaled_radial(
                    cx,
                    cy,
                    rx,
                    ry,
                    lo,
                    lo + span,
                    stops,
                    Extend::Repeat,
                    g_cs,
                    g_hue,
                ) {
                OverlayPaint::Gradient(Box::new(grad), xf)
            } else {
                OverlayPaint::Solid(average_radial_tile_2d(
                    entries, true, vis, cx, cy, rx, ry, cs, hue,
                ))
            };
            return vec![RadialRingLeaf {
                r_lo: dom_lo,
                r_hi: dom_hi,
                paint,
            }];
        }
        for k in (k0 as i64)..=(k1 as i64) {
            let shift = (k as f64) * span;
            let a = (first_t + shift).max(dom_lo);
            let b = (last_t + shift).min(dom_hi);
            if b > a + 1e-15 {
                queue.push_back((a - shift, b - shift, shift, 0));
            }
        }
    } else {
        queue.push_back((dom_lo, dom_hi, 0.0, 0));
    }

    let mut leaves = Vec::new();
    while let Some((a, b, shift, depth)) = queue.pop_front() {
        let r_lo = (a + shift).max(0.0);
        let r_hi = (b + shift).max(r_lo);
        match clamp_and_materialize_non_repeating(entries, a, b, cs, hue, -shift, 0.0) {
            ClampedStops::Solid(c) => leaves.push(RadialRingLeaf {
                r_lo,
                r_hi,
                paint: OverlayPaint::Solid(c),
            }),
            ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => {
                let r0 = (lo + shift).max(0.0);
                let r1 = hi + shift;
                let dr_phys = (r1 - r0) * px_per_r;
                let f32_bad = radial_f32_params(rx, ry, r0, r1).is_none();
                let split_u = find_lut_split_offset(&stops, g_cs, dr_phys);
                if (split_u.is_some() || (f32_bad && dr_phys > 0.25))
                    && depth < 16
                    && leaves.len() + queue.len() + 2 <= ring_cap
                {
                    let eps = ((b - a) * 1e-9).max(1e-15);
                    let mut t_s = if let Some((u_s, _)) = split_u {
                        lo + u_s * (hi - lo)
                    } else {
                        0.5 * (a + b)
                    };
                    if t_s <= a + eps || t_s >= b - eps {
                        t_s = 0.5 * (a + b);
                    }
                    if t_s > a + eps && t_s < b - eps {
                        queue.push_back((a, t_s, shift, depth + 1));
                        queue.push_back((t_s, b, shift, depth + 1));
                        continue;
                    }
                }
                let paint = if split_u.is_none()
                    && dr_phys.is_finite()
                    && let Some((grad, xf)) = make_rescaled_radial(
                        cx,
                        cy,
                        rx,
                        ry,
                        r0,
                        r1,
                        stops,
                        Extend::Pad,
                        g_cs,
                        g_hue,
                    ) {
                    OverlayPaint::Gradient(Box::new(grad), xf)
                } else {
                    OverlayPaint::Solid(average_1d_interval(entries, false, a, b, cs, hue))
                };
                leaves.push(RadialRingLeaf { r_lo, r_hi, paint });
            }
        }
    }
    leaves
}

/// 将 `AdaptivePlan::RadialRings` 按模瓦片分批 + 物理分离同心椭圆环带 + `Compose::Plus` 零接缝绘制。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_radial_rings(
    target: &mut vello_gpu::Scene,
    repeating: bool,
    shape: RadialShape,
    size: RadialSize,
    center: ObjectPositionVal,
    entries: &[ResolvedEntry],
    cs: ColorSpaceTag,
    hue: HueDirection,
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
    let limit = (*tile_budget).clamp(1, MAX_LAYER_BG_TILES);
    let mut total = 0usize;
    for &(tx, tw) in xs {
        for &(ty, th) in ys {
            let vis = KurboRect::new(tx, ty, tx + tw, ty + th).intersect(cull_rect);
            if vis.width() > 0.0 && vis.height() > 0.0 {
                total += 1;
            }
        }
    }
    if total == 0 {
        return;
    }
    let perp_x = paint_scale.perp_scale_x().max(1e-9);
    let perp_y = paint_scale.perp_scale_y().max(1e-9);
    let pad_x = 2.0 / perp_x;
    let pad_y = 2.0 / perp_y;
    let curve_tol = (0.1 / paint_scale.max_scale().max(1.0)).clamp(1e-6, 0.1);
    let (s_x, s_y) = strides;

    let draw_paint_rect =
        |target: &mut vello_gpu::Scene, paint: &OverlayPaint, r: KurboRect| match paint {
            OverlayPaint::Solid(c) => {
                target.set_paint(*c);
                target.fill_rect(&r);
            }
            OverlayPaint::Gradient(g, xf) => {
                if *xf != Affine::IDENTITY {
                    target.set_paint_transform(*xf);
                }
                target.set_paint((**g).clone());
                target.fill_rect(&r);
                if *xf != Affine::IDENTITY {
                    target.reset_paint_transform();
                }
            }
        };
    let draw_paint_path =
        |target: &mut vello_gpu::Scene, paint: &OverlayPaint, path: &BezPath| match paint {
            OverlayPaint::Solid(c) => {
                target.set_paint(*c);
                target.fill_path(path);
            }
            OverlayPaint::Gradient(g, xf) => {
                if *xf != Affine::IDENTITY {
                    target.set_paint_transform(*xf);
                }
                target.set_paint((**g).clone());
                target.fill_path(path);
                if *xf != Affine::IDENTITY {
                    target.reset_paint_transform();
                }
            }
        };

    let mut emitted = 0usize;
    let mut done_tiles = 0usize;
    let mut opened_iso = false;
    let mut first_pass = true;

    for bx in 0..s_x {
        for by in 0..s_y {
            struct TileRings {
                vis: KurboRect,
                cx: f64,
                cy: f64,
                rx: f64,
                ry: f64,
                dom_lo: f64,
                dom_hi: f64,
                batches: Vec<Vec<RadialRingLeaf>>,
            }
            let mut group: Vec<TileRings> = Vec::new();
            let mut max_rb = 0usize;
            for &(tx, tw) in xs.iter().skip(bx).step_by(s_x) {
                for &(ty, th) in ys.iter().skip(by).step_by(s_y) {
                    let tile = KurboRect::new(tx, ty, tx + tw, ty + th);
                    let vis = tile.intersect(cull_rect);
                    if vis.width() <= 0.0 || vis.height() <= 0.0 {
                        continue;
                    }
                    let rem_tiles = total.saturating_sub(done_tiles).max(1);
                    let layer_rem = limit.saturating_sub(emitted);
                    done_tiles += 1;
                    if layer_rem == 0 {
                        continue;
                    }
                    let fair_cap = (layer_rem / rem_tiles).max(1);
                    let (cx, cy, rx, ry) = resolve_radial_geom(shape, size, center, tile);
                    if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
                        continue;
                    }
                    let (dom_lo, dom_hi) = radial_domain_on_rect(vis, cx, cy, rx, ry);
                    let rings = collect_radial_ring_leaves(
                        vis,
                        repeating,
                        cx,
                        cy,
                        rx,
                        ry,
                        entries,
                        cs,
                        hue,
                        paint_scale,
                        fair_cap,
                    );
                    debug_assert!(rings.len() <= fair_cap);
                    emitted += rings.len();
                    if rings.is_empty() {
                        continue;
                    }
                    let min_r_phys = paint_scale.ellipse_min_radius_phys(rx, ry);
                    let max_r_phys = paint_scale.ellipse_max_radius_phys(rx, ry);
                    let dr_sep = if min_r_phys.is_finite() && min_r_phys > 0.0 {
                        1.5 / min_r_phys
                    } else {
                        f64::INFINITY
                    };
                    let batches = cap_radial_ring_batches(
                        rings,
                        dr_sep,
                        max_r_phys,
                        paint_scale,
                        entries,
                        repeating,
                        vis,
                        cx,
                        cy,
                        rx,
                        ry,
                        dom_lo,
                        dom_hi,
                        cs,
                        hue,
                    );
                    max_rb = max_rb.max(batches.len());
                    group.push(TileRings {
                        vis,
                        cx,
                        cy,
                        rx,
                        ry,
                        dom_lo,
                        dom_hi,
                        batches,
                    });
                }
            }
            if group.is_empty() {
                continue;
            }
            if !opened_iso && (s_x > 1 || s_y > 1 || max_rb > 1) {
                target.push_layer(None, None, None, None, None);
                opened_iso = true;
            }
            for rb in 0..max_rb {
                let pushed_blend = opened_iso && !first_pass;
                first_pass = false;
                if pushed_blend {
                    target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::Plus));
                }
                for tr in &group {
                    let Some(rings) = tr.batches.get(rb) else {
                        continue;
                    };
                    let eps = (tr.dom_hi * 1e-12).max(1e-15);
                    for ring in rings {
                        let full_inner = ring.r_lo <= tr.dom_lo + eps;
                        let full_outer = ring.r_hi >= tr.dom_hi - eps;
                        if full_inner && full_outer {
                            draw_paint_rect(target, &ring.paint, tr.vis);
                        } else if full_inner {
                            let p = Ellipse::new(
                                (tr.cx, tr.cy),
                                (tr.rx * ring.r_hi, tr.ry * ring.r_hi),
                                0.0,
                            )
                            .to_path(curve_tol);
                            target.push_clip_rect(&tr.vis);
                            draw_paint_path(target, &ring.paint, &p);
                            target.pop_clip();
                        } else if full_outer {
                            let inner = Ellipse::new(
                                (tr.cx, tr.cy),
                                (tr.rx * ring.r_lo, tr.ry * ring.r_lo),
                                0.0,
                            )
                            .to_path(curve_tol);
                            let mut path = tr.vis.inflate(pad_x, pad_y).to_path(0.1);
                            append_path(&mut path, &inner);
                            target.push_clip_rect(&tr.vis);
                            target.set_fill_rule(Fill::EvenOdd);
                            draw_paint_path(target, &ring.paint, &path);
                            target.set_fill_rule(Fill::NonZero);
                            target.pop_clip();
                        } else {
                            let mut path = Ellipse::new(
                                (tr.cx, tr.cy),
                                (tr.rx * ring.r_hi, tr.ry * ring.r_hi),
                                0.0,
                            )
                            .to_path(curve_tol);
                            let inner = Ellipse::new(
                                (tr.cx, tr.cy),
                                (tr.rx * ring.r_lo, tr.ry * ring.r_lo),
                                0.0,
                            )
                            .to_path(curve_tol);
                            append_path(&mut path, &inner);
                            target.push_clip_rect(&tr.vis);
                            target.set_fill_rule(Fill::EvenOdd);
                            draw_paint_path(target, &ring.paint, &path);
                            target.set_fill_rule(Fill::NonZero);
                            target.pop_clip();
                        }
                    }
                }
                if pushed_blend {
                    target.pop_layer();
                }
            }
        }
    }
    if opened_iso {
        target.pop_layer();
    }
    *tile_budget = tile_budget.saturating_sub(emitted);
}

fn group_radial_ring_batches(rings: &[RadialRingLeaf], dr_sep: f64) -> Vec<Vec<usize>> {
    let mut batches: Vec<Vec<usize>> = Vec::new();
    let mut last_hi: Vec<f64> = Vec::new();
    for (idx, ring) in rings.iter().enumerate() {
        if let Some(b_idx) = last_hi
            .iter()
            .position(|&prev_hi| ring.r_lo - prev_hi >= dr_sep)
        {
            last_hi[b_idx] = ring.r_hi;
            batches[b_idx].push(idx);
        } else {
            last_hi.push(ring.r_hi);
            batches.push(vec![idx]);
        }
    }
    batches
}

fn materialize_batches(
    rings: Vec<RadialRingLeaf>,
    index_batches: Vec<Vec<usize>>,
) -> Vec<Vec<RadialRingLeaf>> {
    let mut slots: Vec<Option<RadialRingLeaf>> = rings.into_iter().map(Some).collect();
    index_batches
        .into_iter()
        .map(|idxs| idxs.into_iter().filter_map(|i| slots[i].take()).collect())
        .collect()
}

/// 按物理间距 `dr_sep` 对同心环带分批，并在密集环带超出 [`MAX_RADIAL_RING_BATCHES`] 时
/// 渐进合并相邻窄环（扁长椭圆下若合并区间沿长轴仍为宏观跨度则重标定物化为径向渐变，保留长轴结构；
/// 双轴均次像素或跨多周期重复时折算为精确 1D 均色），确保单瓦片组混合层数严格有界。
#[allow(clippy::too_many_arguments)]
pub(super) fn cap_radial_ring_batches(
    mut rings: Vec<RadialRingLeaf>,
    dr_sep: f64,
    max_r_phys: f64,
    paint_scale: PaintScale,
    entries: &[ResolvedEntry],
    repeating: bool,
    vis: KurboRect,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    dom_lo: f64,
    dom_hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> Vec<Vec<RadialRingLeaf>> {
    for ring in &mut rings {
        if let OverlayPaint::Gradient(grad, xf) = &ring.paint
            && !is_radial_grad_lut_safe(grad, *xf, paint_scale)
        {
            ring.paint = OverlayPaint::Solid(average_1d_interval(
                entries, repeating, ring.r_lo, ring.r_hi, cs, hue,
            ));
        }
    }
    rings.sort_by(|a, b| a.r_lo.total_cmp(&b.r_lo));
    let mut grouped = group_radial_ring_batches(&rings, dr_sep);
    if grouped.len() <= MAX_RADIAL_RING_BATCHES {
        return materialize_batches(rings, grouped);
    }
    if dr_sep.is_finite() && dr_sep > 0.0 {
        let mut merge_dr = dr_sep / (MAX_RADIAL_RING_BATCHES as f64);
        for _ in 0..6 {
            let mut merged: Vec<RadialRingLeaf> = Vec::with_capacity(rings.len());
            let mut iter = rings.into_iter().peekable();
            while let Some(first) = iter.next() {
                let mut r_lo = first.r_lo;
                let mut r_hi = first.r_hi;
                let mut count = 1usize;
                while let Some(next) = iter.peek() {
                    if next.r_hi - r_lo <= merge_dr {
                        r_hi = r_hi.max(next.r_hi);
                        r_lo = r_lo.min(next.r_lo);
                        count += 1;
                        iter.next();
                    } else {
                        break;
                    }
                }
                if count == 1 {
                    merged.push(first);
                } else {
                    let merged_span_max_phys = (r_hi - r_lo) * max_r_phys;
                    let paint = if !repeating
                        && merged_span_max_phys.is_finite()
                        && merged_span_max_phys > 1.5
                    {
                        match clamp_and_materialize_non_repeating(
                            entries, r_lo, r_hi, cs, hue, 0.0, 0.0,
                        ) {
                            ClampedStops::Solid(c) => OverlayPaint::Solid(c),
                            ClampedStops::Range(stops, lo, hi, g_cs, g_hue) => {
                                let r0 = lo.max(0.0);
                                let span_phys = (hi - r0).max(0.0) * max_r_phys;
                                if span_phys.is_finite()
                                    && is_linear_stops_lut_safe(&stops, g_cs, span_phys)
                                    && let Some((grad, xf)) = make_rescaled_radial(
                                        cx,
                                        cy,
                                        rx,
                                        ry,
                                        r0,
                                        hi,
                                        stops,
                                        Extend::Pad,
                                        g_cs,
                                        g_hue,
                                    )
                                {
                                    OverlayPaint::Gradient(Box::new(grad), xf)
                                } else {
                                    OverlayPaint::Solid(average_1d_interval(
                                        entries, false, r_lo, r_hi, cs, hue,
                                    ))
                                }
                            }
                        }
                    } else {
                        OverlayPaint::Solid(average_1d_interval(
                            entries, repeating, r_lo, r_hi, cs, hue,
                        ))
                    };
                    merged.push(RadialRingLeaf { r_lo, r_hi, paint });
                }
            }
            rings = merged;
            grouped = group_radial_ring_batches(&rings, dr_sep);
            if grouped.len() <= MAX_RADIAL_RING_BATCHES {
                return materialize_batches(rings, grouped);
            }
            merge_dr *= 2.0;
        }
    }
    vec![vec![RadialRingLeaf {
        r_lo: dom_lo,
        r_hi: dom_hi,
        paint: OverlayPaint::Solid(average_radial_tile_2d(
            entries, repeating, vis, cx, cy, rx, ry, cs, hue,
        )),
    }]]
}
