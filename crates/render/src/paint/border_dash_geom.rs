//! `border_dash` 纯几何与解析求交/清除辅助（归属 `paint::border::border_dash`）。
//!
//! 集中管理与渲染管线解耦的数值几何原语：
//! - 对角 `pad` 外推精确解析清除判定（凸角 3 端点 + 凹角受限 Hölder 对偶范数分支定界，零采样混叠）；
//! - 凸切割平面 Voronoi 单元构造辅助（包围盒裁剪最近线段查询、凸多边形半平面裁剪、内点/面积检测）；
//! - 严格凸内孔 `E_Q` 精确布尔差集（9 区域对称内孔判定、线段与单调三次段精确求交、格林公式有向面积与精确三次输出）。

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::f64::consts::FRAC_PI_2;

use vello_common::kurbo::{
    BezPath, CubicBez, ParamCurve, ParamCurveArclen, ParamCurveDeriv, Point, Rect as KurboRect,
    Vec2,
};
use zenui_style::cascade::CornerShapeVal;

use super::super::monotonic_cubic_interval_1d;
use super::{DASH_ACCURACY, to_local_corner};

/// 预展平的中线线段及其包围盒（供 `dist_to_segs` 快速下界剪枝）。
#[derive(Clone, Copy)]
pub(super) struct MidSeg {
    pub a: Point,
    pub b: Point,
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl MidSeg {
    #[inline]
    pub fn new(a: Point, b: Point) -> Self {
        Self {
            a,
            b,
            min_x: a.x.min(b.x),
            min_y: a.y.min(b.y),
            max_x: a.x.max(b.x),
            max_y: a.y.max(b.y),
        }
    }
}

/// 活跃段/间隙交界端点与指向活跃段内部的间隙侧单位切向（用于 `Cap::Butt` 半平面裁剪）。
#[derive(Clone, Copy)]
pub(super) struct DashEnd {
    pub pt: Point,
    pub into_active: Vec2,
}

/// 经精确 `E_Q` 布尔差集裁剪后的单个顺时针无自交连通分量。
pub(super) enum SubtractedComp {
    Poly(Vec<Point>),
    Curved {
        chain: Vec<Point>,
        pa: (usize, f64),
        pb: (usize, f64),
    },
}

/// Pass 3 边缘/内弧探针的最大堆候选：按 `margin = dg - da` 降序优先扩展宽幅未覆盖活跃区，
/// 杜绝亚像素级抛物线扇贝抢占配额导致多像素活跃缺口饥饿。
#[derive(Clone, Copy)]
pub(super) struct ProbeCand {
    pub margin: f64,
    pub probe: Point,
    pub active_pt: Point,
}

impl PartialEq for ProbeCand {
    fn eq(&self, other: &Self) -> bool {
        self.margin.to_bits() == other.margin.to_bits()
    }
}

impl Eq for ProbeCand {}

impl Ord for ProbeCand {
    fn cmp(&self, other: &Self) -> Ordering {
        self.margin.total_cmp(&other.margin)
    }
}

impl PartialOrd for ProbeCand {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// 沿与 `vis_band` 相交的活跃中线段按等弧长采样种子点，确保每段邻近活跃虚线在 Pass 3 前均有种子覆盖。
pub(super) fn collect_active_midline_seeds(
    active_segs: &[MidSeg],
    vis_band: KurboRect,
    base_step: f64,
    max_seeds: usize,
) -> Vec<Point> {
    if active_segs.is_empty() || max_seeds == 0 {
        return Vec::new();
    }
    let mut near: Vec<(MidSeg, f64)> = Vec::new();
    let mut total_len = 0.0_f64;
    for &seg in active_segs {
        if seg.max_x < vis_band.x0
            || seg.min_x > vis_band.x1
            || seg.max_y < vis_band.y0
            || seg.min_y > vis_band.y1
        {
            continue;
        }
        let len = (seg.b - seg.a).hypot();
        if len > 1e-9 {
            near.push((seg, len));
            total_len += len;
        }
    }
    if near.is_empty() || total_len <= 1e-9 {
        return Vec::new();
    }
    let step = base_step.max(total_len / (max_seeds as f64)).max(1e-3);
    let mut out = Vec::with_capacity(((total_len / step).ceil() as usize + 2).min(max_seeds + 8));
    let mut dist_since_seed = step * 0.5;
    let mut prev_end: Option<Point> = None;
    for (seg, len) in near {
        // 不同活跃段之间重置相位，使每段短活跃弧中点都能稳定命中采样。
        if prev_end.is_some_and(|pe| pe.distance(seg.a) > 1e-3) {
            dist_since_seed = step * 0.5;
        }
        let mut s = step - dist_since_seed;
        while s <= len && out.len() < max_seeds {
            out.push(seg.a.lerp(seg.b, (s / len).clamp(0.0, 1.0)));
            s += step;
        }
        dist_since_seed = (len - (s - step)).clamp(0.0, step);
        prev_end = Some(seg.b);
        if out.len() >= max_seeds {
            break;
        }
    }
    out
}

/// 裁至当前视口域盒的精确内超椭圆 `q_cubics` 及其角局部坐标系单调包围盒。
pub(super) struct ClippedInnerQ {
    pub cubics: Vec<CubicBez>,
    pub lx_min: f64,
    pub lx_max: f64,
    pub ly_min: f64,
    pub ly_max: f64,
    pub lx_increasing: bool,
}

impl ClippedInnerQ {
    pub fn new(outer_rect: KurboRect, k: usize, cubics: Vec<CubicBez>) -> Self {
        debug_assert!(!cubics.is_empty());
        let first = to_local_corner(outer_rect, k, cubics[0].p0);
        let last = to_local_corner(outer_rect, k, cubics.last().expect("non-empty").p3);
        let mut lx_min = first.0.min(last.0);
        let mut lx_max = first.0.max(last.0);
        let mut ly_min = first.1.min(last.1);
        let mut ly_max = first.1.max(last.1);
        for cb in &cubics {
            let p0 = to_local_corner(outer_rect, k, cb.p0);
            let p3 = to_local_corner(outer_rect, k, cb.p3);
            lx_min = lx_min.min(p0.0).min(p3.0);
            lx_max = lx_max.max(p0.0).max(p3.0);
            ly_min = ly_min.min(p0.1).min(p3.1);
            ly_max = ly_max.max(p0.1).max(p3.1);
        }
        Self {
            cubics,
            lx_min,
            lx_max,
            ly_min,
            ly_max,
            lx_increasing: last.0 >= first.0,
        }
    }

