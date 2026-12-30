//! Tier-1A 凸环虚线精确外法向锥直接切片（无 `ring_clip`、无 `pad`、无二次抗锯齿）。
//!
//! 几何内凸包与投影子模块位于 `border_dash_convex_hull.rs`；本文件负责外轮廓宏段切分、
//! Steiner 弧长反求、直角 `Cap::Butt + Join::Miter` 折角拼接、带状视口裁剪与单次绘制。

#[path = "border_dash_convex_hull.rs"]
mod hull;

use std::f64::consts::{FRAC_PI_2, PI};

use vello_common::kurbo::{
    Affine, BezPath, CubicBez, ParamCurve, Point as KurboPoint, Rect as KurboRect, Shape, Vec2,
};
use vello_common::peniko::Fill;

use super::super::color;
use super::super::shape::CornerRadii;
use super::super::sink::PaintSink;
use super::super::superellipse::corner_shape_cubics;
use super::{
    CenterPiece, MAX_BORDER_DASHES, build_uniform_centerline_pieces, monotonic_cubic_interval_1d,
};
use hull::{
    InnerHit, InnerHull, InnerSeg, InnerTarget, append_inner_loop_ccw, classify_mid_target,
    corner_radii_pair, cubic_endpoint_pinch_dir, is_sharp_corner, split_outer_cubic_by_lines,
    unwrap_phi_forward,
};

/// 顺时针闭合环上的外轮廓宏段（覆盖整个周长 `[0, total_len]`）。
#[derive(Clone, Copy, Debug)]
enum RingPiece {
    /// 常规连续段（直线或单调三次贝塞尔），沿 Steiner 平行偏移弧长严格单增。
    Span {
        cubic: CubicBez,
        is_line: bool,
        target: InnerTarget,
        s0: f64,
        s1: f64,
        /// 本段起止展开外法向角（用于保持连续支路）。
        phi0: f64,
        phi1: f64,
        /// 本段关联内链端点（构成精确带状包围盒供 $O(1)$ 视口裁剪）。
        q0: KurboPoint,
        q1: KurboPoint,
        /// 本段所覆盖的内链段下标闭区间（无内链段时为空）。
        in_seg_lo: usize,
        in_seg_hi: usize,
    },
    /// 合法外直角 `[0, w] × [0, w]`（`Cap::Butt + Join::Miter`，弧长恒等于 `w`）。
    ///
    /// - `corner = 1/2/3` 完整落于 `[s_mid - w/2, s_mid + w/2]`；
    /// - `corner = 0`（TL）拆分为环首出射半段 `[0, w/2]`（`is_tl_out = true`）与
    ///   环尾入射半段 `[L - w/2, L]`（`is_tl_in = true`），从而在 `!seam_fused` 与
    ///   `seam_fused` 下均保持无接缝单调。
    SharpHalf {
        corner: usize,
        /// `false` = 入射臂半段 `[s_mid - w/2, s_mid]`，`true` = 出射臂半段 `[s_mid, s_mid + w/2]`。
        outgoing: bool,
        s0: f64,
        s1: f64,
        outer_vtx: KurboPoint,
        inner_vtx: KurboPoint,
        /// 入射臂方向单位向量（指向外角顶点）或出射臂方向单位向量（离开外角顶点）。
        arm_dir: Vec2,
        /// 由外边界指向内边界的单位内法向（长 `w`）。
        inward: Vec2,
        /// 对应的内链断点下标（逆序内链拼接时锚定于 `inner_vtx`）。
        in_boundary: usize,
    },
}

impl RingPiece {
    #[inline]
    fn s_range(&self) -> (f64, f64) {
        match *self {
            Self::Span { s0, s1, .. } | Self::SharpHalf { s0, s1, .. } => (s0, s1),
        }
    }

    fn ribbon_bbox(&self, hull: &InnerHull, w: f64) -> KurboRect {
        match *self {
            Self::Span {
                cubic,
                q0,
                q1,
                in_seg_lo,
                in_seg_hi,
                ..
            } => {
                let mut bb = cubic.bounding_box();
                bb = bb.union_pt(q0).union_pt(q1);
                let segs = hull.inner_segs();
                if in_seg_lo < in_seg_hi && in_seg_hi <= segs.len() {
                    for seg in &segs[in_seg_lo..in_seg_hi] {
                        bb = bb.union(seg.cubic.bounding_box());
                    }
                }
                bb
            }
            Self::SharpHalf {
                outer_vtx,
                inner_vtx,
                ..
            } => {
                let _ = w;
                KurboRect::from_points(outer_vtx, inner_vtx)
            }
        }
    }
}

