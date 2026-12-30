//! 统一 `Dashed` 边框与 `outline` 的 `K > 1` 凸超椭圆单次 `Fill::NonZero` 合并渲染（归属 `paint::border`）。
//!
//! 几何根因与单路径不变量：
//! - 有限凸超椭圆（`K > 1`，即 `p = 2^K > 2`）拐角的精确法向环厚在对角线处外凸至 `w * 2^(1/2 - 1/p) > w`，
//!   而在两切点平滑收敛回精确宽度 `w`；恒宽描边 `kurbo::stroke` 无法同时兼顾角环满覆与零跨窄孔渗色。
//! - 本模块保持完整闭合中心线（Part A）以精确宽度 `w` 经 `kurbo::stroke_with` 展开入单条 `unified: BezPath`
//!   （完整保留全部 `Join::Miter` 锐角/叠角/斜切、椭圆过渡带、小数 DPI 连续性与超大盒 TL 首尾闭合），
//!   再为每个 `K > 1` 拐角的活跃虚线段追加两类严格顺时针（`+1` 环绕）、零自交的补齐几何（Part B）：
//!   1. **外弧带 `O* -> M`**：`O*(u,v) = M(u,v) - (w/2 + pad)(u,v)` 与中心弧 `M` 按 `Cap::Butt` 法线精切；
//!   2. **内域规范不交 Voronoi 剖分差集 `(V_i ∩ Ω(a_i, G)) \ int(E_Q)`**：
//!      直接将与 Part A 同源的完整闭合中心线 `pieces` 在视口邻域内划分为活跃段 `A`、间隙段 `G` 与
//!      带间隙侧切向的端面 `DashEnd`，先以端面/域界探针及裁剪边界 BFS 闭合活跃种子集，再构造两两内部严格不交、
//!      共享规范中垂线内边并经 Bauer 最大值原理认证的凸 Voronoi 剖分单元 `V_i ∩ Ω(a_i, G)`
//!      （活跃内域总绕数恒为 `+1`、绝不叠层破坏解析面积抗锯齿，共享内边反序抵消且零小数 DPI 接缝裂缝），
//!      最后与解耦构造的精确严格凸内孔 `int(E_Q)` 做精确布尔差集（内边直接复用 `q_cubics`，零弦高、零负绕数）。
//! - 最终仅调用**单次** `target.fill_path(&unified)`（`Fill::NonZero`），零离屏图层、零额外裁剪、
//!   半透明绝不双倍变暗、小数 DPI 零接缝裂缝。

use std::collections::BinaryHeap;
use std::ops::Range;

use vello_common::kurbo::{
    BezPath, Cap, CubicBez, Join, ParamCurve, ParamCurveArclen, Point, Rect as KurboRect, Stroke,
    StrokeCtx, StrokeOpts, Vec2, stroke_with,
};
use vello_common::peniko::Fill;

use super::super::shape::CornerRadii;
use super::super::superellipse;
use super::super::{PaintScale, PaintSink, color};
use super::{
    CenterPiece, MAX_BORDER_DASHES, clip_center_pieces_with_phase, cubic_arc_acc,
    monotonic_cubic_interval_1d, pieces_to_path,
};

#[path = "border_dash_geom.rs"]
mod geom;

use geom::{
    ClippedInnerQ, DashEnd, MidSeg, ProbeCand, SubtractedComp, append_cubics_subrange,
    append_cubics_subrange_rev, clip_cubic_local_and_screen, clip_polygon_halfplane,
    collect_active_midline_seeds, cubic_unit_tangent, dist_to_segs, eval_cubic_param,
    eval_scalar_deriv, eval_scalar_param, find_cubics_normal_crossing, locate_on_cubics,
    padded_inner_curve_intrudes_opposite, param_strictly_less, point_in_convex_cw,
    polygon_area2_cw, subtract_eq_from_convex_poly, superellipse_phi_clamped, visible_arclen_range,
};

/// 与 `kurbo::dash` 内部弧长精度（`1e-6`）对齐，保证角段起止弧长相位零漂移。
const DASH_ACCURACY: f64 = 1e-6;
/// 中线三次段自适应展平的最大递归深度。
const MAX_MID_FLATTEN_DEPTH: u8 = 8;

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
/// 返回 `Ok(unified)` 表示可直接单次 `fill_path`；返回 `Err(solid)` 时表示由调用方回退至
/// `fill_ring_duty`（`solid == true` 为全实心 `duty = 1.0`，否则按 `duty` 降级）。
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
    // 预过滤零长中线段并保留原始下标，保证邻段切向查询 `(idx ± 1) % n` 恒命中真实相邻非空段，
    // 且可在内域分区时精确排除位于内孔对侧的 `k ^ 2` 对角与两条远端直边（杜绝跨窄孔反偷本角活跃像素）。
    let mut non_empty: Vec<(usize, CenterPiece, f64, f64)> = Vec::with_capacity(pieces.len());
    let mut acc_s = 0.0_f64;
    for (orig_idx, (&piece, &len)) in pieces.iter().zip(piece_lens.iter()).enumerate() {
        if len > 1e-12 {
            non_empty.push((orig_idx, piece, acc_s, len));
        }
        acc_s += len;
    }

    // 外/内补齐带沿外框/内孔各自外扩 `pad`（约 1.5 物理像素，受内孔半宽及对角净距约束绝不跨孔），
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
            corner_ranges,
            &non_empty,
            k,
            start_s,
            total_len,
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
        CenterPiece::Arc { p0, c1, c2, p1 } => {
            let cb = CubicBez::new(p0, c1, c2, p1);
            cb.arclen(cubic_arc_acc(cb))
        }
    }
}

