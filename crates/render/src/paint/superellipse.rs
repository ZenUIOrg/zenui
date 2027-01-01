//! W3C CSS Borders 4 `corner-shape` / `superellipse(K)` 几何规范核心：
//! - W3C 对角内凸包防重叠缩放（防止大凹角 `scoop`/`notch` 对角交叉反转）；
//! - 逐角命中判定（覆盖全部凸角与凹角超椭圆，供 `ClipShape::RoundedRect` 与 `Scene::hit_test` 复用）；
//! - 严格单调 20 段切线三角形 G¹ 参数三次贝塞尔路径构造（供 Tier-1 `SparseStrips` 精确渲染凹角、`p > 8` 与复杂边框/阴影）；
//! - 与 `sdf_common.wgsl` 同源的 Tier-0 凸角准入谓词、边框内缩系数及离线精度误差表门禁。

use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_4};

use vello_common::kurbo::{BezPath, CubicBez, PathEl, Point as KurboPoint, Rect as KurboRect};
use zenui_style::cascade::CornerShapeVal;

use super::shape::CornerRadii;

/// 固定 4 段 `22.5°` 四分之一圆弧三次贝塞尔切线手柄长度 `(4/3) * tan(π / 32)`：
/// 径向误差 `<= 6.66e-8 * r`（`r = 4096` 时 `0.00027 px`），四角累计弧长偏差 `<= 0.00088 px`。
const QUARTER_ARC_4SEG_K: f64 = 0.131_321_871_142_885_65;
const QUARTER_ARC_4SEG_CS: [(f64, f64); 5] = [
    (1.0, 0.0),
    (0.923_879_532_511_286_7, 0.382_683_432_365_089_8),
    (FRAC_1_SQRT_2, FRAC_1_SQRT_2),
    (0.382_683_432_365_089_8, 0.923_879_532_511_286_7),
    (0.0, 1.0),
];

/// 计算单角曲线在归一化角坐标系 `(s, t) ∈ [0, 1]²` 中给定横坐标 `s` 对应的纵坐标 `t = φ_K(s)`：
/// `(0, 0)` 为盒外角顶点，`(1, 0)` 与 `(0, 1)` 为两条盒边切点。
#[inline]
pub(crate) fn superellipse_phi(s: f64, shape: CornerShapeVal) -> f64 {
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
    let p = 2.0_f64.powf(k.abs());
    if k > 0.0 {
        let one_minus_s = (1.0 - s).clamp(0.0, 1.0);
        let inner = (1.0 - one_minus_s.powf(p)).max(0.0);
        (1.0 - inner.powf(1.0 / p)).clamp(0.0, 1.0)
    } else {
        (1.0 - s.powf(p)).max(0.0).powf(1.0 / p).clamp(0.0, 1.0)
    }
}

