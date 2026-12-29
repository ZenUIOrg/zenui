//! 统一 `Dashed` 边框与 `outline` 的 `K > 1` 凸超椭圆拐角分段无重绘辅助（归属 `paint::border`）。
//!
//! 当统一环（`only_side == None`）存在有限 `K > 1` 凸超椭圆（如 `squircle`）拐角弧时，
//! 对角线法向环厚 `w * 2^(1/2 - 1/p) > w`；若将整条闭合路径统一加粗，直边在窄内孔盒上会跨孔
//! 渗入对侧虚线空隙。本模块将中心线拆分为“直边 / `K <= 1` 拐角（精确宽 `w`）”与
//! “`K > 1` 拐角弧（局部法向宽 + 防跨孔角区多边形裁剪）”两类分段，维持严格连续弧长相位，
//! 无重绘（半透明不双倍变暗）且在 TL 未加粗时保留首尾闭合 `Join::Miter`。

use vello_common::kurbo::{BezPath, Cap, Join, Rect as KurboRect, Stroke};

use super::super::shape::CornerRadii;
use super::super::superellipse;
use super::super::{PaintSink, color};
use super::{
    CenterPiece, MAX_BORDER_DASHES, append_run_tail, clip_center_pieces_with_phase_from,
    path_arclen, pieces_to_path, split_bezpath_at_arclen,
};

/// 返回统一 `Dashed` 边框在角 `k` 处是否需要按凸超椭圆法向环厚加粗描边及其描边宽度：
/// 仅对有限 `K > 1`（`p = 2^K > 2`）且中线存在非退化拐角弧的角返回 `Some(w_k)`；
/// `round`/`bevel`/`scoop`/`notch`/`square` 与 `K <= 1` 均返回 `None` 保持精确宽度 `w`。
pub(super) fn uniform_dashed_corner_stroke_width(
    outer_clamped: CornerRadii,
    mid_corners: CornerRadii,
    w: f64,
    k: usize,
) -> Option<f64> {
    let shape = outer_clamped.shapes.to_array()[k];
    if shape.is_square() || shape.is_notch() {
        return None;
    }
    let k_val = shape.k_f64();
    if !k_val.is_finite() || k_val <= 1.0 + 1e-6 {
        return None;
    }
    let (mid_rx, mid_ry) = match k {
        0 => mid_corners.tl,
        1 => mid_corners.tr,
        2 => mid_corners.br,
        _ => mid_corners.bl,
    };
    if mid_rx <= 0.0 || mid_ry <= 0.0 {
        return None;
    }
    let p = 2.0_f64.powf(k_val);
    let factor = if p.is_finite() {
        2.0_f64.powf(0.5 - 1.0 / p)
    } else {
        std::f64::consts::SQRT_2
    };
    Some(w * factor.clamp(1.0, std::f64::consts::SQRT_2) * 1.02)
}

/// 构造统一 `Dashed` 边框在加粗角 `k` 处的防跨孔裁剪多边形：
/// 严格约束在角 `k` 与相邻直边的精确 `Cap::Butt` 切缝矩形内，并扣除跨越 `inner_rect` 指向对侧边框的半盒，
/// 使加粗拐角弧既能填满对角线 `K > 1` 月牙厚度，又绝不跨窄内孔渗入对侧虚线空隙或与邻段重绘。
fn uniform_corner_clip_path(
    outer: KurboRect,
    inner: KurboRect,
    mid_corners: CornerRadii,
    w: f64,
    k: usize,
) -> BezPath {
    let (mid_rx, mid_ry) = match k {
        0 => mid_corners.tl,
        1 => mid_corners.tr,
        2 => mid_corners.br,
        _ => mid_corners.bl,
    };
    let rx = (mid_rx + w * 0.5).min(outer.width());
    let ry = (mid_ry + w * 0.5).min(outer.height());
    let map_pt = |u: f64, v: f64| -> (f64, f64) {
        match k {
            0 => (outer.x0 + u, outer.y0 + v),
            1 => (outer.x1 - u, outer.y0 + v),
            2 => (outer.x1 - u, outer.y1 - v),
            _ => (outer.x0 + u, outer.y1 - v),
        }
    };
    let mut path = BezPath::new();
    if inner.width() <= 0.0 || inner.height() <= 0.0 {
        path.move_to(map_pt(0.0, 0.0));
        path.line_to(map_pt(rx, 0.0));
        path.line_to(map_pt(rx, ry));
        path.line_to(map_pt(0.0, ry));
        path.close_path();
        return path;
    }
    let in_u0 = w;
    let in_u1 = (outer.width() - w).max(w);
    let in_v0 = w;
    let in_v1 = (outer.height() - w).max(w);
    let u_a = rx.min(in_u0);
    let u_b = rx.min(in_u1);
    let y_a = ry;
    let y_b = ry.min(in_v1);
    let y_c = ry.min(in_v0);

    path.move_to(map_pt(0.0, 0.0));
    path.line_to(map_pt(rx, 0.0));
    if rx > u_b {
        path.line_to(map_pt(rx, y_c));
        path.line_to(map_pt(u_b, y_c));
    }
    if u_b > u_a {
        path.line_to(map_pt(u_b, y_b));
        path.line_to(map_pt(u_a, y_b));
    }
    path.line_to(map_pt(u_a, y_a));
    path.line_to(map_pt(0.0, y_a));
    path.close_path();
    path
}

