//! Tier-1B 通用混合/凹角/越界虚线环精确切片（零 `ring_clip`、零 `pad`、零 CDT、零 PDE）。
//!
//! 扫描带布尔环带与三角剖分位于 `border_dash_universal_slab.rs`；本文件负责直边 OFF 中点快速切出、
//! 游离中线边界重路由、约化可见图测地场、1-不规则红绿细化与规范共享边轮廓缝合。

#[path = "border_dash_universal_slab.rs"]
mod slab;

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use vello_common::kurbo::{
    BezPath, CubicBez, ParamCurveArclen, PathEl, Point as KurboPoint, Rect as KurboRect,
};
use vello_common::peniko::Fill;

use super::super::shape::CornerRadii;
use super::super::sink::PaintSink;
use super::super::{PaintScale, color};
use super::{
    CenterPiece, MAX_BORDER_DASHES, build_uniform_centerline_pieces, clip_center_pieces_with_phase,
    cubic_arc_acc,
};
use slab::{
    INF_DIST, MAX_TIER1B_TRIS, MidSeg, Pt2, ReflexNode, SlabBuildResult, SlabRing,
    corner_radii_pair, cross2, flatten_cubic, flatten_rounded_rect_poly, stitch_half_edge_loops,
};

const MAX_REFINE_PASSES: usize = 6;
const SENTINEL_PHI: f64 = 1e6;

/// 约化可见图上的凹点公切线判定：射线 `u -> target` 须局部擦过/进入 $R$ 且形成有效最短路转折。
#[inline]
fn reflex_tangent_ok(node: ReflexNode, target: Pt2) -> bool {
    let c_prev = cross2(node.prev, node.p, target);
    let c_next = cross2(node.p, node.next, target);
    // 任一邻边方向呈现转向切换（非严格双侧指向孔内），即容许作为公切线候选。
    c_prev >= -1e-7 || c_next >= -1e-7
}

#[derive(Clone, Copy)]
struct DijkState {
    dist: f64,
    idx: usize,
}

impl PartialEq for DijkState {
    fn eq(&self, other: &Self) -> bool {
        self.dist.to_bits() == other.dist.to_bits() && self.idx == other.idx
    }
}
impl Eq for DijkState {}
impl PartialOrd for DijkState {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for DijkState {
    fn cmp(&self, other: &Self) -> Ordering {
        other.dist.total_cmp(&self.dist)
    }
}

/// 约化可见图测地场 $\Phi(p) = d_R(p, \gamma_{\mathrm{OFF}}) - d_R(p, \gamma_{\mathrm{ON}})$。
struct GeoOracle<'a> {
    ring: &'a SlabRing,
    reflex: Vec<ReflexNode>,
    on_segs: Vec<MidSeg>,
    off_segs: Vec<MidSeg>,
}

impl<'a> GeoOracle<'a> {
    fn build(ring: &'a SlabRing, on_segs: Vec<MidSeg>, off_segs: Vec<MidSeg>) -> Self {
        let mut reflex = ring.reflex_nodes.clone();
        let n = reflex.len();

        // 1. 构建稀疏公切线可见图邻接表。
        let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
        for i in 0..n {
            for j in (i + 1)..n {
                if !reflex_tangent_ok(reflex[i], reflex[j].p)
                    || !reflex_tangent_ok(reflex[j], reflex[i].p)
                {
                    continue;
                }
                if ring.vis(reflex[i].p, reflex[j].p) {
                    let d = reflex[i].p.dist(reflex[j].p);
                    adj[i].push((j, d));
                    adj[j].push((i, d));
                }
            }
        }

        // 2. 为每个凹顶点计算到 ON/OFF 中线的直接可见距离。
        for node in &mut reflex {
            node.dist_on = direct_vis_dist(ring, node.p, &on_segs, INF_DIST);
            node.dist_off = direct_vis_dist(ring, node.p, &off_segs, INF_DIST);
        }

        // 3. 分别对 ON 与 OFF 跑多源 Dijkstra 传播测地距离。
        let run_dijkstra = |dists: &mut [f64]| {
            let mut heap = BinaryHeap::with_capacity(n);
            for (i, &d) in dists.iter().enumerate() {
                if d < INF_DIST * 0.5 {
                    heap.push(DijkState { dist: d, idx: i });
                }
            }
            while let Some(st) = heap.pop() {
                if st.dist > dists[st.idx] + 1e-12 {
                    continue;
                }
                for &(nb, w_e) in &adj[st.idx] {
                    let next_d = st.dist + w_e;
                    if next_d < dists[nb] - 1e-12 {
                        dists[nb] = next_d;
                        heap.push(DijkState {
                            dist: next_d,
                            idx: nb,
                        });
                    }
                }
            }
        };

        let mut d_on: Vec<f64> = reflex.iter().map(|r| r.dist_on).collect();
        let mut d_off: Vec<f64> = reflex.iter().map(|r| r.dist_off).collect();
        run_dijkstra(&mut d_on);
        run_dijkstra(&mut d_off);
        for i in 0..n {
            reflex[i].dist_on = d_on[i];
            reflex[i].dist_off = d_off[i];
        }

        Self {
            ring,
            reflex,
            on_segs,
            off_segs,
        }
    }

    fn eval_phi(&self, p: Pt2) -> f64 {
        let mut best_on = direct_vis_dist(self.ring, p, &self.on_segs, INF_DIST);
        for node in &self.reflex {
            if node.dist_on >= best_on {
                continue;
            }
            let d = p.dist(node.p);
            if d + node.dist_on >= best_on {
                continue;
            }
            if self.ring.vis(p, node.p) {
                best_on = d + node.dist_on;
            }
        }

        let mut best_off = direct_vis_dist(self.ring, p, &self.off_segs, INF_DIST);
        for node in &self.reflex {
            if node.dist_off >= best_off {
                continue;
            }
            let d = p.dist(node.p);
            if d + node.dist_off >= best_off {
                continue;
            }
            if self.ring.vis(p, node.p) {
                best_off = d + node.dist_off;
            }
        }

        let on_inf = best_on >= INF_DIST * 0.5;
        let off_inf = best_off >= INF_DIST * 0.5;
        match (on_inf, off_inf) {
            (false, false) => best_off - best_on,
            (false, true) => SENTINEL_PHI,
            (true, false) => -SENTINEL_PHI,
            (true, true) => {
                // 完全孤立子岛兜底：退化为欧氏有向距离。
                let eu_on = min_euclid_dist(p, &self.on_segs);
                let eu_off = min_euclid_dist(p, &self.off_segs);
                eu_off - eu_on
            }
        }
    }
}

/// 计算点 `p` 到线段集合 `segs` 的最小直接可见距离（带下界包围盒剪枝）。
fn direct_vis_dist(ring: &SlabRing, p: Pt2, segs: &[MidSeg], mut best: f64) -> f64 {
    for s in segs {
        let bx = (s.x0 - p.x).max(0.0).max(p.x - s.x1);
        if bx >= best {
            continue;
        }
        let by = (s.y0 - p.y).max(0.0).max(p.y - s.y1);
        if by >= best || bx * bx + by * by >= best * best {
            continue;
        }
        let (q, d) = s.closest_point(p);
        if d >= best {
            continue;
        }
        if ring.vis(p, q) {
            best = d;
        }
    }
    best
}