/// W3C CSS Borders 4 对角防重叠缩放因子（归一化盒 `[0, 1]²` 内的单个对角对 `(TL, BR)` 或 `(TR, BL)`）。
///
/// 若两角均为凸角（`K >= 0`），经邻边缩减后数学上永不交叉，直接零开销返回 `1.0`；
/// 仅当至少一角为凹角（`K < 0`）且对角包围盒重叠（`a1 + a2 > 1 && b1 + b2 > 1`）时，
/// 求解精确最小统一缩放系数 `λ ∈ (0, 1]` 使缩放后两角内曲线恰好相切而不交叉。
pub(crate) fn opposite_corner_scale_factor(
    a1: f64,
    b1: f64,
    s1: CornerShapeVal,
    a2: f64,
    b2: f64,
    s2: CornerShapeVal,
) -> f64 {
    if a1 <= 0.0 || b1 <= 0.0 || a2 <= 0.0 || b2 <= 0.0 {
        return 1.0;
    }
    if s1.is_square()
        || s2.is_square()
        || (s1.is_convex() && s2.is_convex())
        || a1 + a2 <= 1.0
        || b1 + b2 <= 1.0
    {
        return 1.0;
    }
    // 给定角 1 的归一化横坐标 `u1 ∈ [0, 1]`，求 `max_{u2 ∈ [0, 1]} min(a1*u1 + a2*u2, b1*φ1(u1) + b2*φ2(u2))`：
    // 因为前项随 `u2` 严格单增、后项随 `u2` 严格单减，唯一极大值落在两者交点处。
    let best_for_u1 = |u1: f64| -> f64 {
        let y1 = b1
            * if s1.is_notch() {
                1.0
            } else {
                superellipse_phi(u1, s1)
            };
        let x1 = a1 * u1;
        if s2.is_notch() {
            return (x1 + a2).min(y1 + b2);
        }
        if x1 >= y1 + b2 {
            return y1 + b2;
        }
        if x1 + a2 <= y1 {
            return x1 + a2;
        }
        let mut lo = 0.0_f64;
        let mut hi = 1.0_f64;
        for _ in 0..32 {
            let mid = 0.5 * (lo + hi);
            let lhs = x1 + a2 * mid;
            let rhs = y1 + b2 * superellipse_phi(mid, s2);
            if lhs < rhs {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        x1 + a2 * 0.5 * (lo + hi)
    };

    let alpha = if s1.is_notch() {
        best_for_u1(1.0)
    } else {
        const GRID: usize = 32;
        let mut best_idx = 0usize;
        let mut best_val = f64::NEG_INFINITY;
        for i in 0..=GRID {
            let u1 = (i as f64) / (GRID as f64);
            let v = best_for_u1(u1);
            if v > best_val {
                best_val = v;
                best_idx = i;
            }
        }
        let mut lo = (best_idx.saturating_sub(1) as f64) / (GRID as f64);
        let mut hi = ((best_idx + 1).min(GRID) as f64) / (GRID as f64);
        for _ in 0..32 {
            let m1 = lo + 0.381_966_011_25 * (hi - lo);
            let m2 = lo + 0.618_033_988_75 * (hi - lo);
            if best_for_u1(m1) < best_for_u1(m2) {
                lo = m1;
            } else {
                hi = m2;
            }
        }
        best_val.max(best_for_u1(0.5 * (lo + hi)))
    };

    if alpha > 1.0 && alpha.is_finite() {
        (1.0 / alpha).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// 对已完成邻边缩减的 [`CornerRadii`] 施加 W3C CSS Borders 4 对角内凸包防重叠缩放。
pub(crate) fn clamp_opposite_corner_overlap(
    corners: CornerRadii,
    width: f64,
    height: f64,
) -> CornerRadii {
    if !corners.shapes.has_concave() || width <= 0.0 || height <= 0.0 {
        return corners;
    }
    let scale_a = opposite_corner_scale_factor(
        corners.tl.0 / width,
        corners.tl.1 / height,
        corners.shapes.top_left,
        corners.br.0 / width,
        corners.br.1 / height,
        corners.shapes.bottom_right,
    );
    let scale_b = opposite_corner_scale_factor(
        corners.tr.0 / width,
        corners.tr.1 / height,
        corners.shapes.top_right,
        corners.bl.0 / width,
        corners.bl.1 / height,
        corners.shapes.bottom_left,
    );
    let f = scale_a.min(scale_b).clamp(0.0, 1.0);
    if f >= 1.0 - 1e-12 {
        return corners;
    }
    let scale_pair = |(rx, ry): (f64, f64)| -> (f64, f64) {
        let sx = rx * f;
        let sy = ry * f;
        if sx > 0.0 && sy > 0.0 && sx.is_finite() && sy.is_finite() {
            (sx, sy)
        } else {
            (0.0, 0.0)
        }
    };
    CornerRadii {
        tl: scale_pair(corners.tl),
        tr: scale_pair(corners.tr),
        br: scale_pair(corners.br),
        bl: scale_pair(corners.bl),
        shapes: corners.shapes,
    }
}

/// 计算单角 `corner-shape` 在边框内缩或外扩时的半径调节系数（严格有界于 `[0.0, 1.0]`）：
/// - `round` (`K = 1`) 及所有 `K >= 1` 凸角（含 `squircle`）：精确 `1.0`（`inner_raw = max(0, r - b)`）；
/// - `bevel` (`K = 0`): `2 - √2 ≈ 0.5858`（45° 斜边垂直厚度等于边宽）；
/// - `scoop` (`K = -1`): `√2 - 1 ≈ 0.4142`；
/// - `square` / `notch`: `0.0`（`square` 保持直角，`notch` 内切缺口沿内边距盒保持等厚双臂）。
///
/// 系数落在 `[0, 1]` 保证未叠角缩减的原始内缩结果 `inner_raw ⊆ outer` 对任意 `K`、椭圆半径与不等宽四边恒成立；
/// 若后续 `clamp_overlap` 进一步压小内角半径（`inner_clamped != inner_raw`），调用方须额外叠加外盒裁剪。
#[inline]
pub(crate) fn corner_inset_radius_factor(shape: CornerShapeVal) -> f64 {
    if shape.is_round() {
        return 1.0;
    }
    if shape.is_square() || shape.is_notch() {
        return 0.0;
    }
    let h = shape.half_corner_progress();
    if h <= 1e-6 {
        return 0.0;
    }
    ((1.0 - FRAC_1_SQRT_2) / h).clamp(0.0, 1.0)
}

/// 判定归一化角坐标 `(s, t) ∈ [0, 1]²`（距该角两条外边的相对距离）是否落在 `shape` 形状内部。
#[inline]
pub(crate) fn point_in_corner_shape(s: f64, t: f64, shape: CornerShapeVal) -> bool {
    if shape.is_square() {
        return true;
    }
    if shape.is_notch() {
        return s >= 1.0 || t >= 1.0;
    }
    let k = shape.k_f64();
    if k == 0.0 {
        return s + t >= 1.0;
    }
    if shape.is_round() {
        let u = 1.0 - s;
        let v = 1.0 - t;
        return u * u + v * v <= 1.0;
    }
    if shape == CornerShapeVal::SCOOP {
        return s * s + t * t >= 1.0;
    }
    let p = 2.0_f64.powf(k.abs());
    if k > 0.0 {
        let u = (1.0 - s).max(0.0);
        let v = (1.0 - t).max(0.0);
        u.powf(p) + v.powf(p) <= 1.0
    } else {
        s.max(0.0).powf(p) + t.max(0.0).powf(p) >= 1.0
    }
}

/// 校验单角 `(rx, ry, shape)` 是否满足 Tier-0 GPU 解析 SDF 精确域，并返回着色器使用的凸超椭圆幂次 `p`：
/// - 返回 `Some(0.0)`：零半径或 `square`（直角，零弓形裁切）；
/// - 返回 `Some(p)`（`p ∈ [1.0, 8.0]`）：凸超椭圆（`r > 4096` 时仅允许无相消解析幂次 `p ∈ {1, 2, 4}`）；
/// - 返回 `None`：凹角（`K < 0`）、`p > 8` 或 `r > 4096` 的一般幂次，统一交由 Tier-1 `SparseStrips` 精确渲染。
#[inline]
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) fn tier0_corner_exponent(rx: f32, ry: f32, shape: CornerShapeVal) -> Option<f32> {
    if !(rx.is_finite() && ry.is_finite()) {
        return None;
    }
    if rx <= 1e-6 || ry <= 1e-6 || shape.is_square() {
        return Some(0.0);
    }
    if shape.is_concave() {
        return None;
    }
    let p = shape.exponent_p();
    if !p.is_finite() || p < 1.0 - 1e-5 || p > 8.0 + 1e-4 {
        return None;
    }
    let r_max = rx.max(ry);
    let is_special_exact =
        (p - 1.0).abs() < 1e-4 || (p - 2.0).abs() < 1e-4 || (p - 4.0).abs() < 1e-4;
    if r_max > 4096.0 && !is_special_exact {
        return None;
    }
    Some(p as f32)
}

/// 将 4 个角的凸超椭圆指数 `p`（`0.0` 或 `[1.0, 8.0]`）按 4.12 定点无损打包进 2 个 `u32`：
/// `1.0` / `2.0` / `4.0` / `8.0` 全部比特精确编码（`p * 4096`），零 NaN 风险。
#[inline]
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) fn pack_corner_p_pair(p0: f32, p1: f32) -> u32 {
    let enc = |p: f32| -> u32 {
        if !p.is_finite() || p <= 0.0 {
            0
        } else {
            (p * 4096.0).round().clamp(0.0, 65535.0) as u32
        }
    };
    (enc(p0) << 16) | enc(p1)
}

/// 解包由 [`pack_corner_p_pair`] 打包的两个超椭圆幂次（供 CPU 校验与离线测试复用）。
#[inline]
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) fn unpack_corner_p_pair(packed: u32) -> (f32, f32) {
    let hi = ((packed >> 16) & 0xffff) as f32 / 4096.0;
    let lo = (packed & 0xffff) as f32 / 4096.0;
    (hi, lo)
}

/// 按顺时针方向向 `path` 追加单个超椭圆角弧（`corner`: `0=TL, 1=TR, 2=BR, 3=BL`）。
///
/// 假定当前路径点已位于该角的入边切点：
/// - `TL`: `(x0, y0 + ry) -> (x0 + rx, y0)`
/// - `TR`: `(x1 - rx, y0) -> (x1, y0 + ry)`
/// - `BR`: `(x1, y1 - ry) -> (x1 - rx, y1)`
/// - `BL`: `(x0 + rx, y1) -> (x0, y1 - ry)`
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_superellipse_corner(
    path: &mut BezPath,
    corner: usize,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    rx: f64,
    ry: f64,
    shape: CornerShapeVal,
) {
    // 将归一化角坐标 `(s, t) ∈ [0, 1]²`（`(0, 0)` 为盒外角顶点，`(1, 0)` 沿水平边，`(0, 1)` 沿垂直边）
    // 映射至实际盒坐标。
    let map_st = |s: f64, t: f64| -> KurboPoint {
        match corner {
            0 => KurboPoint::new(x0 + s * rx, y0 + t * ry), // TL
            1 => KurboPoint::new(x1 - s * rx, y0 + t * ry), // TR
            2 => KurboPoint::new(x1 - s * rx, y1 - t * ry), // BR
            _ => KurboPoint::new(x0 + s * rx, y1 - t * ry), // BL
        }
    };
    // 顺时针行走顺序：TL/BR 从 `(0, 1) -> (1, 0)`；TR/BL 从 `(1, 0) -> (0, 1)`。
    let forward_to_horizontal = corner == 0 || corner == 2;
    let end_st = if forward_to_horizontal {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };

    if rx <= 0.0 || ry <= 0.0 {
        return;
    }
    if shape.is_square() {
        path.line_to(map_st(0.0, 0.0));
        path.line_to(map_st(end_st.0, end_st.1));
        return;
    }
    if shape == CornerShapeVal::BEVEL {
        path.line_to(map_st(end_st.0, end_st.1));
        return;
    }
    if shape.is_notch() {
        path.line_to(map_st(1.0, 1.0));
        path.line_to(map_st(end_st.0, end_st.1));
        return;
    }
    if shape.is_round() || shape == CornerShapeVal::SCOOP {
        let is_round = shape.is_round();
        let emit = |s: f64, t: f64| -> KurboPoint {
            if forward_to_horizontal {
                map_st(s, t)
            } else {
                map_st(t, s)
            }
        };
        for seg in 0..4usize {
            let (c0, s0) = QUARTER_ARC_4SEG_CS[seg];
            let (c1, s1) = QUARTER_ARC_4SEG_CS[seg + 1];
            let (p1, p2, p3) = if is_round {
                (
                    emit(
                        (1.0 - c0) + QUARTER_ARC_4SEG_K * s0,
                        (1.0 - s0) - QUARTER_ARC_4SEG_K * c0,
                    ),
                    emit(
                        (1.0 - c1) - QUARTER_ARC_4SEG_K * s1,
                        (1.0 - s1) + QUARTER_ARC_4SEG_K * c1,
                    ),
                    emit(1.0 - c1, 1.0 - s1),
                )
            } else {
                (
                    emit(s0 + QUARTER_ARC_4SEG_K * c0, c0 - QUARTER_ARC_4SEG_K * s0),
                    emit(s1 - QUARTER_ARC_4SEG_K * c1, c1 + QUARTER_ARC_4SEG_K * s1),
                    emit(s1, c1),
                )
            };
            path.curve_to(p1, p2, p3);
        }
        return;
    }

    // 一般有限超椭圆（凸 `K > 0` 如 `squircle` 或凹 `K < 0` 如 `superellipse(-2)`）：
    // `p >= 2` 按法向转角 `α`、`1 < p < 2` 按极角 `θ` 放置非均匀节点，构造每八分象限 10 段（单角 20 段）
    // 切线三角形 G¹ 参数三次贝塞尔：每个控制点严格落在 `[u_a, u_b] × [v_b, v_a]` 单调包围盒内，
    // 数学上保证严格单调、零越界外鼓、零凹角自交，且全幂次 `p ∈ (1, 1024]` 径向误差 `< 2e-5 * r`。
    let k = shape.k_f64();
    let p = 2.0_f64.powf(k.abs()).clamp(1.0, 1024.0);
    if p <= 1.0001 {
        if forward_to_horizontal {
            path.line_to(map_st(1.0, 0.0));
        } else {
            path.line_to(map_st(0.0, 1.0));
        }
        return;
    }
    let is_convex = k > 0.0;
    let ud = 2.0_f64.powf(-1.0 / p);
    const SEGS_PER_OCTANT: usize = 10;
    const KNOT_FRACS_HIGH: [f64; SEGS_PER_OCTANT + 1] = [
        0.0, 0.002, 0.01, 0.035, 0.09, 0.18, 0.30, 0.45, 0.62, 0.81, 1.0,
    ];
    const KNOT_FRACS_LOW: [f64; SEGS_PER_OCTANT + 1] = [
        0.0, 0.02, 0.07, 0.15, 0.25, 0.36, 0.48, 0.61, 0.74, 0.87, 1.0,
    ];
    let knot_fracs = if p < 2.0 {
        &KNOT_FRACS_LOW
    } else {
        &KNOT_FRACS_HIGH
    };

    // 计算第一八分象限节点 `(u, v, slope)`，`slope = dv/du ∈ [-1, 0]`：
    // - `p >= 2` 按法向转角 `α` 参数化，自动把节点聚拢到 `O(1/p)` 高曲率拐角带；
    // - `1 < p < 2` 按极角 `θ` 参数化 `u = sin(θ)^(2/p), v = cos(θ)^(2/p)`，均匀覆盖近斜边全弧。
    let eval_knot = |frac: f64| -> (f64, f64, f64) {
        if frac <= 0.0 {
            return (0.0, 1.0, 0.0);
        }
        if frac >= 1.0 {
            return (ud, ud, -1.0);
        }
        if p < 2.0 {
            let theta = FRAC_PI_4 * frac;
            let u = theta.sin().powf(2.0 / p);
            let v = theta.cos().powf(2.0 / p);
            let m = -(u / v).powf(p - 1.0);
            (u, v, m)
        } else {
            let tan_a = (FRAC_PI_4 * frac).tan();
            let lambda = tan_a.powf(1.0 / (p - 1.0));
            let v = (1.0 + lambda.powf(p)).powf(-1.0 / p);
            let u = lambda * v;
            (u, v, -tan_a)
        }
    };

    // 单次计算八分象限 1 的 `SEGS_PER_OCTANT`（10）段 G¹ 严格单调三次贝塞尔 `[(p0, c1, c2, p1)]`。
    let mut oct1 = [((0.0_f64, 0.0_f64), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)); SEGS_PER_OCTANT];
    for i in 0..SEGS_PER_OCTANT {
        let (ua, va, m0) = eval_knot(knot_fracs[i]);
        let (ub, vb, m1) = eval_knot(knot_fracs[i + 1]);
        let denom = m0 - m1;
        let uq = if denom.abs() > 1e-12 {
            (((vb - va) + m0 * ua - m1 * ub) / denom).clamp(ua, ub)
        } else {
            0.5 * (ua + ub)
        };
        let vq = (va + m0 * (uq - ua)).clamp(vb, va);
        let mx = 0.5 * (ua + ub);
        let my = 0.5 * (va + vb);
        let eval_mid = |w: f64| -> f64 {
            let bx = (mx + 0.75 * w * (uq - mx)).clamp(0.0, 1.0);
            let by = (my + 0.75 * w * (vq - my)).clamp(0.0, 1.0);
            bx.powf(p) + by.powf(p) - 1.0
        };
        let w = if eval_mid(1.0) <= 0.0 {
            1.0
        } else if eval_mid(0.0) >= 0.0 {
            0.0
        } else {
            let mut lo = 0.0_f64;
            let mut hi = 1.0_f64;
            for _ in 0..32 {
                let mid = 0.5 * (lo + hi);
                if eval_mid(mid) < 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            0.5 * (lo + hi)
        };
        let c1 = (ua + w * (uq - ua), va + w * (vq - va));
        let c2 = (ub + w * (uq - ub), vb + w * (vq - vb));
        oct1[i] = ((ua, va), c1, c2, (ub, vb));
    }

    // 利用 `(u, v) <-> (v, u)` 对称性将 10 段八分象限 1 组合为从 `(s=1, t=0)` 走向 `(s=0, t=1)` 的 20 段。
    let to_st = |uv: (f64, f64)| -> KurboPoint {
        if is_convex {
            map_st(1.0 - uv.0, 1.0 - uv.1)
        } else {
            map_st(uv.0, uv.1)
        }
    };
    let mut cubics: [(KurboPoint, KurboPoint, KurboPoint); SEGS_PER_OCTANT * 2] =
        [(KurboPoint::ZERO, KurboPoint::ZERO, KurboPoint::ZERO); SEGS_PER_OCTANT * 2];
    let mut idx = 0usize;

    if is_convex {
        for &(_, c1, c2, p1) in &oct1 {
            cubics[idx] = (to_st(c1), to_st(c2), to_st(p1));
            idx += 1;
        }
        for &(p0, c1, c2, _) in oct1.iter().rev() {
            cubics[idx] = (
                to_st((c2.1, c2.0)),
                to_st((c1.1, c1.0)),
                to_st((p0.1, p0.0)),
            );
            idx += 1;
        }
    } else {
        for &(_, c1, c2, p1) in &oct1 {
            cubics[idx] = (
                to_st((c1.1, c1.0)),
                to_st((c2.1, c2.0)),
                to_st((p1.1, p1.0)),
            );
            idx += 1;
        }
        for &(p0, c1, c2, _) in oct1.iter().rev() {
            cubics[idx] = (to_st(c2), to_st(c1), to_st(p0));
            idx += 1;
        }
    }

    if !forward_to_horizontal {
        for (c1, c2, end) in cubics {
            path.curve_to(c1, c2, end);
        }
    } else {
        // TL/BR：需从 `(0, 1)` 走向 `(1, 0)`，将三次贝塞尔序列严格逆向。
        let start_pt = map_st(1.0, 0.0);
        for i in (0..cubics.len()).rev() {
            let (c1, c2, _) = cubics[i];
            let prev_pt = if i == 0 { start_pt } else { cubics[i - 1].2 };
            path.curve_to(c2, c1, prev_pt);
        }
    }
}

/// 构造矩形单角（`0=TL, 1=TR, 2=BR, 3=BL`，顺时针）与 [`append_superellipse_corner`] 严格同源的
/// 三次贝塞尔段序列（供虚线/点线中心线与不对称斜切描边宽共享）：
/// - 零半径或退化盒返回空向量；
/// - `round` / `scoop` 产出 4 段、`bevel`（及 `p <= 1.0001`）产出 1 段、`square` / `notch` 产出 2 段、其余有限超椭圆产出 20 段。
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) fn corner_shape_cubics(
    rect: KurboRect,
    corners: CornerRadii,
    corner: usize,
) -> Vec<CubicBez> {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Vec::new();
    }
    let ((rx, ry), shape, start) = match corner {
        0 => (
            corners.tl,
            corners.shapes.top_left,
            KurboPoint::new(rect.x0, rect.y0 + corners.tl.1),
        ),
        1 => (
            corners.tr,
            corners.shapes.top_right,
            KurboPoint::new(rect.x1 - corners.tr.0, rect.y0),
        ),
        2 => (
            corners.br,
            corners.shapes.bottom_right,
            KurboPoint::new(rect.x1, rect.y1 - corners.br.1),
        ),
        _ => (
            corners.bl,
            corners.shapes.bottom_left,
            KurboPoint::new(rect.x0 + corners.bl.0, rect.y1),
        ),
    };
    if rx <= 0.0 || ry <= 0.0 {
        return Vec::new();
    }
    let mut path = BezPath::new();
    path.move_to(start);
    append_superellipse_corner(
        &mut path, corner, rect.x0, rect.y0, rect.x1, rect.y1, rx, ry, shape,
    );
    let mut out = Vec::new();
    let mut cur = start;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => cur = p,
            PathEl::LineTo(p) => {
                out.push(CubicBez::new(
                    cur,
                    cur.lerp(p, 1.0 / 3.0),
                    cur.lerp(p, 2.0 / 3.0),
                    p,
                ));
                cur = p;
            }
            PathEl::CurveTo(c1, c2, p) => {
                out.push(CubicBez::new(cur, c1, c2, p));
                cur = p;
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use vello_common::kurbo::{Rect as KurboRect, Shape};
    use zenui_style::cascade::CornerShapes;

    use super::super::shape::build_rounded_rect_path;

    // -------------------------------------------------------------------------
    // 离线数值误差表门禁（与 `sdf_common.wgsl` 1:1 同构的 `f32` 求值器 vs `f64` GL16 参考）：
    //   1. 椭圆雅可比约化（含 `50,000 : 0.1` 偏心率）< 0.01 LSB；
    //   2. 凸超椭圆 `r <= 4096` 全八分象限（`p ∈ [1, 8]`）< 0.1 LSB；
    //   3. 凸超椭圆 `r = 50,000` 可见切线带（`p ∈ {1, 2, 4}` 及 Horner 域）< 0.25 LSB；
    //   4. W3C CSS Borders 4 对角重叠缩放精确性及 `BezPath` 绕数一致性。
    // -------------------------------------------------------------------------

    const GL4_X: [f32; 2] = [0.339_981_04, 0.861_136_3];
    const GL4_W: [f32; 2] = [0.652_145_15, 0.347_854_85];

    const GL16_X: [f64; 8] = [
        0.095_012_509_837_637_44,
        0.281_603_550_779_258_9,
        0.458_016_777_657_227_37,
        0.617_876_244_402_643_8,
        0.755_404_408_355_003,
        0.865_631_202_387_831_8,
        0.944_575_023_073_232_6,
        0.989_400_934_991_649_9,
    ];
    const GL16_W: [f64; 8] = [
        0.189_450_610_455_068_5,
        0.182_603_415_044_923_58,
        0.169_156_519_395_002_54,
        0.149_595_988_816_576_74,
        0.124_628_971_255_533_87,
        0.095_158_511_682_492_78,
        0.062_253_523_938_647_89,
        0.027_152_459_411_754_095,
    ];

    fn se_t_of_u_f64(u: f64, r: f64, p: f64) -> f64 {
        if (p - 1.0).abs() < 1e-12 {
            return u;
        }
        let un = (u / r).clamp(0.0, 1.0);
        let w = un.powf(p);
        if w < 1e-4 {
            let a = 1.0 / p;
            return r
                * (a * w)
                * (1.0
                    + w * ((1.0 - a) * 0.5
                        + w * ((1.0 - a) * (2.0 - a) / 6.0
                            + w * ((1.0 - a) * (2.0 - a) * (3.0 - a) / 24.0))));
        }
        r * (1.0 - (1.0 - w).max(0.0).powf(1.0 / p))
    }

    fn se_u_of_t_f64(t: f64, r: f64, p: f64) -> f64 {
        if (p - 1.0).abs() < 1e-12 {
            return t;
        }
        let tn = (t / r).clamp(0.0, 1.0);
        if tn < 1e-4 {
            let poly = p
                * tn
                * (1.0
                    + tn * ((1.0 - p) * 0.5
                        + tn * ((p - 1.0) * (p - 2.0) / 6.0
                            - tn * (p - 1.0) * (p - 2.0) * (p - 3.0) / 24.0)));
            return r * poly.max(0.0).powf(1.0 / p);
        }
        r * (1.0 - (1.0 - tn).powf(p)).max(0.0).powf(1.0 / p)
    }

    fn ref_se_spandrel_f64(s0: f64, s1: f64, t0: f64, t1: f64, rx: f64, ry: f64, p: f64) -> f64 {
        if rx <= 1e-9 || ry <= 1e-9 || s1 <= s0 || t1 <= t0 {
            return 0.0;
        }
        let k = rx / ry;
        let r = rx;
        let u0 = (rx - s1).max(0.0);
        let u1 = (rx - s0).min(rx);
        let kt0 = (t0 * k).min(r);
        let kt1 = (t1 * k).min(r);
        if u1 <= u0 || kt1 <= kt0 {
            return 0.0;
        }
        let a_raw = se_u_of_t_f64(kt0, r, p);
        if u1 <= a_raw {
            return 0.0;
        }
        let b_raw = se_u_of_t_f64(kt1, r, p);
        let sub = (u1 - u0) * (kt1 - kt0);
        if u0 >= b_raw {
            return sub * (ry / rx);
        }
        let a = a_raw.clamp(u0, u1);
        let b = b_raw.clamp(u0, u1);
        let mut area = (u1 - b) * (kt1 - kt0);
        if b > a {
            let ud = r * 2.0_f64.powf(-1.0 / p);
            let intervals: &[(f64, f64)] = if a < ud && ud < b {
                &[(a, ud), (ud, b)]
            } else {
                &[(a, b)]
            };
            for &(lo, hi) in intervals {
                let mid = 0.5 * (lo + hi);
                let half = 0.5 * (hi - lo);
                let mut acc = 0.0;
                for i in 0..8 {
                    let hm =
                        (se_t_of_u_f64(mid - half * GL16_X[i], r, p) - kt0).clamp(0.0, kt1 - kt0);
                    let hp =
                        (se_t_of_u_f64(mid + half * GL16_X[i], r, p) - kt0).clamp(0.0, kt1 - kt0);
                    acc += GL16_W[i] * (hm + hp);
                }
                area += half * acc;
            }
        }
        area * (ry / rx)
    }

    fn wgsl_se_t_of_u_f32(u: f32, r: f32, p: f32) -> f32 {
        if (p - 1.0).abs() < 1e-4 {
            return u;
        }
        if (p - 2.0).abs() < 1e-4 {
            let root = ((r - u) * (r + u)).max(0.0).sqrt();
            return (u * u) / (r + root).max(1e-6);
        }
        let un = (u / r).clamp(0.0, 1.0);
        if (p - 4.0).abs() < 1e-4 {
            let u2 = un * un;
            let w = u2 * u2;
            let omw = (1.0 - w).max(0.0);
            let s2 = omw.sqrt();
            let s4 = s2.sqrt();
            return r * w / ((1.0 + s2) * (1.0 + s4));
        }
        let w = if un > 0.0 { un.powf(p) } else { 0.0 };
        let inv_p = 1.0 / p;
        if w < 1e-2 {
            let c1 = (1.0 - inv_p) * 0.5;
            let c2 = (1.0 - inv_p) * (2.0 - inv_p) * (1.0 / 6.0);
            let c3 = (1.0 - inv_p) * (2.0 - inv_p) * (3.0 - inv_p) * (1.0 / 24.0);
            return r * (inv_p * w) * (1.0 + w * (c1 + w * (c2 + w * c3)));
        }
        r * (1.0 - (1.0 - w).max(0.0).powf(inv_p))
    }

    fn wgsl_se_u_of_t_f32(t: f32, r: f32, p: f32) -> f32 {
        if (p - 1.0).abs() < 1e-4 {
            return t;
        }
        if (p - 2.0).abs() < 1e-4 {
            return (t * (2.0 * r - t)).max(0.0).sqrt();
        }
        let tn = (t / r).clamp(0.0, 1.0);
        if (p - 4.0).abs() < 1e-4 {
            let poly = tn * (4.0 + tn * (-6.0 + tn * (4.0 - tn)));
            return r * poly.max(0.0).sqrt().sqrt();
        }
        let inv_p = 1.0 / p;
        if tn < 1e-2 {
            let c1 = (1.0 - p) * 0.5;
            let c2 = (p - 1.0) * (p - 2.0) * (1.0 / 6.0);
            let c3 = -(p - 1.0) * (p - 2.0) * (p - 3.0) * (1.0 / 24.0);
            let poly = p * tn * (1.0 + tn * (c1 + tn * (c2 + tn * c3)));
            return r * poly.max(0.0).powf(inv_p);
        }
        let om = (1.0 - tn).max(0.0);
        r * (1.0 - om.powf(p)).max(0.0).powf(inv_p)
    }

    fn wgsl_circle_spandrel_f32(
        s0: f32,
        s1: f32,
        u0: f32,
        t0: f32,
        t1: f32,
        v0: f32,
        r: f32,
    ) -> f32 {
        if r <= 1e-6 || s1 <= s0 || t1 <= t0 {
            return 0.0;
        }
        let u1 = (u0 + (s1 - s0)).min(r);
        let v1 = (v0 + (t1 - t0)).min(r);
        let swap = (s0 + s1) < (t0 + t1);
        let (cu0, cu1, ct0, ct1) = if swap {
            (v0, v1, s0, s1)
        } else {
            (u0, u1, t0, t1)
        };
        if cu1 <= cu0 || ct1 <= ct0 {
            return 0.0;
        }
        let a_raw = (ct0 * (2.0 * r - ct0)).max(0.0).sqrt();
        if cu1 <= a_raw {
            return 0.0;
        }
        let b_raw = (ct1 * (2.0 * r - ct1)).max(0.0).sqrt();
        let sub_area = (cu1 - cu0) * (ct1 - ct0);
        if cu0 >= b_raw {
            return sub_area;
        }
        let a = a_raw.clamp(cu0, cu1);
        let b = b_raw.clamp(cu0, cu1);
        let mut area = (cu1 - b) * (ct1 - ct0);
        if b > a {
            let ta =
                ((a * a) / (r + ((r - a) * (r + a)).max(0.0).sqrt()).max(1e-6)).clamp(ct0, ct1);
            let tb =
                ((b * b) / (r + ((r - b) * (r + b)).max(0.0).sqrt()).max(1e-6)).clamp(ct0, ct1);
            let du = b - a;
            let dt = tb - ta;
            let trap = du * 0.5 * ((ta - ct0) + (tb - ct0));
            let chord = (du * du + dt * dt).sqrt();
            let w = chord / (2.0 * r);
            let seg = if w < 0.25 {
                let w2 = w * w;
                ((chord * chord * chord) / (8.0 * r))
                    * (0.666_666_7 + w2 * (0.2 + w2 * (0.107_142_86 + 0.069_444_45 * w2)))
            } else {
                let wc = w.min(1.0);
                r * r * (wc.asin() - wc * (1.0 - wc * wc).max(0.0).sqrt())
            };
            area += (trap - seg).max(0.0);
        }
        area.clamp(0.0, sub_area)
    }

    fn wgsl_se_octant_area_f32(cu0: f32, cu1: f32, ct0: f32, ct1: f32, r: f32, p: f32) -> f32 {
        if cu1 <= cu0 || ct1 <= ct0 {
            return 0.0;
        }
        let a_raw = wgsl_se_u_of_t_f32(ct0, r, p);
        if cu1 <= a_raw {
            return 0.0;
        }
        let b_raw = wgsl_se_u_of_t_f32(ct1, r, p);
        let sub = (cu1 - cu0) * (ct1 - ct0);
        if cu0 >= b_raw {
            return sub;
        }
        let a = a_raw.clamp(cu0, cu1);
        let b = b_raw.clamp(cu0, cu1);
        let mut area = (cu1 - b) * (ct1 - ct0);
        if b > a {
            let dt = ct1 - ct0;
            if (p - 1.0).abs() < 1e-4 {
                let ha = (a - ct0).clamp(0.0, dt);
                let hb = (b - ct0).clamp(0.0, dt);
                area += 0.5 * (b - a) * (ha + hb);
            } else {
                let mid = 0.5 * (a + b);
                let half = 0.5 * (b - a);
                let mut acc = 0.0_f32;
                for i in 0..2 {
                    let hm = (wgsl_se_t_of_u_f32(mid - half * GL4_X[i], r, p) - ct0).clamp(0.0, dt);
                    let hp = (wgsl_se_t_of_u_f32(mid + half * GL4_X[i], r, p) - ct0).clamp(0.0, dt);
                    acc += GL4_W[i] * (hm + hp);
                }
                area += half * acc;
            }
        }
        area.clamp(0.0, sub)
    }

    #[allow(clippy::too_many_arguments)]
    fn wgsl_corner_se_spandrel_f32(
        s0: f32,
        s1: f32,
        u0: f32,
        t0: f32,
        t1: f32,
        v0: f32,
        rx: f32,
        ry: f32,
        p: f32,
    ) -> f32 {
        if rx <= 1e-6 || ry <= 1e-6 || s1 <= s0 || t1 <= t0 || p <= 0.0 {
            return 0.0;
        }
        let (r, jac, es0, es1, eu0, et0, et1, ev0) = if rx >= ry {
            let k = rx / ry;
            (
                rx,
                ry / rx,
                s0,
                s1,
                u0,
                (t0 * k).min(rx),
                (t1 * k).min(rx),
                (v0 * k).min(rx),
            )
        } else {
            let k = ry / rx;
            (
                ry,
                rx / ry,
                (s0 * k).min(ry),
                (s1 * k).min(ry),
                (u0 * k).min(ry),
                t0,
                t1,
                v0,
            )
        };
        if (p - 2.0).abs() < 1e-4 {
            return jac * wgsl_circle_spandrel_f32(es0, es1, eu0, et0, et1, ev0, r);
        }
        let u1 = (eu0 + (es1 - es0)).min(r);
        let v1 = (ev0 + (et1 - et0)).min(r);
        let ud = r * 2.0_f32.powf(-1.0 / p);
        if u1 <= ud {
            return jac * wgsl_se_octant_area_f32(eu0, u1, et0, et1, r, p);
        }
        if v1 <= ud {
            return jac * wgsl_se_octant_area_f32(ev0, v1, es0, es1, r, p);
        }
        let td = r - ud;
        let q2_du = (u1 - eu0.max(ud)).max(0.0);
        let q2_dv = (v1 - ev0.max(ud)).max(0.0);
        let mut area = q2_du * q2_dv;
        if eu0 < ud && et0 < td {
            area += wgsl_se_octant_area_f32(eu0, u1.min(ud), et0, et1.min(td), r, p);
        }
        if ev0 < ud && es0 < td {
            area += wgsl_se_octant_area_f32(ev0, v1.min(ud), es0, es1.min(td), r, p);
        }
        jac * area
    }

    #[test]
    fn offline_error_table_elliptical_jacobian_and_superellipse_precision_gates() {
        // 1. Elliptical Jacobian reduction up to 50,000 : 0.1 eccentricity -> < 0.01 LSB
        let mut max_ell_lsb = 0.0_f64;
        for (rx, ry) in [
            (50_000.0_f64, 0.1_f64),
            (0.1, 50_000.0),
            (50_000.0, 12.0),
            (120.0, 8.0),
            (3.0, 19.0),
        ] {
            for x_idx in 0..32 {
                let px = (x_idx as f64) * rx.min(48.0) / 31.0;
                for y_idx in 0..32 {
                    let py = (y_idx as f64) * ry.min(48.0) / 31.0;
                    let s0 = (px - 0.5).max(0.0);
                    let s1 = (px + 0.5).min(rx);
                    let t0 = (py - 0.5).max(0.0);
                    let t1 = (py + 0.5).min(ry);
                    if s1 <= s0 || t1 <= t0 {
                        continue;
                    }
                    let u0 = (rx - s1).max(0.0);
                    let v0 = (ry - t1).max(0.0);
                    let got = f64::from(wgsl_corner_se_spandrel_f32(
                        s0 as f32, s1 as f32, u0 as f32, t0 as f32, t1 as f32, v0 as f32,
                        rx as f32, ry as f32, 2.0,
                    ));
                    let ref_v = ref_se_spandrel_f64(s0, s1, t0, t1, rx, ry, 2.0);
                    max_ell_lsb = max_ell_lsb.max((got - ref_v).abs() * 255.0);
                }
            }
        }
        assert!(
            max_ell_lsb < 0.01,
            "elliptical Jacobian error {max_ell_lsb:.6} LSB exceeded 0.01 LSB gate"
        );

        // 2. Convex superellipse r <= 4096 ALL octants (p in [1, 8]) -> < 0.1 LSB
        for p in [1.0_f64, 1.5, 2.0, 2.5, 3.0, 4.0, 6.0, 8.0] {
            let mut max_lsb = 0.0_f64;
            for r in [0.5_f64, 1.0, 2.0, 4.0, 12.0, 64.0, 512.0, 4096.0] {
                for step in 0..=80 {
                    let u_c = r * (step as f64) / 80.0;
                    let t_c = se_t_of_u_f64(u_c, r, p);
                    let s_c = r - u_c;
                    for d in [-0.25_f64, 0.0, 0.25] {
                        let s0 = (s_c + d - 0.5).max(0.0);
                        let s1 = (s_c + d + 0.5).min(r);
                        let t0 = (t_c + d - 0.5).max(0.0);
                        let t1 = (t_c + d + 0.5).min(r);
                        if s1 <= s0 || t1 <= t0 {
                            continue;
                        }
                        let u0 = (r - s1).max(0.0);
                        let v0 = (r - t1).max(0.0);
                        let got = f64::from(wgsl_corner_se_spandrel_f32(
                            s0 as f32, s1 as f32, u0 as f32, t0 as f32, t1 as f32, v0 as f32,
                            r as f32, r as f32, p as f32,
                        ));
                        let ref_v = ref_se_spandrel_f64(s0, s1, t0, t1, r, r, p);
                        max_lsb = max_lsb.max((got - ref_v).abs() * 255.0);
                    }
                }
            }
            assert!(
                max_lsb < 0.1,
                "superellipse p={p} r<=4096 error {max_lsb:.6} LSB exceeded 0.1 LSB gate"
            );
        }

        // 3. Convex superellipse r = 50,000 visible tangent band -> < 0.25 LSB
        let r_big = 50_000.0_f64;
        for p in [1.0_f64, 2.0, 4.0] {
            let mut max_lsb = 0.0_f64;
            let u_lim = se_u_of_t_f64(1000.0, r_big, p).min(r_big * 0.25);
            for step in 0..=120 {
                let u_c = u_lim * (step as f64) / 120.0;
                let t_c = se_t_of_u_f64(u_c, r_big, p);
                let u0 = (u_c - 0.5).max(0.0);
                let u1 = (u_c + 0.5).min(r_big);
                let s0 = r_big - u1;
                let s1 = r_big - u0;
                let t0 = (t_c - 0.5).max(0.0);
                let t1 = (t_c + 0.5).min(r_big);
                if s1 <= s0 || t1 <= t0 {
                    continue;
                }
                let v0 = (r_big - t1).max(0.0);
                let got = f64::from(wgsl_corner_se_spandrel_f32(
                    s0 as f32,
                    s1 as f32,
                    u0 as f32,
                    t0 as f32,
                    t1 as f32,
                    v0 as f32,
                    r_big as f32,
                    r_big as f32,
                    p as f32,
                ));
                let ref_v = ref_se_spandrel_f64(s0, s1, t0, t1, r_big, r_big, p);
                max_lsb = max_lsb.max((got - ref_v).abs() * 255.0);
            }
            assert!(
                max_lsb < 0.25,
                "superellipse p={p} r=50000 tangent band error {max_lsb:.6} LSB exceeded 0.25 LSB gate"
            );
        }
    }

    #[test]
    fn w3c_opposite_corner_overlap_scaling_and_bezpath_winding_parity() {
        // Opposite scoop + scoop (100x100, r=100) must scale by exact 1/sqrt(2) so arcs kiss at (50, 50).
        let scoop_pair = opposite_corner_scale_factor(
            1.0,
            1.0,
            CornerShapeVal::SCOOP,
            1.0,
            1.0,
            CornerShapeVal::SCOOP,
        );
        assert!(
            (scoop_pair - FRAC_1_SQRT_2).abs() < 1e-8,
            "scoop+scoop expected 1/sqrt(2), got {scoop_pair}"
        );

        let notch_pair = opposite_corner_scale_factor(
            0.8,
            0.8,
            CornerShapeVal::NOTCH,
            0.8,
            0.8,
            CornerShapeVal::NOTCH,
        );
        assert!(
            (notch_pair - 0.625).abs() < 1e-8,
            "notch+notch expected 0.625, got {notch_pair}"
        );

        let scoop_round = opposite_corner_scale_factor(
            1.0,
            1.0,
            CornerShapeVal::SCOOP,
            1.0,
            1.0,
            CornerShapeVal::ROUND,
        );
        assert!((scoop_round - 1.0).abs() < 1e-8);

        let scoop_bevel = opposite_corner_scale_factor(
            1.0,
            1.0,
            CornerShapeVal::SCOOP,
            1.0,
            1.0,
            CornerShapeVal::BEVEL,
        );
        assert!((scoop_bevel - 2.0 * (2.0_f64.sqrt() - 1.0)).abs() < 1e-8);

        // Verify BezPath winding matches point_in_corner_shape for every corner shape
        let rect = KurboRect::new(0.0, 0.0, 100.0, 100.0);
        for shape in [
            CornerShapeVal::BEVEL,
            CornerShapeVal::ROUND,
            CornerShapeVal::SQUIRCLE,
            CornerShapeVal::SQUARE,
            CornerShapeVal::SCOOP,
            CornerShapeVal::NOTCH,
            CornerShapeVal::from_f64(1.5),
            CornerShapeVal::from_f64(-2.0),
        ] {
            let c = CornerRadii::uniform(40.0, 30.0)
                .with_shapes(CornerShapes::all(shape))
                .clamp_overlap(100.0, 100.0);
            let path = build_rounded_rect_path(rect, c);
            // Sample interior & exterior points cleanly away from boundary
            for &(px, py) in &[
                (50.0_f64, 50.0_f64),
                (5.0, 5.0),
                (95.0, 5.0),
                (95.0, 95.0),
                (5.0, 95.0),
                (20.0, 15.0),
                (35.0, 26.0),
            ] {
                let s = (px.min(100.0 - px)) / 40.0;
                let t = (py.min(100.0 - py)) / 30.0;
                let analytic = if s >= 1.0 || t >= 1.0 {
                    true
                } else {
                    point_in_corner_shape(s, t, shape)
                };
                // Skip points within 0.02 of boundary to avoid tie differences
                let dist_to_curve = (t - superellipse_phi(s, shape)).abs();
                if s < 1.0 && t < 1.0 && dist_to_curve < 0.02 {
                    continue;
                }
                let winding = path.winding(KurboPoint::new(px, py)) != 0;
                assert_eq!(
                    winding, analytic,
                    "BezPath winding mismatch for {shape:?} at ({px}, {py})"
                );
            }
        }
    }

    #[test]
    fn superellipse_cubics_are_strictly_monotone_zero_overshoot_and_accurate_for_all_k() {
        use vello_common::kurbo::ParamCurve;

        let rect = KurboRect::new(0.0, 0.0, 200.0, 200.0);
        for k in [
            0.05, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 5.0, 6.0, 10.0, -0.5, -1.0, -2.0, -5.0,
            -6.0, -10.0,
        ] {
            let shape = CornerShapeVal::from_f64(k);
            let p = 2.0_f64.powf(k.abs()).clamp(1.0, 1024.0);
            let is_convex = k >= 0.0;
            let c = CornerRadii {
                tl: (100.0, 100.0),
                tr: (100.0, 100.0),
                br: (100.0, 100.0),
                bl: (100.0, 100.0),
                shapes: CornerShapes::all(shape),
            };
            for corner in 0..4usize {
                let cubics = corner_shape_cubics(rect, c, corner);
                assert!(!cubics.is_empty(), "k={k} corner={corner}");
                for cb in &cubics {
                    // 1. Zero out-of-box overshoot across all control points and curve samples.
                    for pt in [cb.p0, cb.p1, cb.p2, cb.p3] {
                        assert!(
                            (-1e-9..=200.0 + 1e-9).contains(&pt.x)
                                && (-1e-9..=200.0 + 1e-9).contains(&pt.y),
                            "control point {pt:?} bulged outside [0,200]^2 for k={k} corner={corner}"
                        );
                    }
                    // 2. Strict monotonicity of control points on both X and Y (`monotonic_cubic_interval_1d`).
                    let mono_x = (cb.p0.x <= cb.p1.x + 1e-12
                        && cb.p1.x <= cb.p2.x + 1e-12
                        && cb.p2.x <= cb.p3.x + 1e-12)
                        || (cb.p0.x >= cb.p1.x - 1e-12
                            && cb.p1.x >= cb.p2.x - 1e-12
                            && cb.p2.x >= cb.p3.x - 1e-12);
                    let mono_y = (cb.p0.y <= cb.p1.y + 1e-12
                        && cb.p1.y <= cb.p2.y + 1e-12
                        && cb.p2.y <= cb.p3.y + 1e-12)
                        || (cb.p0.y >= cb.p1.y - 1e-12
                            && cb.p1.y >= cb.p2.y - 1e-12
                            && cb.p2.y >= cb.p3.y - 1e-12);
                    assert!(
                        mono_x && mono_y,
                        "non-monotone cubic {cb:?} for k={k} corner={corner}"
                    );
                    // 3. Tight radial distance error against exact `u^p + v^p = 1` across all K.
                    for step in 0..=16 {
                        let t = (step as f64) / 16.0;
                        let pt = cb.eval(t);
                        let (s, tt) = match corner {
                            0 => (pt.x / 100.0, pt.y / 100.0),
                            1 => ((200.0 - pt.x) / 100.0, pt.y / 100.0),
                            2 => ((200.0 - pt.x) / 100.0, (200.0 - pt.y) / 100.0),
                            _ => (pt.x / 100.0, (200.0 - pt.y) / 100.0),
                        };
                        assert!(
                            (-1e-9..=1.0 + 1e-9).contains(&s) && (-1e-9..=1.0 + 1e-9).contains(&tt),
                            "curve sample ({s},{tt}) outside [0,1]^2 for k={k} corner={corner}"
                        );
                        let (u, v) = if is_convex {
                            (1.0 - s, 1.0 - tt)
                        } else {
                            (s, tt)
                        };
                        let norm =
                            (u.clamp(0.0, 1.0).powf(p) + v.clamp(0.0, 1.0).powf(p)).powf(1.0 / p);
                        let err = (norm - 1.0).abs();
                        assert!(
                            err < 2e-5,
                            "curve radial error {err} exceeded 2e-5 for k={k} corner={corner} at ({u},{v})"
                        );
                    }
                }
            }
        }
    }
}