/// 将统一环中心线按是否属于需加粗的 `K > 1` 拐角切分为连续分段，保持精确累计弧长相位，
/// 并使未加粗的直边与锐角仍合并于同一路径以保留 `Join::Miter`。
fn build_uniform_dashed_runs(
    mid: KurboRect,
    mid_corners: CornerRadii,
    corner_widen: &[Option<f64>; 4],
) -> Vec<(Vec<CenterPiece>, Option<usize>)> {
    let c = mid_corners.clamp_overlap(mid.width(), mid.height());
    let (mx0, my0, mx1, my1) = (mid.x0, mid.y0, mid.x1, mid.y1);
    let mut runs: Vec<(Vec<CenterPiece>, Option<usize>)> = Vec::with_capacity(8);
    let mut cur_plain: Vec<CenterPiece> = Vec::new();
    let flush_plain = |cur_plain: &mut Vec<CenterPiece>,
                       runs: &mut Vec<(Vec<CenterPiece>, Option<usize>)>| {
        if !cur_plain.is_empty() {
            runs.push((std::mem::take(cur_plain), None));
        }
    };
    let push_corner = |k: usize,
                       cur_plain: &mut Vec<CenterPiece>,
                       runs: &mut Vec<(Vec<CenterPiece>, Option<usize>)>| {
        let cubics = superellipse::corner_shape_cubics(mid, c, k);
        if cubics.is_empty() {
            return;
        }
        if corner_widen[k].is_some() {
            flush_plain(cur_plain, runs);
            runs.push((
                cubics.into_iter().map(CenterPiece::from_cubic).collect(),
                Some(k),
            ));
        } else {
            for cb in cubics {
                cur_plain.push(CenterPiece::from_cubic(cb));
            }
        }
    };

    let push_hline = |y: f64, x0: f64, x1: f64, cur_plain: &mut Vec<CenterPiece>| {
        if (x1 - x0).abs() > x0.abs().max(x1.abs()) * 1e-12 {
            cur_plain.push(CenterPiece::HLine { y, x0, x1 });
        }
    };
    let push_vline = |x: f64, y0: f64, y1: f64, cur_plain: &mut Vec<CenterPiece>| {
        if (y1 - y0).abs() > y0.abs().max(y1.abs()) * 1e-12 {
            cur_plain.push(CenterPiece::VLine { x, y0, y1 });
        }
    };

    push_hline(my0, mx0 + c.tl.0, mx1 - c.tr.0, &mut cur_plain);
    push_corner(1, &mut cur_plain, &mut runs);
    push_vline(mx1, my0 + c.tr.1, my1 - c.br.1, &mut cur_plain);
    push_corner(2, &mut cur_plain, &mut runs);
    push_hline(my1, mx1 - c.br.0, mx0 + c.bl.0, &mut cur_plain);
    push_corner(3, &mut cur_plain, &mut runs);
    push_vline(mx0, my1 - c.bl.1, my0 + c.tl.1, &mut cur_plain);
    push_corner(0, &mut cur_plain, &mut runs);
    flush_plain(&mut cur_plain, &mut runs);
    runs
}