fn min_euclid_dist(p: Pt2, segs: &[MidSeg]) -> f64 {
    let mut best = INF_DIST;
    for s in segs {
        let (_, d) = s.closest_point(p);
        if d < best {
            best = d;
        }
    }
    best
}

/// 纯直边段 OFF 中点快速切出信息（防止 `2000:1` 极薄环膨胀）。
struct StraightCutout {
    hole_poly: Vec<Pt2>,
    fast_rects: Vec<KurboRect>,
    cut_box: KurboRect,
}

/// 扫描四条直边，仅当邻角与对角均以 `2.5 * w` 安全裕度避开直边带时，
/// 在精确 OFF 中点 $s_k = k \cdot T + 4w$ 处切出纯直边并直接发射解析实线矩形。
#[allow(clippy::too_many_arguments)]
fn build_straight_strip_cutouts(
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_corners: CornerRadii,
    inner_rect: KurboRect,
    inner_corners: CornerRadii,
    pieces: &[CenterPiece],
    w: f64,
    dash_on: f64,
    dash_period: f64,
    origin: Pt2,
) -> Vec<StraightCutout> {
    if inner_rect.width() <= 0.0 || inner_rect.height() <= 0.0 {
        return Vec::new();
    }
    let width = outer_rect.width();
    let height = outer_rect.height();
    let half = 0.5 * w;
    let mg = 2.5 * w;
    let x0 = outer_rect.x0;
    let y0 = outer_rect.y0;
    let x1 = outer_rect.x1;
    let y1 = outer_rect.y1;

    // 计算四条主直边在中线 `pieces` 中的起止弧长。
    let mut side_s: [Option<(f64, f64, f64, f64)>; 4] = [None; 4];
    let mut s_acc = 0.0_f64;
    for p in pieces {
        let len = p.length();
        match *p {
            CenterPiece::HLine { y, x0: a, x1: b } if b > a && (y - (y0 + half)).abs() <= 1e-4 => {
                side_s[0] = Some((s_acc, a, b, len));
            }
            CenterPiece::VLine { x, y0: a, y1: b } if b > a && (x - (x1 - half)).abs() <= 1e-4 => {
                side_s[1] = Some((s_acc, a, b, len));
            }
            CenterPiece::HLine { y, x0: a, x1: b } if a > b && (y - (y1 - half)).abs() <= 1e-4 => {
                side_s[2] = Some((s_acc, a, b, len));
            }
            CenterPiece::VLine { x, y0: a, y1: b } if a > b && (x - (x0 + half)).abs() <= 1e-4 => {
                side_s[3] = Some((s_acc, a, b, len));
            }
            _ => {}
        }
        s_acc += len;
    }

    let oc = [0, 1, 2, 3].map(|k| corner_radii_pair(outer_clamped, k));
    let mc = [0, 1, 2, 3].map(|k| corner_radii_pair(mid_corners, k));
    let ic = [0, 1, 2, 3].map(|k| corner_radii_pair(inner_corners, k));
    let max_cx = |k: usize| oc[k].0.max(mc[k].0 + half).max(ic[k].0 + w);
    let max_cy = |k: usize| oc[k].1.max(mc[k].1 + half).max(ic[k].1 + w);

    let mut cutouts = Vec::new();
    let off_mid_offset = dash_on + 0.5 * (dash_period - dash_on);

    // 针对每条边，用统一的 1D 参数 `u ∈ [0, edge_len]` 截出精确 OFF 中点区间 `[ua, ub]`。
    for (side, slot) in side_s.iter().enumerate() {
        let Some((s_start, a_coord, b_coord, edge_len)) = *slot else {
            continue;
        };
        if edge_len < 12.0 * w {
            continue;
        }
        // 邻角 + 对角安全净空检验（防全宽凹角从对侧伸入当前直边带）。
        let (safe_lo, safe_hi, opp_clear) = match side {
            0 => {
                let lo = x0 + max_cx(0) + mg;
                let hi = x1 - max_cx(1) - mg;
                let opp_ok = (height - max_cy(2)) > w + mg && (height - max_cy(3)) > w + mg;
                (lo - a_coord, hi - a_coord, opp_ok)
            }
            1 => {
                let lo = y0 + max_cy(1) + mg;
                let hi = y1 - max_cy(2) - mg;
                let opp_ok = (width - max_cx(0)) > w + mg && (width - max_cx(3)) > w + mg;
                (lo - a_coord, hi - a_coord, opp_ok)
            }
            2 => {
                let hi_x = x1 - max_cx(2) - mg;
                let lo_x = x0 + max_cx(3) + mg;
                let opp_ok = (height - max_cy(0)) > w + mg && (height - max_cy(1)) > w + mg;
                (a_coord - hi_x, a_coord - lo_x, opp_ok)
            }
            _ => {
                let hi_y = y1 - max_cy(3) - mg;
                let lo_y = y0 + max_cy(0) + mg;
                let opp_ok = (width - max_cx(1)) > w + mg && (width - max_cx(2)) > w + mg;
                (a_coord - hi_y, a_coord - lo_y, opp_ok)
            }
        };
        let _ = b_coord;
        if !opp_clear {
            continue;
        }
        let u_lo = safe_lo.max(0.0);
        let u_hi = safe_hi.min(edge_len);
        if u_hi - u_lo < 10.0 * w {
            continue;
        }

        // 将切点对齐至严格位于 `[u_lo, u_hi]` 内的 OFF 间隙中点 `s = k * period + off_mid_offset`。
        let k_a = ((s_start + u_lo - off_mid_offset) / dash_period).ceil();
        let k_b = ((s_start + u_hi - off_mid_offset) / dash_period).floor();
        if !k_a.is_finite() || !k_b.is_finite() || k_b <= k_a {
            continue;
        }
        let k_span = k_b - k_a;
        let used_fast: usize = cutouts
            .iter()
            .map(|c: &StraightCutout| c.fast_rects.len())
            .sum();
        if k_span > (MAX_BORDER_DASHES.saturating_sub(used_fast)) as f64 {
            continue;
        }
        let s_a = k_a * dash_period + off_mid_offset;
        let s_b = k_b * dash_period + off_mid_offset;
        let ua = s_a - s_start;
        let ub = s_b - s_start;
        if ub - ua < dash_period {
            continue;
        }

        let map_rect = |u0: f64, u1: f64, pad_orth: f64| -> KurboRect {
            match side {
                0 => KurboRect::new(
                    a_coord + u0 - origin.x,
                    y0 - pad_orth - origin.y,
                    a_coord + u1 - origin.x,
                    y0 + w + pad_orth - origin.y,
                ),
                1 => KurboRect::new(
                    x1 - w - pad_orth - origin.x,
                    a_coord + u0 - origin.y,
                    x1 + pad_orth - origin.x,
                    a_coord + u1 - origin.y,
                ),
                2 => KurboRect::new(
                    a_coord - u1 - origin.x,
                    y1 - w - pad_orth - origin.y,
                    a_coord - u0 - origin.x,
                    y1 + pad_orth - origin.y,
                ),
                _ => KurboRect::new(
                    x0 - pad_orth - origin.x,
                    a_coord - u1 - origin.y,
                    x0 + w + pad_orth - origin.x,
                    a_coord - u0 - origin.y,
                ),
            }
        };

        let inner_min = inner_rect.width().min(inner_rect.height());
        let pad_orth = (0.25 * w).min(0.25 * inner_min).clamp(1e-4, 1.0);
        let hole_r = map_rect(ua, ub, pad_orth);
        let hole_poly = vec![
            Pt2::new(hole_r.x0, hole_r.y0),
            Pt2::new(hole_r.x1, hole_r.y0),
            Pt2::new(hole_r.x1, hole_r.y1),
            Pt2::new(hole_r.x0, hole_r.y1),
        ];
        // 仅过滤严格落于切出区间内部 `[ua + 0.5w, ub - 0.5w]` 的中线段，保留跨切口边界的 OFF 半段
        // 供 Stage 4 精确截断在切口壁上，确保切口外侧 `w` 宽间隙不断链、零 ON 渗色。
        let cut_box = map_rect(ua + 0.5 * w, ub - 0.5 * w, 0.5 * pad_orth);

        let k_count = (k_span.round() as usize).min(MAX_BORDER_DASHES);
        let mut fast_rects = Vec::with_capacity(k_count);
        for offset in 1..=k_count {
            let ds0 = (k_a + offset as f64) * dash_period - s_start;
            let ds1 = ds0 + dash_on;
            if ds0 >= ua - 1e-6 && ds1 <= ub + 1e-6 {
                fast_rects.push(map_rect(ds0, ds1, 0.0));
            }
        }

        cutouts.push(StraightCutout {
            hole_poly,
            fast_rects,
            cut_box,
        });
    }

    cutouts
}

