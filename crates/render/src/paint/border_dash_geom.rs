//! `border_dash` 纯几何与解析求交/清除辅助（归属 `paint::border::border_dash`）。
//!
//! 集中管理与渲染管线解耦的数值几何原语：
//! - 对角 `pad` 外推精确解析清除判定（凸角 3 端点 + 凹角受限 Hölder 对偶范数，零采样混叠）；
//! - 单调三次贝塞尔视口与局域盒裁剪、自适应折线细分及可见弧长收紧；
//! - Voronoi 最近投影、中轴距离、开/闭折线半平面裁剪、三次段格林有向面积与精确子段输出。

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::f64::consts::FRAC_PI_2;

use vello_common::kurbo::{
    BezPath, CubicBez, ParamCurve, ParamCurveArclen, ParamCurveDeriv, Point, Rect as KurboRect,
    Vec2,
};
use zenui_style::cascade::CornerShapeVal;

use super::super::super::superellipse;
use super::super::monotonic_cubic_interval_1d;
use super::{DASH_ACCURACY, MAX_INNER_SUBDIV_DEPTH, to_local_corner};

#[inline]
pub(super) fn line_cubic(a: Point, b: Point) -> CubicBez {
    CubicBez::new(a, a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b)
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
///   上分片凸，精确 `O(1)` 3 端点检查即得全局最大值；
/// - 对角为凹角（`K_opp < 0` 或 `notch`）：对安全补集 `E_pad` 与 `B_opp'` 用受限 Hölder 对偶范数
///   支撑函数差求精确像素欧氏最小净距（`z = s^p` 换元彻底消除高阶凹角 `O(1/p)` 尖膝奇异性）。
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
    // 覆盖两侧贝塞尔逼近的最大径向误差：20 段 G¹ 超椭圆 < 2e-5 * r，1 段 KAPPA `scoop` < 2.73e-4 * r。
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
                pad_y + i_y * superellipse::superellipse_phi(s, k_shape)
            };
            let s_opp = ((hole_w - x) / opp_rx).clamp(0.0, 1.0);
            let y_opp = hole_h - opp_ry * superellipse::superellipse_phi(s_opp, opp_shape);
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
    // 任意区间 `[ta, tb] ⊆ [0, π/2]` 上 `cos(tb) <= cos(θ) <= cos(ta)` 且 `sin(ta) <= sin(θ) <= sin(tb)`，
    // 因此 `h_opp(cos(tb), sin(ta)) - h_e_pad(cos(ta), sin(tb))` 为全局精确下界。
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

/// 求射线 `m_pt + lam * n_in`（`lam >= 0`）与折线 `q_pts` 的最近交点参数及命中段下标 `(lam, seg_idx)`。
pub(super) fn ray_polyline_crossing(
    q_pts: &[Point],
    m_pt: Point,
    n_in: Vec2,
) -> Option<(f64, usize)> {
    let mut best: Option<(f64, usize)> = None;
    for (seg_idx, seg) in q_pts.windows(2).enumerate() {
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
            if best.is_none_or(|(b, _)| clamped < b) {
                best = Some((clamped, seg_idx));
            }
        }
    }
    best
}