/// 统一 `Dashed` 边框含 `K > 1` 拐角时的分段无重绘渲染：
/// 直边保持 `w` 杜绝跨窄孔渗色，加粗拐角按自身法向环厚描边并配防跨孔角区裁剪，
/// 全程维持严格连续虚线弧长相位，且当 TL 未加粗时保留首尾闭合 `Join::Miter`。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_uniform_dashed_with_widened_corners<S: PaintSink>(
    target: &mut S,
    outer_rect: KurboRect,
    inner_rect: KurboRect,
    mid_rect: KurboRect,
    mid_corners: CornerRadii,
    outer_path: &BezPath,
    ring_clip: &BezPath,
    needs_outer_clip: bool,
    w: f64,
    corner_widen: &[Option<f64>; 4],
    paint: [u8; 4],
    dash_pattern: [f64; 2],
    dash_period: f64,
    duty: f32,
    cap: Cap,
    join: Join,
    visible_local_clip: Option<KurboRect>,
    fill_ring_duty: &impl Fn(&mut S, f32),
) {
    let raw_runs = build_uniform_dashed_runs(mid_rect, mid_corners, corner_widen);
    if raw_runs.is_empty() {
        return;
    }
    let mut runs_with_phase: Vec<(Vec<CenterPiece>, Option<usize>, f64, f64)> =
        Vec::with_capacity(raw_runs.len());
    let mut cum_len = 0.0_f64;
    for (pieces, corner_opt) in raw_runs {
        let len: f64 = pieces.iter().map(CenterPiece::length).sum();
        runs_with_phase.push((pieces, corner_opt, cum_len, len));
        cum_len += len;
    }
    let total_len = cum_len;
    let max_total_len = (MAX_BORDER_DASHES as f64) * dash_period;

    let stroke_run =
        |target: &mut S, sub_path: &BezPath, phase_opt: Option<f64>, corner_opt: Option<usize>| {
            if sub_path.elements().is_empty() {
                return;
            }
            let run_w = corner_opt.and_then(|k| corner_widen[k]).unwrap_or(w);
            if let Some(k) = corner_opt {
                let corner_clip =
                    uniform_corner_clip_path(outer_rect, inner_rect, mid_corners, w, k);
                target.push_clip_path(&corner_clip);
            }
            let stroke = match phase_opt {
                Some(phase) => Stroke::new(run_w)
                    .with_caps(cap)
                    .with_join(join)
                    .with_dashes(phase, dash_pattern),
                None => Stroke::new(run_w).with_caps(cap).with_join(join),
            };
            target.set_stroke(stroke);
            target.stroke_path(sub_path);
            if corner_opt.is_some() {
                target.pop_clip();
            }
        };

    if total_len.is_finite() && total_len <= max_total_len {
        let mut draw_items: Vec<(BezPath, Option<f64>, Option<usize>)> =
            Vec::with_capacity(runs_with_phase.len() + 1);
        for (pieces, corner_opt, start_s, _) in &runs_with_phase {
            let path = pieces_to_path(pieces, false);
            if !path.elements().is_empty() {
                draw_items.push((path, Some(start_s.rem_euclid(dash_period)), *corner_opt));
            }
        }
        // 首尾均未加粗（TL 可能是锐角 `Join::Miter`）时，对齐闭合环首尾活动段融合语义。
        if draw_items.len() >= 2
            && draw_items[0].2.is_none()
            && draw_items.last().is_some_and(|item| item.2.is_none())
        {
            let dash_on = dash_pattern[0];
            let dash_off = (dash_period - dash_on).max(0.0);
            let phase_tol =
                (total_len.abs() * 1e-12)
                    .max(dash_period * 1e-6)
                    .min(if dash_off > 0.0 {
                        0.25 * dash_off
                    } else {
                        dash_period * 1e-6
                    });
            let phi_end = total_len.rem_euclid(dash_period);
            if phi_end > phase_tol && phi_end <= dash_on + phase_tol {
                let first = draw_items.remove(0);
                let last = draw_items.pop().expect("draw_items had >= 2 items");
                let last_len = path_arclen(&last.0);
                let first_len = path_arclen(&first.0);
                let split_eps = (last_len.max(first_len) * 1e-14).max(f64::MIN_POSITIVE);
                let d_tail = phi_end.min(dash_on).min(last_len);
                let (_, tail_seg) =
                    split_bezpath_at_arclen(&last.0, (last_len - d_tail).max(0.0), split_eps);
                let body_end = last_len - phi_end - 0.5 * dash_off;
                if body_end > split_eps {
                    let (last_body, _) = split_bezpath_at_arclen(&last.0, body_end, split_eps);
                    if !last_body.elements().is_empty() {
                        draw_items.push((last_body, last.1, None));
                    }
                }
                let d_head = dash_on.min(first_len);
                let (head_seg, _) = split_bezpath_at_arclen(&first.0, d_head, split_eps);
                let mut corner_dash = tail_seg;
                append_run_tail(&mut corner_dash, &head_seg);
                if !corner_dash.elements().is_empty() {
                    draw_items.push((corner_dash, None, None));
                }
                if first_len > dash_period + split_eps {
                    let (_, first_body) = split_bezpath_at_arclen(&first.0, dash_period, split_eps);
                    if !first_body.elements().is_empty() {
                        draw_items.push((first_body, Some(0.0), None));
                    }
                }
            } else if dash_off > 0.0 && (phi_end <= phase_tol || phi_end >= dash_period - phase_tol)
            {
                let overshoot = if phi_end <= phase_tol {
                    phi_end
                } else {
                    phi_end - dash_period
                };
                if let Some(last) = draw_items.last_mut() {
                    let last_len = path_arclen(&last.0);
                    let split_eps = (last_len * 1e-14).max(f64::MIN_POSITIVE);
                    let body_end = last_len - overshoot - 0.5 * dash_off;
                    if body_end > split_eps {
                        let (trimmed, _) = split_bezpath_at_arclen(&last.0, body_end, split_eps);
                        last.0 = trimmed;
                    } else {
                        draw_items.pop();
                    }
                }
            }
        }
        if needs_outer_clip {
            target.push_clip_path(outer_path);
        }
        target.set_fill_rule(vello_common::peniko::Fill::EvenOdd);
        target.push_clip_path(ring_clip);
        target.set_fill_rule(vello_common::peniko::Fill::NonZero);
        target.set_paint(color(paint));
        for (sub_path, phase_opt, corner_opt) in &draw_items {
            stroke_run(target, sub_path, *phase_opt, *corner_opt);
        }
        target.pop_clip();
        if needs_outer_clip {
            target.pop_clip();
        }
        return;
    }

    let mut clipped_items: Vec<(BezPath, Option<f64>, Option<usize>)> = Vec::new();
    let mut vis_len = 0.0_f64;
    for (pieces, corner_opt, start_s, _) in &runs_with_phase {
        let run_w = corner_opt.and_then(|k| corner_widen[k]).unwrap_or(w);
        let sub = clip_center_pieces_with_phase_from(
            pieces,
            visible_local_clip.map(|r| r.inflate(run_w * 2.0, run_w * 2.0)),
            dash_pattern[0],
            dash_period,
            false,
            *start_s,
        );
        for (p, phase_opt, len) in sub {
            vis_len += len;
            clipped_items.push((p, phase_opt, *corner_opt));
        }
    }
    if !vis_len.is_finite() || vis_len > max_total_len {
        fill_ring_duty(target, duty);
        return;
    }
    if vis_len <= 0.0 {
        return;
    }
    if needs_outer_clip {
        target.push_clip_path(outer_path);
    }
    target.set_fill_rule(vello_common::peniko::Fill::EvenOdd);
    target.push_clip_path(ring_clip);
    target.set_fill_rule(vello_common::peniko::Fill::NonZero);
    target.set_paint(color(paint));
    for (sub_path, phase_opt, corner_opt) in &clipped_items {
        stroke_run(target, sub_path, *phase_opt, *corner_opt);
    }
    target.pop_clip();
    if needs_outer_clip {
        target.pop_clip();
    }
}
