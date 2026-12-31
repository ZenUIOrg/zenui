//! Tier-1A 凸环虚线精确外法向锥直接切片（无 `ring_clip`、无 `pad`、无二次抗锯齿）。
//!
//! 对所有闭合均匀凸虚线边框（`W > w && H > w`、四角均凸且未发生内盒越界），按外边界
//! 顺时针直接向精确内凸包 $\Omega_{\mathrm{in}}^{\mathrm{eff}}$ 投影：
//! - 曲线角严格在 `superellipse::corner_shape_cubics` 上做平移保护牛顿投影，并以
//!   Steiner 平行偏移弧长 $s_{\mathrm{off}} = s_{\mathrm{in}}(Q) + \frac{w}{2}\phi(\mathbf{n})$
//!   参数化，保证与 Tier-0 GPU `sdf_quad_dashed.wgsl` 误差 $\le 1\text{ LSB}$；
//! - 合法直角外角使用精确 `Cap::Butt + Join::Miter` 折角多边形，与直边无缝拼接；
//! - 支持全部四种内孔态（开孔、水平缝、垂直缝、中心点）及 $O(1)$ 带状包围盒视口裁剪。

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use vello_common::kurbo::{
    BezPath, CubicBez, ParamCurve, ParamCurveArclen, ParamCurveDeriv, Point as KurboPoint,
    Rect as KurboRect, Vec2,
};

use super::super::super::shape::CornerRadii;
use super::super::super::superellipse::corner_shape_cubics;
use super::super::cubic_arc_acc;

/// 判断单角外轮廓是否为几何直角（零半径或 `square`）。
#[inline]
pub(super) fn is_sharp_corner(corners: CornerRadii, corner: usize) -> bool {
    let (rx, ry) = corner_radii_pair(corners, corner);
    let shape = corner_shape(corners, corner);
    rx <= 0.0 || ry <= 0.0 || shape.is_square()
}

#[inline]
pub(super) fn corner_radii_pair(corners: CornerRadii, corner: usize) -> (f64, f64) {
    match corner {
        0 => corners.tl,
        1 => corners.tr,
        2 => corners.br,
        _ => corners.bl,
    }
}

#[inline]
fn corner_shape(corners: CornerRadii, corner: usize) -> zenui_style::cascade::CornerShapeVal {
    match corner {
        0 => corners.shapes.top_left,
        1 => corners.shapes.top_right,
        2 => corners.shapes.bottom_right,
        _ => corners.shapes.bottom_left,
    }
}

/// 在单调三次贝塞尔上求解 `x(t) == target` 或 `y(t) == target` 的精确参数 `t ∈ [0, 1]`。
pub(super) fn solve_monotonic_coord(cb: CubicBez, target: f64, is_x: bool) -> Option<f64> {
    let (p0, p1, p2, p3) = if is_x {
        (cb.p0.x, cb.p1.x, cb.p2.x, cb.p3.x)
    } else {
        (cb.p0.y, cb.p1.y, cb.p2.y, cb.p3.y)
    };
    let (lo, hi) = if p0 <= p3 { (p0, p3) } else { (p3, p0) };
    if target < lo - 1e-12 || target > hi + 1e-12 {
        return None;
    }
    let inc = p3 >= p0;
    if (target - p0).abs() <= 1e-12 {
        return Some(0.0);
    }
    if (target - p3).abs() <= 1e-12 {
        return Some(1.0);
    }
    let eval = |t: f64| -> f64 {
        let u = 1.0 - t;
        u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
    };
    let (mut a, mut b) = (0.0_f64, 1.0_f64);
    for _ in 0..56 {
        let m = 0.5 * (a + b);
        let vm = eval(m);
        if (inc && vm < target) || (!inc && vm > target) {
            a = m;
        } else {
            b = m;
        }
    }
    Some(0.5 * (a + b))
}

/// 求单角外轮廓曲线链与水平线 `y = y_val`（`is_x == false`）或垂直线 `x = x_val`（`is_x == true`）的交点另一轴坐标。
fn corner_chain_axis_cross(cubics: &[CubicBez], coord: f64, is_x: bool) -> Option<f64> {
    for &cb in cubics {
        if let Some(t) = solve_monotonic_coord(cb, coord, is_x) {
            let pt = cb.eval(t);
            return Some(if is_x { pt.y } else { pt.x });
        }
    }
    None
}

/// 内凸包单段（顺时针闭合链上的直线或三次贝塞尔，均预存累计内弧长）。
#[derive(Clone, Copy, Debug)]
pub(super) struct InnerSeg {
    pub(super) cubic: CubicBez,
    pub(super) is_line: bool,
    s0: f64,
    s1: f64,
}

impl InnerSeg {
    fn line(a: KurboPoint, b: KurboPoint, s0: f64) -> Self {
        let len = a.distance(b);
        let c1 = a.lerp(b, 1.0 / 3.0);
        let c2 = a.lerp(b, 2.0 / 3.0);
        Self {
            cubic: CubicBez::new(a, c1, c2, b),
            is_line: true,
            s0,
            s1: s0 + len,
        }
    }

    fn curve(cb: CubicBez, s0: f64) -> Self {
        let len = cb.arclen(cubic_arc_acc(cb));
        Self {
            cubic: cb,
            is_line: false,
            s0,
            s1: s0 + len,
        }
    }

    #[inline]
    pub(super) fn eval(&self, t: f64) -> KurboPoint {
        if self.is_line {
            self.cubic.p0.lerp(self.cubic.p3, t)
        } else {
            self.cubic.eval(t)
        }
    }

    #[inline]
    fn arclen_at(&self, t: f64) -> f64 {
        let tc = t.clamp(0.0, 1.0);
        if self.is_line {
            self.s0 + (self.s1 - self.s0) * tc
        } else if tc <= 0.0 {
            self.s0
        } else if tc >= 1.0 {
            self.s1
        } else {
            let sub = self.cubic.subsegment(0.0..tc);
            self.s0 + sub.arclen(cubic_arc_acc(sub))
        }
    }
}

