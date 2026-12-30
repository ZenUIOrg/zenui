//! 统一 `Dashed` 边框与 `outline` 的 `K > 1` 凸超椭圆单次 `Fill::NonZero` 合并渲染（归属 `paint::border`）。
//!
//! 几何根因与单路径不变量：
//! - 有限凸超椭圆（`K > 1`，即 `p = 2^K > 2`）拐角的精确法向环厚在对角线处外凸至 `w * 2^(1/2 - 1/p) > w`，
//!   而在两切点平滑收敛回精确宽度 `w`；恒宽描边 `kurbo::stroke` 无法同时兼顾角环满覆与零跨窄孔渗色。
//! - 本模块保持完整闭合中心线（Part A）以精确宽度 `w` 经 `kurbo::stroke_with` 展开入单条 `unified: BezPath`
//!   （完整保留全部 `Join::Miter` 锐角/叠角/斜切、椭圆过渡带、小数 DPI 连续性与超大盒 TL 首尾闭合），
//!   再为每个 `K > 1` 拐角的活跃虚线段追加两条代数保正顺时针（`+1` 环绕）无自交封闭带（Part B）：
//!   1. **外弧带 `O* -> M`**：`O*(u,v) = M(u,v) - (w/2)(u,v)` 与中心弧 `M` 按 `Cap::Butt` 法线精切；
//!   2. **受界内弧带 `M_ext -> Q`**：将中线沿相邻直边延伸至真实内孔域 `[0, x_dom] × [0, y_dom]`，
//!      与解耦构造的精确内超椭圆 `Q`（`corner_shape_cubics`，零弦高误差）按最近中心线弧长映射 `s*(q)`
//!      构造每条活跃虚线的顺时针 Voronoi 封闭带，经精确凸端点/受限 Hölder 对偶范数清除判定控制 `pad` 外扩，
//!      并按 `O(w)` 常量视口扩边裁剪；相邻虚线段逐比特共享 `M_ext(s) <-> C(s) <-> Q*(s)` 切边，
//!      杜绝跨窄孔/对角异形角渗色、超大盒视口膨胀、悬伸直边串缝与内拐角截断。
//! - 最终仅调用**单次** `target.fill_path(&unified)`（`Fill::NonZero`），零离屏图层、零额外裁剪、
//!   半透明绝不双倍变暗、小数 DPI 零接缝裂缝。

use std::ops::Range;

use vello_common::kurbo::{
    BezPath, Cap, CubicBez, Join, ParamCurve, ParamCurveArclen, Point, Rect as KurboRect, Stroke,
    StrokeCtx, StrokeOpts, Vec2, stroke_with,
};
use vello_common::peniko::Fill;

use super::super::shape::CornerRadii;
use super::super::superellipse;
use super::super::{PaintScale, PaintSink, color};
use super::{CenterPiece, MAX_BORDER_DASHES, clip_center_pieces_with_phase, pieces_to_path};

#[path = "border_dash_geom.rs"]
mod geom;

use geom::{
    append_cubics_subrange, append_cubics_subrange_rev, clip_cubic_local_and_screen,
    clip_open_chain_halfplane, clip_polygon_halfplane, closest_arclen_from,
    closest_arclen_on_polyline, cubics_subrange_area2, eval_cubic_param, eval_polyline_at_s,
    find_cubics_normal_crossing, line_cubic, locate_on_cubics, min_dist_for_medial,
    padded_inner_curve_intrudes_opposite, param_strictly_less, sample_m_cubic_rec,
    sample_q_cubic_rec, signed_area_cw, visible_arclen_range,
};

/// 与 `kurbo::dash` 内部弧长精度（`1e-6`）对齐，保证角段起止弧长相位零漂移。
const DASH_ACCURACY: f64 = 1e-6;
/// 自适应内曲线折线细分的递归深度上限（兼顾大半径精度与极小顶点数）。
const MAX_INNER_SUBDIV_DEPTH: u8 = 8;

/// 判定统一 `Dashed` 边框的角 `k`（`0=TL, 1=TR, 2=BR, 3=BL`）是否需要 `K > 1` 凸超椭圆双带补全：
/// 仅对有限 `K > 1`（`p = 2^K > 2`）且中线存在非退化拐角弧的角返回 `true`；
/// `round`/`bevel`/`scoop`/`notch`/`square` 与 `K <= 1` 均返回 `false` 走零开销快路径。
pub(super) fn corner_needs_superellipse_supplement(
    outer_clamped: CornerRadii,
    mid_corners: CornerRadii,
    k: usize,
) -> bool {
    let shape = outer_clamped.shapes.to_array()[k];
    if shape.is_square() || shape.is_notch() {
        return false;
    }
    let k_val = shape.k_f64();
    if !k_val.is_finite() || k_val <= 1.0 + 1e-6 {
        return false;
    }
    let (mid_rx, mid_ry) = corner_pair(mid_corners, k);
    mid_rx > 0.0 && mid_ry > 0.0
}

#[inline]
fn corner_pair(c: CornerRadii, k: usize) -> (f64, f64) {
    match k {
        0 => c.tl,
        1 => c.tr,
        2 => c.br,
        _ => c.bl,
    }
}

#[inline]
fn to_local_corner(outer: KurboRect, k: usize, p: Point) -> (f64, f64) {
    match k {
        0 => (p.x - outer.x0, p.y - outer.y0),
        1 => (outer.x1 - p.x, p.y - outer.y0),
        2 => (outer.x1 - p.x, outer.y1 - p.y),
        _ => (p.x - outer.x0, outer.y1 - p.y),
    }
}