    /// 精确 9 区域对称判定点 `p` 是否严格落入凸内孔 `int(E_Q)`：
    /// 先检 `< min - eps` 再检 `> max + eps`，随后先检 `<= min + eps` 再检 `>= max - eps`，
    /// 保证视口截断 `q_cubics` 时贴墙出口/入口点均零误判。
    pub fn contains_hole_interior(&self, outer_rect: KurboRect, k: usize, p: Point) -> bool {
        let (lx, ly) = to_local_corner(outer_rect, k, p);
        const EPS: f64 = 1e-9;
        if lx < self.lx_min - EPS || ly < self.ly_min - EPS {
            return false;
        }
        if lx > self.lx_max + EPS || ly > self.ly_max + EPS {
            return true;
        }
        if lx <= self.lx_min + EPS || ly <= self.ly_min + EPS {
            return false;
        }
        if lx >= self.lx_max - EPS || ly >= self.ly_max - EPS {
            return true;
        }
        let n = self.cubics.len() as f64;
        let mut lo = 0.0_f64;
        let mut hi = n;
        for _ in 0..44 {
            let mid = 0.5 * (lo + hi);
            let q_pt = eval_scalar_param(&self.cubics, mid);
            let q_lx = to_local_corner(outer_rect, k, q_pt).0;
            if (self.lx_increasing && q_lx < lx) || (!self.lx_increasing && q_lx > lx) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let q_pt = eval_scalar_param(&self.cubics, 0.5 * (lo + hi));
        let q_ly = to_local_corner(outer_rect, k, q_pt).1;
        ly > q_ly + EPS
    }
}

/// 与 `superellipse::corner_shape_cubics` 严格同口径（`p <= 1024.0`）的归一化角曲线纵坐标 `φ_K(s)`：
/// `(0, 0)` 为盒外角顶点，`(1, 0)` 与 `(0, 1)` 为两条盒边切点。
#[inline]
pub(super) fn superellipse_phi_clamped(s: f64, shape: CornerShapeVal) -> f64 {
    if s <= 0.0 {
        return 1.0;
    }
    if s >= 1.0 {
        return 0.0;
    }
    if shape.is_square() {
        return 0.0;
    }
    if shape.is_notch() {
        return 1.0;
    }
    let k = shape.k_f64();
    if k == 0.0 {
        return (1.0 - s).clamp(0.0, 1.0);
    }
    let p = 2.0_f64.powf(k.abs()).clamp(1.0, 1024.0);
    if k > 0.0 {
        let one_minus_s = (1.0 - s).clamp(0.0, 1.0);
        let inner = (1.0 - one_minus_s.powf(p)).max(0.0);
        (1.0 - inner.powf(1.0 / p)).clamp(0.0, 1.0)
    } else {
        (1.0 - s.powf(p)).max(0.0).powf(1.0 / p).clamp(0.0, 1.0)
    }
}

pub(super) fn clip_cubic_local_and_screen(
    outer_rect: KurboRect,
    k: usize,
    cb: CubicBez,
    x_dom: f64,
    y_dom: f64,
    vis: Option<KurboRect>,
) -> Option<(f64, f64)> {
    let p0 = to_local_corner(outer_rect, k, cb.p0);
    let p1 = to_local_corner(outer_rect, k, cb.p1);
    let p2 = to_local_corner(outer_rect, k, cb.p2);
    let p3 = to_local_corner(outer_rect, k, cb.p3);
    let (tx0, tx1) = monotonic_cubic_interval_1d(p0.0, p1.0, p2.0, p3.0, 0.0, x_dom)?;
    let (ty0, ty1) = monotonic_cubic_interval_1d(p0.1, p1.1, p2.1, p3.1, 0.0, y_dom)?;
    let mut ta = tx0.max(ty0);
    let mut tb = tx1.min(ty1);
    if let Some(v) = vis {
        let (vx0, vx1) =
            monotonic_cubic_interval_1d(cb.p0.x, cb.p1.x, cb.p2.x, cb.p3.x, v.x0, v.x1)?;
        let (vy0, vy1) =
            monotonic_cubic_interval_1d(cb.p0.y, cb.p1.y, cb.p2.y, cb.p3.y, v.y0, v.y1)?;
        ta = ta.max(vx0).max(vy0);
        tb = tb.min(vx1).min(vy1);
    }
    (tb > ta + 1e-12).then_some((ta, tb))
}

#[inline]
fn lp_norm(x: f64, y: f64, r: f64) -> f64 {
    let ax = x.abs();
    let ay = y.abs();
    let (hi, lo) = if ax >= ay { (ax, ay) } else { (ay, ax) };
    if hi <= 0.0 {
        return 0.0;
    }
    if r >= 1e6 {
        return hi;
    }
    hi * (1.0 + (lo / hi).powf(r)).powf(1.0 / r)
}

/// 精确解析判定带 `pad` 外推的内曲线 `Q_padded` 是否侵入或紧贴对角 `opp = k ^ 2` 的内孔环带（零采样混叠）：
/// - 对角为凸角（`K_opp >= 0`）：差函数 `Y_pad(X) - Y_opp(X)` 在 `[X_lo, pad_x]` 与 `[pad_x, X_hi]`
///   上分片凸，精确 `O(1)` 3 端点检查即得全局最大值；且与 `corner_shape_cubics` 对齐 `p <= 1024.0`；
/// - 对角为凹角（`K_opp < 0` 或 `notch`）：对安全补集 `E_pad` 与 `B_opp'` 用受限 Hölder 对偶范数
///   支撑函数差做单调区间分支定界求精确像素欧氏最小净距。
#[allow(clippy::too_many_arguments)]
pub(super) fn padded_inner_curve_intrudes_opposite(
    hole_w: f64,
    hole_h: f64,
    i_x0: f64,
    i_y0: f64,
    pad_x: f64,
    pad_y: f64,
    k_shape: CornerShapeVal,
    opp_rx: f64,
    opp_ry: f64,
    opp_shape: CornerShapeVal,
) -> bool {
    let opp_rx = opp_rx.min(hole_w);
    let opp_ry = opp_ry.min(hole_h);
    if opp_rx <= 0.0
        || opp_ry <= 0.0
        || opp_shape.is_square()
        || i_x0 + opp_rx <= hole_w - 1e-6
        || i_y0 + opp_ry <= hole_h - 1e-6
    {
        return false;
    }
    let i_x = i_x0 - pad_x;
    let i_y = i_y0 - pad_y;
    if i_x <= 1e-12 || i_y <= 1e-12 {
        return true;
    }
    // 覆盖两侧贝塞尔逼近的最大径向误差：
    // - 20 段 G¹ 超椭圆径向误差 < 2e-5 * r；
    // - 1 段 KAPPA 四分之一圆弧相对理想圆有单侧正向鼓出 r_kap - 1 ∈ [0, +2.7253e-4]：
    //   * 对凸 `ROUND` 对角，该鼓出向对角顶点外移（phi_kap <= phi_true），严格增大净距、属保守方向；
    //   * 对凹 `SCOOP` 对角，同一鼓出向内孔中心侵近本角，必须显式预留 `3e-4 * r` 裕度。
    let k_err = i_x0.max(i_y0) * 3e-5;
    let opp_err = opp_rx.max(opp_ry)
        * if opp_shape == CornerShapeVal::SCOOP {
            3e-4
        } else {
            3e-5
        };
    let margin = (k_err + opp_err).max(1e-3);

    if opp_shape.is_convex() {
        let x_lo = (hole_w - opp_rx).max(0.0);
        let x_hi = i_x0.min(hole_w);
        if x_lo > x_hi + 1e-12 {
            return false;
        }
        let check_x = |x: f64| -> bool {
            let y_pad = if x <= pad_x {
                i_y0
            } else {
                let s = ((x - pad_x) / i_x).clamp(0.0, 1.0);
                pad_y + i_y * superellipse_phi_clamped(s, k_shape)
            };
            let s_opp = ((hole_w - x) / opp_rx).clamp(0.0, 1.0);
            let y_opp = hole_h - opp_ry * superellipse_phi_clamped(s_opp, opp_shape);
            y_pad - y_opp > -margin
        };
        if check_x(x_lo) || check_x(x_hi) {
            return true;
        }
        return x_lo < pad_x && pad_x < x_hi && check_x(pad_x);
    }

    let q = 2.0_f64.powf(k_shape.k_f64()).clamp(2.0, 1024.0);
    let q_dual = q / (q - 1.0);
    let h_e_pad = |a: f64, b: f64| a * i_x0 + b * i_y0 - lp_norm(a * i_x, b * i_y, q_dual);

    let (is_notch, x0_opp, y0_opp, p_opp, p_dual, z_lo, z_hi) = if opp_shape.is_notch() {
        let x0 = (hole_w - opp_rx).max(0.0);
        let y0 = (hole_h - opp_ry).max(0.0);
        if x0 >= i_x0 || y0 >= i_y0 {
            return false;
        }
        (true, x0, y0, 1.0, 1.0, 0.0, 1.0)
    } else {
        let s_min = ((hole_w - i_x0) / opp_rx).max(0.0);
        let t_min = ((hole_h - i_y0) / opp_ry).max(0.0);
        if s_min >= 1.0 || t_min >= 1.0 {
            return false;
        }
        let p = 2.0_f64.powf(opp_shape.k_f64().abs()).clamp(1.0, 1024.0);
        let z_lo = if s_min > 0.0 { s_min.powf(p) } else { 0.0 };
        let z_hi = if t_min > 0.0 {
            -(p * t_min.ln()).exp_m1()
        } else {
            1.0
        };
        if z_lo >= z_hi {
            return false;
        }
        let p_dual = if p > 1.0 + 1e-9 {
            (p / (p - 1.0)).min(1e6)
        } else {
            1e6
        };
        (false, 0.0, 0.0, p, p_dual, z_lo, z_hi)
    };

    let h_opp = |a: f64, b: f64| -> f64 {
        if is_notch {
            a * x0_opp + b * y0_opp
        } else {
            let big_a = a * opp_rx;
            let big_b = b * opp_ry;
            let z_u = if big_a <= 0.0 {
                0.0
            } else if big_b <= 0.0 {
                1.0
            } else if p_opp <= 1.0 + 1e-9 {
                if big_a >= big_b { 1.0 } else { 0.0 }
            } else {
                1.0 / (1.0 + (p_dual * (big_b / big_a).ln()).clamp(-700.0, 700.0).exp())
            };
            let z = z_u.clamp(z_lo, z_hi);
            let s = z.powf(1.0 / p_opp);
            let t = (1.0 - z).max(0.0).powf(1.0 / p_opp);
            a * (hole_w - opp_rx * s) + b * (hole_h - opp_ry * t)
        }
    };
    let delta = |theta: f64| -> f64 {
        let (b, a) = theta.sin_cos();
        h_opp(a, b) - h_e_pad(a, b)
    };
    // `B_opp'` 与 `E_pad` 均位于非负象限，故 `h_opp(a, b)` 与 `h_e_pad(a, b)` 对 `(a, b)` 分量单调非减；
    // 任意区间 `[ta, tb] ⊆ [0, π/2]` 上 `h_opp(cos(tb), sin(ta)) - h_e_pad(cos(ta), sin(tb))` 为精确下界。
    let lower_bound = |ta: f64, tb: f64| -> f64 {
        let (sa, ca) = ta.sin_cos();
        let (sb, cb) = tb.sin_cos();
        h_opp(cb, sa) - h_e_pad(ca, sb)
    };

    for &th in &[
        0.0,
        FRAC_PI_2,
        0.5 * FRAC_PI_2,
        opp_rx.atan2(opp_ry),
        i_x.atan2(i_y),
    ] {
        if delta(th) < margin {
            return true;
        }
    }

    #[derive(Copy, Clone)]
    struct AngleInterval {
        lb: f64,
        ta: f64,
        tb: f64,
    }
    impl PartialEq for AngleInterval {
        fn eq(&self, other: &Self) -> bool {
            self.lb.to_bits() == other.lb.to_bits()
        }
    }
    impl Eq for AngleInterval {}
    impl Ord for AngleInterval {
        fn cmp(&self, other: &Self) -> Ordering {
            other.lb.total_cmp(&self.lb)
        }
    }
    impl PartialOrd for AngleInterval {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    let mut heap = BinaryHeap::with_capacity(64);
    const INIT_BINS: usize = 16;
    for i in 0..INIT_BINS {
        let ta = FRAC_PI_2 * (i as f64) / (INIT_BINS as f64);
        let tb = FRAC_PI_2 * ((i + 1) as f64) / (INIT_BINS as f64);
        let lb = lower_bound(ta, tb);
        if lb < margin {
            heap.push(AngleInterval { lb, ta, tb });
        }
    }

    let mut iters = 0usize;
    while let Some(iv) = heap.pop() {
        let mid = 0.5 * (iv.ta + iv.tb);
        if delta(mid) < margin {
            return true;
        }
        iters += 1;
        if iv.tb - iv.ta <= 1e-13 || iters >= 1024 {
            return true;
        }
        let lb_l = lower_bound(iv.ta, mid);
        if lb_l < margin {
            heap.push(AngleInterval {
                lb: lb_l,
                ta: iv.ta,
                tb: mid,
            });
        }
        let lb_r = lower_bound(mid, iv.tb);
        if lb_r < margin {
            heap.push(AngleInterval {
                lb: lb_r,
                ta: mid,
                tb: iv.tb,
            });
        }
    }
    false
}

pub(super) fn visible_arclen_range(
    cubics: &[CubicBez],
    cum: &[f64],
    vis: KurboRect,
) -> Option<(f64, f64)> {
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

/// 求点 `p` 到预展平线段集 `segs` 的精确欧氏最小距离与最近点（利用线段 AABB 下界剪枝）。
pub(super) fn dist_to_segs(p: Point, segs: &[MidSeg]) -> (f64, Point) {
    let mut best_d2 = f64::INFINITY;
    let mut best_pt = Point::ZERO;
    for seg in segs {
        let dx_bb = if p.x < seg.min_x {
            seg.min_x - p.x
        } else if p.x > seg.max_x {
            p.x - seg.max_x
        } else {
            0.0
        };
        let dy_bb = if p.y < seg.min_y {
            seg.min_y - p.y
        } else if p.y > seg.max_y {
            p.y - seg.max_y
        } else {
            0.0
        };
        if dx_bb * dx_bb + dy_bb * dy_bb >= best_d2 {
            continue;
        }
        let ab = seg.b - seg.a;
        let len2 = ab.hypot2();
        let t = if len2 <= 1e-24 {
            0.0
        } else {
            ((p - seg.a).dot(ab) / len2).clamp(0.0, 1.0)
        };
        let proj = seg.a + ab * t;
        let d2 = (p - proj).hypot2();
        if d2 < best_d2 {
            best_d2 = d2;
            best_pt = proj;
        }
    }
    (best_d2.sqrt(), best_pt)
}

/// 屏幕坐标系（`+x` 向右、`+y` 向下）下顺时针凸多边形内点判定（含边界容差）。
pub(super) fn point_in_convex_cw(p: Point, poly: &[Point]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let e = b - a;
        let elen = e.hypot();
        if elen <= 1e-12 {
            continue;
        }
        if e.cross(p - a) < -1e-7 * elen {
            return false;
        }
    }
    true
}

/// 屏幕坐标系（`+x` 向右、`+y` 向下）下多边形的两倍顺时针有向面积（以 `poly[0]` 为原点防大坐标相消）。
pub(super) fn polygon_area2_cw(poly: &[Point]) -> f64 {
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
pub(super) fn clip_polygon_halfplane(
    poly: &[Point],
    signed_dist: impl Fn(Point) -> f64,
) -> Vec<Point> {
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

#[inline]
pub(super) fn scalar_to_param(n_cubics: usize, u: f64) -> (usize, f64) {
    let u_clamped = u.clamp(0.0, n_cubics as f64);
    if u_clamped >= n_cubics as f64 {
        return (n_cubics - 1, 1.0);
    }
    let idx = (u_clamped.floor() as usize).min(n_cubics - 1);
    (idx, (u_clamped - idx as f64).clamp(0.0, 1.0))
}

#[inline]
pub(super) fn eval_scalar_param(cubics: &[CubicBez], u: f64) -> Point {
    let p = scalar_to_param(cubics.len(), u);
    cubics[p.0].eval(p.1)
}

#[inline]
pub(super) fn eval_scalar_deriv(cubics: &[CubicBez], u: f64) -> Vec2 {
    let p = scalar_to_param(cubics.len(), u);
    cubics[p.0].deriv().eval(p.1).to_vec2()
}

/// 求有向线段 `a -> b` 与严格凸单调三次链 `qc` 的全部交点 `(s_seg, u_scalar)`（按 `s_seg` 升序）。
///
/// 因 `qc` 严格凸，有向叉积导数 `(b - a) × q'(u)` 最多变号一次，将 `[0, N]` 分为至多两段单调区间；
/// 每段必须先检查端点/极值点距离容差 `|f| <= 1e-8 * |b - a|`，避免贴墙端点因 `±1e-14` 同号舍入被跳过。
pub(super) fn intersect_segment_q_cubics(qc: &[CubicBez], a: Point, b: Point) -> Vec<(f64, f64)> {
    let v = b - a;
    let len = v.hypot();
    if qc.is_empty() || len <= 1e-12 {
        return Vec::new();
    }
    let len2 = len * len;
    let n = qc.len() as f64;
    let f = |u: f64| -> f64 { v.cross(eval_scalar_param(qc, u) - a) };
    let df = |u: f64| -> f64 { v.cross(eval_scalar_deriv(qc, u)) };

    let df0 = df(0.0);
    let dfn = df(n);
    let ranges: [(f64, f64); 2];
    let range_count: usize;
    if df0 * dfn < 0.0 {
        let mut lo = 0.0_f64;
        let mut hi = n;
        let inc = dfn > df0;
        for _ in 0..44 {
            let mid = 0.5 * (lo + hi);
            let dm = df(mid);
            if (inc && dm < 0.0) || (!inc && dm > 0.0) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let u_ext = 0.5 * (lo + hi);
        ranges = [(0.0, u_ext), (u_ext, n)];
        range_count = 2;
    } else {
        ranges = [(0.0, n), (0.0, 0.0)];
        range_count = 1;
    }

    let tol = 1e-8 * len;
    let mut raw_u = Vec::with_capacity(4);
    for &(ra, rb) in &ranges[..range_count] {
        let fa = f(ra);
        let fb = f(rb);
        if fa.abs() <= tol {
            raw_u.push(ra);
        }
        if fb.abs() <= tol {
            raw_u.push(rb);
        }
        if fa * fb < 0.0 {
            let mut lo = ra;
            let mut hi = rb;
            let inc = fb > fa;
            for _ in 0..48 {
                let mid = 0.5 * (lo + hi);
                let fm = f(mid);
                if (inc && fm < 0.0) || (!inc && fm > 0.0) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            raw_u.push(0.5 * (lo + hi));
        }
    }

    raw_u.sort_by(|x, y| x.total_cmp(y));
    let mut dedup_u: Vec<f64> = Vec::with_capacity(raw_u.len());
    for u in raw_u {
        if dedup_u.last().is_none_or(|&prev| (u - prev).abs() >= 1e-5) {
            dedup_u.push(u);
        }
    }

    let mut hits = Vec::with_capacity(dedup_u.len());
    for u in dedup_u {
        let q = eval_scalar_param(qc, u);
        let s = (q - a).dot(v) / len2;
        if (-1e-7..=1.0 + 1e-7).contains(&s) {
            hits.push((s.clamp(0.0, 1.0), u));
        }
    }
    hits.sort_by(|x, y| x.0.total_cmp(&y.0));
    hits
}

/// 将擦边端点投影至 `qc` 上的精确标量参数 `u ∈ [0, N]`（粗采样 + 32 步黄金分割细化）。
pub(super) fn project_point_on_q_cubics(qc: &[CubicBez], pt: Point) -> f64 {
    let n = qc.len();
    let samples_per = 8usize;
    let total = n * samples_per;
    let mut best_u = 0.0_f64;
    let mut best_d2 = f64::INFINITY;
    for i in 0..=total {
        let u = (i as f64) / (samples_per as f64);
        let d2 = (eval_scalar_param(qc, u) - pt).hypot2();
        if d2 < best_d2 {
            best_d2 = d2;
            best_u = u;
        }
    }
    let step = 1.0 / (samples_per as f64);
    let mut a = (best_u - step).max(0.0);
    let mut b = (best_u + step).min(n as f64);
    const INV_PHI: f64 = 0.618_033_988_749_894_9;
    let mut c = b - INV_PHI * (b - a);
    let mut d = a + INV_PHI * (b - a);
    let mut fc = (eval_scalar_param(qc, c) - pt).hypot2();
    let mut fd = (eval_scalar_param(qc, d) - pt).hypot2();
    for _ in 0..32 {
        if fc < fd {
            b = d;
            d = c;
            fd = fc;
            c = b - INV_PHI * (b - a);
            fc = (eval_scalar_param(qc, c) - pt).hypot2();
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + INV_PHI * (b - a);
            fd = (eval_scalar_param(qc, d) - pt).hypot2();
        }
    }
    0.5 * (a + b)
}

/// 精确计算顺时针凸多边形 `poly` 与严格凸内孔 `int(E_Q)` 的布尔差集 `poly \ int(E_Q)`：
/// 每个输出分量均保证严格顺时针（`area2 > 1e-12`）、零自交、零侵入 `int(E_Q)`，
/// 内边直接复用精确三次子段 `q.cubics[pa..pb]`（零弦高误差）。
pub(super) fn subtract_eq_from_convex_poly(
    poly: &[Point],
    outer_rect: KurboRect,
    k: usize,
    q: &ClippedInnerQ,
) -> Vec<SubtractedComp> {
    let n = poly.len();
    if n < 3 {
        return Vec::new();
    }

    struct OpenChain {
        pts: Vec<Point>,
        qa: Option<f64>,
        qb: Option<f64>,
    }

    let mut chains: Vec<OpenChain> = Vec::new();
    let mut cur: Option<OpenChain> = None;
    let mut any_inside = false;

    let push_pt = |buf: &mut Vec<Point>, pt: Point| {
        if buf.last().is_none_or(|p| p.distance(pt) > 1e-9) {
            buf.push(pt);
        }
    };

    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let hits = intersect_segment_q_cubics(&q.cubics, a, b);

        // 构造升序边界参数表 `(s, Option<u_q>)`，起止端点保留命中的 `u_q`。
        let mut knots: Vec<(f64, Option<f64>)> = Vec::with_capacity(hits.len() + 2);
        knots.push((0.0, None));
        for &(s, u) in &hits {
            if s <= 1e-9 {
                knots[0].1 = Some(u);
            } else if s >= 1.0 - 1e-9 {
                if knots.last().is_some_and(|&(ks, _)| ks >= 1.0 - 1e-9) {
                    knots.last_mut().expect("non-empty").1 = Some(u);
                } else {
                    knots.push((1.0, Some(u)));
                }
            } else if knots.last().is_none_or(|&(ks, _)| s - ks > 1e-9) {
                knots.push((s, Some(u)));
            }
        }
        if knots.last().is_none_or(|&(ks, _)| 1.0 - ks > 1e-9) {
            knots.push((1.0, None));
        }

        for win in knots.windows(2) {
            let (s0, u0) = win[0];
            let (s1, u1) = win[1];
            if s1 - s0 <= 1e-9 {
                continue;
            }
            let mid = a.lerp(b, 0.5 * (s0 + s1));
            if !q.contains_hole_interior(outer_rect, k, mid) {
                let p0 = u0.map_or_else(|| a.lerp(b, s0), |u| eval_scalar_param(&q.cubics, u));
                let p1 = u1.map_or_else(|| a.lerp(b, s1), |u| eval_scalar_param(&q.cubics, u));
                if let Some(ref mut ch) = cur {
                    push_pt(&mut ch.pts, p0);
                    push_pt(&mut ch.pts, p1);
                    ch.qb = u1;
                } else {
                    let mut pts = Vec::with_capacity(8);
                    pts.push(p0);
                    push_pt(&mut pts, p1);
                    cur = Some(OpenChain {
                        pts,
                        qa: u0,
                        qb: u1,
                    });
                }
            } else {
                any_inside = true;
                if let Some(ch) = cur.take() {
                    chains.push(ch);
                }
            }
        }
    }
    if let Some(ch) = cur.take() {
        chains.push(ch);
    }
    if chains.is_empty() {
        return Vec::new();
    }
    if !any_inside {
        return if polygon_area2_cw(poly) > 1e-12 {
            vec![SubtractedComp::Poly(poly.to_vec())]
        } else {
            Vec::new()
        };
    }

    if chains.len() >= 2
        && chains[0].qa.is_none()
        && chains.last().expect("len >= 2").qb.is_none()
        && chains
            .last()
            .expect("len >= 2")
            .pts
            .last()
            .expect("non-empty")
            .distance(chains[0].pts[0])
            <= 1e-6
    {
        let tail = chains.pop().expect("len >= 2");
        let head = &mut chains[0];
        let mut merged = tail.pts;
        for &pt in &head.pts {
            push_pt(&mut merged, pt);
        }
        head.pts = merged;
        head.qa = tail.qa;
    }

    let n_cubics = q.cubics.len();
    let mut out = Vec::with_capacity(chains.len());
    for mut ch in chains {
        if ch.pts.len() < 2 {
            continue;
        }
        let u_a = ch
            .qa
            .unwrap_or_else(|| project_point_on_q_cubics(&q.cubics, ch.pts[0]));
        let u_b = ch.qb.unwrap_or_else(|| {
            project_point_on_q_cubics(&q.cubics, *ch.pts.last().expect("len >= 2"))
        });
        let pa = scalar_to_param(n_cubics, u_a);
        let pb = scalar_to_param(n_cubics, u_b);
        if !param_strictly_less(pa, pb) {
            continue;
        }
        ch.pts[0] = eval_cubic_param(&q.cubics, pa);
        *ch.pts.last_mut().expect("len >= 2") = eval_cubic_param(&q.cubics, pb);
        let origin = ch.pts[0];
        let mut area2 = 0.0_f64;
        for win in ch.pts.windows(2) {
            let va = win[0] - origin;
            let vb = win[1] - origin;
            area2 += va.x * vb.y - va.y * vb.x;
        }
        area2 -= cubics_subrange_area2(&q.cubics, pa, pb, origin);
        if area2 > 1e-12 {
            out.push(SubtractedComp::Curved {
                chain: ch.pts,
                pa,
                pb,
            });
        }
    }
    out
}

/// 屏幕坐标系（`+x` 向右、`+y` 向下）下单条三次贝塞尔以 `origin` 为原点的格林公式两倍顺时针有向面积贡献。
#[inline]
fn cubic_signed_area2(cb: CubicBez, origin: Point) -> f64 {
    let p0 = cb.p0 - origin;
    let p1 = cb.p1 - origin;
    let p2 = cb.p2 - origin;
    let p3 = cb.p3 - origin;
    let cross = |a: Vec2, b: Vec2| a.x * b.y - a.y * b.x;
    (6.0 * (cross(p0, p1) + cross(p2, p3))
        + 3.0 * (cross(p0, p2) + cross(p1, p3) + cross(p1, p2))
        + cross(p0, p3))
        * 0.1
}

pub(super) fn cubics_subrange_area2(
    cubics: &[CubicBez],
    a: (usize, f64),
    b: (usize, f64),
    origin: Point,
) -> f64 {
    if a.0 == b.0 {
        return if b.1 > a.1 + 1e-12 {
            cubic_signed_area2(cubics[a.0].subsegment(a.1..b.1), origin)
        } else {
            0.0
        };
    }
    let mut sum = 0.0_f64;
    if a.1 < 1.0 - 1e-12 {
        sum += cubic_signed_area2(cubics[a.0].subsegment(a.1..1.0), origin);
    }
    for &c in &cubics[(a.0 + 1)..b.0] {
        sum += cubic_signed_area2(c, origin);
    }
    if b.1 > 1e-12 {
        sum += cubic_signed_area2(cubics[b.0].subsegment(0.0..b.1), origin);
    }
    sum
}

pub(super) fn locate_on_cubics(
    cubics: &[CubicBez],
    cum: &[f64],
    s: f64,
    prefer_prev: bool,
) -> ((usize, f64), Point, Vec2) {
    let last = cubics.len() - 1;
    let total = cum[cubics.len()];
    let s_clamped = s.clamp(cum[0], total);
    let idx = match cum.binary_search_by(|v| v.total_cmp(&s_clamped)) {
        Ok(i) => {
            if prefer_prev && i > 0 {
                (i - 1).min(last)
            } else {
                i.min(last)
            }
        }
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

pub(super) fn cubic_unit_tangent(cb: CubicBez, t: f64) -> Vec2 {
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

/// 在完整未裁剪的严格单调外角三次链 `cubics` 上求 `(p - m_pt) · t_vec == 0` 的唯一法线交点。
/// 调用不变量：`cubics` 须为完整单调角链（当前仅由 `append_outer_ribbon` 在 `outer_star` 上调用）。
pub(super) fn find_cubics_normal_crossing(
    cubics: &[CubicBez],
    m_pt: Point,
    t_vec: Vec2,
) -> (usize, f64) {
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
pub(super) fn param_strictly_less(a: (usize, f64), b: (usize, f64)) -> bool {
    a.0 < b.0 || (a.0 == b.0 && a.1 + 1e-12 < b.1)
}

#[inline]
pub(super) fn eval_cubic_param(cubics: &[CubicBez], p: (usize, f64)) -> Point {
    cubics[p.0].eval(p.1)
}

pub(super) fn append_cubics_subrange(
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

pub(super) fn append_cubics_subrange_rev(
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