pub(super) fn sample_m_cubic_rec(
    cb: CubicBez,
    s_start: f64,
    s_end: f64,
    flatness_limit: f64,
    depth: u8,
    m_pts: &mut Vec<Point>,
    m_s: &mut Vec<f64>,
) {
    if depth < MAX_INNER_SUBDIV_DEPTH {
        let d1 = cb.p1.distance(cb.p0.lerp(cb.p3, 1.0 / 3.0));
        let d2 = cb.p2.distance(cb.p0.lerp(cb.p3, 2.0 / 3.0));
        if d1.max(d2) > flatness_limit {
            let left = cb.subsegment(0.0..0.5);
            let right = cb.subsegment(0.5..1.0);
            let s_mid = (s_start + left.arclen(DASH_ACCURACY)).clamp(s_start, s_end);
            sample_m_cubic_rec(left, s_start, s_mid, flatness_limit, depth + 1, m_pts, m_s);
            sample_m_cubic_rec(right, s_mid, s_end, flatness_limit, depth + 1, m_pts, m_s);
            return;
        }
    }
    if m_pts.last().is_none_or(|p| p.distance(cb.p3) > 1e-9) {
        m_pts.push(cb.p3);
        m_s.push(s_end);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sample_q_cubic_rec(
    cb: CubicBez,
    cidx: usize,
    t0: f64,
    t1: f64,
    flatness_limit: f64,
    depth: u8,
    q_pts: &mut Vec<Point>,
    q_params: &mut Vec<(usize, f64)>,
) {
    if depth < MAX_INNER_SUBDIV_DEPTH {
        let d1 = cb.p1.distance(cb.p0.lerp(cb.p3, 1.0 / 3.0));
        let d2 = cb.p2.distance(cb.p0.lerp(cb.p3, 2.0 / 3.0));
        if d1.max(d2) > flatness_limit {
            let tm = 0.5 * (t0 + t1);
            sample_q_cubic_rec(
                cb.subsegment(0.0..0.5),
                cidx,
                t0,
                tm,
                flatness_limit,
                depth + 1,
                q_pts,
                q_params,
            );
            sample_q_cubic_rec(
                cb.subsegment(0.5..1.0),
                cidx,
                tm,
                t1,
                flatness_limit,
                depth + 1,
                q_pts,
                q_params,
            );
            return;
        }
    }
    if t1 >= 1.0 - 1e-12 || q_pts.last().is_none_or(|p| p.distance(cb.p3) > 1e-9) {
        q_pts.push(cb.p3);
        q_params.push((cidx, t1));
    }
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

/// 求点 `p` 到 `m_pts` 的中轴判定距离：全部顶点均严格落在光滑曲线 `M` 上（零内凹弦高），
/// 同时对非邻接非断开直段做线段投影，仅在连续光滑段（`cos θ >= 0.95`）上跳过 `cut_seg ± 2`，
/// 遇 `C⁰` 邻角折点或视口裁断跳变 `m_gaps` 立刻停止跳过，确保邻角长直臂绝不被忽略且视口跳变不形成伪连线。
pub(super) fn min_dist_for_medial(
    m_pts: &[Point],
    m_gaps: &[usize],
    cut_seg: usize,
    p: Point,
) -> f64 {
    let mut best_d2 = f64::INFINITY;
    for &v in m_pts {
        best_d2 = best_d2.min((p - v).hypot2());
    }
    let seg_count = m_pts.len().saturating_sub(1);
    let is_smooth_joint = |v_idx: usize| -> bool {
        if v_idx == 0
            || v_idx >= seg_count
            || m_gaps.contains(&(v_idx - 1))
            || m_gaps.contains(&v_idx)
        {
            return false;
        }
        let d0 = m_pts[v_idx] - m_pts[v_idx - 1];
        let d1 = m_pts[v_idx + 1] - m_pts[v_idx];
        let l0 = d0.hypot();
        let l1 = d1.hypot();
        l0 > 1e-12 && l1 > 1e-12 && d0.dot(d1) >= 0.95 * l0 * l1
    };
    let mut skip_lo = cut_seg;
    while skip_lo > cut_seg.saturating_sub(2) && is_smooth_joint(skip_lo) {
        skip_lo -= 1;
    }
    let mut skip_hi = cut_seg;
    while skip_hi < (cut_seg + 2).min(seg_count.saturating_sub(1)) && is_smooth_joint(skip_hi + 1) {
        skip_hi += 1;
    }
    for i in 0..seg_count {
        if (skip_lo..=skip_hi).contains(&i) || m_gaps.contains(&i) {
            continue;
        }
        let a = m_pts[i];
        let b = m_pts[i + 1];
        let ab = b - a;
        let len2 = ab.hypot2();
        let t = if len2 <= 1e-24 {
            0.0
        } else {
            ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
        };
        best_d2 = best_d2.min((p - (a + ab * t)).hypot2());
    }
    best_d2.sqrt()
}

/// 求点 `q` 在折线 `(pts, s_vals)` 上的精确最近投影弧长（跳过视口裁断跳变段 `gaps`）。
pub(super) fn closest_arclen_on_polyline(
    pts: &[Point],
    s_vals: &[f64],
    gaps: &[usize],
    q: Point,
) -> f64 {
    closest_arclen_from(pts, s_vals, gaps, q, 0).0
}

/// 从 `start_seg` 起求点 `q` 在折线 `(pts, s_vals)` 上的最近投影弧长、命中段索引、投影点与有符号内侧距离。
pub(super) fn closest_arclen_from(
    pts: &[Point],
    s_vals: &[f64],
    gaps: &[usize],
    q: Point,
    start_seg: usize,
) -> (f64, usize, Point, f64) {
    let seg_count = pts.len().saturating_sub(1);
    let mut best_d2 = f64::INFINITY;
    let mut best_seg = start_seg.min(seg_count.saturating_sub(1));
    let mut best_s = s_vals[best_seg];
    let mut best_proj = pts[best_seg];
    let mut best_signed_in = 0.0_f64;
    for i in start_seg.min(seg_count)..seg_count {
        if gaps.contains(&i) {
            continue;
        }
        let a = pts[i];
        let b = pts[i + 1];
        let ab = b - a;
        let len2 = ab.hypot2();
        let t = if len2 <= 1e-24 {
            0.0
        } else {
            ((q - a).dot(ab) / len2).clamp(0.0, 1.0)
        };
        let proj = a + ab * t;
        let d2 = (q - proj).hypot2();
        if d2 < best_d2 {
            best_d2 = d2;
            best_seg = i;
            best_s = s_vals[i] + (s_vals[i + 1] - s_vals[i]) * t;
            best_proj = proj;
            best_signed_in = if len2 > 1e-24 {
                (ab.x * (q.y - proj.y) - ab.y * (q.x - proj.x)) / len2.sqrt()
            } else {
                0.0
            };
        }
    }
    (best_s, best_seg, best_proj, best_signed_in)
}

/// 在单调非减弧长表 `(pts, s_vals)` 上线性插值 `s`，返回所在段下界索引与插值点。
pub(super) fn eval_polyline_at_s(pts: &[Point], s_vals: &[f64], s: f64) -> (usize, Point) {
    let last = pts.len() - 1;
    if s <= s_vals[0] {
        return (0, pts[0]);
    }
    if s >= s_vals[last] {
        return (last, pts[last]);
    }
    let hi = s_vals.partition_point(|&v| v < s);
    let lo = hi - 1;
    let ds = s_vals[hi] - s_vals[lo];
    let t = if ds <= 1e-15 {
        0.0
    } else {
        ((s - s_vals[lo]) / ds).clamp(0.0, 1.0)
    };
    (lo, pts[lo].lerp(pts[hi], t))
}

/// 屏幕坐标系（`+x` 向右、`+y` 向下）下多边形的两倍顺时针有向面积（以 `poly[0]` 为原点防大坐标相消）。
pub(super) fn signed_area_cw(poly: &[Point]) -> f64 {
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

/// 用半平面 `signed_dist(p) >= 0` 裁剪两端已落在半平面内的开折线 `qa -> ... -> qb`
/// （首尾端点数学上位于 `Q ⊆ {lx >= w, ly >= w}`，按 `max(0.0)` 免疫超大坐标 ULP 相消，保证严格保端点）。
pub(super) fn clip_open_chain_halfplane(
    chain: &[Point],
    signed_dist: impl Fn(Point) -> f64,
) -> Vec<Point> {
    if chain.len() < 2 {
        return Vec::new();
    }
    let last = chain.len() - 1;
    let mut out = Vec::with_capacity(chain.len() + 2);
    let mut prev = chain[0];
    let mut prev_d = signed_dist(prev).max(0.0);
    let mut prev_in = true;
    out.push(prev);
    for (i, &curr) in chain.iter().enumerate().skip(1) {
        let raw_d = signed_dist(curr);
        let curr_d = if i == last { raw_d.max(0.0) } else { raw_d };
        let curr_in = i == last || curr_d >= -1e-12;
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
    if let Some(tail) = out.last_mut() {
        *tail = chain[last];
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