#[inline]
fn piece_start_point(piece: &CenterPiece) -> Point {
    match *piece {
        CenterPiece::HLine { y, x0, .. } => Point::new(x0, y),
        CenterPiece::VLine { x, y0, .. } => Point::new(x, y0),
        CenterPiece::Arc { p0, .. } => p0.into(),
    }
}

#[inline]
fn piece_end_point(piece: &CenterPiece) -> Point {
    match *piece {
        CenterPiece::HLine { y, x1, .. } => Point::new(x1, y),
        CenterPiece::VLine { x, y1, .. } => Point::new(x, y1),
        CenterPiece::Arc { p1, .. } => p1.into(),
    }
}

#[inline]
fn piece_start_tangent(piece: &CenterPiece) -> Vec2 {
    match *piece {
        CenterPiece::HLine { x0, x1, .. } => Vec2::new(if x1 >= x0 { 1.0 } else { -1.0 }, 0.0),
        CenterPiece::VLine { y0, y1, .. } => Vec2::new(0.0, if y1 >= y0 { 1.0 } else { -1.0 }),
        CenterPiece::Arc { p0, c1, c2, p1 } => {
            cubic_unit_tangent(CubicBez::new(p0, c1, c2, p1), 0.0)
        }
    }
}

#[inline]
fn piece_end_tangent(piece: &CenterPiece) -> Vec2 {
    match *piece {
        CenterPiece::HLine { x0, x1, .. } => Vec2::new(if x1 >= x0 { 1.0 } else { -1.0 }, 0.0),
        CenterPiece::VLine { y0, y1, .. } => Vec2::new(0.0, if y1 >= y0 { 1.0 } else { -1.0 }),
        CenterPiece::Arc { p0, c1, c2, p1 } => {
            cubic_unit_tangent(CubicBez::new(p0, c1, c2, p1), 1.0)
        }
    }
}

fn eval_piece_at_local_s(piece: &CenterPiece, len: f64, local_s: f64) -> (Point, Vec2) {
    let s = local_s.clamp(0.0, len);
    match *piece {
        CenterPiece::HLine { y, x0, x1 } => {
            let dir = if x1 >= x0 { 1.0 } else { -1.0 };
            (Point::new(x0 + dir * s, y), Vec2::new(dir, 0.0))
        }
        CenterPiece::VLine { x, y0, y1 } => {
            let dir = if y1 >= y0 { 1.0 } else { -1.0 };
            (Point::new(x, y0 + dir * s), Vec2::new(0.0, dir))
        }
        CenterPiece::Arc { p0, c1, c2, p1 } => {
            let cb = CubicBez::new(p0, c1, c2, p1);
            let t = if s <= 0.0 {
                0.0
            } else if s >= len {
                1.0
            } else {
                cb.inv_arclen(s, cubic_arc_acc(cb)).clamp(0.0, 1.0)
            };
            (cb.eval(t), cubic_unit_tangent(cb, t))
        }
    }
}

fn flatten_cubic_into_segs(cb: CubicBez, flatness: f64, depth: u8, out: &mut Vec<MidSeg>) {
    if depth < MAX_MID_FLATTEN_DEPTH {
        let d1 = cb.p1.distance(cb.p0.lerp(cb.p3, 1.0 / 3.0));
        let d2 = cb.p2.distance(cb.p0.lerp(cb.p3, 2.0 / 3.0));
        if d1.max(d2) > flatness {
            flatten_cubic_into_segs(cb.subsegment(0.0..0.5), flatness, depth + 1, out);
            flatten_cubic_into_segs(cb.subsegment(0.5..1.0), flatness, depth + 1, out);
            return;
        }
    }
    if cb.p0.distance(cb.p3) > 1e-12 {
        out.push(MidSeg::new(cb.p0, cb.p3));
    }
}

fn flatten_piece_subrange(
    piece: &CenterPiece,
    len: f64,
    la: f64,
    lb: f64,
    flatness: f64,
    out: &mut Vec<MidSeg>,
) {
    if lb <= la + 1e-12 {
        return;
    }
    match *piece {
        CenterPiece::HLine { y, x0, x1 } => {
            let dir = if x1 >= x0 { 1.0 } else { -1.0 };
            let a = Point::new(x0 + dir * la, y);
            let b = Point::new(x0 + dir * lb, y);
            out.push(MidSeg::new(a, b));
        }
        CenterPiece::VLine { x, y0, y1 } => {
            let dir = if y1 >= y0 { 1.0 } else { -1.0 };
            let a = Point::new(x, y0 + dir * la);
            let b = Point::new(x, y0 + dir * lb);
            out.push(MidSeg::new(a, b));
        }
        CenterPiece::Arc { p0, c1, c2, p1 } => {
            let cb = CubicBez::new(p0, c1, c2, p1);
            let acc = cubic_arc_acc(cb);
            let ta = if la <= 1e-12 {
                0.0
            } else {
                cb.inv_arclen(la, acc).clamp(0.0, 1.0)
            };
            let tb = if lb >= len - 1e-12 {
                1.0
            } else {
                cb.inv_arclen(lb, acc).clamp(0.0, 1.0)
            };
            if tb > ta + 1e-12 {
                let sub = if ta > 1e-12 || tb < 1.0 - 1e-12 {
                    cb.subsegment(ta..tb)
                } else {
                    cb
                };
                flatten_cubic_into_segs(sub, flatness, 0, out);
            }
        }
    }
}

struct VisibleMidlinePartition {
    active_segs: Vec<MidSeg>,
    gap_segs: Vec<MidSeg>,
    dash_ends: Vec<DashEnd>,
}