/// 构造按顺时针从 `s = 0` 出发覆盖整圈 `[0, total_len]` 的有序宏段序列。
fn build_ring_pieces(
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    hull: &InnerHull,
    w: f64,
    ang_weight: f64,
    use_sharp_miter: [bool; 4],
) -> (Vec<RingPiece>, f64) {
    let x0 = outer_rect.x0;
    let y0 = outer_rect.y0;
    let x1 = outer_rect.x1;
    let y1 = outer_rect.y1;
    let half = 0.5 * w;

    // 1. 收集外轮廓原始顺时针段（跳过由 `use_sharp_miter` 接管的 `[0, w]^2` 外直角段）。
    //    元组第 4 项记录归属外角编号（`Some(k)` 表示来自角 `k` 外曲线，`None` 表示直边）。
    let mut raw_segs: Vec<(CubicBez, bool, Option<usize>, Option<usize>)> = Vec::with_capacity(92);
    let push_line = |dst: &mut Vec<(CubicBez, bool, Option<usize>, Option<usize>)>,
                     a: KurboPoint,
                     b: KurboPoint| {
        if a.distance(b) > 1e-12 {
            let c1 = a.lerp(b, 1.0 / 3.0);
            let c2 = a.lerp(b, 2.0 / 3.0);
            dst.push((CubicBez::new(a, c1, c2, b), true, None, None));
        }
    };
    let push_corner_raw = |dst: &mut Vec<(CubicBez, bool, Option<usize>, Option<usize>)>,
                           k: usize| {
        if use_sharp_miter[k] {
            // 占位标记：稍后替换为 `SharpHalf` 对。
            let dummy = CubicBez::new(
                KurboPoint::ZERO,
                KurboPoint::ZERO,
                KurboPoint::ZERO,
                KurboPoint::ZERO,
            );
            dst.push((dummy, true, Some(k), Some(k)));
            return;
        }
        if is_sharp_corner(outer_clamped, k) {
            // 未启用斜切特化时（退化缝或相邻微角侵入）：相邻直边已直接交于外角顶点，走统一 Steiner 投影。
            return;
        }
        for cb in corner_shape_cubics(outer_rect, outer_clamped, k) {
            if cb.p0.distance(cb.p3) > 1e-12 {
                dst.push((cb, false, None, Some(k)));
            }
        }
    };

    let eff_rx = |k: usize| -> f64 {
        if use_sharp_miter[k] {
            w
        } else if is_sharp_corner(outer_clamped, k) {
            0.0
        } else {
            corner_radii_pair(outer_clamped, k).0
        }
    };
    let eff_ry = |k: usize| -> f64 {
        if use_sharp_miter[k] {
            w
        } else if is_sharp_corner(outer_clamped, k) {
            0.0
        } else {
            corner_radii_pair(outer_clamped, k).1
        }
    };

    // 顺时针顺序：Top -> TR -> Right -> BR -> Bottom -> BL -> Left -> TL。
    push_line(
        &mut raw_segs,
        KurboPoint::new(x0 + eff_rx(0), y0),
        KurboPoint::new(x1 - eff_rx(1), y0),
    );
    push_corner_raw(&mut raw_segs, 1);
    push_line(
        &mut raw_segs,
        KurboPoint::new(x1, y0 + eff_ry(1)),
        KurboPoint::new(x1, y1 - eff_ry(2)),
    );
    push_corner_raw(&mut raw_segs, 2);
    push_line(
        &mut raw_segs,
        KurboPoint::new(x1 - eff_rx(2), y1),
        KurboPoint::new(x0 + eff_rx(3), y1),
    );
    push_corner_raw(&mut raw_segs, 3);
    push_line(
        &mut raw_segs,
        KurboPoint::new(x0, y1 - eff_ry(3)),
        KurboPoint::new(x0, y0 + eff_ry(0)),
    );
    push_corner_raw(&mut raw_segs, 0);

    // 2. 收集全部内凸包 Voronoi 分界线（轴对齐）。
    let mut x_splits = Vec::with_capacity(6);
    let mut y_splits = Vec::with_capacity(6);
    match hull {
        InnerHull::Loop {
            inner_rect,
            irx,
            iry,
            ..
        } => {
            x_splits.push(inner_rect.x0 + irx[0]);
            x_splits.push(inner_rect.x1 - irx[1]);
            x_splits.push(inner_rect.x1 - irx[2]);
            x_splits.push(inner_rect.x0 + irx[3]);
            y_splits.push(inner_rect.y0 + iry[0]);
            y_splits.push(inner_rect.y0 + iry[1]);
            y_splits.push(inner_rect.y1 - iry[2]);
            y_splits.push(inner_rect.y1 - iry[3]);
        }
        InnerHull::HSeg {
            y_mid,
            x_min,
            x_max,
            ..
        } => {
            x_splits.push(*x_min);
            x_splits.push(*x_max);
            y_splits.push(*y_mid);
        }
        InnerHull::VSeg {
            x_mid,
            y_min,
            y_max,
            ..
        } => {
            x_splits.push(*x_mid);
            y_splits.push(*y_min);
            y_splits.push(*y_max);
        }
        InnerHull::Point { center, .. } => {
            x_splits.push(center.x);
            y_splits.push(center.y);
        }
    }

    // 3. 沿分界线细分所有非占位外段，并把 `s = 0` 环首旋转对齐。
    //    在 `Loop` 态中，外角 `k` 仅按自身及相邻角的分界线切分（跳过对角 `(k + 2) & 3` 的角框线），
    //    并把 `owner_corner` 传入 `classify_mid_target` 结合精确内曲线外侧余量杜绝任何对角劫持。
    let mut split_items: Vec<RawRingItem> = Vec::with_capacity(raw_segs.len() + 24);
    let mut x_local = Vec::with_capacity(4);
    let mut y_local = Vec::with_capacity(4);
    for (cb, is_line, sharp_k, owner_corner) in raw_segs {
        if let Some(k) = sharp_k {
            split_items.push(RawRingItem::Sharp(k));
        } else {
            let (xs, ys): (&[f64], &[f64]) = match (hull, owner_corner) {
                (InnerHull::Loop { .. }, Some(c)) if x_splits.len() == 4 && y_splits.len() == 4 => {
                    let opp = (c + 2) & 3;
                    x_local.clear();
                    y_local.clear();
                    for idx in 0..4 {
                        if idx != opp {
                            x_local.push(x_splits[idx]);
                            y_local.push(y_splits[idx]);
                        }
                    }
                    (&x_local, &y_local)
                }
                _ => (&x_splits, &y_splits),
            };
            for (sub, sub_line) in split_outer_cubic_by_lines(cb, is_line, xs, ys) {
                let mid = if sub_line {
                    sub.p0.lerp(sub.p3, 0.5)
                } else {
                    sub.eval(0.5)
                };
                let target = classify_mid_target(hull, mid, owner_corner);
                split_items.push(RawRingItem::Seg(sub, sub_line, target));
            }
        }
    }

    // 旋转使环首 `s = 0` 精确对齐顶边锚点：
    // - `use_sharp_miter[0]`：TL 出射半段在环首，入射半段在环尾；
    // - 其余形态：`s = 0` 对齐顶法向 `-π/2`（即 `x >= x_start` 的首段，`Point` 态为 `x >= cx, y <= cy`）。
    let start_idx = if use_sharp_miter[0] {
        // 先找到 `RawRingItem::Sharp(0)` 的位置，将其保留在环尾，环首插入 TL 出射半段。
        0usize
    } else {
        find_zero_phase_start(&split_items, hull)
    };
    if start_idx > 0 && start_idx < split_items.len() {
        split_items.rotate_left(start_idx);
    }

    // 4. 逐段累积精确 Steiner 弧长（`s_off = s_in + (w/2) * (phi - phi_start)`）或直角半段弧长。
    let mut pieces = Vec::with_capacity(split_items.len() + 8);
    let mut s_cur = 0.0_f64;
    let mut phi_cur = -FRAC_PI_2;
    let loop_corner_boundaries = match hull {
        InnerHull::Loop { corner_ranges, .. } => [
            corner_ranges[0].0,
            corner_ranges[1].0,
            corner_ranges[2].0,
            corner_ranges[3].0,
        ],
        _ => [0; 4],
    };

    let make_sharp_half = |k: usize, outgoing: bool, s0: f64| -> RingPiece {
        let (outer_vtx, inner_vtx, in_dir, out_dir, in_inward, out_inward) = match k {
            0 => (
                KurboPoint::new(x0, y0),
                KurboPoint::new(x0 + w, y0 + w),
                Vec2::new(0.0, -1.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(0.0, 1.0),
            ),
            1 => (
                KurboPoint::new(x1, y0),
                KurboPoint::new(x1 - w, y0 + w),
                Vec2::new(1.0, 0.0),
                Vec2::new(0.0, 1.0),
                Vec2::new(0.0, 1.0),
                Vec2::new(-1.0, 0.0),
            ),
            2 => (
                KurboPoint::new(x1, y1),
                KurboPoint::new(x1 - w, y1 - w),
                Vec2::new(0.0, 1.0),
                Vec2::new(-1.0, 0.0),
                Vec2::new(-1.0, 0.0),
                Vec2::new(0.0, -1.0),
            ),
            _ => (
                KurboPoint::new(x0, y1),
                KurboPoint::new(x0 + w, y1 - w),
                Vec2::new(-1.0, 0.0),
                Vec2::new(0.0, -1.0),
                Vec2::new(0.0, -1.0),
                Vec2::new(1.0, 0.0),
            ),
        };
        RingPiece::SharpHalf {
            corner: k,
            outgoing,
            s0,
            s1: s0 + half,
            outer_vtx,
            inner_vtx,
            arm_dir: if outgoing { out_dir } else { in_dir },
            inward: if outgoing { out_inward } else { in_inward },
            in_boundary: if k == 0 && outgoing {
                0
            } else {
                loop_corner_boundaries[k]
            },
        }
    };

    if use_sharp_miter[0] {
        pieces.push(make_sharp_half(0, true, s_cur));
        s_cur += half;
    }

    for item in split_items {
        match item {
            RawRingItem::Sharp(k) => {
                if k == 0 {
                    // TL 入射半段落在环尾 `[L - w/2, L]`。
                    pieces.push(make_sharp_half(0, false, s_cur));
                    s_cur += half;
                    phi_cur = 1.5 * PI;
                } else {
                    pieces.push(make_sharp_half(k, false, s_cur));
                    s_cur += half;
                    pieces.push(make_sharp_half(k, true, s_cur));
                    s_cur += half;
                    phi_cur = match k {
                        1 => 0.0,
                        2 => FRAC_PI_2,
                        _ => PI,
                    };
                }
            }
            RawRingItem::Seg(cb, is_line, target) => {
                // 若整条短子段双端均落于捏点容差球内，则无径向伸展、直接跳过且不扰动 `phi_cur`；
                // 仅对严格靠近捏点的单一端点启用单侧切线方向，杜绝双端反号造成 `±π` 假弧长或 `-2π` 相移。
                let (pin0, pin1) = if let Some((v, tol)) = hull.pinch_vertex_and_tol(target) {
                    let near0 = cb.p0.distance(v) <= tol;
                    let near1 = cb.p3.distance(v) <= tol;
                    if near0 && near1 {
                        continue;
                    }
                    (
                        near0.then(|| cubic_endpoint_pinch_dir(cb, is_line, true)),
                        near1.then(|| cubic_endpoint_pinch_dir(cb, is_line, false)),
                    )
                } else {
                    (None, None)
                };
                let mut h0 = hull.project_with_pinch_dir(cb.p0, target, phi_cur, pin0);
                h0.phi = unwrap_phi_forward(h0.phi, phi_cur);
                let mid = if is_line {
                    cb.p0.lerp(cb.p3, 0.5)
                } else {
                    cb.eval(0.5)
                };
                let hm = hull.project(mid, target, h0.phi);
                let h1 = hull.project_with_pinch_dir(cb.p3, target, hm.phi, pin1);
                let ds_in = (h1.s_in - h0.s_in).max(0.0);
                let dphi = (h1.phi - h0.phi).max(0.0);
                let len = ds_in + ang_weight * dphi;
                if len <= 1e-12 {
                    continue;
                }
                // 按 Gauss-Bonnet 连续极限计入跨零面积径向捏点段时的前向法向角跳变，
                // 保证 `HSeg`/`VSeg`/`Point` 总 Steiner 周长连续恒为 `L(∂H) + 2π·w_ang`。
                let jump_phi = (h0.phi - phi_cur).max(0.0);
                s_cur += ang_weight * jump_phi;
                let (in_seg_lo, in_seg_hi) = if h0.seg_idx != usize::MAX && h1.seg_idx != usize::MAX
                {
                    let lo = h0.seg_idx.min(h1.seg_idx);
                    let hi = (h0.seg_idx.max(h1.seg_idx) + 1).min(hull.inner_segs().len());
                    (lo, hi)
                } else {
                    (0, 0)
                };
                pieces.push(RingPiece::Span {
                    cubic: cb,
                    is_line,
                    target,
                    s0: s_cur,
                    s1: s_cur + len,
                    phi0: h0.phi,
                    phi1: h1.phi,
                    q0: h0.q,
                    q1: h1.q,
                    in_seg_lo,
                    in_seg_hi,
                });
                s_cur += len;
                phi_cur = h1.phi.max(phi_cur);
            }
        }
    }

    if !use_sharp_miter[0] && !pieces.is_empty() {
        let tail_phi = (1.5 * PI - phi_cur).max(0.0);
        s_cur += ang_weight * tail_phi;
    }

    (pieces, s_cur)
}

enum RawRingItem {
    Seg(CubicBez, bool, InnerTarget),
    Sharp(usize),
}

/// 定位 `s = 0`（顶法向 `-π/2` 起点）在 `split_items` 中的起始下标。
///
/// 任意凸外轮廓在 4 种 `InnerHull` 态下按顺时针均对应严格单调非降的循环区域秩 `0..R`；
/// 在唯一循环回绕跃降 `rank[prev] > rank[i]` 处切开旋转，即可保证哪怕椭圆微角 TL 越过
/// `LoopEdge(0)` 一直侵入 `LoopCorner(1)`（或 `HSegPart(1)` / `VSegPart(1)`），旋转后的
/// `pieces` 与内链索引 `InnerHit.seg_idx` 仍全局单调非降。
fn find_zero_phase_start(items: &[RawRingItem], hull: &InnerHull) -> usize {
    let n = items.len();
    if n <= 1 {
        return 0;
    }
    let item_rank = |item: &RawRingItem| -> u8 {
        match (hull, item) {
            (InnerHull::Loop { .. }, RawRingItem::Sharp(k)) => match *k {
                1 => 1,
                2 => 3,
                3 => 5,
                _ => 7,
            },
            (InnerHull::Loop { .. }, RawRingItem::Seg(_, _, target)) => match *target {
                InnerTarget::LoopEdge(0) => 0,
                InnerTarget::LoopCorner(1) => 1,
                InnerTarget::LoopEdge(1) => 2,
                InnerTarget::LoopCorner(2) => 3,
                InnerTarget::LoopEdge(2) => 4,
                InnerTarget::LoopCorner(3) => 5,
                InnerTarget::LoopEdge(3) => 6,
                InnerTarget::LoopCorner(0) => 7,
                _ => 0,
            },
            (InnerHull::HSeg { .. }, RawRingItem::Seg(_, _, InnerTarget::HSegPart(part))) => {
                (*part as u8).min(3)
            }
            (InnerHull::VSeg { .. }, RawRingItem::Seg(_, _, InnerTarget::VSegPart(part))) => {
                (*part as u8).min(4)
            }
            (InnerHull::Point { center, .. }, RawRingItem::Seg(cb, is_line, _)) => {
                let mid = if *is_line {
                    cb.p0.lerp(cb.p3, 0.5)
                } else {
                    cb.eval(0.5)
                };
                if mid.x >= center.x && mid.y <= center.y {
                    0
                } else if mid.x >= center.x {
                    1
                } else if mid.y >= center.y {
                    2
                } else {
                    3
                }
            }
            _ => 0,
        }
    };

    let mut best_idx = 0usize;
    let mut best_key = (u8::MAX, 0u8);
    let mut found_drop = false;
    for i in 0..n {
        let prev_r = item_rank(&items[(i + n - 1) % n]);
        let cur_r = item_rank(&items[i]);
        if prev_r > cur_r {
            let key = (cur_r, u8::MAX - prev_r);
            if !found_drop || key < best_key {
                found_drop = true;
                best_key = key;
                best_idx = i;
            }
        }
    }
    if found_drop { best_idx } else { 0 }
}

/// 在单个 `RingPiece::Span` 内单调反求 `s_target ∈ [s0, s1]` 对应的外参数 `t`、外点 `P` 与内命中 `InnerHit`。
fn invert_span_at_s(
    piece: RingPiece,
    hull: &InnerHull,
    ang_weight: f64,
    s_target: f64,
) -> (f64, KurboPoint, InnerHit) {
    let RingPiece::Span {
        cubic,
        is_line,
        target,
        s0,
        s1,
        phi0,
        phi1,
        ..
    } = piece
    else {
        unreachable!("invert_span_at_s only accepts RingPiece::Span");
    };
    let (pin0, pin1) = if let Some((v, tol)) = hull.pinch_vertex_and_tol(target) {
        let near0 = cubic.p0.distance(v) <= tol;
        let near1 = cubic.p3.distance(v) <= tol;
        (
            (near0 && !near1).then(|| cubic_endpoint_pinch_dir(cubic, is_line, true)),
            (near1 && !near0).then(|| cubic_endpoint_pinch_dir(cubic, is_line, false)),
        )
    } else {
        (None, None)
    };
    if s_target <= s0 + 1e-12 {
        let h = hull.project_with_pinch_dir(cubic.p0, target, phi0, pin0);
        return (0.0, cubic.p0, h);
    }
    if s_target >= s1 - 1e-12 {
        let h = hull.project_with_pinch_dir(cubic.p3, target, phi1, pin1);
        return (1.0, cubic.p3, h);
    }
    let h_start = hull.project_with_pinch_dir(cubic.p0, target, phi0, pin0);
    let eval_pt = |t: f64| -> KurboPoint {
        if is_line {
            cubic.p0.lerp(cubic.p3, t)
        } else {
            cubic.eval(t)
        }
    };
    // 直线投射到同向直边：恒速解析反求，零迭代。
    if is_line && (phi1 - phi0).abs() <= 1e-12 {
        let t = ((s_target - s0) / (s1 - s0)).clamp(0.0, 1.0);
        let p = eval_pt(t);
        let h = hull.project(p, target, phi0);
        return (t, p, h);
    }

    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut best_t = ((s_target - s0) / (s1 - s0)).clamp(0.0, 1.0);
    let mut best_p = eval_pt(best_t);
    let mut best_h = hull.project(best_p, target, phi0 + (phi1 - phi0) * best_t);

    for _ in 0..48 {
        let m = 0.5 * (lo + hi);
        let pm = eval_pt(m);
        let hint = phi0 + (phi1 - phi0) * m;
        let hm = hull.project(pm, target, hint);
        let sm =
            s0 + (hm.s_in - h_start.s_in).max(0.0) + ang_weight * (hm.phi - h_start.phi).max(0.0);
        best_t = m;
        best_p = pm;
        best_h = hm;
        if (sm - s_target).abs() <= 1e-11 || (hi - lo) <= 1e-13 {
            break;
        }
        if sm < s_target {
            lo = m;
        } else {
            hi = m;
        }
    }
    (best_t, best_p, best_h)
}

/// 在已按 `s0..s1` 排好序的 `pieces` 中二分定位包含 `s` 的段索引。
fn find_piece_at_s(pieces: &[RingPiece], s: f64, prefer_next: bool) -> usize {
    let n = pieces.len();
    if n <= 1 {
        return 0;
    }
    let mut lo = 0usize;
    let mut hi = n - 1;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let (_, s1) = pieces[mid].s_range();
        if (prefer_next && s1 <= s + 1e-12) || (!prefer_next && s1 < s - 1e-12) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// 向路径逆序追加内凸包从终点 `hit_b` 回到起点 `hit_a` 的精确曲线段（已处于 `hit_b.q`，末尾回到 `hit_a.q`）。
fn append_inner_chain_reversed(
    path: &mut BezPath,
    hull: &InnerHull,
    hit_a: InnerHit,
    hit_b: InnerHit,
    wraps_seam: bool,
) {
    let segs = hull.inner_segs();
    if segs.is_empty() || hit_a.seg_idx == usize::MAX || hit_b.seg_idx == usize::MAX {
        // `Point` 态：`hit_a.q == hit_b.q == center`，零段。
        return;
    }
    let n = segs.len();
    // 统一将端点表达为“位于某段内部 `(idx, t)`”或“位于段界点 `(boundary, 0.0)`”。
    let emit_rev_sub = |path: &mut BezPath, seg: InnerSeg, t_lo: f64, t_hi: f64| {
        if t_hi <= t_lo + 1e-12 {
            return;
        }
        if seg.is_line {
            let start = seg.eval(t_lo);
            path.line_to(start);
        } else {
            let sub = seg.cubic.subsegment(t_lo..t_hi);
            path.curve_to(sub.p2, sub.p1, sub.p0);
        }
    };

    if !wraps_seam {
        let b_idx = hit_b.seg_idx;
        let a_idx = hit_a.seg_idx;
        if !hit_b.at_vertex && !hit_a.at_vertex && b_idx == a_idx {
            if hit_b.t > hit_a.t + 1e-12 {
                emit_rev_sub(path, segs[b_idx], hit_a.t, hit_b.t);
            }
            return;
        }
        let mut cur_end = if hit_b.at_vertex {
            b_idx.min(n)
        } else {
            if hit_b.t > 1e-12 {
                emit_rev_sub(path, segs[b_idx], 0.0, hit_b.t);
            }
            b_idx
        };
        let stop_idx = if hit_a.at_vertex { a_idx.min(n) } else { a_idx };
        while cur_end > stop_idx + usize::from(!hit_a.at_vertex) {
            cur_end -= 1;
            emit_rev_sub(path, segs[cur_end], 0.0, 1.0);
        }
        if !hit_a.at_vertex && cur_end > a_idx {
            emit_rev_sub(path, segs[a_idx], hit_a.t, 1.0);
        }
    } else {
        // 跨 `s = 0` 接缝（`seam_fused`）：先从 `hit_b` 逆回内链起点 `0`，再从内链尾 `n` 逆回 `hit_a`。
        let mut cur_end = if hit_b.at_vertex {
            hit_b.seg_idx.min(n)
        } else {
            if hit_b.t > 1e-12 {
                emit_rev_sub(path, segs[hit_b.seg_idx], 0.0, hit_b.t);
            }
            hit_b.seg_idx
        };
        while cur_end > 0 {
            cur_end -= 1;
            emit_rev_sub(path, segs[cur_end], 0.0, 1.0);
        }
        let mut tail_end = n;
        let stop_idx = if hit_a.at_vertex {
            hit_a.seg_idx.min(n)
        } else {
            hit_a.seg_idx
        };
        while tail_end > stop_idx + usize::from(!hit_a.at_vertex) {
            tail_end -= 1;
            emit_rev_sub(path, segs[tail_end], 0.0, 1.0);
        }
        if !hit_a.at_vertex && tail_end > hit_a.seg_idx {
            emit_rev_sub(path, segs[hit_a.seg_idx], hit_a.t, 1.0);
        }
    }
}

/// 沿一条实线段区间 `[a, b]`（或跨缝双区间）发射单个严格顺时针闭合无自交轮廓至 `out`。
/// `tl_step_y == Some(y_cut)` 时合并 `k = last_k` 与 `k = 0` 在 TL 尖角内侧的重叠区并绕开外角缺口。
#[allow(clippy::too_many_arguments)]
fn emit_dash_polygon(
    out: &mut BezPath,
    pieces: &[RingPiece],
    hull: &InnerHull,
    w: f64,
    ang_weight: f64,
    ranges: &[(f64, f64)],
    wraps_seam: bool,
    tl_step_y: Option<f64>,
) {
    if ranges.is_empty() || pieces.is_empty() {
        return;
    }
    let half = 0.5 * w;

    // 采集全部穿过该实线段的连续局部片元（支持 `Span` 与 `SharpHalf` 任意混排）。
    #[derive(Clone, Copy)]
    enum DashSlice {
        Span {
            piece_idx: usize,
            t0: f64,
            t1: f64,
            p0: KurboPoint,
            p1: KurboPoint,
            h0: InnerHit,
            h1: InnerHit,
        },
        Sharp {
            piece: RingPiece,
            local_a: f64,
            local_b: f64,
        },
    }

    let mut slices: Vec<DashSlice> = Vec::with_capacity(8);
    let mut range_hits = 0usize;
    for &(ra, rb) in ranges {
        if rb <= ra + 1e-12 {
            continue;
        }
        let prev_len = slices.len();
        let p_lo = find_piece_at_s(pieces, ra, true);
        let p_hi = find_piece_at_s(pieces, rb, false);
        for (pi, &piece) in pieces.iter().enumerate().take(p_hi + 1).skip(p_lo) {
            let (ps0, ps1) = piece.s_range();
            let ca = ra.max(ps0);
            let cb = rb.min(ps1);
            if cb <= ca + 1e-12 {
                continue;
            }
            match piece {
                RingPiece::Span { .. } => {
                    let (t0, p0, h0) = invert_span_at_s(piece, hull, ang_weight, ca);
                    let (t1, p1, h1) = invert_span_at_s(piece, hull, ang_weight, cb);
                    if t1 > t0 + 1e-12 || p0.distance(p1) > 1e-12 || h0.q.distance(h1.q) > 1e-12 {
                        slices.push(DashSlice::Span {
                            piece_idx: pi,
                            t0,
                            t1,
                            p0,
                            p1,
                            h0,
                            h1,
                        });
                    }
                }
                RingPiece::SharpHalf { corner, .. } => {
                    if corner != 0 && cb <= ca + (1e-4_f64).min(0.01 * w) {
                        continue;
                    }
                    slices.push(DashSlice::Sharp {
                        piece,
                        local_a: (ca - ps0).clamp(0.0, half),
                        local_b: (cb - ps0).clamp(0.0, half),
                    });
                }
            }
        }
        if slices.len() > prev_len {
            range_hits += 1;
        }
    }
    if slices.is_empty() {
        return;
    }

    // 检查是否整条实线段完全落于同一外直角的单个半段内（纯轴对齐矩形特例）。
    if slices.len() == 1
        && let DashSlice::Sharp {
            piece:
                RingPiece::SharpHalf {
                    outgoing,
                    outer_vtx,
                    arm_dir,
                    inward,
                    ..
                },
            local_a,
            local_b,
        } = slices[0]
    {
        let (o0, o1) = if outgoing {
            (
                outer_vtx + arm_dir * (half + local_a),
                outer_vtx + arm_dir * (half + local_b),
            )
        } else {
            (
                outer_vtx - arm_dir * (w - local_a),
                outer_vtx - arm_dir * (w - local_b),
            )
        };
        let i1 = o1 + inward * w;
        let i0 = o0 + inward * w;
        out.move_to(o0);
        out.line_to(o1);
        out.line_to(i1);
        out.line_to(i0);
        out.close_path();
        return;
    }

    // 确定整条实线段的起止点、外边界顺时针发射序列、以及端点直角斜切步阶。
    // 规则（与 `sdf_quad_dashed.wgsl` 精确同源）：
    // - 若起点落于 `SharpHalf(outgoing = false)`（即实线在入射臂半段起步且跨过直角中线 `s_mid`），
    //   则该直角触发斜切，外边界经外角顶点绕行，内端帽带 6 顶点 L 形步阶；
    // - 若起点落于 `SharpHalf(outgoing = true)`（实线不跨 `s_mid`，仅从出射臂 `x = half + local_a` 起步），
    //   则起端为垂直于出射臂的精确 `Cap::Butt` 直线切口；
    // - 终点完全对称。
    let mut started = false;
    let mut last_outer_pt: Option<KurboPoint> = None;
    let mut start_hit_info: Option<InnerHit> = None;
    let mut end_hit_info: Option<InnerHit> = None;
    let mut start_cap_inner_pts: Vec<KurboPoint> = Vec::new();
    let mut end_cap_inner_pts: Vec<KurboPoint> = Vec::new();

    let n_slices = slices.len();
    for (idx, &sl) in slices.iter().enumerate() {
        let is_first = idx == 0;
        let is_last = idx + 1 == n_slices;
        match sl {
            DashSlice::Span {
                piece_idx,
                t0,
                t1,
                p0,
                p1,
                h0,
                h1,
            } => {
                let RingPiece::Span { cubic, is_line, .. } = pieces[piece_idx] else {
                    unreachable!();
                };
                if !started {
                    out.move_to(p0);
                    started = true;
                    start_hit_info = Some(h0);
                } else if last_outer_pt.is_some_and(|prev| prev.distance(p0) > 1e-9) {
                    // 桥接在 `build_ring_pieces` 中被跳过的前置零弧长径向直线段（如退化捏点处斜角边），
                    // 保证外轮廓连续不短切有效边框三角形。
                    out.line_to(p0);
                }
                if is_line {
                    out.line_to(p1);
                } else {
                    let sub = cubic.subsegment(t0..t1);
                    out.curve_to(sub.p1, sub.p2, sub.p3);
                }
                last_outer_pt = Some(p1);
                end_hit_info = Some(h1);
            }
            DashSlice::Sharp {
                piece:
                    RingPiece::SharpHalf {
                        corner,
                        outgoing,
                        outer_vtx,
                        inner_vtx,
                        arm_dir,
                        inward,
                        in_boundary,
                        ..
                    },
                local_a,
                local_b,
            } => {
                let corner_hit = InnerHit {
                    q: inner_vtx,
                    s_in: 0.0,
                    phi: 0.0,
                    seg_idx: in_boundary,
                    t: 0.0,
                    at_vertex: true,
                };
                if !outgoing {
                    // 入射臂半段 `[s_mid - half, s_mid]`。
                    let crosses_corner = !is_last
                        && matches!(
                            slices[idx + 1],
                            DashSlice::Sharp {
                                piece: RingPiece::SharpHalf {
                                    corner: nc,
                                    outgoing: true,
                                    ..
                                },
                                ..
                            } if nc == corner
                        );
                    let start_pt = outer_vtx - arm_dir * (w - local_a);
                    if !started {
                        out.move_to(start_pt);
                        started = true;
                        start_hit_info = Some(corner_hit);
                        if crosses_corner && local_a > 1e-9 {
                            // 实线在入射臂半段内起步并跨过直角：精确 6 顶点 L 形步阶（返回顺序为内顶点 -> 内臂中线 -> 切口点）。
                            let mid_arm_inner = inner_vtx - inward * half;
                            let step_corner = start_pt + inward * half;
                            start_cap_inner_pts.push(mid_arm_inner);
                            start_cap_inner_pts.push(step_corner);
                        } else if !crosses_corner {
                            start_cap_inner_pts.push(start_pt + inward * w);
                        }
                    } else if last_outer_pt.is_some_and(|prev| prev.distance(start_pt) > 1e-9) {
                        out.line_to(start_pt);
                    }
                    if crosses_corner {
                        if corner == 0
                            && let Some(y_cut) = tl_step_y
                        {
                            out.line_to(KurboPoint::new(outer_vtx.x, y_cut));
                            out.line_to(KurboPoint::new(outer_vtx.x + half, y_cut));
                            let top_step = KurboPoint::new(outer_vtx.x + half, outer_vtx.y);
                            out.line_to(top_step);
                            last_outer_pt = Some(top_step);
                        } else {
                            out.line_to(outer_vtx);
                            last_outer_pt = Some(outer_vtx);
                        }
                    } else {
                        // 止于入射臂半段内（不跨 `s_mid`）：精确 `Cap::Butt` 直线端帽。
                        let end_pt = outer_vtx - arm_dir * (w - local_b);
                        out.line_to(end_pt);
                        last_outer_pt = Some(end_pt);
                        end_cap_inner_pts.push(end_pt + inward * w);
                    }
                    end_hit_info = Some(corner_hit);
                } else {
                    // 出射臂半段 `[s_mid, s_mid + half]`。
                    let came_from_corner = !is_first
                        && matches!(
                            slices[idx - 1],
                            DashSlice::Sharp {
                                piece: RingPiece::SharpHalf {
                                    corner: pc,
                                    outgoing: false,
                                    ..
                                },
                                ..
                            } if pc == corner
                        );
                    if !came_from_corner {
                        // 从出射臂起端起步（不跨 `s_mid`）：精确 `Cap::Butt` 直线端帽。
                        let start_pt = outer_vtx + arm_dir * (half + local_a);
                        if !started {
                            out.move_to(start_pt);
                            started = true;
                            start_hit_info = Some(corner_hit);
                            start_cap_inner_pts.push(start_pt + inward * w);
                        } else if last_outer_pt.is_some_and(|prev| prev.distance(start_pt) > 1e-9) {
                            out.line_to(start_pt);
                        }
                    }
                    let end_pt = outer_vtx + arm_dir * (half + local_b);
                    out.line_to(end_pt);
                    last_outer_pt = Some(end_pt);
                    if is_last && came_from_corner && local_b < half - 1e-9 {
                        // 实线跨过直角并止于出射臂半段内：精确 6 顶点 L 形端帽步阶。
                        let step_corner = end_pt + inward * half;
                        let mid_arm_inner = inner_vtx - inward * half;
                        end_cap_inner_pts.push(step_corner);
                        end_cap_inner_pts.push(mid_arm_inner);
                    } else if is_last && !came_from_corner {
                        end_cap_inner_pts.push(end_pt + inward * w);
                    }
                    end_hit_info = Some(corner_hit);
                }
            }
            DashSlice::Sharp { .. } => unreachable!(),
        }
    }

    let (Some(hit_a), Some(hit_b)) = (start_hit_info, end_hit_info) else {
        return;
    };
    // 末端切口 -> 内轮廓逆序回溯 -> 始端步阶 -> 闭合。
    for &pt in &end_cap_inner_pts {
        out.line_to(pt);
    }
    out.line_to(hit_b.q);
    let effective_wraps_seam = wraps_seam && range_hits >= 2;
    append_inner_chain_reversed(out, hull, hit_a, hit_b, effective_wraps_seam);
    for &pt in &start_cap_inner_pts {
        out.line_to(pt);
    }
    out.close_path();
}

/// 沿单条长宏段（直线或单调外角三次贝塞尔）计算与 `vis` 相交的参数区间 `[s_lo, s_hi]`（$O(1)$ 精确解析裁剪，供 `33.5M px` 盒使用）。
fn clip_span_to_visible_s(
    piece: RingPiece,
    hull: &InnerHull,
    w: f64,
    ang_weight: f64,
    vis: KurboRect,
) -> Option<(f64, f64)> {
    let bb = piece.ribbon_bbox(hull, w);
    if bb.x1 < vis.x0 || bb.x0 > vis.x1 || bb.y1 < vis.y0 || bb.y0 > vis.y1 {
        return None;
    }
    let (s0, s1) = piece.s_range();
    let RingPiece::Span {
        cubic,
        is_line,
        target,
        phi0,
        phi1,
        q0,
        q1,
        ..
    } = piece
    else {
        return Some((s0, s1));
    };
    if (s1 - s0) <= 10.0 * w {
        return Some((s0, s1));
    }
    let mid_pt = if is_line {
        cubic.p0.lerp(cubic.p3, 0.5)
    } else {
        cubic.eval(0.5)
    };
    let h_mid = hull.project(mid_pt, target, 0.5 * (phi0 + phi1));
    let max_thick = cubic
        .p0
        .distance(q0)
        .max(cubic.p3.distance(q1))
        .max(mid_pt.distance(h_mid.q))
        .max(w);
    // 若带状厚度接近段长（如退化缝/点态下极窄斜角），直接保留整段避免过紧裁剪。
    if max_thick * 2.0 >= (s1 - s0) {
        return Some((s0, s1));
    }
    let pad = max_thick * 1.5 + w;
    let vis_pad = vis.inflate(pad, pad);
    let tx = monotonic_cubic_interval_1d(
        cubic.p0.x, cubic.p1.x, cubic.p2.x, cubic.p3.x, vis_pad.x0, vis_pad.x1,
    )?;
    let ty = monotonic_cubic_interval_1d(
        cubic.p0.y, cubic.p1.y, cubic.p2.y, cubic.p3.y, vis_pad.y0, vis_pad.y1,
    )?;
    let t_lo = tx.0.max(ty.0);
    let t_hi = tx.1.min(ty.1);
    if t_hi < t_lo {
        return None;
    }
    if is_line && (phi1 - phi0).abs() <= 1e-12 {
        let len = s1 - s0;
        return Some((s0 + len * t_lo, s0 + len * t_hi));
    }
    let d0 = cubic_endpoint_pinch_dir(cubic, is_line, true);
    let h_start = hull.project_with_pinch_dir(cubic.p0, target, phi0, Some(d0));
    let eval_s = |t: f64| -> f64 {
        let pt = if is_line {
            cubic.p0.lerp(cubic.p3, t)
        } else {
            cubic.eval(t)
        };
        let h = hull.project(pt, target, phi0 + (phi1 - phi0) * t);
        (s0 + (h.s_in - h_start.s_in).max(0.0) + ang_weight * (h.phi - h_start.phi).max(0.0))
            .clamp(s0, s1)
    };
    let s_lo = if t_lo <= 1e-12 { s0 } else { eval_s(t_lo) };
    let s_hi = if t_hi >= 1.0 - 1e-12 {
        s1
    } else {
        eval_s(t_hi)
    };
    (s_hi > s_lo + 1e-12).then_some((s_lo, s_hi))
}

/// 构造闭合均匀凸虚线环的单次 `Fill::NonZero` 精确路径（零 `ring_clip`、零 `pad`、零二次抗锯齿）。
///
/// 返回 `None` 表示不可分辨或超 `MAX_BORDER_DASHES` 预算，调用方应退化为占空比均值填充。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_convex_dashed_ring_path(
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    inner_rect: KurboRect,
    inner_corners: CornerRadii,
    w: f64,
    dash_pattern: [f64; 2],
    dash_period: f64,
    visible_local_clip: Option<KurboRect>,
) -> Option<BezPath> {
    let (ox, oy) = (outer_rect.x0, outer_rect.y0);
    let width = outer_rect.width();
    let height = outer_rect.height();
    if !ox.is_finite()
        || !oy.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || width <= w
        || height <= w
        || !w.is_finite()
        || w <= 0.0
        || dash_period <= 0.0
    {
        return None;
    }
    // 归一化到局部原点 `(0, 0, width, height)` 计算几何并在输出时平移回世界坐标，
    // 消除大滚动/大坐标偏移下 `f64` ULP 超过退化捏点容差引起的平移不变量破坏。
    let translate = ox != 0.0 || oy != 0.0;
    let outer_rect = if translate {
        KurboRect::new(0.0, 0.0, width, height)
    } else {
        outer_rect
    };
    let inner_rect = if translate {
        super::super::shape::inset_rect(outer_rect, w, w, w, w)
    } else {
        inner_rect
    };
    let inner_corners = if translate {
        inner_corners.clamp_overlap(inner_rect.width(), inner_rect.height())
    } else {
        inner_corners
    };
    let visible_local_clip = if translate {
        visible_local_clip.map(|v| KurboRect::new(v.x0 - ox, v.y0 - oy, v.x1 - ox, v.y1 - oy))
    } else {
        visible_local_clip
    };
    let finish = |mut p: BezPath| -> BezPath {
        if translate && !p.elements().is_empty() {
            p.apply_affine(Affine::translate((ox, oy)));
        }
        p
    };
    let two_w = 2.0 * w;
    let sharp = [0, 1, 2, 3].map(|k| is_sharp_corner(outer_clamped, k));
    let all_four_sharp = sharp.iter().all(|&s| s);
    let use_sharp_miter = if all_four_sharp && width >= two_w && height >= two_w {
        [true; 4]
    } else if width > two_w && height > two_w {
        let rx = [0, 1, 2, 3].map(|k| {
            if sharp[k] {
                0.0
            } else {
                corner_radii_pair(outer_clamped, k).0
            }
        });
        let ry = [0, 1, 2, 3].map(|k| {
            if sharp[k] {
                0.0
            } else {
                corner_radii_pair(outer_clamped, k).1
            }
        });
        [
            sharp[0] && rx[1] <= width - w + 1e-9 && ry[3] <= height - w + 1e-9,
            sharp[1] && rx[0] <= width - w + 1e-9 && ry[2] <= height - w + 1e-9,
            sharp[2] && rx[3] <= width - w + 1e-9 && ry[1] <= height - w + 1e-9,
            sharp[3] && rx[2] <= width - w + 1e-9 && ry[0] <= height - w + 1e-9,
        ]
    } else {
        [false; 4]
    };

    let hull = InnerHull::build(
        outer_rect,
        outer_clamped,
        inner_rect,
        inner_corners,
        w,
        all_four_sharp,
    );
    // 形态 4（中心单点 `W <= 2w && H <= 2w`）下真实中线盒周长随盒尺寸趋零，将角权重限制在真实中线周长
    // `L_mid / 2π` 与 `w / 2` 的较小值，避免小盒（如 `7×7, w=4`，`L_mid = 12 <= 3w`）被固定 `πw` 凿出虚假扇形缝。
    let ang_weight = if matches!(hull, InnerHull::Point { .. }) {
        let half = 0.5 * w;
        let mid_rect = super::super::shape::inset_rect(outer_rect, half, half, half, half);
        let mid_corners = outer_clamped
            .inset(half, half, half, half)
            .clamp_overlap(mid_rect.width(), mid_rect.height());
        let l_mid: f64 = build_uniform_centerline_pieces(outer_rect, mid_rect, mid_corners)
            .iter()
            .map(CenterPiece::length)
            .sum();
        if l_mid.is_finite() && l_mid > 0.0 {
            (l_mid / std::f64::consts::TAU).min(half)
        } else {
            half
        }
    } else {
        0.5 * w
    };
    let (pieces, total_len) = build_ring_pieces(
        outer_rect,
        outer_clamped,
        &hull,
        w,
        ang_weight,
        use_sharp_miter,
    );
    if !total_len.is_finite() || total_len <= 1e-12 || pieces.is_empty() {
        return Some(BezPath::new());
    }

    let dash_on = dash_pattern[0];
    let max_vis_len = (MAX_BORDER_DASHES as f64) * dash_period;

    // 1. 精确带状包围盒视口裁剪（无视口时保留全圈 `[0, total_len]`）。
    let mut vis_ranges: Vec<(f64, f64)> = Vec::new();
    match visible_local_clip {
        None => {
            if total_len > max_vis_len {
                return None;
            }
            vis_ranges.push((0.0, total_len));
        }
        Some(vis) => {
            for &piece in &pieces {
                if let Some((a, b)) = clip_span_to_visible_s(piece, &hull, w, ang_weight, vis)
                    && b > a + 1e-12
                {
                    if let Some(last) = vis_ranges.last_mut()
                        && a <= last.1 + 1e-9
                    {
                        last.1 = last.1.max(b);
                    } else {
                        vis_ranges.push((a, b));
                    }
                }
            }
            if vis_ranges.is_empty() {
                return Some(BezPath::new());
            }
            let vis_len: f64 = vis_ranges.iter().map(|(a, b)| b - a).sum();
            if !vis_len.is_finite() || vis_len > max_vis_len {
                return None;
            }
        }
    }

    // 2. 全圈仅一段实线（`total_len <= dash_on + seam_eps`，与 Tier-0 接缝容差对齐并在极小缩放下按 `0.01w` 缩放）：
    //    发射完整闭合环带（外 CW + 内 CCW），同时杜绝 `last_k == 0` 触发 `seam_fused` 重复描边。
    let seam_eps = (1e-4_f64).min(0.01 * w);
    if total_len <= dash_on + seam_eps {
        return Some(finish(build_solid_convex_ring_path(
            outer_rect,
            outer_clamped,
            &hull,
        )));
    }

    // 3. 枚举全部与 `vis_ranges` 相交的活跃实线段（含 `seam_fused` 与 TL 尖角重叠阶梯合并）。
    let end_phase = total_len.rem_euclid(dash_period);
    let last_k = ((total_len - 1e-9) / dash_period).floor().max(0.0) as u64;
    let seam_fused = last_k > 0 && end_phase > seam_eps && end_phase <= dash_on + seam_eps;
    let tl_sharp_overlap = !seam_fused
        && use_sharp_miter[0]
        && end_phase > dash_on + seam_eps
        && end_phase < dash_on + 0.5 * w - 1e-9;

    // `last_k == 0` 且触发 TL 尖角重叠时发射外 CW（绕开外角缺口）+ 内 CCW 两条无自交简洁轮廓。
    if tl_sharp_overlap && last_k == 0 {
        let y_cut = outer_rect.y0 + w - (0.5 * w - (end_phase - dash_on));
        return Some(finish(build_tl_step_full_ring_path(
            outer_rect, &pieces, &hull, w, y_cut,
        )));
    }

    let mut emitted_dashes = 0usize;
    let mut path = BezPath::new();
    let merge_seam = seam_fused || tl_sharp_overlap;
    let first_k_min = if merge_seam { 1u64 } else { 0u64 };
    let last_k_max = if merge_seam {
        last_k.saturating_sub(1)
    } else {
        last_k
    };

    if merge_seam {
        let tail_start = (last_k as f64) * dash_period;
        let tail_end = if seam_fused {
            total_len
        } else {
            (tail_start + dash_on).min(total_len)
        };
        let tl_step_y =
            tl_sharp_overlap.then_some(outer_rect.y0 + w - (0.5 * w - (end_phase - dash_on)));
        let head_end = dash_on.min(total_len);
        let touches_vis = vis_ranges
            .iter()
            .any(|&(va, vb)| vb >= tail_start - 1e-9 || va <= head_end + 1e-9);
        if touches_vis {
            emit_dash_polygon(
                &mut path,
                &pieces,
                &hull,
                w,
                ang_weight,
                &[(tail_start, tail_end), (0.0, head_end)],
                true,
                tl_step_y,
            );
            emitted_dashes += 1;
        }
    }

    let mut last_emitted_k: Option<u64> = None;
    for &(va, vb) in &vis_ranges {
        let k_start = ((va - dash_on) / dash_period).floor().max(0.0) as u64;
        let k_end = (vb / dash_period).floor().max(0.0) as u64;
        let lo_k = k_start.max(first_k_min);
        let hi_k = k_end.min(last_k_max);
        if lo_k > hi_k {
            continue;
        }
        for k in lo_k..=hi_k {
            if last_emitted_k == Some(k) {
                continue;
            }
            let a = (k as f64) * dash_period;
            let b = (a + dash_on).min(total_len);
            if b <= va - 1e-9 || a >= vb + 1e-9 {
                continue;
            }
            emitted_dashes += 1;
            if emitted_dashes > MAX_BORDER_DASHES {
                return None;
            }
            emit_dash_polygon(
                &mut path,
                &pieces,
                &hull,
                w,
                ang_weight,
                &[(a, b)],
                false,
                None,
            );
            last_emitted_k = Some(k);
        }
    }

    Some(finish(path))
}

/// 当 `last_k == 0` 且 `!seam_fused && use_sharp_miter[0] && dash_on < end_phase < dash_on + 0.5w` 时，
/// 发射绕开未斜切 TL 外角缺口的外 CW 轮廓与内孔 CCW 轮廓（彻底消除 8 字自交）。
fn build_tl_step_full_ring_path(
    outer_rect: KurboRect,
    pieces: &[RingPiece],
    hull: &InnerHull,
    w: f64,
    y_cut: f64,
) -> BezPath {
    let half = 0.5 * w;
    let (x0, y0) = (outer_rect.x0, outer_rect.y0);
    let mut path = BezPath::new();
    let start = KurboPoint::new(x0 + half, y0);
    path.move_to(start);
    let mut last_outer_pt = start;
    for &piece in pieces {
        match piece {
            RingPiece::SharpHalf {
                corner: 0,
                outgoing: false,
                ..
            } => {
                path.line_to(KurboPoint::new(x0, y_cut));
                let step = KurboPoint::new(x0 + half, y_cut);
                path.line_to(step);
                last_outer_pt = step;
            }
            RingPiece::SharpHalf {
                outgoing: false,
                outer_vtx,
                ..
            } => {
                path.line_to(outer_vtx);
                last_outer_pt = outer_vtx;
            }
            RingPiece::SharpHalf {
                outgoing: true,
                outer_vtx,
                arm_dir,
                ..
            } => {
                let pt = outer_vtx + arm_dir * w;
                path.line_to(pt);
                last_outer_pt = pt;
            }
            RingPiece::Span { cubic, is_line, .. } => {
                if last_outer_pt.distance(cubic.p0) > 1e-9 {
                    path.line_to(cubic.p0);
                }
                if is_line {
                    path.line_to(cubic.p3);
                } else {
                    path.curve_to(cubic.p1, cubic.p2, cubic.p3);
                }
                last_outer_pt = cubic.p3;
            }
        }
    }
    path.close_path();
    append_inner_loop_ccw(&mut path, hull);
    path
}

/// 当整圈均处于实线（`total_len <= dash_on + seam_eps`）时，用精确外 CW + 内 CCW（NonZero）填充完整环带。
fn build_solid_convex_ring_path(
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    hull: &InnerHull,
) -> BezPath {
    let mut path = super::super::shape::build_rounded_rect_path(outer_rect, outer_clamped);
    append_inner_loop_ccw(&mut path, hull);
    path
}

/// 绘制闭合均匀凸虚线边框（单次 `Fill::NonZero` 绘制、零 `ring_clip`、零 `pad`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_uniform_dashed_convex<S: PaintSink>(
    target: &mut S,
    outer_rect: KurboRect,
    outer_clamped: CornerRadii,
    inner_rect: KurboRect,
    inner_corners: CornerRadii,
    w: f64,
    paint: [u8; 4],
    dash_pattern: [f64; 2],
    dash_period: f64,
    duty: f32,
    visible_local_clip: Option<KurboRect>,
    fill_ring_duty: &dyn Fn(&mut S, f32),
) {
    let Some(path) = build_convex_dashed_ring_path(
        outer_rect,
        outer_clamped,
        inner_rect,
        inner_corners,
        w,
        dash_pattern,
        dash_period,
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