/// 精确内凸包 $\Omega_{\mathrm{in}}^{\mathrm{eff}}$ 的四种拓扑形态。
pub(super) enum InnerHull {
    /// 形态 1：`W > 2w && H > 2w`（或四直角 `W >= 2w && H >= 2w`）开孔闭合环。
    Loop {
        segs: Vec<InnerSeg>,
        /// 四条直边在内链中的起止索引（空范围表示零长直边）：`[top, right, bottom, left]`。
        edge_idx: [Option<usize>; 4],
        /// 四角曲线在内链中的范围（空范围表示尖内角顶点）：`[tl, tr, br, bl]`。
        corner_ranges: [(usize, usize); 4],
        /// 四角尖内角顶点与锚定内弧长（当 `corner_ranges[k]` 为空时使用）。
        corner_vertices: [(KurboPoint, f64); 4],
        /// 内盒边界坐标 `[in_x0, in_y0, in_x1, in_y1]` 及四角内半径。
        inner_rect: KurboRect,
        irx: [f64; 4],
        iry: [f64; 4],
        total_in_len: f64,
    },
    /// 形态 2：`H <= 2w < W` 居中水平缝 `[x_min, x_max] × {y_mid}`。
    HSeg {
        y_mid: f64,
        x_min: f64,
        x_max: f64,
        segs: [InnerSeg; 2],
        total_in_len: f64,
        pinch_tol: f64,
    },
    /// 形态 3：`W <= 2w < H` 居中垂直缝 `{x_mid} × [y_min, y_max]`。
    VSeg {
        x_mid: f64,
        y_min: f64,
        y_max: f64,
        segs: [InnerSeg; 2],
        total_in_len: f64,
        pinch_tol: f64,
    },
    /// 形态 4：退化为中心单点 `(cx, cy)`（定理 0 保证恒在 $\Omega_{\mathrm{out}}^{\mathrm{cubic}}$ 内）。
    Point { center: KurboPoint, pinch_tol: f64 },
}

/// 在内凸包上的精确投影命中点。
#[derive(Clone, Copy, Debug)]
pub(super) struct InnerHit {
    pub(super) q: KurboPoint,
    /// 内弧长 $s_{\mathrm{in}}(Q) \in [0, L_{\mathrm{in}}]$（`Point` 态为 0）。
    pub(super) s_in: f64,
    /// 展开后的顺时针外法向极角（弧度，`top = -π/2` 起单调递增至 `3π/2`）。
    pub(super) phi: f64,
    /// 内链定位：`(seg_idx, t)`；`seg_idx == usize::MAX` 表示无内链段（仅 `Point` 态）。
    pub(super) seg_idx: usize,
    pub(super) t: f64,
    /// 若落在零长内角顶点/缝端点，记录该顶点在内链上的边界插入位置 `vertex_seg_boundary`
    /// （使得逆序回溯内链时精确衔接相邻段端点，零 1-ULP 裂缝）。
    pub(super) at_vertex: bool,
}

/// 在单条凸三次贝塞尔上对 $g(t) = (C(t) - P) \cdot C'(t) = 0$ 做平移保护牛顿求根。
///
/// 先将控制点整体平移 `-P` 消除大坐标（`33.5M px`）下的有效位抵消，
/// 每次迭代先检收敛再更新 `t`，最多 56 步（通常 5–8 步收敛至 52 位精度）。
fn project_onto_cubic(cb: CubicBez, p: KurboPoint) -> (f64, KurboPoint, f64) {
    let p0 = cb.p0 - p;
    let p1 = cb.p1 - p;
    let p2 = cb.p2 - p;
    let p3 = cb.p3 - p;
    let shifted = CubicBez::new(
        KurboPoint::new(p0.x, p0.y),
        KurboPoint::new(p1.x, p1.y),
        KurboPoint::new(p2.x, p2.y),
        KurboPoint::new(p3.x, p3.y),
    );
    let d1 = shifted.deriv();
    let d2 = d1.deriv();

    let eval_g = |t: f64| -> (f64, f64) {
        let c = shifted.eval(t).to_vec2();
        let dc = d1.eval(t).to_vec2();
        let ddc = d2.eval(t).to_vec2();
        (c.dot(dc), dc.hypot2() + c.dot(ddc))
    };

    let (g0, _) = eval_g(0.0);
    if g0 >= 0.0 {
        return (0.0, cb.p0, p0.hypot2());
    }
    let (g1, _) = eval_g(1.0);
    if g1 <= 0.0 {
        return (1.0, cb.p3, p3.hypot2());
    }

    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut t = (-g0 / (g1 - g0)).clamp(0.05, 0.95);
    let scale = (p0.hypot2().max(p3.hypot2())).max(1.0);
    let g_tol = 1e-13 * scale;

    for _ in 0..56 {
        let (gv, dg) = eval_g(t);
        if gv.abs() <= g_tol || (hi - lo) <= 1e-14 {
            break;
        }
        if gv < 0.0 {
            lo = t;
        } else {
            hi = t;
        }
        let next = if dg > 1e-24 {
            let cand = t - gv / dg;
            if cand > lo && cand < hi {
                cand
            } else {
                0.5 * (lo + hi)
            }
        } else {
            0.5 * (lo + hi)
        };
        t = next;
    }
    let q = cb.eval(t);
    (t, q, (q - p).hypot2())
}