/// 将单条扁平化后的中线折线按全局虚线相位 `[0, dash_on]` / `[dash_on, dash_period]` 切分为精确 ON/OFF 子段。
/// 超过 `max_segs` 硬上限时返回 `false`，由调用方退化为占空比均值填充。
fn split_polyline_by_dash_phase(
    pts: &[Pt2],
    start_phase: f64,
    dash_on: f64,
    dash_period: f64,
    max_segs: usize,
    out: &mut Vec<MidSeg>,
) -> bool {
    let mut phase = start_phase.rem_euclid(dash_period);
    for win in pts.windows(2) {
        let mut a = win[0];
        let b = win[1];
        let mut rem = a.dist(b);
        while rem > 1e-9 {
            if out.len() >= max_segs {
                return false;
            }
            let is_on = phase < dash_on;
            let step = if is_on {
                (dash_on - phase).min(rem)
            } else {
                (dash_period - phase).min(rem)
            };
            let next = if (rem - step).abs() <= 1e-9 {
                b
            } else {
                a.lerp(b, step / rem)
            };
            if a.dist2(next) > 1e-12 {
                out.push(MidSeg::new(a, next, is_on));
            }
            a = next;
            rem -= step;
            phase = (phase + step).rem_euclid(dash_period);
            if (phase - dash_period).abs() <= 1e-10 {
                phase = 0.0;
            }
        }
    }
    true
}

/// 抽取闭合中线的 ON/OFF 子段列表（支持超大盒局部视口相位裁剪与原点平移）。
#[allow(clippy::too_many_arguments)]
fn extract_midline_segs(
    pieces: &[CenterPiece],
    dash_on: f64,
    dash_period: f64,
    flat_tol: f64,
    vis_clip: Option<KurboRect>,
    origin: Pt2,
    cutouts: &[StraightCutout],
) -> Option<Vec<MidSeg>> {
    let max_raw_segs = MAX_BORDER_DASHES * 8;
    let mut raw_segs: Vec<MidSeg> = Vec::with_capacity(256);

    if let Some(vis) = vis_clip {
        // 必须传 `is_closed = false` 保留 `s = 0` 接缝两侧的全部 OFF 间隙，
        // 测地 Voronoi 场 `GeoOracle` 会自然在 `s = 0` 处无缝衔接相邻 ON 段，同时保证间隙零假阳性填充。
        let clipped = clip_center_pieces_with_phase(pieces, Some(vis), dash_on, dash_period, false);
        let vis_len: f64 = clipped.iter().map(|(_, _, l)| *l).sum();
        if !vis_len.is_finite() || vis_len > (MAX_BORDER_DASHES as f64) * dash_period {
            return None;
        }
        for (sub_path, phase_opt, _) in clipped {
            let mut poly: Vec<Pt2> = Vec::new();
            let mut cur = KurboPoint::ZERO;
            for el in sub_path.elements() {
                match *el {
                    PathEl::MoveTo(p) => {
                        if poly.len() >= 2 {
                            let ph = phase_opt.unwrap_or(0.0);
                            if phase_opt.is_some() {
                                if !split_polyline_by_dash_phase(
                                    &poly,
                                    ph,
                                    dash_on,
                                    dash_period,
                                    max_raw_segs,
                                    &mut raw_segs,
                                ) {
                                    return None;
                                }
                            } else {
                                for win in poly.windows(2) {
                                    if raw_segs.len() >= max_raw_segs {
                                        return None;
                                    }
                                    raw_segs.push(MidSeg::new(win[0], win[1], true));
                                }
                            }
                        }
                        poly.clear();
                        cur = p;
                        poly.push(Pt2::new(p.x - origin.x, p.y - origin.y));
                    }
                    PathEl::LineTo(p) => {
                        cur = p;
                        poly.push(Pt2::new(p.x - origin.x, p.y - origin.y));
                    }
                    PathEl::CurveTo(c1, c2, p) => {
                        let cb = CubicBez::new(cur, c1, c2, p);
                        let mut tmp = Vec::new();
                        flatten_cubic(cb, flat_tol, &mut tmp);
                        for q in tmp {
                            poly.push(Pt2::new(q.x - origin.x, q.y - origin.y));
                        }
                        cur = p;
                    }
                    _ => {}
                }
            }
            if poly.len() >= 2 {
                if let Some(ph) = phase_opt {
                    if !split_polyline_by_dash_phase(
                        &poly,
                        ph,
                        dash_on,
                        dash_period,
                        max_raw_segs,
                        &mut raw_segs,
                    ) {
                        return None;
                    }
                } else {
                    for win in poly.windows(2) {
                        if raw_segs.len() >= max_raw_segs {
                            return None;
                        }
                        raw_segs.push(MidSeg::new(win[0], win[1], true));
                    }
                }
            }
        }
    } else {
        let mut s_acc = 0.0_f64;
        for p in pieces {
            let mut poly = Vec::new();
            match *p {
                CenterPiece::HLine { y, x0, x1 } => {
                    poly.push(Pt2::new(x0 - origin.x, y - origin.y));
                    poly.push(Pt2::new(x1 - origin.x, y - origin.y));
                }
                CenterPiece::VLine { x, y0, y1 } => {
                    poly.push(Pt2::new(x - origin.x, y0 - origin.y));
                    poly.push(Pt2::new(x - origin.x, y1 - origin.y));
                }
                CenterPiece::Arc { p0, c1, c2, p1 } => {
                    let cb = CubicBez::new(p0, c1, c2, p1);
                    poly.push(Pt2::new(cb.p0.x - origin.x, cb.p0.y - origin.y));
                    let mut tmp = Vec::new();
                    flatten_cubic(cb, flat_tol, &mut tmp);
                    for q in tmp {
                        poly.push(Pt2::new(q.x - origin.x, q.y - origin.y));
                    }
                }
            }
            let len = match *p {
                CenterPiece::Arc { p0, c1, c2, p1 } => {
                    let cb = CubicBez::new(p0, c1, c2, p1);
                    cb.arclen(cubic_arc_acc(cb))
                }
                _ => p.length(),
            };
            if !split_polyline_by_dash_phase(
                &poly,
                s_acc.rem_euclid(dash_period),
                dash_on,
                dash_period,
                max_raw_segs,
                &mut raw_segs,
            ) {
                return None;
            }
            s_acc += len;
        }
    }

    // 过滤已切入 `cutouts` 的中线子段。
    if !cutouts.is_empty() {
        raw_segs.retain(|s| {
            let m = s.midpoint();
            !cutouts.iter().any(|c| {
                m.x >= c.cut_box.x0
                    && m.x <= c.cut_box.x1
                    && m.y >= c.cut_box.y0
                    && m.y <= c.cut_box.y1
            })
        });
    }
    Some(raw_segs)
}