/// 判定原始 `pieces` 下标是否属于角 `k` 经内孔 `E_Q` 隔开的对侧三段（对角 `k ^ 2` 及其两侧远直边）：
/// 对侧段与本角内域 `D_k = B_k \ int(E_Q)` 被内孔严格隔断，绝不应跨孔抢占本角活跃环带的 Voronoi 归属。
#[inline]
fn is_opposite_side_piece(orig_idx: usize, corner_ranges: &[Range<usize>; 4], k: usize) -> bool {
    match k {
        0 => orig_idx >= corner_ranges[1].end && orig_idx < corner_ranges[3].start,
        1 => orig_idx >= corner_ranges[2].end && orig_idx < corner_ranges[0].start,
        2 => orig_idx >= corner_ranges[3].end || orig_idx < corner_ranges[1].start,
        _ => orig_idx < corner_ranges[2].start,
    }
}

/// 将完整闭合中心线 `non_empty` 中与角 `k` 同侧连通的 5 段（本角、两邻直边、两邻角）裁至 `vis_search`，
/// 按与 `Part A` 严格同源的全局弧长相位切分为活跃段 `active_segs`、间隙段 `gap_segs` 与端面 `dash_ends`。
#[allow(clippy::too_many_arguments)]
fn extract_visible_midline_partition(
    non_empty: &[(usize, CenterPiece, f64, f64)],
    corner_ranges: &[Range<usize>; 4],
    k: usize,
    total_len: f64,
    vis_search: KurboRect,
    w: f64,
    dash_on: f64,
    dash_period: f64,
    max_total_len: f64,
    is_huge: bool,
) -> VisibleMidlinePartition {
    let mut part = VisibleMidlinePartition {
        active_segs: Vec::new(),
        gap_segs: Vec::new(),
        dash_ends: Vec::new(),
    };
    let n = non_empty.len();
    if n == 0 {
        return part;
    }

    // 与 `kurbo::dash` / `clip_center_pieces_with_phase` 的闭合首尾融合规则逐比特对齐：
    // 当 `total_len % dash_period` 落入 `(phase_tol, dash_on + phase_tol]` 时，
    // 末段活跃虚线跨过 `s = total_len == 0` 无缝并入首段活跃虚线，此处不存在 `Cap::Butt` 端面，
    // 且当余量落入 `(dash_on, dash_on + phase_tol]` 时同步忽略末尾极短尾隙与末段 `cyc_mid` 端面。
    let dash_off = (dash_period - dash_on).max(0.0);
    let phase_tol = (dash_period * 1e-6)
        .max(total_len * 1e-12)
        .max(1e-9)
        .min(0.25 * dash_off.max(1e-9));
    let rem = total_len.rem_euclid(dash_period);
    let closed_seam_merged = rem > phase_tol && rem <= dash_on + phase_tol;
    let flatness = (w * 0.005).clamp(1e-4, 0.05);
    let eps = (total_len * 1e-12).max(1e-9);
    let mut vis_total_len = 0.0_f64;

    for (idx, &(orig_idx, piece, s0, len)) in non_empty.iter().enumerate() {
        if is_opposite_side_piece(orig_idx, corner_ranges, k) {
            continue;
        }
        let clip_range = match piece {
            CenterPiece::HLine { y, x0, x1 } => {
                if y < vis_search.y0 || y > vis_search.y1 {
                    None
                } else {
                    let lo_x = x0.min(x1).max(vis_search.x0);
                    let hi_x = x0.max(x1).min(vis_search.x1);
                    if hi_x <= lo_x + 1e-12 {
                        None
                    } else if x1 >= x0 {
                        Some(((lo_x - x0).clamp(0.0, len), (hi_x - x0).clamp(0.0, len)))
                    } else {
                        Some(((x0 - hi_x).clamp(0.0, len), (x0 - lo_x).clamp(0.0, len)))
                    }
                }
            }
            CenterPiece::VLine { x, y0, y1 } => {
                if x < vis_search.x0 || x > vis_search.x1 {
                    None
                } else {
                    let lo_y = y0.min(y1).max(vis_search.y0);
                    let hi_y = y0.max(y1).min(vis_search.y1);
                    if hi_y <= lo_y + 1e-12 {
                        None
                    } else if y1 >= y0 {
                        Some(((lo_y - y0).clamp(0.0, len), (hi_y - y0).clamp(0.0, len)))
                    } else {
                        Some(((y0 - hi_y).clamp(0.0, len), (y0 - lo_y).clamp(0.0, len)))
                    }
                }
            }
            CenterPiece::Arc { p0, c1, c2, p1 } => {
                let cb = CubicBez::new(p0, c1, c2, p1);
                let tx = monotonic_cubic_interval_1d(
                    cb.p0.x,
                    cb.p1.x,
                    cb.p2.x,
                    cb.p3.x,
                    vis_search.x0,
                    vis_search.x1,
                );
                let ty = monotonic_cubic_interval_1d(
                    cb.p0.y,
                    cb.p1.y,
                    cb.p2.y,
                    cb.p3.y,
                    vis_search.y0,
                    vis_search.y1,
                );
                if let (Some((tx0, tx1)), Some((ty0, ty1))) = (tx, ty) {
                    let ta = tx0.max(ty0);
                    let tb = tx1.min(ty1);
                    if tb > ta + 1e-12 {
                        let acc = cubic_arc_acc(cb);
                        let la = if ta > 1e-12 {
                            cb.subsegment(0.0..ta).arclen(acc)
                        } else {
                            0.0
                        };
                        let lb = if tb < 1.0 - 1e-12 {
                            la + cb.subsegment(ta..tb).arclen(acc)
                        } else {
                            len
                        };
                        Some((la.clamp(0.0, len), lb.clamp(0.0, len)))
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
        };

        let Some((la, lb)) = clip_range else {
            continue;
        };
        if lb <= la + 1e-12 {
            continue;
        }
        vis_total_len += lb - la;
        if is_huge && vis_total_len > max_total_len + 32.0 * w {
            return VisibleMidlinePartition {
                active_segs: Vec::new(),
                gap_segs: Vec::new(),
                dash_ends: Vec::new(),
            };
        }

        let ga = s0 + la;
        let gb = s0 + lb;
        let cyc_lo = ((ga - eps) / dash_period).floor().max(0.0) as i64;
        let cyc_hi = ((gb + eps) / dash_period).floor().max(0.0) as i64;
        for cyc in cyc_lo..=cyc_hi {
            let cyc_start = (cyc as f64) * dash_period;
            let cyc_mid = cyc_start + dash_on;
            let cyc_end = cyc_start + dash_period;

            let act_a = ga.max(cyc_start);
            let act_b = gb.min(cyc_mid);
            if act_b > act_a + 1e-12 {
                flatten_piece_subrange(
                    &piece,
                    len,
                    (act_a - s0).clamp(0.0, len),
                    (act_b - s0).clamp(0.0, len),
                    flatness,
                    &mut part.active_segs,
                );
            }

            let gap_a = ga.max(cyc_mid);
            let gap_b = gb.min(cyc_end);
            let is_merged_tail_gap = closed_seam_merged && cyc_mid >= total_len - phase_tol - eps;
            if gap_b > gap_a + 1e-12 && !is_merged_tail_gap {
                flatten_piece_subrange(
                    &piece,
                    len,
                    (gap_a - s0).clamp(0.0, len),
                    (gap_b - s0).clamp(0.0, len),
                    flatness,
                    &mut part.gap_segs,
                );
            }

            // 活跃段起点（间隙 -> 活跃）：在 `C⁰` 邻段折点处取前驱间隙段的出射切向，
            // 使极限半平面 `lim_{ε→0+} H(a, g(ε))` 严格切掉间隙侧。
            if cyc_start >= ga - eps
                && cyc_start <= gb + eps
                && !(closed_seam_merged
                    && (cyc_start.abs() <= eps || (cyc_start - total_len).abs() <= eps))
            {
                let loc = (cyc_start - s0).clamp(0.0, len);
                let (pt, into_active) = if loc <= 1e-8 {
                    let prev_piece = &non_empty[(idx + n - 1) % n].1;
                    (piece_start_point(&piece), piece_end_tangent(prev_piece))
                } else {
                    eval_piece_at_local_s(&piece, len, loc)
                };
                part.dash_ends.push(DashEnd { pt, into_active });
            }

            // 活跃段终点（活跃 -> 间隙）：在 `C⁰` 邻段折点处取后继间隙段的反向入射切向。
            if cyc_mid >= ga - eps
                && cyc_mid <= gb + eps
                && cyc_mid < total_len - eps
                && !is_merged_tail_gap
            {
                let loc = (cyc_mid - s0).clamp(0.0, len);
                let (pt, into_active) = if loc >= len - 1e-8 {
                    let next_piece = &non_empty[(idx + 1) % n].1;
                    (piece_end_point(&piece), -piece_start_tangent(next_piece))
                } else {
                    let (p, t) = eval_piece_at_local_s(&piece, len, loc);
                    (p, -t)
                };
                part.dash_ends.push(DashEnd { pt, into_active });
            }
        }
    }

    part
}

/// 判定点 `p` 是否落在角 `k` 外轮廓超椭圆（`p <= 1024.0` 同源）之内，过滤外侧空白以压低大盒单元数。
fn in_outer_corner(outer_rect: KurboRect, outer_clamped: CornerRadii, k: usize, p: Point) -> bool {
    let (lx, ly) = to_local_corner(outer_rect, k, p);
    if lx < -1e-6 || ly < -1e-6 {
        return false;
    }
    let (rx, ry) = corner_pair(outer_clamped, k);
    if rx <= 1e-9 || ry <= 1e-9 || lx >= rx || ly >= ry {
        return true;
    }
    let shape = outer_clamped.shapes.to_array()[k];
    ly >= ry * superellipse_phi_clamped(lx / rx, shape) - 1e-6
}

/// 在给定初始凸多边形 `init_poly` 上执行相对间隙集 `gap_segs` 的切割平面裁剪与保守内缩认证：
/// 由 Bauer 最大值原理，凸多边形上 `Φ_a(p) = ||p - a||² - dist(p, G)²` 在顶点取最大值，
/// 迭代至全部顶点满足 `||v - a|| - dist(v, G) <= tol`（触顶时执行保守内缩认证）即严格保证零跨缝渗色。
fn clip_convex_against_gaps(
    mut poly: Vec<Point>,
    a: Point,
    gap_segs: &[MidSeg],
    tol: f64,
    max_total_cuts: usize,
    strict_verify: bool,
) -> Vec<Point> {
    if poly.len() < 3 {
        return Vec::new();
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut max_d2 = 0.0_f64;
    for &v in &poly {
        min_x = min_x.min(v.x);
        min_y = min_y.min(v.y);
        max_x = max_x.max(v.x);
        max_y = max_y.max(v.y);
        max_d2 = max_d2.max((v - a).hypot2());
    }
    // 任意顶点 `v ∈ poly` 仅可能被距 `v` 小于 `||v - a|| <= max_d` 的间隙段裁切，
    // 按 `poly` 包围盒外扩 `max_d` 过滤严格精确、零漏裁。
    let reach = max_d2.sqrt() + tol + 1e-6;
    let local_gaps: Vec<MidSeg> = gap_segs
        .iter()
        .copied()
        .filter(|s| {
            s.max_x >= min_x - reach
                && s.min_x <= max_x + reach
                && s.max_y >= min_y - reach
                && s.min_y <= max_y + reach
        })
        .collect();
    if !local_gaps.is_empty() {
        let mut total_cuts = 0usize;
        let mut viol: Vec<(f64, Point)> = Vec::with_capacity(32);
        let mut cuts: Vec<Point> = Vec::with_capacity(16);
        for _ in 0..24 {
            viol.clear();
            for &v in &poly {
                let (dg, g) = dist_to_segs(v, &local_gaps);
                let ex = v.distance(a) - dg;
                if ex > tol {
                    viol.push((ex, g));
                }
            }
            if viol.is_empty() {
                break;
            }
            // 每轮按超量降序优先裁切最大违约顶点，避免细碎顶点抢占切面配额。
            viol.sort_by(|x, y| y.0.total_cmp(&x.0));
            cuts.clear();
            for &(_, g) in &viol {
                if cuts.len() >= 16 {
                    break;
                }
                if cuts.iter().all(|&pg| pg.distance(g) > 1e-6) {
                    cuts.push(g);
                }
            }
            for &g in &cuts {
                if total_cuts >= max_total_cuts {
                    break;
                }
                let diff = a - g;
                let len = diff.hypot();
                if len <= 1e-12 {
                    return Vec::new();
                }
                let n = diff / len;
                let mid = a.midpoint(g);
                poly = clip_polygon_halfplane(&poly, |p| (p - mid).dot(n));
                total_cuts += 1;
                if poly.len() < 3 {
                    return Vec::new();
                }
            }
            if total_cuts >= max_total_cuts {
                break;
            }
        }
        // 若触及上限仍有残余超量，对残余超量顶点执行保守内缩认证，杜绝任何跨缝渗色。
        for _ in 0..8 {
            let mut rem: Vec<(Point, f64)> = Vec::new();
            for &v in &poly {
                let (dg, g) = dist_to_segs(v, &local_gaps);
                let ex = v.distance(a) - dg;
                if ex > tol {
                    if let Some(entry) = rem.iter_mut().find(|(pg, _)| pg.distance(g) <= 1e-6) {
                        entry.1 = entry.1.max(ex);
                    } else {
                        rem.push((g, ex));
                    }
                }
            }
            if rem.is_empty() {
                break;
            }
            for (g, ex) in rem {
                let diff = a - g;
                let len = diff.hypot();
                if len <= 1e-12 {
                    return Vec::new();
                }
                let n = diff / len;
                let safe_pt = a.midpoint(g) + n * ex;
                poly = clip_polygon_halfplane(&poly, |p| (p - safe_pt).dot(n));
                if poly.len() < 3 {
                    return Vec::new();
                }
            }
        }
        if strict_verify
            && poly
                .iter()
                .any(|&v| v.distance(a) - dist_to_segs(v, &local_gaps).0 > tol)
        {
            return Vec::new();
        }
    }
    if polygon_area2_cw(&poly) <= 1e-9 {
        Vec::new()
    } else {
        poly
    }
}

/// 构造种子发现阶段的单种子受界凸切割平面 Voronoi 单元 `Ω(a, G) ⊆ b_k_vis`。
fn build_voronoi_cell(
    b_k_vis: KurboRect,
    a: Point,
    butt_dir: Option<Vec2>,
    gap_segs: &[MidSeg],
    r_clip: f64,
    tol: f64,
) -> Vec<Point> {
    let x0 = b_k_vis.x0.max(a.x - r_clip);
    let y0 = b_k_vis.y0.max(a.y - r_clip);
    let x1 = b_k_vis.x1.min(a.x + r_clip);
    let y1 = b_k_vis.y1.min(a.y + r_clip);
    if x1 <= x0 + 1e-9 || y1 <= y0 + 1e-9 {
        return Vec::new();
    }
    let mut poly = vec![
        Point::new(x0, y0),
        Point::new(x1, y0),
        Point::new(x1, y1),
        Point::new(x0, y1),
    ];
    if let Some(dir) = butt_dir {
        poly = clip_polygon_halfplane(&poly, |p| (p - a).dot(dir));
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    clip_convex_against_gaps(poly, a, gap_segs, tol, 96, false)
}

/// 由已闭合的活跃种子集 `seeds` 构造两两内部严格不交的规范 Voronoi 剖分单元 `V_i ∩ Ω(a_i, G)`：
/// 任意两种子 `(i < j)` 共用逐比特一致的中垂线半平面，保证：
/// 1. 合并区域与 `⋃_i Ω(a_i, G)` 严格一致，共享内边反序抵消、小数 DPI 零接缝裂缝；
/// 2. 任意活跃像素总绕数恒为 `+1`（绝不出现 `w >= 2` 叠层破坏解析面积抗锯齿）。
fn build_disjoint_voronoi_cell(
    b_k_vis: KurboRect,
    seeds: &[(Point, Option<Vec2>)],
    idx: usize,
    gap_segs: &[MidSeg],
    r_clip: f64,
    tol: f64,
) -> Vec<Point> {
    let (a_i, butt_dir) = seeds[idx];
    let x0 = b_k_vis.x0.max(a_i.x - r_clip);
    let y0 = b_k_vis.y0.max(a_i.y - r_clip);
    let x1 = b_k_vis.x1.min(a_i.x + r_clip);
    let y1 = b_k_vis.y1.min(a_i.y + r_clip);
    if x1 <= x0 + 1e-9 || y1 <= y0 + 1e-9 {
        return Vec::new();
    }
    let mut poly = vec![
        Point::new(x0, y0),
        Point::new(x1, y0),
        Point::new(x1, y1),
        Point::new(x0, y1),
    ];
    if let Some(dir) = butt_dir {
        poly = clip_polygon_halfplane(&poly, |p| (p - a_i).dot(dir));
        if poly.len() < 3 {
            return Vec::new();
        }
    }

    let mut max_r2 = poly
        .iter()
        .map(|&v| (v - a_i).hypot2())
        .fold(0.0_f64, f64::max);
    let init_r2_bound = 4.0 * max_r2 + 1e-9;
    let mut neighbors: Vec<(f64, usize)> = seeds
        .iter()
        .enumerate()
        .filter_map(|(j, &(a_j, _))| {
            if j == idx {
                return None;
            }
            let d2 = (a_j - a_i).hypot2();
            (d2 <= init_r2_bound).then_some((d2, j))
        })
        .collect();
    neighbors.sort_by(|x, y| x.0.total_cmp(&y.0));

    for (dist2, j) in neighbors {
        // 若 `||a_j - a_i|| > 2 * max_{v ∈ poly} ||v - a_i||`，由三角不等式该中垂线绝不裁切 `poly`。
        if dist2 > 4.0 * max_r2 + 1e-9 {
            break;
        }
        let a_j = seeds[j].0;
        let (lo, hi, sign) = if idx < j {
            (a_i, a_j, -1.0_f64)
        } else {
            (a_j, a_i, 1.0_f64)
        };
        let diff = hi - lo;
        let dlen = diff.hypot();
        if dlen <= 1e-12 {
            continue;
        }
        let n = diff / dlen;
        let mid = lo.midpoint(hi);
        if poly.iter().all(|&v| sign * (v - mid).dot(n) >= -1e-12) {
            continue;
        }
        poly = clip_polygon_halfplane(&poly, |p| sign * (p - mid).dot(n));
        if poly.len() < 3 {
            return Vec::new();
        }
        max_r2 = poly
            .iter()
            .map(|&v| (v - a_i).hypot2())
            .fold(0.0_f64, f64::max);
    }

    clip_convex_against_gaps(poly, a_i, gap_segs, tol, 256, true)
}

fn emit_subtracted_comp(
    unified: &mut BezPath,
    comp: &SubtractedComp,
    q_cubics: Option<&[CubicBez]>,
) {
    match comp {
        SubtractedComp::Poly(poly) => {
            if poly.len() >= 3 {
                unified.move_to(poly[0]);
                for &pt in &poly[1..] {
                    unified.line_to(pt);
                }
                unified.close_path();
            }
        }
        SubtractedComp::Curved { chain, pa, pb } => {
            if let Some(qc) = q_cubics
                && chain.len() >= 2
            {
                unified.move_to(chain[0]);
                for &pt in &chain[1..] {
                    unified.line_to(pt);
                }
                append_cubics_subrange_rev(unified, qc, *pa, *pb);
                unified.close_path();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_corner_inner_voronoi_cells(
    unified: &mut BezPath,
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    inner_corners: CornerRadii,
    corner_ranges: &[Range<usize>; 4],
    non_empty: &[(usize, CenterPiece, f64, f64)],
    k: usize,
    total_len: f64,
    hole_w: f64,
    hole_h: f64,
    i_x0: f64,
    i_y0: f64,
    x_dom: f64,
    y_dom: f64,
    w: f64,
    pad: f64,
    dash_on: f64,
    dash_period: f64,
    max_total_len: f64,
    is_huge: bool,
    visible_local_clip: Option<KurboRect>,
) {
    if x_dom <= w + 1e-9 || y_dom <= w + 1e-9 {
        return;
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
        return;
    }

    let p_a = to_screen_corner(outer_rect, k, w, w);
    let p_b = to_screen_corner(outer_rect, k, x_dom, y_dom);
    let b_k = KurboRect::new(
        p_a.x.min(p_b.x),
        p_a.y.min(p_b.y),
        p_a.x.max(p_b.x),
        p_a.y.max(p_b.y),
    );
    let pad_max = pad_x.max(pad_y);
    let vis_q = visible_local_clip.map(|r| r.inflate(4.0 * w + pad_max, 4.0 * w + pad_max));
    let b_k_vis = match vis_q {
        Some(v) => b_k.intersect(v),
        None => b_k,
    };
    if b_k_vis.width() <= 1e-9 || b_k_vis.height() <= 1e-9 {
        return;
    }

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
        return;
    }

    let mut q_cubics = Vec::with_capacity(raw_q.len());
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
        if sub.p0.distance(sub.p3) > 1e-9 {
            q_cubics.push(sub);
        }
    }
    let q_opt = if q_cubics.is_empty() {
        let full_q = ClippedInnerQ::new(outer_rect, k, raw_q);
        if full_q.contains_hole_interior(outer_rect, k, b_k_vis.center()) {
            return;
        }
        None
    } else {
        Some(ClippedInnerQ::new(outer_rect, k, q_cubics))
    };

    let vis_search = b_k_vis.inflate(4.0 * w + pad_max, 4.0 * w + pad_max);
    let part = extract_visible_midline_partition(
        non_empty,
        corner_ranges,
        k,
        total_len,
        vis_search,
        w,
        dash_on,
        dash_period,
        max_total_len,
        is_huge,
    );
    if part.active_segs.is_empty() {
        return;
    }

    let r_clip = (6.0 * w + pad_max).max(dash_period);
    let cell_tol = (w * 2e-5).clamp(1e-4, 1e-3);
    let nudge = (w * 1e-3).clamp(1e-4, 0.05);
    let mut seeds: Vec<(Point, Option<Vec2>)> = Vec::new();
    let mut cells: Vec<Vec<Point>> = Vec::new();
    let mut frontier: BinaryHeap<ProbeCand> = BinaryHeap::new();

    let in_eq = |pt: Point| -> bool {
        q_opt
            .as_ref()
            .is_some_and(|q| q.contains_hole_interior(outer_rect, k, pt))
    };
    let enqueue_comp_probes =
        |comp: &SubtractedComp, cells: &[Vec<Point>], frontier: &mut BinaryHeap<ProbeCand>| {
            let mut consider = |q_pt: Point| {
                if q_pt.x < b_k_vis.x0
                    || q_pt.x > b_k_vis.x1
                    || q_pt.y < b_k_vis.y0
                    || q_pt.y > b_k_vis.y1
                {
                    return;
                }
                if !in_outer_corner(outer_rect, outer_clamped, k, q_pt) || in_eq(q_pt) {
                    return;
                }
                if cells.iter().any(|c| point_in_convex_cw(q_pt, c)) {
                    return;
                }
                let (da, a_pt) = dist_to_segs(q_pt, &part.active_segs);
                let (dg, _) = dist_to_segs(q_pt, &part.gap_segs);
                let margin = dg - da;
                if margin > 1e-6 {
                    frontier.push(ProbeCand {
                        margin,
                        probe: q_pt,
                        active_pt: a_pt,
                    });
                }
            };
            let mut probe_edge = |p0: Point, p1: Point| {
                let e = p1 - p0;
                let elen = e.hypot();
                if elen <= 1e-9 {
                    return;
                }
                let out_n = Vec2::new(e.y, -e.x) / elen;
                for &frac in &[0.02_f64, 0.1, 0.25, 0.5, 0.75, 0.9, 0.98] {
                    consider(p0.lerp(p1, frac) + out_n * nudge);
                }
            };
            match comp {
                SubtractedComp::Poly(poly) => {
                    let m = poly.len();
                    for i in 0..m {
                        probe_edge(poly[i], poly[(i + 1) % m]);
                    }
                }
                SubtractedComp::Curved { chain, pa, pb } => {
                    for win in chain.windows(2) {
                        probe_edge(win[0], win[1]);
                    }
                    // 沿内弧 `q_cubics` 越过 `[pa, pb]` 端点探查紧贴 `Q` 的相邻活跃楔形（其最宽处恒落于 `Q` 边界）。
                    if let Some(ref q) = q_opt {
                        let qn = q.cubics.len() as f64;
                        let ua = (pa.0 as f64) + pa.1;
                        let ub = (pb.0 as f64) + pb.1;
                        for &(u_edge, dir) in &[(ua, -1.0_f64), (ub, 1.0_f64)] {
                            let d_len = eval_scalar_deriv(&q.cubics, u_edge).hypot().max(1e-6);
                            let du = (nudge / d_len).clamp(1e-5, 0.25);
                            let u_p = (u_edge + dir * du).clamp(1e-5, (qn - 1e-5).max(1e-5));
                            let pt = eval_scalar_param(&q.cubics, u_p);
                            let d = eval_scalar_deriv(&q.cubics, u_p);
                            let dl = d.hypot();
                            let out_pt = if dl > 1e-12 {
                                pt + Vec2::new(d.y, -d.x) * (nudge * 0.05 / dl)
                            } else {
                                pt
                            };
                            consider(out_pt);
                        }
                    }
                }
            }
        };
    let try_add_cell = |a: Point,
                        butt_dir: Option<Vec2>,
                        seeds: &mut Vec<(Point, Option<Vec2>)>,
                        cells: &mut Vec<Vec<Point>>,
                        frontier: &mut BinaryHeap<ProbeCand>| {
        if seeds.iter().any(|&(s, _)| s.distance(a) <= 1e-4) {
            return;
        }
        let cell = build_voronoi_cell(b_k_vis, a, butt_dir, &part.gap_segs, r_clip, cell_tol);
        if cell.is_empty() {
            return;
        }
        if cells
            .iter()
            .any(|ec| cell.iter().all(|&v| point_in_convex_cw(v, ec)))
        {
            return;
        }
        let comps = match q_opt.as_ref() {
            Some(q) => subtract_eq_from_convex_poly(&cell, outer_rect, k, q),
            None => vec![SubtractedComp::Poly(cell.clone())],
        };
        if comps.is_empty() {
            return;
        }
        seeds.push((a, butt_dir));
        cells.push(cell);
        for comp in &comps {
            enqueue_comp_probes(comp, cells, frontier);
        }
    };

    // Pass 1：可见虚线端面种子（附精确 `Cap::Butt` 半平面）。
    for de in &part.dash_ends {
        try_add_cell(
            de.pt,
            Some(de.into_active),
            &mut seeds,
            &mut cells,
            &mut frontier,
        );
    }

    // Pass 2a：沿邻近 `b_k_vis` 且处于内孔外侧的活跃中线段按等弧长直接铺设种子，确保宽幅活跃虚线无须依赖 BFS 可达。
    let active_seeds = collect_active_midline_seeds(
        &part.active_segs,
        b_k_vis.inflate(1.5 * w, 1.5 * w),
        (0.25 * w).max(1.0),
        256,
    );
    for a_pt in active_seeds {
        if !in_eq(a_pt) {
            try_add_cell(a_pt, None, &mut seeds, &mut cells, &mut frontier);
        }
    }

    // Pass 2b：域盒四角、`q_cubics` 采样与四壁采样种子。
    let mut probes = Vec::with_capacity(68);
    probes.push(Point::new(b_k_vis.x0, b_k_vis.y0));
    probes.push(Point::new(b_k_vis.x1, b_k_vis.y0));
    probes.push(Point::new(b_k_vis.x1, b_k_vis.y1));
    probes.push(Point::new(b_k_vis.x0, b_k_vis.y1));
    if let Some(ref q) = q_opt {
        let qn = q.cubics.len() as f64;
        for i in 0..=32 {
            probes.push(eval_scalar_param(&q.cubics, qn * (i as f64) / 32.0));
        }
    }
    for i in 1..=7 {
        let f = (i as f64) / 8.0;
        let x = b_k_vis.x0 + f * b_k_vis.width();
        let y = b_k_vis.y0 + f * b_k_vis.height();
        probes.push(Point::new(x, b_k_vis.y0));
        probes.push(Point::new(x, b_k_vis.y1));
        probes.push(Point::new(b_k_vis.x0, y));
        probes.push(Point::new(b_k_vis.x1, y));
    }
    for pt in probes {
        if !in_outer_corner(outer_rect, outer_clamped, k, pt) || in_eq(pt) {
            continue;
        }
        if cells.iter().any(|c| point_in_convex_cw(pt, c)) {
            continue;
        }
        let (da, a_pt) = dist_to_segs(pt, &part.active_segs);
        let (dg, _) = dist_to_segs(pt, &part.gap_segs);
        if da < dg - 1e-7 {
            try_add_cell(a_pt, None, &mut seeds, &mut cells, &mut frontier);
        }
    }

    // Pass 3：按 `dg - da` 余量降序优先闭合全部未覆盖活跃前沿，杜绝亚像素扇贝抢占配额。
    let cap_f = seeds.len() + (4 * part.dash_ends.len() + 64).clamp(128, 384);
    while let Some(cand) = frontier.pop() {
        if cells.len() >= cap_f {
            break;
        }
        if cells.iter().any(|c| point_in_convex_cw(cand.probe, c)) {
            continue;
        }
        try_add_cell(cand.active_pt, None, &mut seeds, &mut cells, &mut frontier);
    }

    // 阶段 2：基于闭合种子集构造两两内部严格不交的规范 Voronoi 剖分，再执行精确 `E_Q` 差集并输出。
    let q_slice = q_opt.as_ref().map(|q| q.cubics.as_slice());
    for i in 0..seeds.len() {
        let cell =
            build_disjoint_voronoi_cell(b_k_vis, &seeds, i, &part.gap_segs, r_clip, cell_tol);
        if cell.is_empty() {
            continue;
        }
        let comps = match q_opt.as_ref() {
            Some(q) => subtract_eq_from_convex_poly(&cell, outer_rect, k, q),
            None => vec![SubtractedComp::Poly(cell)],
        };
        for comp in &comps {
            emit_subtracted_comp(unified, comp, q_slice);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_corner_superellipse_supplements(
    unified: &mut BezPath,
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_corners: CornerRadii,
    inner_corners: CornerRadii,
    corner_pieces: &[CenterPiece],
    corner_ranges: &[Range<usize>; 4],
    non_empty: &[(usize, CenterPiece, f64, f64)],
    k: usize,
    start_s: f64,
    total_len: f64,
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
    let (i_x0, i_y0, x_dom, y_dom) = if has_inner {
        let in_x = i_rx.clamp(0.0, hole_w);
        let in_y = i_ry.clamp(0.0, hole_h);
        (in_x, in_y, w + in_x, w + in_y)
    } else {
        (0.0, 0.0, 0.0, 0.0)
    };

    let vis_outer = visible_local_clip.map(|r| r.inflate(8.0 * w + pad, 8.0 * w + pad));
    if let Some(vis) = vis_outer {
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
            total_k += cb.arclen(cubic_arc_acc(cb));
            mid_cubics.push(cb);
            mid_cum.push(total_k);
        }
    }
    if mid_cubics.is_empty() || !total_k.is_finite() || total_k <= 1e-12 {
        return;
    }

    // 1. 外弧带 `O* -> M`（仅需 `[0, total_k]` 上可见活跃区间）。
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
    if !outer_star.is_empty() {
        let outer_range = if let Some(vis) = vis_outer {
            visible_arclen_range(&mid_cubics, &mid_cum, vis).filter(|&(lo, hi)| {
                !((is_huge || total_k > max_total_len) && hi - lo > max_total_len + 32.0 * w)
            })
        } else {
            Some((0.0, total_k))
        };
        if let Some((v_a, v_b)) = outer_range {
            let mid_seg_eps = (total_k * 1e-9).max(1e-9);
            if v_b > v_a + mid_seg_eps {
                let mut base = ((start_s + v_a) / dash_period).floor() * dash_period;
                while base < start_s + v_b {
                    let oa = (base - start_s).max(v_a);
                    let ob = (base + dash_on - start_s).min(v_b);
                    if ob > oa + mid_seg_eps {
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
                    base += dash_period;
                }
            }
        }
    }

    // 2. 内域切割平面 Voronoi 单元差集 `Ω(a_i, G) \ int(E_Q)`。
    if has_inner {
        append_corner_inner_voronoi_cells(
            unified,
            outer_rect,
            outer_clamped,
            inner_corners,
            corner_ranges,
            non_empty,
            k,
            total_len,
            hole_w,
            hole_h,
            i_x0,
            i_y0,
            x_dom,
            y_dom,
            w,
            pad,
            dash_on,
            dash_period,
            max_total_len,
            is_huge,
            visible_local_clip,
        );
    }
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
    let (theta_a, m_a, t_a) = locate_on_cubics(mid_cubics, mid_cum, s_a, false);
    let (theta_b, m_b, t_b) = locate_on_cubics(mid_cubics, mid_cum, s_b, true);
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
}