#[inline]
fn to_screen_corner(outer: KurboRect, k: usize, lx: f64, ly: f64) -> Point {
    match k {
        0 => Point::new(outer.x0 + lx, outer.y0 + ly),
        1 => Point::new(outer.x1 - lx, outer.y0 + ly),
        2 => Point::new(outer.x1 - lx, outer.y1 - ly),
        _ => Point::new(outer.x0 + lx, outer.y1 - ly),
    }
}

/// 构造统一 `Dashed` 边框（含至少一个 `K > 1` 拐角）的单次 `Fill::NonZero` 合并轮廓路径。
///
/// 返回 `Some(unified)` 表示可直接单次 `fill_path`；返回 `None` 时表示由调用方回退至
/// `fill_ring_duty`（`solid` 标志为 `true` 表示全实心 `duty = 1.0`，否则按 `duty` 降级）。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_uniform_dashed_superellipse_path(
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_rect: KurboRect,
    mid_corners: CornerRadii,
    inner_corners: CornerRadii,
    pieces: &[CenterPiece],
    corner_ranges: &[Range<usize>; 4],
    needs_supplement: &[bool; 4],
    w: f64,
    dash_pattern: [f64; 2],
    dash_period: f64,
    cap: Cap,
    join: Join,
    paint_scale: PaintScale,
    visible_local_clip: Option<KurboRect>,
) -> Result<BezPath, bool> {
    if pieces.is_empty() {
        return Ok(BezPath::new());
    }
    let piece_lens: Vec<f64> = pieces.iter().map(piece_dash_arclen).collect();
    let total_len: f64 = piece_lens.iter().sum();
    if !total_len.is_finite() {
        return Err(false);
    }
    if total_len <= 0.0 {
        return Ok(BezPath::new());
    }
    // 闭合总周长不大于首个实线段长时整环无空隙，直接实心填充避免 `kurbo::finish_closed` 窄环内折。
    if total_len <= dash_pattern[0] {
        return Err(true);
    }

    let max_total_len = (MAX_BORDER_DASHES as f64) * dash_period;
    let tol = (0.25 / paint_scale.max_scale().max(1.0)).clamp(1e-4, 0.25);
    let mut stroke_ctx = StrokeCtx::default();
    let mut unified = BezPath::new();

    let is_huge = total_len > max_total_len;
    if !is_huge {
        let mid_path = pieces_to_path(pieces, true);
        let style = Stroke::new(w)
            .with_caps(cap)
            .with_join(join)
            .with_dashes(0.0, dash_pattern);
        stroke_with(
            &mid_path,
            &style,
            &StrokeOpts::default(),
            tol,
            &mut stroke_ctx,
        );
        unified.extend(stroke_ctx.output().iter());
    } else {
        let clipped = clip_center_pieces_with_phase(
            pieces,
            visible_local_clip.map(|r| r.inflate(w * 2.0, w * 2.0)),
            dash_pattern[0],
            dash_period,
            true,
        );
        let vis_len: f64 = clipped.iter().map(|(_, _, len)| *len).sum();
        if !vis_len.is_finite() || vis_len > max_total_len {
            return Err(false);
        }
        if vis_len <= 0.0 {
            return Ok(BezPath::new());
        }
        for (sub_path, phase_opt, _) in &clipped {
            let style = match phase_opt {
                Some(phase) => Stroke::new(w)
                    .with_caps(cap)
                    .with_join(join)
                    .with_dashes(*phase, dash_pattern),
                None => Stroke::new(w).with_caps(cap).with_join(join),
            };
            stroke_with(
                sub_path,
                &style,
                &StrokeOpts::default(),
                tol,
                &mut stroke_ctx,
            );
            unified.extend(stroke_ctx.output().iter());
        }
    }

    let c_mid = mid_corners.clamp_overlap(mid_rect.width(), mid_rect.height());
    let mw = mid_rect.width().max(0.0);
    let mh = mid_rect.height().max(0.0);
    let edge_lens = [
        (mw - c_mid.tl.0 - c_mid.tr.0).max(0.0),
        (mh - c_mid.tr.1 - c_mid.br.1).max(0.0),
        (mw - c_mid.br.0 - c_mid.bl.0).max(0.0),
        (mh - c_mid.bl.1 - c_mid.tl.1).max(0.0),
    ];
    // 外/内补齐带沿外框/内孔各自外扩 `pad`（约 1.5 物理像素，受内孔半宽约束绝不跨孔），
    // 使外/内曲线边缘完全由 `ring_clip` 单次抗锯齿，杜绝同边重合导致的双重覆盖率相乘变淡。
    let pad = (1.5 / paint_scale.min_scale().max(1e-3)).min(w * 0.25);
    for k in 0..4 {
        if !needs_supplement[k] || corner_ranges[k].is_empty() {
            continue;
        }
        let start_s: f64 = piece_lens[..corner_ranges[k].start].iter().sum();
        append_corner_superellipse_supplements(
            &mut unified,
            outer_rect,
            outer_clamped,
            c_mid,
            inner_corners,
            &pieces[corner_ranges[k].clone()],
            k,
            start_s,
            edge_lens[(k + 3) % 4],
            edge_lens[k],
            w,
            pad,
            dash_pattern[0],
            dash_period,
            max_total_len,
            is_huge,
            visible_local_clip,
        );
    }

    Ok(unified)
}