/// Stage 4：将中线按 $\partial R$ 边界切分、循环旋转至 `in_r == true` 起点，
/// 并把越出 $R$ 的连续游离段沿 $\partial R$ 较短弧重路由回环带内部。
fn reroute_midline_excursions(ring: &SlabRing, raw_segs: &[MidSeg]) -> (Vec<MidSeg>, Vec<MidSeg>) {
    // 1. 按 `ring.boundary_edges` 切分每条原始中线段。
    let mut split: Vec<(MidSeg, bool)> = Vec::with_capacity(raw_segs.len() + 32);
    let mut ts = Vec::with_capacity(8);
    for s in raw_segs {
        ts.clear();
        ts.push(0.0_f64);
        ts.push(1.0_f64);
        let len = (s.dx * s.dx + s.dy * s.dy).sqrt();
        if len > 1e-10 {
            for e in &ring.boundary_edges {
                if e.x1 < s.x0 - 1e-8
                    || e.x0 > s.x1 + 1e-8
                    || e.y1 < s.y0 - 1e-8
                    || e.y0 > s.y1 + 1e-8
                {
                    continue;
                }
                let den = s.dx * e.dy - s.dy * e.dx;
                if den.abs() <= 1e-12 * len {
                    continue;
                }
                let rx = e.ax - s.ax;
                let ry = e.ay - s.ay;
                let t = (rx * e.dy - ry * e.dx) / den;
                let u = (rx * s.dy - ry * s.dx) / den;
                if t > 1e-7 && t < 1.0 - 1e-7 && (-1e-7..=1.0 + 1e-7).contains(&u) {
                    ts.push(t);
                }
            }
        }
        crate::sort_util::sort_f64s(&mut ts);
        ts.dedup_by(|a, b| (*a - *b).abs() <= 1e-7);
        for win in ts.windows(2) {
            let a = Pt2::new(s.ax + s.dx * win[0], s.ay + s.dy * win[0]);
            let b = Pt2::new(s.ax + s.dx * win[1], s.ay + s.dy * win[1]);
            if a.dist2(b) <= 1e-12 {
                continue;
            }
            let seg = MidSeg::new(a, b, s.is_on);
            let inside = ring.in_r(seg.midpoint());
            split.push((seg, inside));
        }
    }

    if split.is_empty() {
        return (Vec::new(), Vec::new());
    }

    // 2. 循环旋转使索引 0 落在 `in_r == true` 段上，避免跨零游离段错误配对首尾入口。
    if let Some(first_in) = split.iter().position(|&(_, inside)| inside) {
        split.rotate_left(first_in);
    }

    let mut on_segs = Vec::with_capacity(split.len());
    let mut off_segs = Vec::with_capacity(split.len());
    let mut push_seg = |seg: MidSeg| {
        if seg.is_on {
            on_segs.push(seg);
        } else {
            off_segs.push(seg);
        }
    };

    // 3. 收集内段并重路由连续外游离段。
    let mut i = 0usize;
    let n = split.len();
    while i < n {
        if split[i].1 {
            push_seg(split[i].0);
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < n && !split[i].1 {
            let prev_end = Pt2::new(split[i - 1].0.bx, split[i - 1].0.by);
            let cur_start = Pt2::new(split[i].0.ax, split[i].0.ay);
            if prev_end.dist2(cur_start) > 1e-4 {
                break;
            }
            i += 1;
        }
        let exc = &split[start..i];
        // 跳过悬空切口断头（游离段前后均无连接内段），避免跨切口误连。
        let prev_in = split[(start + n - 1) % n];
        let next_in = split[i % n];
        let p_in = Pt2::new(exc[0].0.ax, exc[0].0.ay);
        let p_out = Pt2::new(exc[exc.len() - 1].0.bx, exc[exc.len() - 1].0.by);
        let connected_start = prev_in.1 && Pt2::new(prev_in.0.bx, prev_in.0.by).dist2(p_in) <= 1e-4;
        let connected_end = next_in.1 && Pt2::new(next_in.0.ax, next_in.0.ay).dist2(p_out) <= 1e-4;
        if connected_start
            && connected_end
            && let Some(arc_pts) = shortest_boundary_arc(&ring.boundary_loops, p_in, p_out, 1.5)
        {
            // 按游离弧长比例把原 ON/OFF 区间重映射到边界较短弧。
            let total_exc: f64 = exc
                .iter()
                .map(|(s, _)| (s.dx * s.dx + s.dy * s.dy).sqrt())
                .sum();
            let total_arc: f64 = arc_pts.windows(2).map(|w| w[0].dist(w[1])).sum();
            if total_exc > 1e-9 && total_arc > 1e-9 {
                let mut exc_cum = Vec::with_capacity(exc.len());
                let mut acc = 0.0_f64;
                for (s, _) in exc {
                    let l = (s.dx * s.dx + s.dy * s.dy).sqrt();
                    exc_cum.push((acc / total_exc, (acc + l) / total_exc, s.is_on));
                    acc += l;
                }
                let mut arc_acc = 0.0_f64;
                for win in arc_pts.windows(2) {
                    let seg_l = win[0].dist(win[1]);
                    if seg_l <= 1e-9 {
                        continue;
                    }
                    let u0 = arc_acc / total_arc;
                    let u1 = (arc_acc + seg_l) / total_arc;
                    arc_acc += seg_l;
                    for &(ea, eb, is_on) in &exc_cum {
                        let ca = u0.max(ea);
                        let cb = u1.min(eb);
                        if cb > ca + 1e-9 {
                            let pa = win[0].lerp(win[1], (ca - u0) / (u1 - u0));
                            let pb = win[0].lerp(win[1], (cb - u0) / (u1 - u0));
                            if pa.dist2(pb) > 1e-12 {
                                push_seg(MidSeg::new(pa, pb, is_on));
                            }
                        }
                    }
                }
            }
        }
    }

    (on_segs, off_segs)
}

/// 在 `boundary_loops` 中寻找同时贴近 `p_in` 与 `p_out`（距离 `<= max_dist`）的环并返回两者间较短边界弧。
fn shortest_boundary_arc(
    loops: &[Vec<Pt2>],
    p_in: Pt2,
    p_out: Pt2,
    max_dist: f64,
) -> Option<Vec<Pt2>> {
    let project_loop = |lp: &[Pt2], p: Pt2| -> (usize, f64, Pt2, f64) {
        let n = lp.len();
        let mut best = (0usize, 0.0_f64, lp[0], f64::INFINITY);
        for i in 0..n {
            let a = lp[i];
            let b = lp[(i + 1) % n];
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 1e-24 {
                (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let q = Pt2::new(a.x + dx * t, a.y + dy * t);
            let d = p.dist(q);
            if d < best.3 {
                best = (i, t, q, d);
            }
        }
        best
    };

    type EdgeHit = (usize, f64, Pt2);
    let mut best_loop: Option<(usize, EdgeHit, EdgeHit, f64)> = None;
    for (li, lp) in loops.iter().enumerate() {
        if lp.len() < 3 {
            continue;
        }
        let h1 = project_loop(lp, p_in);
        let h2 = project_loop(lp, p_out);
        let d = h1.3.max(h2.3);
        if d <= max_dist && best_loop.is_none_or(|b| d < b.3) {
            best_loop = Some((li, (h1.0, h1.1, h1.2), (h2.0, h2.1, h2.2), d));
        }
    }
    let (li, (e1, t1, q1), (e2, t2, q2), _) = best_loop?;
    let lp = &loops[li];
    let n = lp.len();

    let trace = |forward: bool| -> (Vec<Pt2>, f64) {
        let mut pts = vec![q1];
        if e1 == e2 {
            let same_dir = if forward { t2 >= t1 } else { t2 <= t1 };
            if same_dir {
                pts.push(q2);
                let l = q1.dist(q2);
                return (pts, l);
            }
        }
        let mut idx = if forward { (e1 + 1) % n } else { e1 };
        let stop = if forward { (e2 + 1) % n } else { e2 };
        let mut guard = 0usize;
        let mut first = e1 == e2;
        while (first || idx != stop) && guard < n {
            first = false;
            guard += 1;
            pts.push(lp[idx]);
            idx = if forward {
                (idx + 1) % n
            } else {
                (idx + n - 1) % n
            };
        }
        pts.push(q2);
        let len: f64 = pts.windows(2).map(|w| w[0].dist(w[1])).sum();
        (pts, len)
    };

    let (fwd, l_fwd) = trace(true);
    let (bwd, l_bwd) = trace(false);
    Some(if l_fwd <= l_bwd { fwd } else { bwd })
}

/// Stage 6 & Stage 7：1-不规则红绿（Bank–Sherman–Weiser）协调细化 + 规范共享边精确二分求根 + 半边轮廓缝合。
fn refine_and_extract_contours(
    ring: &SlabRing,
    oracle: &GeoOracle<'_>,
    w: f64,
) -> Option<Vec<Vec<Pt2>>> {
    let mut verts: Vec<Pt2> = ring.verts.clone();
    let mut phis: Vec<f64> = verts.iter().map(|&p| oracle.eval_phi(p)).collect();
    let mut red_tris: Vec<[usize; 3]> = ring.tris.clone();
    let mut split_edges: HashMap<(usize, usize), usize> = HashMap::new();
    let mut parent_edge: HashMap<(usize, usize), (usize, usize)> = HashMap::new();

    #[inline]
    fn edge_key(a: usize, b: usize) -> (usize, usize) {
        if a < b { (a, b) } else { (b, a) }
    }

    let min_edge_stop = (0.04 * w).max(1.0);
    let max_edge_force = 1.1 * w;

    // 预提取 ON/OFF 中线中点数组，供同号三角形内漏袋快速检测。
    let on_mids: Vec<Pt2> = oracle.on_segs.iter().map(MidSeg::midpoint).collect();
    let off_mids: Vec<Pt2> = oracle.off_segs.iter().map(MidSeg::midpoint).collect();

    let bisect_edge_zero = |a: Pt2, fa: f64, b: Pt2, fb: f64, steps: usize| -> Pt2 {
        let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
        let mut f_lo = fa;
        let _ = fb;
        for _ in 0..steps {
            let m = 0.5 * (lo + hi);
            let fm = oracle.eval_phi(a.lerp(b, m));
            if (f_lo >= 0.0) == (fm >= 0.0) {
                lo = m;
                f_lo = fm;
            } else {
                hi = m;
            }
        }
        a.lerp(b, 0.5 * (lo + hi))
    };

    let needs_refine = |a: usize, b: usize, c: usize, verts: &[Pt2], phis: &[f64]| -> bool {
        let pa = verts[a];
        let pb = verts[b];
        let pc = verts[c];
        let lab = pa.dist(pb);
        let lbc = pb.dist(pc);
        let lca = pc.dist(pa);
        let max_e = lab.max(lbc).max(lca);
        if max_e <= min_edge_stop {
            return false;
        }
        let fa = phis[a];
        let fb = phis[b];
        let fc = phis[c];
        let max_f = fa.abs().max(fb.abs()).max(fc.abs());
        // 2-Lipschitz 安全跳过（遇不可达孤岛哨兵 `>= 1e5` 时强制禁用）。
        if max_f < 1e5
            && (fa.abs() > 2.0 * lab.max(lca)
                || fb.abs() > 2.0 * lab.max(lbc)
                || fc.abs() > 2.0 * lbc.max(lca))
        {
            return false;
        }
        if max_e > max_edge_force {
            return true;
        }
        let sa = fa >= 0.0;
        let sb = fb >= 0.0;
        let sc = fc >= 0.0;
        if sa == sb && sb == sc {
            // 同号三角形：检查异号中线中点是否落于包围盒内，及边中点/重心是否反号。
            let bx0 = pa.x.min(pb.x).min(pc.x);
            let bx1 = pa.x.max(pb.x).max(pc.x);
            let by0 = pa.y.min(pb.y).min(pc.y);
            let by1 = pa.y.max(pb.y).max(pc.y);
            let opp_mids = if sa { &off_mids } else { &on_mids };
            for &mp in opp_mids {
                if mp.x >= bx0 && mp.x <= bx1 && mp.y >= by0 && mp.y <= by1 {
                    return true;
                }
            }
            let probes = [
                pa.lerp(pb, 0.5),
                pb.lerp(pc, 0.5),
                pc.lerp(pa, 0.5),
                Pt2::new((pa.x + pb.x + pc.x) / 3.0, (pa.y + pb.y + pc.y) / 3.0),
            ];
            for pr in probes {
                if (oracle.eval_phi(pr) >= 0.0) != sa {
                    return true;
                }
            }
            return false;
        }

        // 异号三角形：在两条跨零边上做 15 步精确二分求根，做 3 点零曲率弦检验与重心符号检验。
        let vs = [(pa, fa, sa), (pb, fb, sb), (pc, fc, sc)];
        let mut roots = [Pt2::new(0.0, 0.0); 2];
        let mut ri = 0usize;
        for k in 0..3 {
            let (p0, f0, s0) = vs[k];
            let (p1, f1, s1) = vs[(k + 1) % 3];
            if s0 != s1 && ri < 2 {
                roots[ri] = bisect_edge_zero(p0, f0, p1, f1, 15);
                ri += 1;
            }
        }
        if ri == 2 {
            for &t in &[0.25_f64, 0.5, 0.75] {
                if oracle.eval_phi(roots[0].lerp(roots[1], t)).abs() > 0.13 {
                    return true;
                }
            }
            let cen = Pt2::new((pa.x + pb.x + pc.x) / 3.0, (pa.y + pb.y + pc.y) / 3.0);
            let f_cen = oracle.eval_phi(cen);
            if f_cen.abs() > 0.13 {
                // 判定重心在直线切弦的哪一侧（与孤立单顶点同侧应与孤立顶点同号）。
                let (iso_p, iso_s) = if sa != sb && sa != sc {
                    (pa, sa)
                } else if sb != sa && sb != sc {
                    (pb, sb)
                } else {
                    (pc, sc)
                };
                let c_iso = cross2(roots[0], roots[1], iso_p);
                let c_cen = cross2(roots[0], roots[1], cen);
                let expected_on = if c_iso * c_cen >= 0.0 { iso_s } else { !iso_s };
                if (f_cen >= 0.0) != expected_on {
                    return true;
                }
            }
        }
        false
    };

    for _pass in 0..MAX_REFINE_PASSES {
        let mut marked = vec![false; red_tris.len()];
        let mut any_marked = false;

        // 1. 评估每个红三角形（若已有 1 条剖分边，则在两个虚拟绿子三角形上评估）。
        for (ti, &[a, b, c]) in red_tris.iter().enumerate() {
            let e0 = split_edges.get(&edge_key(a, b)).copied();
            let e1 = split_edges.get(&edge_key(b, c)).copied();
            let e2 = split_edges.get(&edge_key(c, a)).copied();
            let split_cnt =
                usize::from(e0.is_some()) + usize::from(e1.is_some()) + usize::from(e2.is_some());
            let flag = match split_cnt {
                0 => needs_refine(a, b, c, &verts, &phis),
                1 => {
                    if let Some(m) = e0 {
                        needs_refine(a, m, c, &verts, &phis) || needs_refine(m, b, c, &verts, &phis)
                    } else if let Some(m) = e1 {
                        needs_refine(b, m, a, &verts, &phis) || needs_refine(m, c, a, &verts, &phis)
                    } else {
                        let m = e2.unwrap();
                        needs_refine(c, m, b, &verts, &phis) || needs_refine(m, a, b, &verts, &phis)
                    }
                }
                _ => true,
            };
            if flag {
                marked[ti] = true;
                any_marked = true;
            }
        }
        if !any_marked {
            break;
        }

        // 2. 1-不规则红绿闭环：先预标即将被切分的边，向上回溯 `parent_edge` 闭包，
        //    凡有任意子边被切分的祖先边记入 `must_red_edges`，迫使其相邻粗红三角形一并升级红剖分，
        //    彻底杜绝 2-不规则悬挂 T 节点与自重叠内部细缝。
        let mut will_split: HashSet<(usize, usize)> = split_edges.keys().copied().collect();
        let mut must_red_edges: HashSet<(usize, usize)> = HashSet::new();
        loop {
            let mut changed = false;
            for (ti, &[a, b, c]) in red_tris.iter().enumerate() {
                if marked[ti] {
                    for e in [edge_key(a, b), edge_key(b, c), edge_key(c, a)] {
                        if will_split.insert(e) {
                            changed = true;
                        }
                    }
                }
            }
            let snapshot: Vec<(usize, usize)> = will_split.iter().copied().collect();
            for e in snapshot {
                let mut cur = e;
                while let Some(&pe) = parent_edge.get(&cur) {
                    if must_red_edges.insert(pe) {
                        changed = true;
                    }
                    if will_split.insert(pe) {
                        changed = true;
                    }
                    cur = pe;
                }
            }
            for (ti, &[a, b, c]) in red_tris.iter().enumerate() {
                if marked[ti] {
                    continue;
                }
                let es = [edge_key(a, b), edge_key(b, c), edge_key(c, a)];
                let cnt = es.iter().filter(|e| will_split.contains(e)).count();
                let has_grandchild = es.iter().any(|e| must_red_edges.contains(e));
                if cnt >= 2 || has_grandchild {
                    marked[ti] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        // 预算检查：若本轮红剖分后会超出硬上限则止步并直接做绿封口。
        let marked_cnt = marked.iter().filter(|&&m| m).count();
        if red_tris.len() + marked_cnt * 3 > MAX_TIER1B_TRIS {
            break;
        }

        // 3. 对标记的红三角形执行 1-to-4 红剖分，并登记子边 -> 父边映射。
        let mut next_red = Vec::with_capacity(red_tris.len() + marked_cnt * 3);
        let mut get_mid =
            |u: usize, v: usize, verts: &mut Vec<Pt2>, phis: &mut Vec<f64>| -> usize {
                let k = edge_key(u, v);
                if let Some(&mid) = split_edges.get(&k) {
                    return mid;
                }
                let mp = verts[u].lerp(verts[v], 0.5);
                let mid = verts.len();
                verts.push(mp);
                phis.push(oracle.eval_phi(mp));
                split_edges.insert(k, mid);
                parent_edge.insert(edge_key(u, mid), k);
                parent_edge.insert(edge_key(mid, v), k);
                mid
            };

        for (ti, &[a, b, c]) in red_tris.iter().enumerate() {
            if !marked[ti] {
                next_red.push([a, b, c]);
                continue;
            }
            let mab = get_mid(a, b, &mut verts, &mut phis);
            let mbc = get_mid(b, c, &mut verts, &mut phis);
            let mca = get_mid(c, a, &mut verts, &mut phis);
            next_red.push([a, mab, mca]);
            next_red.push([mab, b, mbc]);
            next_red.push([mca, mbc, c]);
            next_red.push([mab, mbc, mca]);
        }
        red_tris = next_red;
    }

    // 4. 最终绿封口：把所有带 1 条悬挂剖分边的红三角形一分为二，数学上消除一切 T 形节点。
    let mut final_tris: Vec<[usize; 3]> = Vec::with_capacity(red_tris.len() + 64);
    for &[a, b, c] in &red_tris {
        let e0 = split_edges.get(&edge_key(a, b)).copied();
        let e1 = split_edges.get(&edge_key(b, c)).copied();
        let e2 = split_edges.get(&edge_key(c, a)).copied();
        match (e0, e1, e2) {
            (None, None, None) => final_tris.push([a, b, c]),
            (Some(m), None, None) => {
                final_tris.push([a, m, c]);
                final_tris.push([m, b, c]);
            }
            (None, Some(m), None) => {
                final_tris.push([b, m, a]);
                final_tris.push([m, c, a]);
            }
            (None, None, Some(m)) => {
                final_tris.push([c, m, b]);
                final_tris.push([m, a, b]);
            }
            _ => {
                // 极端预算截断兜底：仍按 1-to-4（或可用中点扇形）无裂缝封口。
                let mut poly = Vec::with_capacity(6);
                poly.push(a);
                if let Some(m) = e0 {
                    poly.push(m);
                }
                poly.push(b);
                if let Some(m) = e1 {
                    poly.push(m);
                }
                poly.push(c);
                if let Some(m) = e2 {
                    poly.push(m);
                }
                for i in 1..(poly.len() - 1) {
                    final_tris.push([poly[0], poly[i], poly[i + 1]]);
                }
            }
        }
    }

    // Stage 7：规范共享边精确 20 步二分求根（相邻三角形共享逐比特一致的根顶点 ID）+ 半边对消缝合。
    let mut edge_root_cache: HashMap<(usize, usize), usize> = HashMap::new();
    let mut get_root = |u: usize, v: usize, verts: &mut Vec<Pt2>| -> usize {
        let k = edge_key(u, v);
        if let Some(&rid) = edge_root_cache.get(&k) {
            return rid;
        }
        let (p0, f0, p1, f1) = (verts[k.0], phis[k.0], verts[k.1], phis[k.1]);
        let r_pt = bisect_edge_zero(p0, f0, p1, f1, 20);
        let rid = verts.len();
        verts.push(r_pt);
        edge_root_cache.insert(k, rid);
        rid
    };

    let mut he_counts: HashMap<(usize, usize), i32> = HashMap::with_capacity(final_tris.len() * 3);
    let mut emit_poly = |poly: &[usize], verts: &[Pt2]| {
        if poly.len() < 3 {
            return;
        }
        // Y 向下屏幕坐标下，CW 面积 `area2 > 1e-11` 才发射。
        let mut area2 = 0.0_f64;
        for i in 1..(poly.len() - 1) {
            area2 += cross2(verts[poly[0]], verts[poly[i]], verts[poly[i + 1]]);
        }
        if area2 <= 1e-11 {
            return;
        }
        let m = poly.len();
        for i in 0..m {
            let u = poly[i];
            let v = poly[(i + 1) % m];
            if u == v {
                continue;
            }
            if let Some(cnt) = he_counts.get_mut(&(v, u))
                && *cnt > 0
            {
                *cnt -= 1;
                continue;
            }
            *he_counts.entry((u, v)).or_insert(0) += 1;
        }
    };

    let mut poly_buf: Vec<usize> = Vec::with_capacity(4);
    for &[a, b, c] in &final_tris {
        let sa = phis[a] >= 0.0;
        let sb = phis[b] >= 0.0;
        let sc = phis[c] >= 0.0;
        if !sa && !sb && !sc {
            continue;
        }
        if sa && sb && sc {
            emit_poly(&[a, b, c], &verts);
            continue;
        }
        poly_buf.clear();
        let vs = [(a, sa), (b, sb), (c, sc)];
        for k in 0..3 {
            let (u, su) = vs[k];
            let (v, sv) = vs[(k + 1) % 3];
            if su {
                poly_buf.push(u);
            }
            if su != sv {
                let r = get_root(u, v, &mut verts);
                if poly_buf.last().copied() != Some(r) {
                    poly_buf.push(r);
                }
            }
        }
        if poly_buf.len() >= 2 && poly_buf[0] == *poly_buf.last().unwrap() {
            poly_buf.pop();
        }
        emit_poly(&poly_buf, &verts);
    }

    let mut adj: HashMap<usize, Vec<usize>> = HashMap::new();
    for (&(u, v), &cnt) in &he_counts {
        if cnt > 0 {
            for _ in 0..cnt {
                adj.entry(u).or_default().push(v);
            }
        }
    }
    let loops_ids = stitch_half_edge_loops(&verts, &mut adj);
    let contours = loops_ids
        .into_iter()
        .filter(|lp| lp.len() >= 3)
        .map(|lp| lp.into_iter().map(|id| verts[id]).collect())
        .collect();
    Some(contours)
}

/// 构造通用混合/凹角/越界闭合虚线环的单次 `Fill::NonZero` 精确路径（零 `ring_clip`、零 `pad`）。
///
/// 返回 `None` 表示超过预算上限，调用方退化为占空比均值填充。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_universal_dashed_ring_path(
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_rect: KurboRect,
    mid_corners: CornerRadii,
    inner_rect: KurboRect,
    inner_corners: CornerRadii,
    w: f64,
    dash_pattern: [f64; 2],
    dash_period: f64,
    paint_scale: PaintScale,
    visible_local_clip: Option<KurboRect>,
) -> Option<BezPath> {
    if !w.is_finite() || w <= 0.0 || !dash_period.is_finite() || dash_period <= 0.0 {
        return None;
    }
    let pieces = build_uniform_centerline_pieces(outer_rect, mid_rect, mid_corners);
    if pieces.is_empty() {
        return Some(BezPath::new());
    }
    let total_len: f64 = pieces.iter().map(CenterPiece::length).sum();
    if !total_len.is_finite() || total_len <= 1e-12 {
        return Some(BezPath::new());
    }
    if let Some(vis) = visible_local_clip {
        let iv = vis.inflate(2.0 * w, 2.0 * w);
        if iv.x1 < outer_rect.x0
            || iv.x0 > outer_rect.x1
            || iv.y1 < outer_rect.y0
            || iv.y0 > outer_rect.y1
        {
            return Some(BezPath::new());
        }
    }
    let max_budget = (MAX_BORDER_DASHES as f64) * dash_period;

    // Stage 1：超大盒（`> 4096 px`）或整圈超过虚线预算且存在视口裁剪时，启用局部视口裁剪与原点平移至 `O(10^3)` 坐标域；
    // 无视口裁剪且超预算时直接返回 `None` 退化为占空比均值填充，杜绝无界分配。
    let use_vis = visible_local_clip
        .filter(|_| outer_rect.width().max(outer_rect.height()) > 4096.0 || total_len > max_budget)
        .map(|r| r.inflate(4.0 * w, 4.0 * w));
    if use_vis.is_none() && total_len > max_budget {
        return None;
    }
    let origin = match use_vis {
        Some(v) => Pt2::new(v.x0, v.y0),
        None => Pt2::new(outer_rect.x0, outer_rect.y0),
    };
    let flat_tol = (0.35 / paint_scale.max_scale().max(1.0)).clamp(0.05, 0.35);

    let dash_on = dash_pattern[0];
    // 全圈均为实线（`total_len <= dash_on + seam_eps`，与 Tier-0/Tier-1A 对齐并在极小缩放下按 `0.01w` 缩放）：
    // 直接发射布尔环带边界，跳过测地求值。
    let seam_eps = (1e-4_f64).min(0.01 * w);
    if total_len <= dash_on + seam_eps {
        let outer_poly =
            flatten_rounded_rect_poly(outer_rect, outer_clamped, flat_tol, use_vis, origin);
        if outer_poly.len() < 3 {
            return Some(BezPath::new());
        }
        let mut holes: Vec<Vec<Pt2>> = Vec::with_capacity(1);
        if inner_rect.width() > 1e-12 && inner_rect.height() > 1e-12 {
            let inner_poly =
                flatten_rounded_rect_poly(inner_rect, inner_corners, flat_tol, use_vis, origin);
            if inner_poly.len() >= 3 {
                holes.push(inner_poly);
            }
        }
        return match SlabRing::build(&outer_poly, &holes, w) {
            SlabBuildResult::Built(ring) => {
                let mut path = BezPath::new();
                for lp in &ring.boundary_loops {
                    append_closed_poly(&mut path, lp, origin);
                }
                Some(path)
            }
            SlabBuildResult::Empty => Some(BezPath::new()),
            SlabBuildResult::OverBudget => None,
        };
    }

    // Stage 2：纯直边段 OFF 中点快速切出（非视口裁剪路径启用）。
    let cutouts = if use_vis.is_none() {
        build_straight_strip_cutouts(
            outer_rect,
            outer_clamped,
            mid_corners,
            inner_rect,
            inner_corners,
            &pieces,
            w,
            dash_on,
            dash_period,
            origin,
        )
    } else {
        Vec::new()
    };

    // 提前抽取 ON/OFF 中线并完成视口与段数预算校验，超预算时在扁平化与扫描带剖分之前即时返回 `None`。
    let raw_segs = extract_midline_segs(
        &pieces,
        dash_on,
        dash_period,
        flat_tol,
        use_vis,
        origin,
        &cutouts,
    )?;

    let outer_poly =
        flatten_rounded_rect_poly(outer_rect, outer_clamped, flat_tol, use_vis, origin);
    if outer_poly.len() < 3 {
        return Some(BezPath::new());
    }

    let mut holes: Vec<Vec<Pt2>> = Vec::with_capacity(5);
    if inner_rect.width() > 1e-12 && inner_rect.height() > 1e-12 {
        let inner_poly =
            flatten_rounded_rect_poly(inner_rect, inner_corners, flat_tol, use_vis, origin);
        if inner_poly.len() >= 3 {
            holes.push(inner_poly);
        }
    }
    for c in &cutouts {
        holes.push(c.hole_poly.clone());
    }

    // Stage 3：精确扫描带布尔环带 + Steiner + Lawson 翻转。
    let ring = match SlabRing::build(&outer_poly, &holes, w) {
        SlabBuildResult::Built(ring) => ring,
        SlabBuildResult::Empty => {
            // 空环带（如视口严格落于内孔中，或整环已被 Stage 2 直边切出清空）：
            // 直接返回 `fast_rects`（若空则为空路径），严格守住零 `ring_clip` 不变量。
            let mut path = BezPath::new();
            for c in &cutouts {
                for r in &c.fast_rects {
                    append_rect(&mut path, *r, origin);
                }
            }
            return Some(path);
        }
        SlabBuildResult::OverBudget => return None,
    };

    // Stage 4：沿边界重路由游离中线段。
    let (mut on_segs, mut off_segs) = reroute_midline_excursions(&ring, &raw_segs);
    if on_segs.is_empty() && off_segs.is_empty() && !raw_segs.is_empty() {
        for &s in &raw_segs {
            if s.is_on {
                on_segs.push(s);
            } else {
                off_segs.push(s);
            }
        }
    }

    let mut path = BezPath::new();
    for c in &cutouts {
        for r in &c.fast_rects {
            append_rect(&mut path, *r, origin);
        }
    }

    if on_segs.is_empty() {
        return Some(path);
    }
    if off_segs.is_empty() {
        for lp in &ring.boundary_loops {
            append_closed_poly(&mut path, lp, origin);
        }
        return Some(path);
    }

    // Stage 5–7：约化可见图测地场 + 1-不规则红绿细化 + 规范共享边二分求根 + 半边轮廓缝合。
    let oracle = GeoOracle::build(&ring, on_segs, off_segs);
    let contours = refine_and_extract_contours(&ring, &oracle, w)?;
    for lp in &contours {
        append_closed_poly(&mut path, lp, origin);
    }
    Some(path)
}

fn append_closed_poly(path: &mut BezPath, pts: &[Pt2], origin: Pt2) {
    if pts.len() < 3 {
        return;
    }
    path.move_to((pts[0].x + origin.x, pts[0].y + origin.y));
    for p in &pts[1..] {
        path.line_to((p.x + origin.x, p.y + origin.y));
    }
    path.close_path();
}

fn append_rect(path: &mut BezPath, r: KurboRect, origin: Pt2) {
    if r.width() <= 1e-12 || r.height() <= 1e-12 {
        return;
    }
    path.move_to((r.x0 + origin.x, r.y0 + origin.y));
    path.line_to((r.x1 + origin.x, r.y0 + origin.y));
    path.line_to((r.x1 + origin.x, r.y1 + origin.y));
    path.line_to((r.x0 + origin.x, r.y1 + origin.y));
    path.close_path();
}

/// 绘制通用闭合均匀虚线环（单次 `Fill::NonZero` 绘制、零 `ring_clip`、零 `pad`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_uniform_dashed_universal<S: PaintSink>(
    target: &mut S,
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    mid_rect: KurboRect,
    mid_corners: CornerRadii,
    inner_rect: KurboRect,
    inner_corners: CornerRadii,
    w: f64,
    paint: [u8; 4],
    dash_pattern: [f64; 2],
    dash_period: f64,
    duty: f32,
    paint_scale: PaintScale,
    visible_local_clip: Option<KurboRect>,
    fill_ring_duty: &dyn Fn(&mut S, f32),
) {
    let Some(path) = build_universal_dashed_ring_path(
        outer_rect,
        outer_clamped,
        mid_rect,
        mid_corners,
        inner_rect,
        inner_corners,
        w,
        dash_pattern,
        dash_period,
        paint_scale,
        visible_local_clip,
    ) else {
        fill_ring_duty(target, duty);
        return;
    };
    if path.elements().is_empty() {
        return;
    }
    target.set_fill_rule(Fill::NonZero);
    target.set_paint(color(paint));
    target.fill_path(&path);
}
