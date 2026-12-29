//! 统一 `Dashed` 边框与 `outline` 的 `K > 1` 凸超椭圆单次 `Fill::NonZero` 合并渲染（归属 `paint::border`）。
//!
//! 几何根因与单路径不变量：
//! - 有限凸超椭圆（`K > 1`，即 `p = 2^K > 2`）拐角的精确法向环厚在对角线处外凸至 `w * 2^(1/2 - 1/p) > w`，
//!   而在两切点平滑收敛回精确宽度 `w`；恒宽描边 `kurbo::stroke` 无法同时兼顾角环满覆与零跨窄孔渗色。
//! - 本模块保持完整闭合中心线（Part A）以精确宽度 `w` 经 `kurbo::stroke_with` 展开入单条 `unified: BezPath`
//!   （完整保留全部 `Join::Miter` 锐角/叠角/斜切、椭圆过渡带、小数 DPI 连续性与超大盒 TL 首尾闭合），
//!   再为每个 `K > 1` 拐角的活跃虚线段追加两条代数保正顺时针（`+1` 环绕）无自交封闭带（Part B）：
//!   1. **外弧带 `O* -> M`**：`O*(u,v) = M(u,v) - (w/2)(u,v)` 与中心弧 `M` 按 `Cap::Butt` 法线精切；
//!   2. **受界内弧带 `M -> B`**：仅在真实内圆角域 `lx >= w && ly >= w`（`x_tan > w && y_tan > w`）
//!      内构造封闭顺时针内域，并按每条活跃虚线的局部走廊 `[lx_cap, ly_cap]` 与起止 `Cap::Butt` 法线半平面精切，
//!      杜绝跨 0px/1px 窄孔或跨高阶/椭圆垂直臂渗入对侧空隙。
//! - 最终仅调用**单次** `target.fill_path(&unified)`（`Fill::NonZero`），零离屏图层、零额外裁剪、
//!   半透明绝不双倍变暗、小数 DPI 零接缝裂缝。

use std::ops::Range;

use vello_common::kurbo::{
    BezPath, Cap, CubicBez, Join, ParamCurve, ParamCurveArclen, ParamCurveDeriv, Point,
    Rect as KurboRect, Stroke, StrokeCtx, StrokeOpts, Vec2, stroke_with,
};
use vello_common::peniko::Fill;