/// 统一 `Dashed` 边框含 `K > 1` 拐角时的单次 `Fill::NonZero` 绘制入口。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_uniform_dashed_with_superellipse_corners<S: PaintSink>(
    target: &mut S,
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_rect: KurboRect,
    mid_corners: CornerRadii,
    inner_corners: CornerRadii,
    pieces: &[CenterPiece],
    corner_ranges: &[Range<usize>; 4],
    needs_supplement: &[bool; 4],
    outer_path: &BezPath,
    ring_clip: &BezPath,
    needs_outer_clip: bool,
    w: f64,
    paint: [u8; 4],
    dash_pattern: [f64; 2],
    dash_period: f64,
    duty: f32,
    cap: Cap,
    join: Join,
    paint_scale: PaintScale,
    visible_local_clip: Option<KurboRect>,
    fill_ring_duty: &impl Fn(&mut S, f32),
) {
    match build_uniform_dashed_superellipse_path(
        outer_rect,
        outer_clamped,
        mid_rect,
        mid_corners,
        inner_corners,
        pieces,
        corner_ranges,
        needs_supplement,
        w,
        dash_pattern,
        dash_period,
        cap,
        join,
        paint_scale,
        visible_local_clip,
    ) {
        Ok(unified) => {
            if unified.elements().is_empty() {
                return;
            }
            if needs_outer_clip {
                target.push_clip_path(outer_path);
            }
            target.set_fill_rule(Fill::EvenOdd);
            target.push_clip_path(ring_clip);
            target.set_fill_rule(Fill::NonZero);
            target.set_paint(color(paint));
            target.fill_path(&unified);
            target.pop_clip();
            if needs_outer_clip {
                target.pop_clip();
            }
        }
        Err(true) => fill_ring_duty(target, 1.0),
        Err(false) => fill_ring_duty(target, duty),
    }
}