/// 在凸 $G^1$ 内角曲线链 `segs[start..end]` 上二分定位并投影点 `p`。
fn project_onto_inner_chain(
    segs: &[InnerSeg],
    start: usize,
    end: usize,
    p: KurboPoint,
) -> (usize, f64, KurboPoint) {
    debug_assert!(start < end);
    let n = end - start;
    if n == 1 {
        let (t, q, _) = project_onto_cubic(segs[start].cubic, p);
        return (start, t, q);
    }
    // 对任意外侧点 `p`，切向点积 `(C(s) - p) · T(s)` 在凸 $G^1$ 链上跨零严格递增，二分至多 5 步定位段。
    let mut lo = 0usize;
    let mut hi = n - 1;
    let tangent_start = |idx: usize| -> Vec2 {
        let cb = segs[idx].cubic;
        let d = cb.deriv().eval(0.0).to_vec2();
        if d.hypot2() > 1e-24 { d } else { cb.p3 - cb.p0 }
    };
    let tangent_end = |idx: usize| -> Vec2 {
        let cb = segs[idx].cubic;
        let d = cb.deriv().eval(1.0).to_vec2();
        if d.hypot2() > 1e-24 { d } else { cb.p3 - cb.p0 }
    };
    if (segs[start].cubic.p0 - p).dot(tangent_start(start)) >= 0.0 {
        return (start, 0.0, segs[start].cubic.p0);
    }
    if (segs[end - 1].cubic.p3 - p).dot(tangent_end(end - 1)) <= 0.0 {
        return (end - 1, 1.0, segs[end - 1].cubic.p3);
    }
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let seg_i = start + mid;
        let psi = (segs[seg_i].cubic.p3 - p).dot(tangent_end(seg_i));
        if psi < 0.0 {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let idx = start + lo;
    let (t, q, _) = project_onto_cubic(segs[idx].cubic, p);
    (idx, t, q)
}

/// 将原始极角 `raw_phi ∈ (-π, π]` 展开至围绕 `hint_phi` 的连续支路。
#[inline]
fn unwrap_phi_near(raw_phi: f64, hint_phi: f64) -> f64 {
    let mut phi = raw_phi;
    while phi < hint_phi - PI {
        phi += TAU;
    }
    while phi > hint_phi + PI {
        phi -= TAU;
    }
    phi
}

/// 外边界目标内域标签，用于避免 Voronoi 分界线上的浮点抖动。
#[derive(Clone, Copy, Debug)]
pub(super) enum InnerTarget {
    /// `InnerHull::Loop` 的某条直边 `0=top, 1=right, 2=bottom, 3=left`。
    LoopEdge(usize),
    /// `InnerHull::Loop` 的某个内角 `0=TL, 1=TR, 2=BR, 3=BL`。
    LoopCorner(usize),
    /// `InnerHull::HSeg` 的顶面 (`0`)、右端点 (`1`)、底面 (`2`)、左端点 (`3`)。
    HSegPart(usize),
    /// `InnerHull::VSeg` 的顶端点 (`0`)、右面 (`1`)、底端点 (`2`)、左面 (`3`)。
    VSegPart(usize),
    /// `InnerHull::Point` 的中心点。
    PointCenter,
}

impl InnerHull {
    pub(super) fn build(
        outer_rect: KurboRect,
        outer_clamped: CornerRadii,
        inner_rect: KurboRect,
        inner_corners: CornerRadii,
        w: f64,
        all_four_sharp: bool,
    ) -> Self {
        let width = outer_rect.width();
        let height = outer_rect.height();
        let two_w = 2.0 * w;

        // 形态 1：开孔闭合环（或四直角 `W >= 2w && H >= 2w`）。
        if (width > two_w && height > two_w)
            || (all_four_sharp && width >= two_w && height >= two_w)
        {
            let in_x0 = outer_rect.x0 + w;
            let in_y0 = outer_rect.y0 + w;
            let in_x1 = (outer_rect.x1 - w).max(in_x0);
            let in_y1 = (outer_rect.y1 - w).max(in_y0);
            let ir = KurboRect::new(in_x0, in_y0, in_x1, in_y1);
            let ic = if ir.width() > 0.0 && ir.height() > 0.0 {
                inner_corners
            } else {
                CornerRadii::ZERO
            };
            let mut irx = [0.0_f64; 4];
            let mut iry = [0.0_f64; 4];
            for k in 0..4 {
                if !is_sharp_corner(ic, k) {
                    let (rx, ry) = corner_radii_pair(ic, k);
                    irx[k] = rx;
                    iry[k] = ry;
                }
            }
            let _ = inner_rect;

            let mut segs = Vec::with_capacity(84);
            let mut s_acc = 0.0_f64;
            let mut edge_idx = [None; 4];
            let mut corner_ranges = [(0usize, 0usize); 4];
            let mut corner_vertices = [(KurboPoint::ZERO, 0.0_f64); 4];

            let push_edge = |segs: &mut Vec<InnerSeg>,
                             s_acc: &mut f64,
                             a: KurboPoint,
                             b: KurboPoint|
             -> Option<usize> {
                if a.distance(b) > 1e-12 {
                    let idx = segs.len();
                    let seg = InnerSeg::line(a, b, *s_acc);
                    *s_acc = seg.s1;
                    segs.push(seg);
                    Some(idx)
                } else {
                    None
                }
            };
            let push_corner = |segs: &mut Vec<InnerSeg>,
                               s_acc: &mut f64,
                               k: usize,
                               vtx: KurboPoint|
             -> ((usize, usize), (KurboPoint, f64)) {
                let start = segs.len();
                if irx[k] > 0.0 && iry[k] > 0.0 {
                    for cb in corner_shape_cubics(ir, ic, k) {
                        if cb.p0.distance(cb.p3) > 1e-12 {
                            let seg = InnerSeg::curve(cb, *s_acc);
                            *s_acc = seg.s1;
                            segs.push(seg);
                        }
                    }
                }
                let end = segs.len();
                ((start, end), (vtx, *s_acc))
            };

            // 顺时针顺序从顶边出发：Top -> TR -> Right -> BR -> Bottom -> BL -> Left -> TL。
            edge_idx[0] = push_edge(
                &mut segs,
                &mut s_acc,
                KurboPoint::new(in_x0 + irx[0], in_y0),
                KurboPoint::new(in_x1 - irx[1], in_y0),
            );
            let (r1, v1) = push_corner(&mut segs, &mut s_acc, 1, KurboPoint::new(in_x1, in_y0));
            corner_ranges[1] = r1;
            corner_vertices[1] = v1;

            edge_idx[1] = push_edge(
                &mut segs,
                &mut s_acc,
                KurboPoint::new(in_x1, in_y0 + iry[1]),
                KurboPoint::new(in_x1, in_y1 - iry[2]),
            );
            let (r2, v2) = push_corner(&mut segs, &mut s_acc, 2, KurboPoint::new(in_x1, in_y1));
            corner_ranges[2] = r2;
            corner_vertices[2] = v2;

            edge_idx[2] = push_edge(
                &mut segs,
                &mut s_acc,
                KurboPoint::new(in_x1 - irx[2], in_y1),
                KurboPoint::new(in_x0 + irx[3], in_y1),
            );
            let (r3, v3) = push_corner(&mut segs, &mut s_acc, 3, KurboPoint::new(in_x0, in_y1));
            corner_ranges[3] = r3;
            corner_vertices[3] = v3;

            edge_idx[3] = push_edge(
                &mut segs,
                &mut s_acc,
                KurboPoint::new(in_x0, in_y1 - iry[3]),
                KurboPoint::new(in_x0, in_y0 + iry[0]),
            );
            let (r0, v0) = push_corner(&mut segs, &mut s_acc, 0, KurboPoint::new(in_x0, in_y0));
            corner_ranges[0] = r0;
            corner_vertices[0] = v0;

            return Self::Loop {
                segs,
                edge_idx,
                corner_ranges,
                corner_vertices,
                inner_rect: ir,
                irx,
                iry,
                total_in_len: s_acc,
            };
        }

        let cx = 0.5 * (outer_rect.x0 + outer_rect.x1);
        let cy = 0.5 * (outer_rect.y0 + outer_rect.y1);
        // 平移不变的捏点重合容差（仅按盒自身尺寸缩放并封顶 `1e-6 px`，避免大偏移坐标下短子段双端误触发切线翻转）。
        let pinch_tol = (1e-12 * width.max(height).max(1.0)).clamp(1e-10, 1e-6);

        // 形态 2：水平缝 `H <= 2w < W`（按外角曲线在 `y = cy` 处精确裁切，杜绝越出外轮廓）。
        if height <= two_w && width > two_w {
            let mut x_min = outer_rect.x0 + w;
            let mut x_max = outer_rect.x1 - w;
            for k in [0usize, 3] {
                let cbs = corner_shape_cubics(outer_rect, outer_clamped, k);
                if let Some(x) = corner_chain_axis_cross(&cbs, cy, false) {
                    x_min = x_min.max(x);
                }
            }
            for k in [1usize, 2] {
                let cbs = corner_shape_cubics(outer_rect, outer_clamped, k);
                if let Some(x) = corner_chain_axis_cross(&cbs, cy, false) {
                    x_max = x_max.min(x);
                }
            }
            x_min = x_min.min(cx);
            x_max = x_max.max(cx);
            if x_max - x_min > 1e-9 {
                let s_top =
                    InnerSeg::line(KurboPoint::new(x_min, cy), KurboPoint::new(x_max, cy), 0.0);
                let s_bot = InnerSeg::line(
                    KurboPoint::new(x_max, cy),
                    KurboPoint::new(x_min, cy),
                    s_top.s1,
                );
                let total = s_bot.s1;
                return Self::HSeg {
                    y_mid: cy,
                    x_min,
                    x_max,
                    segs: [s_top, s_bot],
                    total_in_len: total,
                    pinch_tol,
                };
            }
        }

        // 形态 3：垂直缝 `W <= 2w < H`（水平缝的精确转置）。
        if width <= two_w && height > two_w {
            let mut y_min = outer_rect.y0 + w;
            let mut y_max = outer_rect.y1 - w;
            for k in [0usize, 1] {
                let cbs = corner_shape_cubics(outer_rect, outer_clamped, k);
                if let Some(y) = corner_chain_axis_cross(&cbs, cx, true) {
                    y_min = y_min.max(y);
                }
            }
            for k in [2usize, 3] {
                let cbs = corner_shape_cubics(outer_rect, outer_clamped, k);
                if let Some(y) = corner_chain_axis_cross(&cbs, cx, true) {
                    y_max = y_max.min(y);
                }
            }
            y_min = y_min.min(cy);
            y_max = y_max.max(cy);
            if y_max - y_min > 1e-9 {
                let s_rgt =
                    InnerSeg::line(KurboPoint::new(cx, y_min), KurboPoint::new(cx, y_max), 0.0);
                let s_lft = InnerSeg::line(
                    KurboPoint::new(cx, y_max),
                    KurboPoint::new(cx, y_min),
                    s_rgt.s1,
                );
                let total = s_lft.s1;
                return Self::VSeg {
                    x_mid: cx,
                    y_min,
                    y_max,
                    segs: [s_rgt, s_lft],
                    total_in_len: total,
                    pinch_tol,
                };
            }
        }

        // 形态 4：中心单点。
        Self::Point {
            center: KurboPoint::new(cx, cy),
            pinch_tol,
        }
    }

    /// 返回退化捏点扇形目标对应的捏点坐标与平移不变容差（非捏点目标返回 `None`）。
    #[inline]
    pub(super) fn pinch_vertex_and_tol(&self, target: InnerTarget) -> Option<(KurboPoint, f64)> {
        match (self, target) {
            (
                Self::HSeg {
                    y_mid,
                    x_max,
                    pinch_tol,
                    ..
                },
                InnerTarget::HSegPart(1),
            ) => Some((KurboPoint::new(*x_max, *y_mid), *pinch_tol)),
            (
                Self::HSeg {
                    y_mid,
                    x_min,
                    pinch_tol,
                    ..
                },
                InnerTarget::HSegPart(3),
            ) => Some((KurboPoint::new(*x_min, *y_mid), *pinch_tol)),
            (
                Self::VSeg {
                    x_mid,
                    y_min,
                    pinch_tol,
                    ..
                },
                InnerTarget::VSegPart(0 | 4),
            ) => Some((KurboPoint::new(*x_mid, *y_min), *pinch_tol)),
            (
                Self::VSeg {
                    x_mid,
                    y_max,
                    pinch_tol,
                    ..
                },
                InnerTarget::VSegPart(2),
            ) => Some((KurboPoint::new(*x_mid, *y_max), *pinch_tol)),
            (Self::Point { center, pinch_tol }, InnerTarget::PointCenter) => {
                Some((*center, *pinch_tol))
            }
            _ => None,
        }
    }

    pub(super) fn inner_segs(&self) -> &[InnerSeg] {
        match self {
            Self::Loop { segs, .. } => segs,
            Self::HSeg { segs, .. } => segs,
            Self::VSeg { segs, .. } => segs,
            Self::Point { .. } => &[],
        }
    }

    /// 将外轮廓点 `p` 按已知单调内域标签投影至内凸包并计算连续展开法向角。
    pub(super) fn project(&self, p: KurboPoint, target: InnerTarget, hint_phi: f64) -> InnerHit {
        self.project_with_pinch_dir(p, target, hint_phi, None)
    }

    /// 带退化捏点单侧极限方向 `pinch_dir` 的投影入口：当外轮廓端点恰好与 `HSeg`/`VSeg`
    /// 捏点重合（`(p - v).hypot2() <= 1e-20`）时，沿曲线单侧切线求极限法向角，保持 `s(t)` 连续单调与镜像对称。
    pub(super) fn project_with_pinch_dir(
        &self,
        p: KurboPoint,
        target: InnerTarget,
        hint_phi: f64,
        pinch_dir: Option<Vec2>,
    ) -> InnerHit {
        match (self, target) {
            (
                Self::Loop {
                    segs,
                    edge_idx,
                    corner_ranges,
                    corner_vertices,
                    inner_rect,
                    irx,
                    iry,
                    total_in_len,
                },
                InnerTarget::LoopEdge(side),
            ) => {
                let raw_phi = match side {
                    0 => -FRAC_PI_2,
                    1 => 0.0,
                    2 => FRAC_PI_2,
                    _ => PI,
                };
                let phi = unwrap_phi_near(raw_phi, hint_phi);
                if let Some(idx) = edge_idx[side] {
                    let seg = segs[idx];
                    let a = seg.cubic.p0;
                    let b = seg.cubic.p3;
                    let t = match side {
                        0 => ((p.x - a.x) / (b.x - a.x)).clamp(0.0, 1.0),
                        1 => ((p.y - a.y) / (b.y - a.y)).clamp(0.0, 1.0),
                        2 => ((p.x - a.x) / (b.x - a.x)).clamp(0.0, 1.0),
                        _ => ((p.y - a.y) / (b.y - a.y)).clamp(0.0, 1.0),
                    };
                    let q = seg.eval(t);
                    InnerHit {
                        q,
                        s_in: seg.arclen_at(t),
                        phi,
                        seg_idx: idx,
                        t,
                        at_vertex: false,
                    }
                } else {
                    // 零长直边：退化为该边终点所接的内角起点。
                    let next_k = (side + 1) & 3;
                    let (start, end) = corner_ranges[next_k];
                    let (q, s_in, seg_idx, t, at_vertex) = if start < end {
                        (segs[start].cubic.p0, segs[start].s0, start, 0.0, false)
                    } else {
                        let (v, sv) = corner_vertices[next_k];
                        let s_adj = if next_k == 0 && hint_phi < 0.0 {
                            0.0
                        } else if next_k == 0 {
                            *total_in_len
                        } else {
                            sv
                        };
                        let boundary = corner_ranges[next_k].0;
                        (v, s_adj, boundary, 0.0, true)
                    };
                    let _ = (inner_rect, irx, iry);
                    InnerHit {
                        q,
                        s_in,
                        phi,
                        seg_idx,
                        t,
                        at_vertex,
                    }
                }
            }
            (
                Self::Loop {
                    segs,
                    corner_ranges,
                    corner_vertices,
                    total_in_len,
                    ..
                },
                InnerTarget::LoopCorner(k),
            ) => {
                let (start, end) = corner_ranges[k];
                if start < end {
                    let (seg_idx, t, q) = project_onto_inner_chain(segs, start, end, p);
                    let d = p - q;
                    let raw_phi = if d.hypot2() > 1e-20 {
                        d.y.atan2(d.x)
                    } else {
                        // 退化零厚重合点：用内曲线外法向（CW 切线左旋 90°）。
                        let tan = segs[seg_idx].cubic.deriv().eval(t).to_vec2();
                        (-tan.x).atan2(tan.y)
                    };
                    let phi = unwrap_phi_near(raw_phi, hint_phi);
                    InnerHit {
                        q,
                        s_in: segs[seg_idx].arclen_at(t),
                        phi,
                        seg_idx,
                        t,
                        at_vertex: false,
                    }
                } else {
                    let (v, sv) = corner_vertices[k];
                    let d = p - v;
                    let raw_phi = if d.hypot2() > 1e-20 {
                        d.y.atan2(d.x)
                    } else {
                        hint_phi
                    };
                    let phi = unwrap_phi_near(raw_phi, hint_phi);
                    // TL 尖内角位于环尾 `s_in = total_in_len`（而环首 `top` 起点为 `s_in = 0`）。
                    let s_in = if k == 0 { *total_in_len } else { sv };
                    InnerHit {
                        q: v,
                        s_in,
                        phi,
                        seg_idx: start,
                        t: 0.0,
                        at_vertex: true,
                    }
                }
            }
            (
                Self::HSeg {
                    y_mid,
                    x_min,
                    x_max,
                    segs,
                    total_in_len,
                    pinch_tol,
                },
                InnerTarget::HSegPart(part),
            ) => match part {
                0 => {
                    let t = ((p.x - *x_min) / (*x_max - *x_min)).clamp(0.0, 1.0);
                    let q = segs[0].eval(t);
                    InnerHit {
                        q,
                        s_in: segs[0].arclen_at(t),
                        phi: unwrap_phi_near(-FRAC_PI_2, hint_phi),
                        seg_idx: 0,
                        t,
                        at_vertex: false,
                    }
                }
                1 => {
                    let v = KurboPoint::new(*x_max, *y_mid);
                    let raw = resolve_pinch_angle(p, v, pinch_dir, hint_phi, *pinch_tol);
                    InnerHit {
                        q: v,
                        s_in: segs[0].s1,
                        phi: unwrap_phi_near(raw, hint_phi),
                        seg_idx: 1,
                        t: 0.0,
                        at_vertex: true,
                    }
                }
                2 => {
                    let t = ((*x_max - p.x) / (*x_max - *x_min)).clamp(0.0, 1.0);
                    let q = segs[1].eval(t);
                    InnerHit {
                        q,
                        s_in: segs[1].arclen_at(t),
                        phi: unwrap_phi_near(FRAC_PI_2, hint_phi),
                        seg_idx: 1,
                        t,
                        at_vertex: false,
                    }
                }
                _ => {
                    let v = KurboPoint::new(*x_min, *y_mid);
                    let raw = resolve_pinch_angle(p, v, pinch_dir, hint_phi, *pinch_tol);
                    InnerHit {
                        q: v,
                        s_in: *total_in_len,
                        phi: unwrap_phi_near(raw, hint_phi),
                        seg_idx: 2,
                        t: 0.0,
                        at_vertex: true,
                    }
                }
            },
            (
                Self::VSeg {
                    x_mid,
                    y_min,
                    y_max,
                    segs,
                    total_in_len,
                    pinch_tol,
                },
                InnerTarget::VSegPart(part),
            ) => match part {
                0 => {
                    // 顶端点起点右半（`mid.x >= x_mid`，结构性固定 `s_in = 0, seg_idx = 0`）。
                    let v = KurboPoint::new(*x_mid, *y_min);
                    let raw = resolve_pinch_angle(p, v, pinch_dir, hint_phi, *pinch_tol);
                    InnerHit {
                        q: v,
                        s_in: 0.0,
                        phi: unwrap_phi_near(raw, hint_phi),
                        seg_idx: 0,
                        t: 0.0,
                        at_vertex: true,
                    }
                }
                4 => {
                    // 顶端点环尾左半（`mid.x < x_mid`，结构性固定 `s_in = total_in_len, seg_idx = 2`）。
                    let v = KurboPoint::new(*x_mid, *y_min);
                    let raw = resolve_pinch_angle(p, v, pinch_dir, hint_phi, *pinch_tol);
                    InnerHit {
                        q: v,
                        s_in: *total_in_len,
                        phi: unwrap_phi_near(raw, hint_phi),
                        seg_idx: 2,
                        t: 0.0,
                        at_vertex: true,
                    }
                }
                1 => {
                    let t = ((p.y - *y_min) / (*y_max - *y_min)).clamp(0.0, 1.0);
                    let q = segs[0].eval(t);
                    InnerHit {
                        q,
                        s_in: segs[0].arclen_at(t),
                        phi: unwrap_phi_near(0.0, hint_phi),
                        seg_idx: 0,
                        t,
                        at_vertex: false,
                    }
                }
                2 => {
                    let v = KurboPoint::new(*x_mid, *y_max);
                    let raw = resolve_pinch_angle(p, v, pinch_dir, hint_phi, *pinch_tol);
                    InnerHit {
                        q: v,
                        s_in: segs[0].s1,
                        phi: unwrap_phi_near(raw, hint_phi),
                        seg_idx: 1,
                        t: 0.0,
                        at_vertex: true,
                    }
                }
                _ => {
                    let t = ((*y_max - p.y) / (*y_max - *y_min)).clamp(0.0, 1.0);
                    let q = segs[1].eval(t);
                    InnerHit {
                        q,
                        s_in: segs[1].arclen_at(t),
                        phi: unwrap_phi_near(PI, hint_phi),
                        seg_idx: 1,
                        t,
                        at_vertex: false,
                    }
                }
            },
            (Self::Point { center, pinch_tol }, InnerTarget::PointCenter) => {
                let raw = resolve_pinch_angle(p, *center, pinch_dir, hint_phi, *pinch_tol);
                InnerHit {
                    q: *center,
                    s_in: 0.0,
                    phi: unwrap_phi_near(raw, hint_phi),
                    seg_idx: usize::MAX,
                    t: 0.0,
                    at_vertex: true,
                }
            }
            _ => unreachable!("InnerTarget always matches InnerHull variant"),
        }
    }
}

/// 将 `raw` 沿顺时针单调非降方向展开至 `[phi_cur - 0.1, phi_cur + 2π - 0.1)`：
/// 任意凸轮廓跨捏点前向跳变均满足 `Δφ ∈ (0, π]`，始终落入正前向支而不折成 `-π`；
/// 同时切分点处 `< 0.1 rad` 的微弱负向数值抖动不会误绕整圈 `+2π`。
#[inline]
pub(super) fn unwrap_phi_forward(raw: f64, phi_cur: f64) -> f64 {
    let tau = 2.0 * PI;
    let mut phi = raw;
    while phi < phi_cur - 0.1 {
        phi += tau;
    }
    while phi >= phi_cur + tau - 0.1 {
        phi -= tau;
    }
    phi
}

/// 退化捏点（`HSeg`/`VSeg`/`Point`）处的径向法向角求解：当 `p` 落于捏点 `v` 的平移不变容差 `pinch_tol`
/// 之内时，沿外曲线单侧切线 `pinch_dir` 求极限角，保证 `s(t)` 连续单调且不受大偏移坐标影响。
#[inline]
fn resolve_pinch_angle(
    p: KurboPoint,
    v: KurboPoint,
    pinch_dir: Option<Vec2>,
    hint_phi: f64,
    pinch_tol: f64,
) -> f64 {
    let d = p - v;
    let tol2 = pinch_tol * pinch_tol;
    if d.hypot2() > tol2 {
        d.y.atan2(d.x)
    } else if let Some(dir) = pinch_dir
        && dir.hypot2() > 1e-20
    {
        dir.y.atan2(dir.x)
    } else {
        hint_phi
    }
}

/// 曲线在起点（`at_start = true`，`t -> 0+`）或终点（`at_start = false`，`t -> 1-`）离开捏点的单侧径向极限方向。
#[inline]
pub(super) fn cubic_endpoint_pinch_dir(cb: CubicBez, is_line: bool, at_start: bool) -> Vec2 {
    if is_line {
        return if at_start {
            cb.p3 - cb.p0
        } else {
            cb.p0 - cb.p3
        };
    }
    let d = if at_start {
        cb.deriv().eval(0.0).to_vec2()
    } else {
        -cb.deriv().eval(1.0).to_vec2()
    };
    if d.hypot2() > 1e-20 {
        d
    } else if at_start {
        cb.eval(1e-4) - cb.p0
    } else {
        cb.eval(1.0 - 1e-4) - cb.p3
    }
}

/// 将闭合内环按逆时针（CCW）追加到 `path`，用于在 `Fill::NonZero` 下精确挖空内孔。
pub(super) fn append_inner_loop_ccw(path: &mut BezPath, hull: &InnerHull) {
    if let InnerHull::Loop { segs, .. } = hull
        && !segs.is_empty()
    {
        let last = segs[segs.len() - 1];
        path.move_to(last.cubic.p3);
        for seg in segs.iter().rev() {
            if seg.is_line {
                path.line_to(seg.cubic.p0);
            } else {
                path.curve_to(seg.cubic.p2, seg.cubic.p1, seg.cubic.p0);
            }
        }
        path.close_path();
    }
}

/// 精确一维 de Casteljau 切分（左右两半共享逐比特一致的中点）。
#[inline]
pub(super) fn split_cubic_de_casteljau(cb: CubicBez, t: f64) -> (CubicBez, CubicBez) {
    let p01 = cb.p0.lerp(cb.p1, t);
    let p12 = cb.p1.lerp(cb.p2, t);
    let p23 = cb.p2.lerp(cb.p3, t);
    let p012 = p01.lerp(p12, t);
    let p123 = p12.lerp(p23, t);
    let mid = p012.lerp(p123, t);
    (
        CubicBez::new(cb.p0, p01, p012, mid),
        CubicBez::new(mid, p123, p23, cb.p3),
    )
}

/// 将单段外曲线（直线或单调三次贝塞尔）按水平/垂直 Voronoi 分界线切分为有序子段。
pub(super) fn split_outer_cubic_by_lines(
    cb: CubicBez,
    is_line: bool,
    x_splits: &[f64],
    y_splits: &[f64],
) -> Vec<(CubicBez, bool)> {
    let mut ts = Vec::with_capacity(8);
    ts.push(0.0_f64);
    ts.push(1.0_f64);
    for &xv in x_splits {
        if let Some(t) = solve_monotonic_coord(cb, xv, true)
            && t > 1e-11
            && t < 1.0 - 1e-11
        {
            ts.push(t);
        }
    }
    for &yv in y_splits {
        if let Some(t) = solve_monotonic_coord(cb, yv, false)
            && t > 1e-11
            && t < 1.0 - 1e-11
        {
            ts.push(t);
        }
    }
    crate::sort_util::sort_f64s(&mut ts);
    ts.dedup_by(|a, b| (*a - *b).abs() <= 1e-10);
    if ts.len() <= 2 {
        return vec![(cb, is_line)];
    }
    let mut out = Vec::with_capacity(ts.len() - 1);
    let mut rem = cb;
    let mut prev_t = 0.0_f64;
    for &t in &ts[1..ts.len() - 1] {
        let local_t = ((t - prev_t) / (1.0 - prev_t)).clamp(0.0, 1.0);
        let (left, right) = split_cubic_de_casteljau(rem, local_t);
        if left.p0.distance(left.p3) > 1e-12 {
            out.push((left, is_line));
        }
        rem = right;
        prev_t = t;
    }
    if rem.p0.distance(rem.p3) > 1e-12 {
        out.push((rem, is_line));
    }
    out
}

/// 在内角单调三次贝塞尔链 `segs[start..end]` 上求解 `x == px` 处的精确 `y` 坐标。
fn eval_inner_corner_y_at_x(segs: &[InnerSeg], start: usize, end: usize, px: f64) -> Option<f64> {
    for seg in &segs[start..end] {
        if let Some(t) = solve_monotonic_coord(seg.cubic, px, true) {
            return Some(seg.eval(t).y);
        }
    }
    None
}

/// 计算点 `mid` 相对凸内角 `k` 外法向锥的有符号外侧余量（仅在 `mid` 落于角 `k` 包围盒内时调用）。
///
/// 返回正值表示严格处于角 `k` 内曲线外侧；负值表示处于内曲线的孔内侧（不可归属角 `k`，
/// 从而杜绝高曲率/对角叶形重叠角框时 `TL` 劫持 `BR` 或 `TR` 劫持 `BL`）。
fn loop_corner_exterior_excess(
    inner_rect: KurboRect,
    segs: &[InnerSeg],
    corner_ranges: [(usize, usize); 4],
    k: usize,
    mid: KurboPoint,
) -> f64 {
    let in_x0 = inner_rect.x0;
    let in_y0 = inner_rect.y0;
    let in_x1 = inner_rect.x1;
    let in_y1 = inner_rect.y1;
    let (start, end) = corner_ranges[k];
    let outside_rect = match k {
        0 => mid.x <= in_x0 + 1e-12 || mid.y <= in_y0 + 1e-12,
        1 => mid.x >= in_x1 - 1e-12 || mid.y <= in_y0 + 1e-12,
        2 => mid.x >= in_x1 - 1e-12 || mid.y >= in_y1 - 1e-12,
        _ => mid.x <= in_x0 + 1e-12 || mid.y >= in_y1 - 1e-12,
    };
    if outside_rect || start >= end {
        return match k {
            0 => (in_x0 - mid.x).max(0.0) + (in_y0 - mid.y).max(0.0) + 1e-3,
            1 => (mid.x - in_x1).max(0.0) + (in_y0 - mid.y).max(0.0) + 1e-3,
            2 => (mid.x - in_x1).max(0.0) + (mid.y - in_y1).max(0.0) + 1e-3,
            _ => (in_x0 - mid.x).max(0.0) + (mid.y - in_y1).max(0.0) + 1e-3,
        };
    }
    let fallback_y = if k <= 1 { in_y0 } else { in_y1 };
    let y_curve = eval_inner_corner_y_at_x(segs, start, end, mid.x).unwrap_or(fallback_y);
    if k <= 1 {
        y_curve - mid.y
    } else {
        mid.y - y_curve
    }
}

/// 为子段中点判定所属的 `InnerHull` Voronoi 区域。
pub(super) fn classify_mid_target(
    hull: &InnerHull,
    mid: KurboPoint,
    owner_corner: Option<usize>,
) -> InnerTarget {
    match hull {
        InnerHull::Loop {
            inner_rect,
            segs,
            corner_ranges,
            irx,
            iry,
            ..
        } => {
            let in_x0 = inner_rect.x0;
            let in_y0 = inner_rect.y0;
            let in_x1 = inner_rect.x1;
            let in_y1 = inner_rect.y1;
            let in_box = [
                mid.x < in_x0 + irx[0] && mid.y < in_y0 + iry[0],
                mid.x > in_x1 - irx[1] && mid.y < in_y0 + iry[1],
                mid.x > in_x1 - irx[2] && mid.y > in_y1 - iry[2],
                mid.x < in_x0 + irx[3] && mid.y > in_y1 - iry[3],
            ];
            let opp_corner = owner_corner.map(|c| (c + 2) & 3);
            let mut best_k: Option<usize> = None;
            let mut best_ex = -1e-6_f64;
            for (k, &inside) in in_box.iter().enumerate() {
                if !inside || opp_corner == Some(k) {
                    continue;
                }
                let ex = loop_corner_exterior_excess(*inner_rect, segs, *corner_ranges, k, mid);
                if ex < -1e-6 {
                    continue;
                }
                let better = match best_k {
                    None => true,
                    Some(prev) => {
                        if (ex - best_ex).abs() <= 1e-6 {
                            owner_corner == Some(k) && owner_corner != Some(prev)
                        } else {
                            ex > best_ex
                        }
                    }
                };
                if better {
                    best_k = Some(k);
                    best_ex = ex;
                }
            }
            if let Some(k) = best_k {
                return InnerTarget::LoopCorner(k);
            }
            // 在四条直边带之间择最近外侧直边（处理退化窄边）。
            let d_top = if mid.y <= in_y0 { in_y0 - mid.y } else { -1.0 };
            let d_rgt = if mid.x >= in_x1 { mid.x - in_x1 } else { -1.0 };
            let d_bot = if mid.y >= in_y1 { mid.y - in_y1 } else { -1.0 };
            let d_lft = if mid.x <= in_x0 { in_x0 - mid.x } else { -1.0 };
            let mut best_side = 0usize;
            let mut best_d = d_top;
            for (s, d) in [(1, d_rgt), (2, d_bot), (3, d_lft)] {
                if d > best_d {
                    best_d = d;
                    best_side = s;
                }
            }
            InnerTarget::LoopEdge(best_side)
        }
        InnerHull::HSeg {
            y_mid,
            x_min,
            x_max,
            ..
        } => {
            if mid.x < *x_min {
                InnerTarget::HSegPart(3)
            } else if mid.x > *x_max {
                InnerTarget::HSegPart(1)
            } else if mid.y <= *y_mid {
                InnerTarget::HSegPart(0)
            } else {
                InnerTarget::HSegPart(2)
            }
        }
        InnerHull::VSeg {
            x_mid,
            y_min,
            y_max,
            ..
        } => {
            if mid.y < *y_min {
                if mid.x >= *x_mid {
                    InnerTarget::VSegPart(0)
                } else {
                    InnerTarget::VSegPart(4)
                }
            } else if mid.y > *y_max {
                InnerTarget::VSegPart(2)
            } else if mid.x >= *x_mid {
                InnerTarget::VSegPart(1)
            } else {
                InnerTarget::VSegPart(3)
            }
        }
        InnerHull::Point { .. } => InnerTarget::PointCenter,
    }
}