use super::super::shape::CornerRadii;
use super::super::superellipse;
use super::super::{PaintScale, PaintSink, color};
use super::{
    CenterPiece, MAX_BORDER_DASHES, clip_center_pieces_with_phase, monotonic_cubic_interval_1d,
    pieces_to_path,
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
            &pieces[corner_ranges[k].clone()],
            k,
            start_s,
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
fn append_corner_superellipse_supplements(
    unified: &mut BezPath,
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_corners: CornerRadii,
    corner_pieces: &[CenterPiece],
    k: usize,
    start_s: f64,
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

    // 视口粗裁：角外接框与可见区域不相交时 O(1) 跳过。
    let vis_inflated = visible_local_clip.map(|r| r.inflate(w * 2.0, w * 2.0));
    if let Some(vis) = vis_inflated {
        let p0 = to_screen_corner(outer_rect, k, 0.0, 0.0);
        let p1 = to_screen_corner(outer_rect, k, x_tan, y_tan);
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

    // 超大盒或超大圆角按单调可见弧段收紧 `[v_a, v_b]`，保持 CPU 严格有界。
    let (v_a, v_b) = if let (true, Some(vis)) = (is_huge || total_k > max_total_len, vis_inflated) {
        let Some((lo, hi)) = visible_arclen_range(&mid_cubics, &mid_cum, vis) else {
            return;
        };
        if hi - lo > max_total_len {
            return;
        }
        (lo, hi)
    } else {
        (0.0, total_k)
    };
    let seg_eps = (total_k * 1e-9).max(1e-9);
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

    // 构造受界内圆角域（`s_lo..s_hi`，严格限定于 `lx >= w && ly >= w` 内孔象限）。
    let inner_domain =
        build_bounded_inner_domain(outer_rect, k, &mid_cubics, &mid_cum, m_x, m_y, w, pad);

    let mut base = ((start_s + v_a) / dash_period).floor() * dash_period;
    while base < start_s + v_b {
        let s_a = (base - start_s).max(v_a);
        let s_b = (base + dash_on - start_s).min(v_b);
        if s_b > s_a + seg_eps {
            if !outer_star.is_empty() {
                append_outer_ribbon(
                    unified,
                    &outer_star,
                    &mid_cubics,
                    &mid_cum,
                    total_k,
                    s_a,
                    s_b,
                    seg_eps,
                );
            }
            if let Some(ref dom) = inner_domain {
                append_inner_ribbon(
                    unified,
                    outer_rect,
                    k,
                    &mid_cubics,
                    &mid_cum,
                    dom,
                    half,
                    s_a,
                    s_b,
                    seg_eps,
                );
            }
        }
        base += dash_period;
    }
}

struct BoundedInnerDomain {
    s_lo: f64,
    s_hi: f64,
    pad_x: f64,
    pad_y: f64,
    /// 受界内圆角域封闭顺时针多边形（已裁至 `[w, x_lim] × [w, y_lim]`，零臂部重叠）。
    domain_poly: Vec<Point>,
}

#[allow(clippy::too_many_arguments)]
fn build_bounded_inner_domain(
    outer_rect: KurboRect,
    k: usize,
    mid_cubics: &[CubicBez],
    mid_cum: &[f64],
    m_x: f64,
    m_y: f64,
    w: f64,
    pad: f64,
) -> Option<BoundedInnerDomain> {
    let half = w * 0.5;
    let x_tan = m_x + half;
    let y_tan = m_y + half;
    let hole_w = (outer_rect.width() - 2.0 * w).max(0.0);
    let hole_h = (outer_rect.height() - 2.0 * w).max(0.0);
    // 任意 `lx <= w` 或 `ly <= w` 像素距 `M` 恒不大于 `w / 2`（Part A 精确覆盖）；
    // 仅当存在真实内孔圆角（`x_tan > w && y_tan > w && hole_w > 0 && hole_h > 0`）时才需要内补齐带。
    if x_tan <= w || y_tan <= w || hole_w <= 0.0 || hole_h <= 0.0 {
        return None;
    }
    let i_x0 = (x_tan - w).clamp(0.0, hole_w);
    let i_y0 = (y_tan - w).clamp(0.0, hole_h);
    let pad_x = pad.min(0.45 * hole_w).min(i_x0);
    let pad_y = pad.min(0.45 * hole_h).min(i_y0);
    let x_in = w + pad_x;
    let y_in = w + pad_y;
    let i_x = (i_x0 - pad_x).max(0.0);
    let i_y = (i_y0 - pad_y).max(0.0);
    let x_lim = x_in + i_x;
    let y_lim = y_in + i_y;

    let eval_b = |m_pt: Point| -> Point {
        let (lx, ly) = to_local_corner(outer_rect, k, m_pt);
        let u = (1.0 - (lx - half) / m_x).clamp(0.0, 1.0);
        let v = (1.0 - (ly - half) / m_y).clamp(0.0, 1.0);
        let bx = lx.max(x_in + i_x * (1.0 - u)).min(x_lim);
        let by = ly.max(y_in + i_y * (1.0 - v)).min(y_lim);
        to_screen_corner(outer_rect, k, bx, by)
    };

    let mut s_lo = f64::INFINITY;
    let mut s_hi = f64::NEG_INFINITY;
    let mut m_pts = Vec::with_capacity(mid_cubics.len() * 4 + 2);
    let mut q_pts = Vec::with_capacity(mid_cubics.len() * 4 + 2);
    // 中心线折线弦高上界严格远小于 `w / 2`（低至 `1e-6` 兼容极端缩放），使中心线侧埋入 Part A 内且零自交。
    let flatness_limit = (w * 0.05).clamp(1e-6, 0.25);

    for (idx, &cb) in mid_cubics.iter().enumerate() {
        let p0 = to_local_corner(outer_rect, k, cb.p0);
        let p1 = to_local_corner(outer_rect, k, cb.p1);
        let p2 = to_local_corner(outer_rect, k, cb.p2);
        let p3 = to_local_corner(outer_rect, k, cb.p3);
        let Some((tx0, tx1)) = monotonic_cubic_interval_1d(p0.0, p1.0, p2.0, p3.0, 0.0, x_lim)
        else {
            continue;
        };
        let Some((ty0, ty1)) = monotonic_cubic_interval_1d(p0.1, p1.1, p2.1, p3.1, 0.0, y_lim)
        else {
            continue;
        };
        let ta = tx0.max(ty0);
        let tb = tx1.min(ty1);
        if tb <= ta + 1e-12 {
            continue;
        }
        let seg_start = mid_cum[idx]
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
            q_pts.push(eval_b(sub.p0));
        }
        sample_inner_cubic_rec(sub, flatness_limit, 0, &eval_b, &mut m_pts, &mut q_pts);
    }

    if !s_lo.is_finite() || !s_hi.is_finite() || s_hi <= s_lo + 1e-9 || m_pts.len() < 2 {
        return None;
    }

    let mut domain_poly = Vec::with_capacity(m_pts.len() + q_pts.len());
    for pt in m_pts {
        if domain_poly
            .last()
            .is_none_or(|p: &Point| p.distance(pt) > 1e-9)
        {
            domain_poly.push(pt);
        }
    }
    for &pt in q_pts.iter().rev() {
        if domain_poly
            .last()
            .is_none_or(|p: &Point| p.distance(pt) > 1e-9)
        {
            domain_poly.push(pt);
        }
    }
    if domain_poly.len() >= 2
        && domain_poly
            .first()
            .expect("len >= 2")
            .distance(*domain_poly.last().expect("len >= 2"))
            <= 1e-9
    {
        domain_poly.pop();
    }
    // 裁至内孔象限 `lx >= w && ly >= w`，彻底消除 `lx < w` 或 `ly < w` 两直臂上的跨臂空隙渗入。
    let domain_poly =
        clip_polygon_halfplane(&domain_poly, |p| to_local_corner(outer_rect, k, p).0 - w);
    let domain_poly =
        clip_polygon_halfplane(&domain_poly, |p| to_local_corner(outer_rect, k, p).1 - w);
    if domain_poly.len() < 3 || signed_area_cw(&domain_poly) <= 1e-12 {
        return None;
    }
    Some(BoundedInnerDomain {
        s_lo,
        s_hi,
        pad_x,
        pad_y,
        domain_poly,
    })
}

fn sample_inner_cubic_rec(
    cb: CubicBez,
    flatness_limit: f64,
    depth: u8,
    eval_b: &impl Fn(Point) -> Point,
    m_pts: &mut Vec<Point>,
    q_pts: &mut Vec<Point>,
) {
    if depth < MAX_INNER_SUBDIV_DEPTH {
        let d1 = cb.p1.distance(cb.p0.lerp(cb.p3, 1.0 / 3.0));
        let d2 = cb.p2.distance(cb.p0.lerp(cb.p3, 2.0 / 3.0));
        if d1.max(d2) > flatness_limit {
            let left = cb.subsegment(0.0..0.5);
            let right = cb.subsegment(0.5..1.0);
            sample_inner_cubic_rec(left, flatness_limit, depth + 1, eval_b, m_pts, q_pts);
            sample_inner_cubic_rec(right, flatness_limit, depth + 1, eval_b, m_pts, q_pts);
            return;
        }
    }
    m_pts.push(cb.p3);
    q_pts.push(eval_b(cb.p3));
}

fn visible_arclen_range(cubics: &[CubicBez], cum: &[f64], vis: KurboRect) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for (idx, &cb) in cubics.iter().enumerate() {
        let Some((tx0, tx1)) =
            monotonic_cubic_interval_1d(cb.p0.x, cb.p1.x, cb.p2.x, cb.p3.x, vis.x0, vis.x1)
        else {
            continue;
        };
        let Some((ty0, ty1)) =
            monotonic_cubic_interval_1d(cb.p0.y, cb.p1.y, cb.p2.y, cb.p3.y, vis.y0, vis.y1)
        else {
            continue;
        };
        let ta = tx0.max(ty0);
        let tb = tx1.min(ty1);
        if tb <= ta + 1e-12 {
            continue;
        }
        let s0 = cum[idx]
            + if ta > 1e-12 {
                cb.subsegment(0.0..ta).arclen(DASH_ACCURACY)
            } else {
                0.0
            };
        let s1 = cum[idx]
            + if tb < 1.0 - 1e-12 {
                cb.subsegment(0.0..tb).arclen(DASH_ACCURACY)
            } else {
                cum[idx + 1] - cum[idx]
            };
        lo = lo.min(s0);
        hi = hi.max(s1);
    }
    (lo.is_finite() && hi.is_finite() && hi > lo).then_some((lo, hi))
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

// 用活跃虚线局部走廊 `[lx_cap, ly_cap]`（`M([s_ia, s_ib])` 坐标上界加 `half + pad`，
// 严格包络 `B(M([s_ia, s_ib]))` 且锁死在当前臂内）与起止 `Cap::Butt` 法线半平面裁剪内孔象限多边形
// `dom.domain_poly`，兼顾零距离阈值丢带、零斜切缺口与零跨臂/跨孔空隙渗入。
#[allow(clippy::too_many_arguments)]
fn append_inner_ribbon(
    unified: &mut BezPath,
    outer_rect: KurboRect,
    k: usize,
    mid_cubics: &[CubicBez],
    mid_cum: &[f64],
    dom: &BoundedInnerDomain,
    half: f64,
    s_a: f64,
    s_b: f64,
    seg_eps: f64,
) {
    let s_ia = s_a.max(dom.s_lo);
    let s_ib = s_b.min(dom.s_hi);
    if s_ib <= s_ia + seg_eps {
        return;
    }
    let (_, m_a, t_a) = locate_on_cubics(mid_cubics, mid_cum, s_ia);
    let (_, m_b, t_b) = locate_on_cubics(mid_cubics, mid_cum, s_ib);
    let (ax, ay) = to_local_corner(outer_rect, k, m_a);
    let (bx, by) = to_local_corner(outer_rect, k, m_b);
    let lx_cap = ax.max(bx) + half + dom.pad_x;
    let ly_cap = ay.max(by) + half + dom.pad_y;

    let mut poly = clip_polygon_halfplane(&dom.domain_poly, |p| {
        lx_cap - to_local_corner(outer_rect, k, p).0
    });
    if poly.len() < 3 {
        return;
    }
    poly = clip_polygon_halfplane(&poly, |p| ly_cap - to_local_corner(outer_rect, k, p).1);
    if poly.len() < 3 {
        return;
    }
    if s_a > dom.s_lo + seg_eps {
        poly = clip_polygon_halfplane(&poly, |p| (p - m_a).dot(t_a));
        if poly.len() < 3 {
            return;
        }
    }
    if s_b < dom.s_hi - seg_eps {
        poly = clip_polygon_halfplane(&poly, |p| (m_b - p).dot(t_b));
        if poly.len() < 3 {
            return;
        }
    }
    if signed_area_cw(&poly) <= 1e-12 {
        return;
    }
    unified.move_to(poly[0]);
    for &pt in &poly[1..] {
        unified.line_to(pt);
    }
    unified.close_path();
}

/// 屏幕坐标系（`+x` 向右、`+y` 向下）下多边形的两倍顺时针有向面积（以 `poly[0]` 为原点防大坐标相消）。
fn signed_area_cw(poly: &[Point]) -> f64 {
    if poly.len() < 3 {
        return 0.0;
    }
    let origin = poly[0];
    let mut area2 = 0.0_f64;
    let mut prev = poly[poly.len() - 1] - origin;
    for &curr_pt in poly {
        let curr = curr_pt - origin;
        area2 += prev.x * curr.y - curr.x * prev.y;
        prev = curr;
    }
    area2
}

/// 用半平面 `signed_dist(p) >= 0` 执行 Sutherland-Hodgman 裁剪并剔除退化重合顶点。
fn clip_polygon_halfplane(poly: &[Point], signed_dist: impl Fn(Point) -> f64) -> Vec<Point> {
    if poly.len() < 3 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(poly.len() + 2);
    let mut prev = *poly.last().expect("poly >= 3");
    let mut prev_d = signed_dist(prev);
    let mut prev_in = prev_d >= -1e-12;
    for &curr in poly {
        let curr_d = signed_dist(curr);
        let curr_in = curr_d >= -1e-12;
        if curr_in != prev_in {
            let denom = prev_d - curr_d;
            if denom.abs() > 1e-15 {
                let t = (prev_d / denom).clamp(0.0, 1.0);
                let hit = prev.lerp(curr, t);
                if out.last().is_none_or(|p: &Point| p.distance(hit) > 1e-9) {
                    out.push(hit);
                }
            }
        }
        if curr_in && out.last().is_none_or(|p: &Point| p.distance(curr) > 1e-9) {
            out.push(curr);
        }
        prev = curr;
        prev_d = curr_d;
        prev_in = curr_in;
    }
    if out.len() >= 2
        && out
            .first()
            .expect("len >= 2")
            .distance(*out.last().expect("len >= 2"))
            <= 1e-9
    {
        out.pop();
    }
    out
}

fn locate_on_cubics(cubics: &[CubicBez], cum: &[f64], s: f64) -> ((usize, f64), Point, Vec2) {
    let last = cubics.len() - 1;
    let total = cum[cubics.len()];
    let s_clamped = s.clamp(0.0, total);
    let idx = match cum.binary_search_by(|v| v.total_cmp(&s_clamped)) {
        Ok(i) => i.min(last),
        Err(i) => i.saturating_sub(1).min(last),
    };
    let cb = cubics[idx];
    let seg_len = cum[idx + 1] - cum[idx];
    let local_s = (s_clamped - cum[idx]).clamp(0.0, seg_len.max(0.0));
    let t = if seg_len <= 1e-15 || local_s <= 0.0 {
        0.0
    } else if local_s >= seg_len {
        1.0
    } else {
        cb.inv_arclen(local_s, DASH_ACCURACY).clamp(0.0, 1.0)
    };
    let pt = cb.eval(t);
    let tan = cubic_unit_tangent(cb, t);
    ((idx, t), pt, tan)
}

fn cubic_unit_tangent(cb: CubicBez, t: f64) -> Vec2 {
    let d = cb.deriv().eval(t).to_vec2();
    let len = d.hypot();
    if len > 1e-12 {
        return d / len;
    }
    let dt = 1e-4;
    let diff = if t + dt <= 1.0 {
        cb.eval(t + dt) - cb.eval(t)
    } else {
        cb.eval(t) - cb.eval((t - dt).max(0.0))
    };
    let dlen = diff.hypot();
    if dlen > 1e-12 {
        return diff / dlen;
    }
    let chord = cb.p3 - cb.p0;
    let chord_len = chord.hypot();
    if chord_len > 1e-12 {
        chord / chord_len
    } else {
        Vec2::new(1.0, 0.0)
    }
}

fn find_cubics_normal_crossing(cubics: &[CubicBez], m_pt: Point, t_vec: Vec2) -> (usize, f64) {
    let g = |p: Point| (p - m_pt).dot(t_vec);
    if g(cubics[0].p0) >= 0.0 {
        return (0, 0.0);
    }
    let last = cubics.len() - 1;
    if g(cubics[last].p3) <= 0.0 {
        return (last, 1.0);
    }
    for (idx, &cb) in cubics.iter().enumerate() {
        if g(cb.p3) >= 0.0 {
            let mut lo = 0.0_f64;
            let mut hi = 1.0_f64;
            for _ in 0..44 {
                let mid = 0.5 * (lo + hi);
                if g(cb.eval(mid)) < 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            return (idx, 0.5 * (lo + hi));
        }
    }
    (last, 1.0)
}

#[inline]
fn param_strictly_less(a: (usize, f64), b: (usize, f64)) -> bool {
    a.0 < b.0 || (a.0 == b.0 && a.1 + 1e-12 < b.1)
}

#[inline]
fn eval_cubic_param(cubics: &[CubicBez], p: (usize, f64)) -> Point {
    cubics[p.0].eval(p.1)
}

fn append_cubics_subrange(
    out: &mut BezPath,
    cubics: &[CubicBez],
    a: (usize, f64),
    b: (usize, f64),
) {
    if a.0 == b.0 {
        if b.1 > a.1 + 1e-12 {
            let sub = cubics[a.0].subsegment(a.1..b.1);
            out.curve_to(sub.p1, sub.p2, sub.p3);
        }
        return;
    }
    if a.1 < 1.0 - 1e-12 {
        let sub = cubics[a.0].subsegment(a.1..1.0);
        out.curve_to(sub.p1, sub.p2, sub.p3);
    }
    for c in &cubics[(a.0 + 1)..b.0] {
        out.curve_to(c.p1, c.p2, c.p3);
    }
    if b.1 > 1e-12 {
        let sub = cubics[b.0].subsegment(0.0..b.1);
        out.curve_to(sub.p1, sub.p2, sub.p3);
    }
}

fn append_cubics_subrange_rev(
    out: &mut BezPath,
    cubics: &[CubicBez],
    a: (usize, f64),
    b: (usize, f64),
) {
    if a.0 == b.0 {
        if b.1 > a.1 + 1e-12 {
            let sub = cubics[a.0].subsegment(a.1..b.1);
            out.curve_to(sub.p2, sub.p1, sub.p0);
        }
        return;
    }
    if b.1 > 1e-12 {
        let sub = cubics[b.0].subsegment(0.0..b.1);
        out.curve_to(sub.p2, sub.p1, sub.p0);
    }
    for c in cubics[(a.0 + 1)..b.0].iter().rev() {
        out.curve_to(c.p2, c.p1, c.p0);
    }
    if a.1 < 1.0 - 1e-12 {
        let sub = cubics[a.0].subsegment(a.1..1.0);
        out.curve_to(sub.p2, sub.p1, sub.p0);
    }
}