#[inline]
fn piece_dash_arclen(piece: &CenterPiece) -> f64 {
    match *piece {
        CenterPiece::HLine { x0, x1, .. } => (x1 - x0).abs(),
        CenterPiece::VLine { y0, y1, .. } => (y1 - y0).abs(),
        CenterPiece::Arc { p0, c1, c2, p1 } => CubicBez::new(p0, c1, c2, p1).arclen(DASH_ACCURACY),
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_corner_dash_intervals(
    k: usize,
    start_s: f64,
    total_k: f64,
    ext_post: f64,
    v_a: f64,
    v_b: f64,
    dash_on: f64,
    dash_period: f64,
    seg_eps: f64,
) -> Vec<(f64, f64)> {
    let mut intervals = Vec::new();
    let push_range = |out: &mut Vec<(f64, f64)>, offset_s: f64, lo: f64, hi: f64| {
        if hi <= lo + seg_eps {
            return;
        }
        let mut base = ((offset_s + lo) / dash_period).floor() * dash_period;
        while base < offset_s + hi {
            let a = (base - offset_s).max(lo);
            let b = (base + dash_on - offset_s).min(hi);
            if b > a + seg_eps {
                out.push((a, b));
            }
            base += dash_period;
        }
    };
    if k != 0 || ext_post <= 1e-9 {
        push_range(&mut intervals, start_s, v_a, v_b);
        return intervals;
    }
    // TL（`k == 0`）后向延伸落在顶边 `pieces[0]` 上，`Part A` 在 `s = total_k` 处将虚线相位归零；
    // 两段在 `total_k` 处同时活跃时合并为单段，与闭合路径的首尾融合保持逐比特一致。
    push_range(&mut intervals, start_s, v_a, v_b.min(total_k));
    let part1_len = intervals.len();
    push_range(&mut intervals, -total_k, v_a.max(total_k), v_b);
    if part1_len > 0
        && intervals.len() > part1_len
        && intervals[part1_len - 1].1 >= total_k - seg_eps
        && intervals[part1_len].0 <= total_k + seg_eps
    {
        intervals[part1_len - 1].1 = intervals[part1_len].1;
        intervals.remove(part1_len);
    }
    intervals
}

#[allow(clippy::too_many_arguments)]
fn append_corner_superellipse_supplements(
    unified: &mut BezPath,
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_corners: CornerRadii,
    inner_corners: CornerRadii,
    corner_pieces: &[CenterPiece],
    k: usize,
    start_s: f64,
    pre_edge_len: f64,
    post_edge_len: f64,
    w: f64,
    pad: f64,
    dash_on: f64,
    dash_period: f64,
    max_total_len: f64,
    is_huge: bool,
    visible_local_clip: Option<KurboRect>,
) {
    let (m_x, m_y) = corner_pair(mid_corners, k);
    if m_x <= 0.0 || m_y <= 0.0 {
        return;
    }
    let half = w * 0.5;
    let x_tan = m_x + half;
    let y_tan = m_y + half;
    let hole_w = (outer_rect.width() - 2.0 * w).max(0.0);
    let hole_h = (outer_rect.height() - 2.0 * w).max(0.0);
    let (i_rx, i_ry) = corner_pair(inner_corners, k);
    let has_inner = hole_w > 0.0 && hole_h > 0.0 && i_rx > 0.0 && i_ry > 0.0;
    let (i_x0, i_y0, ext_pre, ext_post, x_dom, y_dom) = if has_inner {
        let in_x = i_rx.clamp(0.0, hole_w);
        let in_y = i_ry.clamp(0.0, hole_h);
        let x_lim = w + in_x;
        let y_lim = w + in_y;
        let need_x = (x_lim - x_tan).max(0.0);
        let need_y = (y_lim - y_tan).max(0.0);
        let (ep, eq, xm, ym) = if k == 0 || k == 2 {
            let ep = need_y.min(pre_edge_len);
            let eq = need_x.min(post_edge_len);
            (ep, eq, x_tan + eq, y_tan + ep)
        } else {
            let ep = need_x.min(pre_edge_len);
            let eq = need_y.min(post_edge_len);
            (ep, eq, x_tan + ep, y_tan + eq)
        };
        (in_x, in_y, ep, eq, x_lim.min(xm), y_lim.min(ym))
    } else {
        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
    };

    // 物理空间内真实内曲线 `Q` 距延伸中线 `M_ext` 恒不大于 `1.5 * w`，故视口扩边严格为 `O(w)` 常量，
    // 彻底杜绝大半径 `f_mid < f_in` 下的 `O(R)` 视口膨胀。
    let vis_m = visible_local_clip.map(|r| r.inflate(8.0 * w + pad, 8.0 * w + pad));
    let vis_q = visible_local_clip.map(|r| r.inflate(6.0 * w + pad, 6.0 * w + pad));
    if let Some(vis) = vis_m {
        let max_x = x_tan.max(x_dom);
        let max_y = y_tan.max(y_dom);
        let p0 = to_screen_corner(outer_rect, k, 0.0, 0.0);
        let p1 = to_screen_corner(outer_rect, k, max_x, max_y);
        let corner_bb = KurboRect::new(
            p0.x.min(p1.x),
            p0.y.min(p1.y),
            p0.x.max(p1.x),
            p0.y.max(p1.y),
        );
        if corner_bb.x1 < vis.x0
            || corner_bb.x0 > vis.x1
            || corner_bb.y1 < vis.y0
            || corner_bb.y0 > vis.y1
        {
            return;
        }
    }

    let mut mid_cubics = Vec::with_capacity(corner_pieces.len());
    let mut mid_cum = Vec::with_capacity(corner_pieces.len() + 1);
    mid_cum.push(0.0_f64);
    let mut total_k = 0.0_f64;
    for piece in corner_pieces {
        if let CenterPiece::Arc { p0, c1, c2, p1 } = *piece {
            let cb = CubicBez::new(p0, c1, c2, p1);
            total_k += cb.arclen(DASH_ACCURACY);
            mid_cubics.push(cb);
            mid_cum.push(total_k);
        }
    }
    if mid_cubics.is_empty() || !total_k.is_finite() || total_k <= 1e-12 {
        return;
    }

    let mut ext_cubics = Vec::with_capacity(mid_cubics.len() + 2);
    let mut ext_cum = Vec::with_capacity(mid_cubics.len() + 3);
    if ext_pre > 1e-9 {
        let pre_pt = if k == 0 || k == 2 {
            to_screen_corner(outer_rect, k, half, y_tan + ext_pre)
        } else {
            to_screen_corner(outer_rect, k, x_tan + ext_pre, half)
        };
        ext_cubics.push(line_cubic(pre_pt, mid_cubics[0].p0));
        ext_cum.push(-ext_pre);
    }
    ext_cum.push(0.0);
    ext_cubics.extend_from_slice(&mid_cubics);
    ext_cum.extend_from_slice(&mid_cum[1..]);
    if ext_post > 1e-9 {
        let post_pt = if k == 0 || k == 2 {
            to_screen_corner(outer_rect, k, x_tan + ext_post, half)
        } else {
            to_screen_corner(outer_rect, k, half, y_tan + ext_post)
        };
        ext_cubics.push(line_cubic(
            mid_cubics.last().expect("non-empty").p3,
            post_pt,
        ));
        ext_cum.push(total_k + ext_post);
    }
    let ext_len = *ext_cum.last().expect("non-empty") - ext_cum[0];

    let (v_a, v_b) = if let Some(vis) = vis_m {
        let Some((lo, hi)) = visible_arclen_range(&ext_cubics, &ext_cum, vis) else {
            return;
        };
        if (is_huge || ext_len > max_total_len) && hi - lo > max_total_len + 32.0 * w {
            return;
        }
        (lo, hi)
    } else {
        (ext_cum[0], *ext_cum.last().expect("non-empty"))
    };
    let seg_eps = (ext_len * 1e-9).max(1e-9);
    let mid_seg_eps = (total_k * 1e-9).max(1e-9);
    if v_b <= v_a + seg_eps {
        return;
    }

    // 构造外扩 `pad` 的精确外补齐曲线 `O*(u,v) = M(u,v) - (w/2 + pad)(u,v)`：
    // 两切点仍严格落在 `y = y_tan` 与 `x = x_tan` 切缝线上，同时消除与 `ring_clip` 外缘重合的双重 AA 变淡。
    let outer_star_rect = outer_rect.inflate(pad, pad);
    let mut single_outer = CornerRadii::ZERO;
    single_outer.shapes = outer_clamped.shapes;
    match k {
        0 => single_outer.tl = (x_tan + pad, y_tan + pad),
        1 => single_outer.tr = (x_tan + pad, y_tan + pad),
        2 => single_outer.br = (x_tan + pad, y_tan + pad),
        _ => single_outer.bl = (x_tan + pad, y_tan + pad),
    }
    let outer_star = superellipse::corner_shape_cubics(outer_star_rect, single_outer, k);

    let inner_domain = if has_inner {
        build_bounded_inner_domain(
            outer_rect,
            outer_clamped,
            inner_corners,
            k,
            &ext_cubics,
            &ext_cum,
            hole_w,
            hole_h,
            i_x0,
            i_y0,
            x_dom,
            y_dom,
            w,
            pad,
            vis_m,
            vis_q,
        )
    } else {
        None
    };

    let intervals = collect_corner_dash_intervals(
        k,
        start_s,
        total_k,
        ext_post,
        v_a,
        v_b,
        dash_on,
        dash_period,
        seg_eps,
    );
    for (s_a, s_b) in intervals {
        let oa = s_a.max(0.0);
        let ob = s_b.min(total_k);
        if ob > oa + mid_seg_eps && !outer_star.is_empty() {
            append_outer_ribbon(
                unified,
                &outer_star,
                &mid_cubics,
                &mid_cum,
                total_k,
                oa,
                ob,
                mid_seg_eps,
            );
        }
        if let Some(ref dom) = inner_domain {
            append_inner_ribbon(
                unified,
                outer_rect,
                k,
                &ext_cubics,
                &ext_cum,
                dom,
                w,
                s_a,
                s_b,
                seg_eps,
            );
        }
    }
}

struct BoundedInnerDomain {
    s_lo: f64,
    s_hi: f64,
    /// 裁剪至 `[0, x_dom] × [0, y_dom] ∩ vis_m` 的延伸中心线折线及其精确弧长。
    m_pts: Vec<Point>,
    m_s: Vec<f64>,
    /// 解耦构造并裁至 `[0, x_dom] × [0, y_dom] ∩ vis_q` 的精确内超椭圆三次段。
    q_cubics: Vec<CubicBez>,
    /// 与 `q_cubics` 对应的采样点、参数 `(cubic_idx, t)` 及其单调最近中心线弧长 `q_s`。
    q_pts: Vec<Point>,
    q_params: Vec<(usize, f64)>,
    q_s: Vec<f64>,
    /// 为 `true` 时 `Q` 全程位于 `M_ext` 内侧，可直接精确输出三次段（零弦高误差）；
    /// 仅当邻角凹缺口导致 `f_in << f_mid` 使 `Q` 越过 `M_ext` 时置 `false` 并钳回 `M_ext`。
    use_exact_q: bool,
}

#[allow(clippy::too_many_arguments)]
fn build_bounded_inner_domain(
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    inner_corners: CornerRadii,
    k: usize,
    ext_cubics: &[CubicBez],
    ext_cum: &[f64],
    hole_w: f64,
    hole_h: f64,
    i_x0: f64,
    i_y0: f64,
    x_dom: f64,
    y_dom: f64,
    w: f64,
    pad: f64,
    vis_m: Option<KurboRect>,
    vis_q: Option<KurboRect>,
) -> Option<BoundedInnerDomain> {
    if x_dom <= w + 1e-9 || y_dom <= w + 1e-9 {
        return None;
    }
    let cand_pad_x = pad.min(0.45 * hole_w).min(0.9 * (x_dom - w));
    let cand_pad_y = pad.min(0.45 * hole_h).min(0.9 * (y_dom - w));
    let opp = k ^ 2;
    let (opp_rx, opp_ry) = corner_pair(inner_corners, opp);
    let shapes = outer_clamped.shapes.to_array();
    let pad_intrudes_opp = padded_inner_curve_intrudes_opposite(
        hole_w,
        hole_h,
        i_x0,
        i_y0,
        cand_pad_x,
        cand_pad_y,
        shapes[k],
        opp_rx,
        opp_ry,
        shapes[opp],
    );
    let (pad_x, pad_y) = if pad_intrudes_opp {
        (0.0, 0.0)
    } else {
        (cand_pad_x, cand_pad_y)
    };
    let i_x = (i_x0 - pad_x).max(0.0);
    let i_y = (i_y0 - pad_y).max(0.0);
    if i_x <= 1e-9 || i_y <= 1e-9 {
        return None;
    }

    // 与 `M_ext` 完全解耦地构造精确内超椭圆 `raw_q`：当 `pad == 0` 时与 `ring_clip` 内孔曲线逐比特同源。
    let inner_star_rect = KurboRect::new(
        outer_rect.x0 + w + pad_x,
        outer_rect.y0 + w + pad_y,
        outer_rect.x1 - w - pad_x,
        outer_rect.y1 - w - pad_y,
    );
    let mut single_inner = CornerRadii::ZERO;
    single_inner.shapes = outer_clamped.shapes;
    match k {
        0 => single_inner.tl = (i_x, i_y),
        1 => single_inner.tr = (i_x, i_y),
        2 => single_inner.br = (i_x, i_y),
        _ => single_inner.bl = (i_x, i_y),
    }
    let raw_q = superellipse::corner_shape_cubics(inner_star_rect, single_inner, k);
    if raw_q.is_empty() {
        return None;
    }

    let flatness_limit = (w * 0.05).clamp(1e-6, 0.25);
    let mut q_cubics = Vec::with_capacity(raw_q.len());
    let mut q_pts = Vec::with_capacity(raw_q.len() * 4 + 2);
    let mut q_params = Vec::with_capacity(raw_q.len() * 4 + 2);
    for &cb in &raw_q {
        let Some((ta, tb)) = clip_cubic_local_and_screen(outer_rect, k, cb, x_dom, y_dom, vis_q)
        else {
            continue;
        };
        let sub = if ta > 1e-12 || tb < 1.0 - 1e-12 {
            cb.subsegment(ta..tb)
        } else {
            cb
        };
        if sub.p0.distance(sub.p3) <= 1e-9 {
            continue;
        }
        let cidx = q_cubics.len();
        q_cubics.push(sub);
        if q_pts.is_empty() {
            q_pts.push(sub.p0);
            q_params.push((cidx, 0.0));
        }
        sample_q_cubic_rec(
            sub,
            cidx,
            0.0,
            1.0,
            flatness_limit,
            0,
            &mut q_pts,
            &mut q_params,
        );
    }
    if q_cubics.is_empty() || q_pts.len() < 2 {
        return None;
    }

    let mut s_lo = f64::INFINITY;
    let mut s_hi = f64::NEG_INFINITY;
    let mut m_pts = Vec::with_capacity(ext_cubics.len() * 4 + 2);
    let mut m_s = Vec::with_capacity(ext_cubics.len() * 4 + 2);
    for (idx, &cb) in ext_cubics.iter().enumerate() {
        let Some((ta, tb)) = clip_cubic_local_and_screen(outer_rect, k, cb, x_dom, y_dom, vis_m)
        else {
            continue;
        };
        let seg_start = ext_cum[idx]
            + if ta > 1e-12 {
                cb.subsegment(0.0..ta).arclen(DASH_ACCURACY)
            } else {
                0.0
            };
        let sub = if ta > 1e-12 || tb < 1.0 - 1e-12 {
            cb.subsegment(ta..tb)
        } else {
            cb
        };
        let seg_end = seg_start + sub.arclen(DASH_ACCURACY);
        s_lo = s_lo.min(seg_start);
        s_hi = s_hi.max(seg_end);
        if m_pts.is_empty() {
            m_pts.push(sub.p0);
            m_s.push(seg_start);
        }
        sample_m_cubic_rec(
            sub,
            seg_start,
            seg_end,
            flatness_limit,
            0,
            &mut m_pts,
            &mut m_s,
        );
    }
    if !s_lo.is_finite() || !s_hi.is_finite() || s_hi <= s_lo + 1e-9 || m_pts.len() < 2 {
        return None;
    }

    // 沿 `Q` 的单调最近中心线弧长 `s*(q)` 由三角不等式保证单调非减；
    // 单调游标每步完整扫描后缀 `m_cursor..seg_count`（最坏 `O(|Q| · |M|)`，保证跨中轴线阶跃绝不漏检），
    // 并同步检查 `Q` 是否因邻角凹缺口压小内圆角而越至 `M_ext` 外侧。
    let mut q_s = Vec::with_capacity(q_pts.len());
    let mut mono_s = s_lo;
    let mut m_cursor = 0usize;
    let mut use_exact_q = true;
    for q in &mut q_pts {
        let (s, best_seg, proj, signed_in) = closest_arclen_from(&m_pts, &m_s, *q, m_cursor);
        m_cursor = best_seg.saturating_sub(1);
        mono_s = mono_s.max(s.clamp(s_lo, s_hi));
        q_s.push(mono_s);
        if signed_in < -1e-6 {
            use_exact_q = false;
            *q = proj;
        }
    }

    Some(BoundedInnerDomain {
        s_lo,
        s_hi,
        m_pts,
        m_s,
        q_cubics,
        q_pts,
        q_params,
        q_s,
        use_exact_q,
    })
}

#[allow(clippy::too_many_arguments)]
fn append_outer_ribbon(
    unified: &mut BezPath,
    outer_star: &[CubicBez],
    mid_cubics: &[CubicBez],
    mid_cum: &[f64],
    total_k: f64,
    s_a: f64,
    s_b: f64,
    seg_eps: f64,
) {
    let (theta_a, m_a, t_a) = locate_on_cubics(mid_cubics, mid_cum, s_a);
    let (theta_b, m_b, t_b) = locate_on_cubics(mid_cubics, mid_cum, s_b);
    let alpha_a = if s_a <= seg_eps {
        (0usize, 0.0_f64)
    } else {
        find_cubics_normal_crossing(outer_star, m_a, t_a)
    };
    let alpha_b = if s_b >= total_k - seg_eps {
        (outer_star.len() - 1, 1.0_f64)
    } else {
        find_cubics_normal_crossing(outer_star, m_b, t_b)
    };
    if !param_strictly_less(alpha_a, alpha_b) {
        return;
    }
    let o_start = eval_cubic_param(outer_star, alpha_a);
    unified.move_to(o_start);
    append_cubics_subrange(unified, outer_star, alpha_a, alpha_b);
    unified.line_to(m_b);
    append_cubics_subrange_rev(unified, mid_cubics, theta_a, theta_b);
    unified.close_path();
    let _ = m_a;
}

// 沿预计算的单调最近弧长映射 `Q*(s)` 构造活跃虚段 `[s_ia, s_ib]` 的顺时针 Voronoi 封闭带，
// 在内切点处经两段式精确 Voronoi 边界 `M(s) -> C(s) -> Q*(s)`（沿 `Cap::Butt` 内法线行进至
// 中轴线拐点 `C(s)` 后沿中轴线抵 `Q*(s)`）并裁至 `lx >= w && ly >= w` 内孔象限：
// - 光滑区域内 `M(s) -> C(s)` 直接以精确 `Cap::Butt` 法线抵达 `Q`，拐角处自动止于中轴线（零跨臂渗入）；
// - 任意相邻虚线段逐比特共享 `M(s) <-> C(s) <-> Q*(s)` 切边，保证零分区裂缝、零内拐角截断与严格顺时针绕向。
#[allow(clippy::too_many_arguments)]
fn append_inner_ribbon(
    unified: &mut BezPath,
    outer_rect: KurboRect,
    k: usize,
    ext_cubics: &[CubicBez],
    ext_cum: &[f64],
    dom: &BoundedInnerDomain,
    w: f64,
    s_a: f64,
    s_b: f64,
    seg_eps: f64,
) {
    let s_ia = s_a.max(dom.s_lo);
    let s_ib = s_b.min(dom.s_hi);
    if s_ib <= s_ia + seg_eps {
        return;
    }
    let (ia, _) = eval_polyline_at_s(&dom.m_pts, &dom.m_s, s_ia);
    let (ib, _) = eval_polyline_at_s(&dom.m_pts, &dom.m_s, s_ib);
    let (_, ma, ta) = locate_on_cubics(ext_cubics, ext_cum, s_ia);
    let (_, mb, tb) = locate_on_cubics(ext_cubics, ext_cum, s_ib);
    let (ja, pa, qa) = eval_q_star(dom, s_ia);
    let (jb, pb, qb) = eval_q_star(dom, s_ib);

    let ca = if s_a > dom.s_lo + seg_eps {
        medial_corner_pt(dom, s_ia, ma, ta, qa)
    } else {
        None
    };
    let cb = if s_b < dom.s_hi - seg_eps {
        medial_corner_pt(dom, s_ib, mb, tb, qb)
    } else {
        None
    };

    let push_unique = |buf: &mut Vec<Point>, pt: Point| {
        if buf.last().is_none_or(|p| p.distance(pt) > 1e-9) {
            buf.push(pt);
        }
    };
    // 若起止切点落入同一中轴阶跃区间（`qa == qb` 且两侧均止于中轴线 `ca`/`cb`），
    // 直接沿中轴线连接 `cb -> ca`，跳过退化尖刺 `cb -> Q_medial -> ca` 以杜绝椭圆弯曲中轴上的蝴蝶结自交。
    let same_medial_jump = ca.is_some() && cb.is_some() && qa.distance(qb) <= 1e-6;

    // 常规路径直接用精确三次段 `q_cubics[pa..pb]` 封闭内边（零弦高误差，与 `ring_clip` 内孔逐比特对齐）。
    if dom.use_exact_q && !same_medial_jump && param_strictly_less(pa, pb) && qa.distance(qb) > 1e-9
    {
        let mut chain = Vec::with_capacity(ib.saturating_sub(ia) + 8);
        push_unique(&mut chain, qa);
        if let Some(c) = ca {
            push_unique(&mut chain, c);
        }
        push_unique(&mut chain, ma);
        for &pt in &dom.m_pts[(ia + 1).min(dom.m_pts.len())..=ib.min(dom.m_pts.len() - 1)] {
            push_unique(&mut chain, pt);
        }
        push_unique(&mut chain, mb);
        if let Some(c) = cb {
            push_unique(&mut chain, c);
        }
        push_unique(&mut chain, qb);
        if let Some(last) = chain.last_mut() {
            *last = qb;
        }
        chain = clip_open_chain_halfplane(&chain, |p| to_local_corner(outer_rect, k, p).0 - w);
        if chain.len() < 2 {
            return;
        }
        chain = clip_open_chain_halfplane(&chain, |p| to_local_corner(outer_rect, k, p).1 - w);
        if chain.len() < 2 {
            return;
        }
        let origin = chain[0];
        let mut area2 = 0.0_f64;
        for win in chain.windows(2) {
            let a = win[0] - origin;
            let b = win[1] - origin;
            area2 += a.x * b.y - a.y * b.x;
        }
        area2 -= cubics_subrange_area2(&dom.q_cubics, pa, pb, origin);
        if area2 <= 1e-12 {
            return;
        }
        unified.move_to(chain[0]);
        for &pt in &chain[1..] {
            unified.line_to(pt);
        }
        append_cubics_subrange_rev(unified, &dom.q_cubics, pa, pb);
        unified.close_path();
        return;
    }

    let mut poly = Vec::with_capacity(ib.saturating_sub(ia) + jb.saturating_sub(ja) + 8);
    push_unique(&mut poly, ma);
    for &pt in &dom.m_pts[(ia + 1).min(dom.m_pts.len())..=ib.min(dom.m_pts.len() - 1)] {
        push_unique(&mut poly, pt);
    }
    push_unique(&mut poly, mb);
    if let Some(c) = cb {
        push_unique(&mut poly, c);
    }
    if !same_medial_jump {
        push_unique(&mut poly, qb);
        for &pt in dom.q_pts[(ja + 1).min(dom.q_pts.len())..=jb.min(dom.q_pts.len() - 1)]
            .iter()
            .rev()
        {
            push_unique(&mut poly, pt);
        }
        push_unique(&mut poly, qa);
    }
    if let Some(c) = ca {
        push_unique(&mut poly, c);
    }
    if poly.len() >= 2
        && poly
            .first()
            .expect("len >= 2")
            .distance(*poly.last().expect("len >= 2"))
            <= 1e-9
    {
        poly.pop();
    }
    if poly.len() < 3 {
        return;
    }
    // 裁至内孔象限 `lx >= w && ly >= w`，杜绝切边在 `Part A` 覆盖区内越出 `Cap::Butt` 端面。
    poly = clip_polygon_halfplane(&poly, |p| to_local_corner(outer_rect, k, p).0 - w);
    if poly.len() < 3 {
        return;
    }
    poly = clip_polygon_halfplane(&poly, |p| to_local_corner(outer_rect, k, p).1 - w);
    if poly.len() < 3 || signed_area_cw(&poly) <= 1e-12 {
        return;
    }
    unified.move_to(poly[0]);
    for &pt in &poly[1..] {
        unified.line_to(pt);
    }
    unified.close_path();
}

/// 沿精确光滑三次切线的内法线射线 `m_pt + lam * n_in` 求其离开 `m_pt` Voronoi 单元（抵达 `Q` 或中轴线）
/// 的精确拐点 `C`。相切圆盘包含性保证 `min_dist_for_medial(...) >= lam` 关于 `lam` 严格单调，二分恒收敛。
fn medial_corner_pt(
    dom: &BoundedInnerDomain,
    s_cut: f64,
    m_pt: Point,
    t_vec: Vec2,
    q_pt: Point,
) -> Option<Point> {
    let n_in = Vec2::new(-t_vec.y, t_vec.x);
    let mut ray_q: Option<f64> = None;
    if dom.use_exact_q && !dom.q_cubics.is_empty() {
        let g = |p: Point| (p - m_pt).dot(t_vec);
        if g(dom.q_cubics[0].p0) <= 1e-9 && g(dom.q_cubics.last().expect("non-empty").p3) >= -1e-9 {
            let p_hit = find_cubics_normal_crossing(&dom.q_cubics, m_pt, t_vec);
            let hit = eval_cubic_param(&dom.q_cubics, p_hit);
            let lam = (hit - m_pt).dot(n_in);
            if lam >= -1e-9 {
                ray_q = Some(lam.max(0.0));
            }
        }
    } else {
        for seg in dom.q_pts.windows(2) {
            let s = seg[1] - seg[0];
            let denom = s.cross(n_in);
            if denom.abs() <= 1e-12 {
                continue;
            }
            let r = seg[0] - m_pt;
            let lam = s.cross(r) / denom;
            let u = n_in.cross(r) / denom;
            if (-1e-9..=1.0 + 1e-9).contains(&u) && lam >= -1e-9 {
                let clamped = lam.max(0.0);
                if ray_q.is_none_or(|best| clamped < best) {
                    ray_q = Some(clamped);
                }
            }
        }
    }
    let mut hi = ray_q.unwrap_or_else(|| m_pt.distance(q_pt));
    if hi <= 1e-9 {
        return None;
    }
    let cut_seg = dom.m_s.partition_point(|&v| v < s_cut).saturating_sub(1);
    let medial_tol = (hi * 1e-5).min(1e-4);
    if min_dist_for_medial(&dom.m_pts, cut_seg, m_pt + n_in * hi) >= hi - medial_tol {
        return ray_q.map(|lam| m_pt + n_in * lam);
    }
    let mut lo = 0.0_f64;
    for _ in 0..22 {
        let mid = 0.5 * (lo + hi);
        if min_dist_for_medial(&dom.m_pts, cut_seg, m_pt + n_in * mid) >= mid - medial_tol {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(m_pt + n_in * lo)
}

/// 在单调非减最近弧长表 `(q_pts, q_s)` 上定位 `s*(q)` 跨越 `s` 的精确交点 `Q*(s)`。
/// 跨越中轴线时 `s*(q)` 在单段内发生阶跃跳变，必须沿该段对 `closest_arclen_on_polyline` 二分；
/// `use_exact_q` 为真时直接在 `q_cubics` 精确三次段上二分，保证零弦高误差。
fn eval_q_star(dom: &BoundedInnerDomain, s: f64) -> (usize, (usize, f64), Point) {
    let last = dom.q_pts.len() - 1;
    if s <= dom.q_s[0] {
        return (0, dom.q_params[0], dom.q_pts[0]);
    }
    if s >= dom.q_s[last] {
        return (last, dom.q_params[last], dom.q_pts[last]);
    }
    let hi = dom.q_s.partition_point(|&v| v < s);
    let lo = hi - 1;
    if dom.use_exact_q {
        let cidx = dom.q_params[hi].0;
        let mut t_lo = if dom.q_params[lo].0 == cidx {
            dom.q_params[lo].1
        } else {
            0.0
        };
        let mut t_hi = dom.q_params[hi].1;
        let cb = dom.q_cubics[cidx];
        for _ in 0..20 {
            let t_mid = 0.5 * (t_lo + t_hi);
            if closest_arclen_on_polyline(&dom.m_pts, &dom.m_s, cb.eval(t_mid)) < s {
                t_lo = t_mid;
            } else {
                t_hi = t_mid;
            }
        }
        let t_star = 0.5 * (t_lo + t_hi);
        return (lo, (cidx, t_star), cb.eval(t_star));
    }
    let a = dom.q_pts[lo];
    let b = dom.q_pts[hi];
    if a.distance(b) <= 1e-12 {
        return (lo, dom.q_params[lo], a);
    }
    let mut t_lo = 0.0_f64;
    let mut t_hi = 1.0_f64;
    for _ in 0..18 {
        let t_mid = 0.5 * (t_lo + t_hi);
        if closest_arclen_on_polyline(&dom.m_pts, &dom.m_s, a.lerp(b, t_mid)) < s {
            t_lo = t_mid;
        } else {
            t_hi = t_mid;
        }
    }
    (lo, dom.q_params[lo], a.lerp(b, 0.5 * (t_lo + t_hi)))
}
