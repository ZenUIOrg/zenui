// ============================================================================
// Pipeline 1 (Dashed): 实例化椭圆/凸超椭圆圆角矩形 + 均匀虚线边框（Steiner 平行偏移）
// ============================================================================

const DASH_HALF_PI: f32 = 1.5707963268;
const DASH_LN2: f32 = 0.6931471806;
const DASH_GL6_X0: f32 = 0.2386191861;
const DASH_GL6_X1: f32 = 0.6612093865;
const DASH_GL6_X2: f32 = 0.9324695142;
const DASH_GL6_W0: f32 = 0.4679139346;
const DASH_GL6_W1: f32 = 0.3607615730;
const DASH_GL6_W2: f32 = 0.1713244924;

struct QuadVsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) radii: vec4<f32>,
    @location(3) border_widths: vec4<f32>,
    @location(4) bg_color: vec4<f32>,
    @location(5) border_or_bg2: vec4<f32>,
    @location(6) extra: vec4<f32>,
    @location(7) radii_y: vec4<f32>,
    @location(8) shape_clip: vec4<u32>,
};

struct QuadVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) radii: vec4<f32>,
    @location(3) border_widths: vec4<f32>,
    @location(4) bg_color: vec4<f32>,
    @location(5) border_or_bg2: vec4<f32>,
    @location(6) extra: vec4<f32>,
    @location(7) radii_y: vec4<f32>,
    @interpolate(flat)
    @location(8) shape_clip: vec4<u32>,
    @interpolate(flat)
    @location(9) corner_arclens: vec4<f32>,
};

// 严格非负底数 `exp2(e * log2(x))`，零 `pow(neg, ...)` 未定义行为。
fn safe_pow_pos(x: f32, e: f32) -> f32 {
    if x <= 0.0 {
        return select(0.0, 1.0, e == 0.0);
    }
    return exp2(clamp(e * log2(max(x, 1e-30)), -126.0, 126.0));
}

// 计算 `1 - (1 - v^p)^(1/p)`，在 `v^p < 1e-3` 时启用 3 项 Horner 泰勒消除大半径 `f32` 相消。
fn se_one_minus_u(vp: f32, p: f32) -> f32 {
    let inv_p = 1.0 / p;
    if vp < 1e-3 {
        let c1 = (p - 1.0) * (0.5 * inv_p);
        let c2 = (p - 1.0) * (2.0 * p - 1.0) * (inv_p * inv_p * (1.0 / 6.0));
        return vp * inv_p * (1.0 + vp * (c1 + vp * c2));
    }
    return 1.0 - safe_pow_pos(max(1.0 - vp, 0.0), inv_p);
}

// 单位超椭圆 `u^p + v^p = 1` 在低斜率子区间 `[t_lo, t_hi]`（`t = v^(p/2)`）上减去 `r_y * dv` 后的余量积分（GL6）。
fn se_excess_y_gl6(rx: f32, ry: f32, p: f32, t_lo: f32, t_hi: f32) -> f32 {
    if t_hi <= t_lo + 1e-7 {
        return 0.0;
    }
    let mid = 0.5 * (t_lo + t_hi);
    let half = 0.5 * (t_hi - t_lo);
    let inv_p = 1.0 / p;
    let e_num = 3.0 - 2.0 * inv_p;
    let e_q = 2.0 - 2.0 * inv_p;
    let e_om = inv_p - 1.0;
    let aspect = rx / max(ry, 1e-6);
    let coeff = (2.0 * rx * rx) / max(p * ry, 1e-6);
    let loop6 = min(6u, u_vp.params.x);
    var sum = 0.0;
    for (var gi: u32 = 0u; gi < loop6; gi = gi + 1u) {
        let pair = gi >> 1u;
        let xk = select(select(DASH_GL6_X0, DASH_GL6_X1, pair == 1u), DASH_GL6_X2, pair == 2u);
        let wk = select(select(DASH_GL6_W0, DASH_GL6_W1, pair == 1u), DASH_GL6_W2, pair == 2u);
        let sgn = select(-1.0, 1.0, (gi & 1u) != 0u);
        let t = clamp(mid + sgn * half * xk, 1e-7, 0.70710678);
        let om = max(1.0 - t * t, 0.5);
        let om_q = safe_pow_pos(om, e_om);
        let q = aspect * safe_pow_pos(t, e_q) * om_q;
        let num = safe_pow_pos(t, e_num) * (om_q * om_q);
        sum = sum + wk * (num / (1.0 + sqrt(1.0 + q * q)));
    }
    return coeff * half * sum;
}

// 在高斜率子区间 `[v_lo, v_hi] ⊆ [v_split, v_d]` 上以 `sv = sqrt(v)` 换元减去 `r_x * (-du)` 后的余量积分（GL6），
// 消除 `1 < p < 1.3` 在 `v_split` 附近 `v^(p-1)` 边界层导致的弧长欠积（该高斜率八分象限误差 `< 0.01 px`）。
fn se_excess_x_gl6(rx: f32, ry: f32, p: f32, v_lo: f32, v_hi: f32) -> f32 {
    if v_hi <= v_lo + 1e-7 {
        return 0.0;
    }
    let s_lo = sqrt(max(v_lo, 0.0));
    let s_hi = sqrt(max(v_hi, 0.0));
    let mid = 0.5 * (s_lo + s_hi);
    let half = 0.5 * (s_hi - s_lo);
    let inv_p = 1.0 / p;
    let e_om = inv_p - 1.0;
    let aspect = rx / max(ry, 1e-6);
    let loop6 = min(6u, u_vp.params.x);
    var sum = 0.0;
    for (var gi: u32 = 0u; gi < loop6; gi = gi + 1u) {
        let pair = gi >> 1u;
        let xk = select(select(DASH_GL6_X0, DASH_GL6_X1, pair == 1u), DASH_GL6_X2, pair == 2u);
        let wk = select(select(DASH_GL6_W0, DASH_GL6_W1, pair == 1u), DASH_GL6_W2, pair == 2u);
        let sgn = select(-1.0, 1.0, (gi & 1u) != 0u);
        let sv = clamp(mid + sgn * half * xk, 1e-4, 0.9999995);
        let v = sv * sv;
        let vp = safe_pow_pos(v, p);
        let om = max(1.0 - vp, 0.5);
        let q = aspect * safe_pow_pos(v, p - 1.0) * safe_pow_pos(om, e_om);
        sum = sum + wk * ((2.0 * sv * ry) / max(q + sqrt(1.0 + q * q), 1e-6));
    }
    return half * sum;
}

// S45-GL6：求单位超椭圆从 `(u=1, v=0)` 到 `(u, v_end)`（`v_end <= 2^(-1/p)`）的精确弧长。
// 当 `rx > 1.5 * ry` 时在像素 45° 膝点 `v_split` 拆分；当 `max(rx, ry) > 512` 时二分区间守住 `r <= 4096` < 0.03 LSB。
fn se_arc_octant(rx: f32, ry: f32, p: f32, v_end_in: f32) -> f32 {
    if v_end_in <= 1e-7 {
        return 0.0;
    }
    let vd = exp2(-1.0 / p);
    let v_end = min(v_end_in, vd);
    if p <= 1.0001 {
        return v_end * sqrt(rx * rx + ry * ry);
    }
    if abs(p - 2.0) < 1e-4 && abs(rx - ry) <= 1e-4 * max(rx, ry) {
        return rx * asin(clamp(v_end, 0.0, 1.0));
    }

    var v_split = v_end;
    if rx > 1.5 * ry && p > 1.0005 {
        let ratio = rx / max(ry, 1e-6);
        let log_r = (p / (p - 1.0)) * log2(ratio);
        if log_r < 80.0 {
            let vp_split = 1.0 / (1.0 + exp2(log_r));
            v_split = min(v_end, safe_pow_pos(vp_split, 1.0 / p));
        } else {
            v_split = 0.0;
        }
    }

    var acc = 0.0;
    let split_big = max(rx, ry) > 512.0;
    let n_segs = min(select(1u, 2u, split_big), u_vp.params.x);
    if v_split > 1e-7 {
        let t_end = safe_pow_pos(v_split, 0.5 * p);
        acc = acc + ry * v_split;
        let t_mid = 0.5 * t_end;
        for (var si: u32 = 0u; si < n_segs; si = si + 1u) {
            let a = select(0.0, t_mid, si != 0u);
            let b = select(t_end, t_mid, split_big && si == 0u);
            acc = acc + se_excess_y_gl6(rx, ry, p, a, b);
        }
    }
    if v_end > v_split + 1e-7 {
        let omu_a = se_one_minus_u(safe_pow_pos(v_split, p), p);
        let omu_b = se_one_minus_u(safe_pow_pos(v_end, p), p);
        acc = acc + rx * max(omu_b - omu_a, 0.0);
        let sv_mid = 0.5 * (sqrt(max(v_split, 0.0)) + sqrt(max(v_end, 0.0)));
        let v_mid = sv_mid * sv_mid;
        for (var si: u32 = 0u; si < n_segs; si = si + 1u) {
            let a = select(v_split, v_mid, si != 0u);
            let b = select(v_end, v_mid, split_big && si == 0u);
            acc = acc + se_excess_x_gl6(rx, ry, p, a, b);
        }
    }
    return acc;
}

// 单角完整象限内弧长（在顶点着色器中逐角预计算并 `@interpolate(flat)` 传递至片元，片元求积减 5×）。
fn se_quadrant_arclen(rx: f32, ry: f32, p: f32) -> f32 {
    if rx <= 1e-5 || ry <= 1e-5 || p <= 0.5 {
        return 0.0;
    }
    if p <= 1.0001 {
        return sqrt(rx * rx + ry * ry);
    }
    if abs(p - 2.0) < 1e-4 && abs(rx - ry) <= 1e-4 * max(rx, ry) {
        return DASH_HALF_PI * rx;
    }
    let vd = exp2(-1.0 / p);
    let loop2 = min(2u, u_vp.params.x);
    var total = 0.0;
    for (var oct: u32 = 0u; oct < loop2; oct = oct + 1u) {
        let a = select(rx, ry, oct != 0u);
        let b = select(ry, rx, oct != 0u);
        total = total + se_arc_octant(a, b, p, vd);
    }
    return total;
}

// 统一计算四角内缩半径（与 `sdf_quad.wgsl` 严格同源：逐轴按 `corner_inset_radius_factor` 扣减 + CSS 零轴归一 + 叠角夹紧）。
fn compute_inner_radii(
    bounds: vec4<f32>,
    radii_x: vec4<f32>,
    radii_y: vec4<f32>,
    bw: vec4<f32>,
    corner_p: vec4<f32>,
) -> mat2x4<f32> {
    let iw = max((bounds.z - bw.y) - (bounds.x + bw.w), 0.0);
    let ih = max((bounds.w - bw.z) - (bounds.y + bw.x), 0.0);
    let fac = vec4<f32>(
        corner_inset_radius_factor(corner_p.x),
        corner_inset_radius_factor(corner_p.y),
        corner_inset_radius_factor(corner_p.z),
        corner_inset_radius_factor(corner_p.w),
    );
    var irx = max(radii_x - vec4<f32>(bw.w, bw.y, bw.y, bw.w) * fac, vec4<f32>(0.0));
    var iry = max(radii_y - vec4<f32>(bw.x, bw.x, bw.z, bw.z) * fac, vec4<f32>(0.0));
    let keep = (irx > vec4<f32>(1e-6)) & (iry > vec4<f32>(1e-6));
    irx = select(vec4<f32>(0.0), irx, keep);
    iry = select(vec4<f32>(0.0), iry, keep);

    let sum_top = irx.x + irx.y;
    let sum_bot = irx.w + irx.z;
    let sum_lft = iry.x + iry.w;
    let sum_rgt = iry.y + iry.z;
    let f_top = select(1.0, iw / sum_top, sum_top > 0.0);
    let f_bot = select(1.0, iw / sum_bot, sum_bot > 0.0);
    let f_lft = select(1.0, ih / sum_lft, sum_lft > 0.0);
    let f_rgt = select(1.0, ih / sum_rgt, sum_rgt > 0.0);
    let f = clamp(min(min(f_top, f_bot), min(f_lft, f_rgt)), 0.0, 1.0);
    return mat2x4<f32>(irx * f, iry * f);
}

@vertex
fn vs_quad(in: QuadVsIn) -> QuadVsOut {
    // 紧包 `bounds ∩ clip_rect` 并各外扩 1px 覆盖亚像素抗锯齿边缘；完全被裁剪时退化为零面积三角形。
    let x0 = max(floor(in.bounds.x), floor(in.clip_rect.x)) - 1.0;
    let y0 = max(floor(in.bounds.y), floor(in.clip_rect.y)) - 1.0;
    let x1 = min(ceil(in.bounds.z), ceil(in.clip_rect.z)) + 1.0;
    let y1 = min(ceil(in.bounds.w), ceil(in.clip_rect.w)) + 1.0;

    var out: QuadVsOut;
    if x1 <= x0 || y1 <= y0 {
        out.position = vec4<f32>(-2.0, -2.0, 0.0, 1.0);
    } else {
        let u = f32(in.vi & 1u);
        let v = f32((in.vi >> 1u) & 1u);
        let px = vec2<f32>(mix(x0, x1, u), mix(y0, y1, v));
        out.position = px_to_ndc(px);
    }
    out.bounds = in.bounds;
    out.clip_rect = in.clip_rect;
    out.radii = in.radii;
    out.border_widths = in.border_widths;
    out.bg_color = in.bg_color;
    out.border_or_bg2 = in.border_or_bg2;
    out.extra = in.extra;
    out.radii_y = in.radii_y;
    out.shape_clip = in.shape_clip;

    let cp = unpack_corner_p(in.shape_clip.zw);
    let inner_r = compute_inner_radii(in.bounds, in.radii, in.radii_y, in.border_widths, cp);
    let irx = inner_r[0];
    let iry = inner_r[1];
    // 顶点着色器每虚线边框仅执行 4 个顶点；通过受界循环共用唯一一份 `se_quadrant_arclen` 展开体，
    // 消除 4 份重复内联带来的 ~40 KiB DXIL 膨胀，求值结果逐比特一致。
    let loop4 = min(4u, u_vp.params.x);
    var arclens = vec4<f32>(0.0);
    for (var ci: u32 = 0u; ci < loop4; ci = ci + 1u) {
        var rx = irx.w;
        var ry = iry.w;
        var p = cp.w;
        if ci == 0u {
            rx = irx.x;
            ry = iry.x;
            p = cp.x;
        } else if ci == 1u {
            rx = irx.y;
            ry = iry.y;
            p = cp.y;
        } else if ci == 2u {
            rx = irx.z;
            ry = iry.z;
            p = cp.z;
        }
        let len = se_quadrant_arclen(rx, ry, p);
        if ci == 0u {
            arclens.x = len;
        } else if ci == 1u {
            arclens.y = len;
        } else if ci == 2u {
            arclens.z = len;
        } else {
            arclens.w = len;
        }
    }
    out.corner_arclens = arclens;
    return out;
}

// 闭式前缀累计活跃长度 `F(x) = ∫_0^x 1_{(t mod period) < dash_len} dt`（`x >= 0`）。
fn dash_prefix_on(x: f32, dash_len: f32, period: f32) -> f32 {
    let xc = max(x, 0.0);
    let k = floor(xc / period);
    let r = max(xc - k * period, 0.0);
    return k * dash_len + min(r, dash_len);
}

// 精确闭式 O(1) 无循环 1D 闭合环虚线像素覆盖率（带解析梯度带宽 `grad_s = ||∇ s||` 归一化）：
// 将任意窗口 `[s - g/2, s + g/2]` 在 `L = total_perim` 周期环上拆为 `n_revs` 个整圈与至多两段不跨缝
// 残余区间 `[u, min(v, L)] ∪ [0, max(v - L, 0)]`，直接以 `F(b) - F(a)` 精确求积（奇偶圈数自动居中，
// 连续无跳变、天然精确涵盖 `seam_fused` 与非整周期环）。
fn dash_1d_cov(
    s_val: f32,
    grad_s: f32,
    total_perim: f32,
    dash_len: f32,
    period: f32,
) -> f32 {
    let g = max(grad_s, 1e-4);
    let total_on = dash_prefix_on(total_perim, dash_len, period);
    let n_revs = floor(g / total_perim);
    let g_rem = clamp(g - n_revs * total_perim, 0.0, total_perim);
    let is_odd = n_revs - 2.0 * floor(0.5 * n_revs);
    let s = s_val - floor(s_val / total_perim) * total_perim;
    let a_rem = s + 0.5 * is_odd * total_perim - 0.5 * g_rem;
    let u = clamp(a_rem - floor(a_rem / total_perim) * total_perim, 0.0, total_perim);
    let v = u + g_rem;
    var rem_on = 0.0;
    if v <= total_perim {
        rem_on = max(dash_prefix_on(v, dash_len, period) - dash_prefix_on(u, dash_len, period), 0.0);
    } else {
        rem_on = max(total_on - dash_prefix_on(u, dash_len, period), 0.0)
            + dash_prefix_on(v - total_perim, dash_len, period);
    }
    return clamp((n_revs * total_on + rem_on) / g, 0.0, 1.0);
}

fn safe_atan2(dy: f32, dx: f32) -> f32 {
    return select(atan2(dy, dx), 0.7853981634, abs(dx) <= 1e-6 && abs(dy) <= 1e-6);
}

// `z2 = log2(v/u)` 参数化残差与精确导数求值（全非正 `exp2`，零三角函数、零 `pow`、零大半径相消）。
// 返回 `vec4(F, dF, d_signed, 0.0)`；且额外需要 `(u, v, nx, ny)` 时由调用方复算一次。
struct ProjEval {
    f: f32,
    df: f32,
    d_signed: f32,
    u: f32,
    v: f32,
    nx: f32,
    ny: f32,
};

fn eval_proj_z2(z2: f32, px: f32, py: f32, rx: f32, ry: f32, p: f32) -> ProjEval {
    let inv_p = 1.0 / p;
    let swap = z2 > 0.0;
    let z = select(z2, -z2, swap);
    let r = exp2(clamp(z, -126.0, 0.0));
    let rp = exp2(clamp(p * z, -126.0, 0.0));
    let one_m_a = select(
        1.0 - exp2(-inv_p * log2(1.0 + rp)),
        rp * inv_p * (1.0 - rp * ((p + 1.0) * (0.5 * inv_p) - rp * (p + 1.0) * (2.0 * p + 1.0) * (inv_p * inv_p * (1.0 / 6.0)))),
        rp < 1e-2,
    );
    let a = 1.0 - one_m_a;
    let b = r * a;

    let u = select(a, b, swap);
    let v = select(b, a, swap);
    let dx = select((px - rx) + rx * one_m_a, px - rx * u, swap);
    let dy = select(py - ry * v, (py - ry) + ry * one_m_a, swap);

    let r_pm1 = exp2(clamp((p - 1.0) * z, -126.0, 0.0));
    let gx_raw = select(1.0 / max(rx, 1e-6), r_pm1 / max(rx, 1e-6), swap);
    let gy_raw = select(r_pm1 / max(ry, 1e-6), 1.0 / max(ry, 1e-6), swap);
    let g_len = max(sqrt(gx_raw * gx_raw + gy_raw * gy_raw), 1e-30);
    let nx = gx_raw / g_len;
    let ny = gy_raw / g_len;

    let f_val = dx * ny - dy * nx;
    let d_signed = dx * nx + dy * ny;
    let inv_1p = 1.0 / (1.0 + rp);
    let du_fac = select(rx * u * (rp * inv_1p), rx * u * inv_1p, swap);
    let dv_fac = select(ry * v * inv_1p, ry * v * (rp * inv_1p), swap);
    let speed = sqrt(du_fac * du_fac + dv_fac * dv_fac);
    let df_val = DASH_LN2 * (speed + (p - 1.0) * nx * ny * d_signed);

    var out: ProjEval;
    out.f = f_val;
    out.df = df_val;
    out.d_signed = d_signed;
    out.u = u;
    out.v = v;
    out.nx = nx;
    out.ny = ny;
    return out;
}

// 算法 0-A' + S45-GL6 + 精确 Steiner 解析梯度：
// 在归一化角帧 `(px >= 0, py >= 0)`（顺时针由 `(rx, 0)` 走向 `(0, ry)`）上返回 `vec2(s_off_local, grad_s)`。
fn superellipse_corner_steiner(
    px: f32,
    py: f32,
    rx: f32,
    ry: f32,
    p: f32,
    w: f32,
    full_in_len: f32,
) -> vec2<f32> {
    let half = 0.5 * w;

    // 0. 精确零内半径点（`R == w * f(p)`）：直接解析求角，零迭代且与 `r_in -> 0+` 无缝连续。
    if rx <= 1e-5 || ry <= 1e-5 {
        let phi = safe_atan2(py, px);
        let d_ctr = max(sqrt(px * px + py * py), 1e-4);
        return vec2<f32>(half * phi, half / d_ctr);
    }

    // 1. 精确正圆快路径（零迭代，与原 `sdf_quad_dashed.wgsl` 逐比特对齐）。
    if abs(p - 2.0) < 1e-4 && abs(rx - ry) <= 1e-4 * max(rx, ry) {
        let phi = safe_atan2(py, px);
        let d_ctr = max(sqrt(px * px + py * py), 1e-4);
        let s_off = (rx + half) * phi;
        let grad_s = (rx + half) / d_ctr;
        return vec2<f32>(s_off, grad_s);
    }

    // 2. 精确斜角 `bevel`（`p <= 1.0001`）闭式解析分支（零除零、零迭代）。
    if p <= 1.0001 {
        let denom = max(rx * rx + ry * ry, 1e-12);
        let t = clamp(((rx - px) * rx + py * ry) / denom, 0.0, 1.0);
        let u = 1.0 - t;
        let v = t;
        let s_in = t * full_in_len;
        let qx = rx * u;
        let qy = ry * v;
        let ex = px - qx;
        let ey = py - qy;
        let dist = sqrt(ex * ex + ey * ey);
        let at_end = (t <= 1e-6 || t >= 1.0 - 1e-6) && dist > 1e-5;
        let phi = select(safe_atan2(rx, ry), safe_atan2(max(ey, 0.0), max(ex, 0.0)), at_end);
        let grad_s = select(1.0, half / max(dist, 1e-4), at_end);
        return vec2<f32>(s_in + half * phi, grad_s);
    }

    // 3. 一般凸超椭圆 `p ∈ (1, 8]`：`z2 = log2(v/u)` 保护牛顿-二分（12 步，< 0.49 LSB）。
    let ux = px / max(rx, 1e-6);
    let uy = py / max(ry, 1e-6);
    let inv_p = 1.0 / p;
    let inv_pm1 = 1.0 / max(p - 1.0, 1e-5);
    let z_cap = min(130.0 * inv_pm1 + 130.0, 1e5);

    var lo: f32;
    var hi: f32;
    var u_norm = 2.0;
    if ux < 1.1 && uy < 1.1 {
        u_norm = safe_pow_pos(ux, p) + safe_pow_pos(uy, p);
    }
    let is_interior = ux < 1.0 && uy < 1.0 && u_norm < 1.0;
    var z_rad = 0.0;
    var z_far = 0.0;
    if is_interior {
        // 内边界抗锯齿像素精确双侧夹逼 `[z_horiz, z_vert]`，消除 183 LSB 符号翻转失效。
        let u_h = safe_pow_pos(max(1.0 - safe_pow_pos(uy, p), 1e-30), inv_p);
        let v_v = safe_pow_pos(max(1.0 - safe_pow_pos(ux, p), 1e-30), inv_p);
        let z_h = log2(max(uy, 1e-30)) - log2(max(u_h, 1e-30));
        let z_v = log2(max(v_v, 1e-30)) - log2(max(ux, 1e-30));
        lo = clamp(min(z_h, z_v), -z_cap, z_cap);
        hi = clamp(max(z_h, z_v), -z_cap, z_cap);
    } else {
        z_rad = clamp(log2(max(py * rx, 1e-30)) - log2(max(px * ry, 1e-30)), -z_cap, z_cap);
        z_far = clamp(inv_pm1 * (log2(max(py * ry, 1e-30)) - log2(max(px * rx, 1e-30))), -z_cap, z_cap);
        lo = min(z_rad, z_far);
        hi = max(z_rad, z_far);
    }

    var z = 0.5 * (lo + hi);
    if p < 1.5 {
        let t0 = py * ry - (px - rx) * rx;
        let t1 = px * rx - (py - ry) * ry;
        if t0 > 0.0 && t1 > 0.0 {
            z = clamp(log2(max(t0, 1e-30)) - log2(max(t1, 1e-30)), lo, hi);
        } else if t0 <= 0.0 && px > rx {
            z = clamp(
                inv_pm1 * (log2(max(py * ry, 1e-30)) - log2(max((px - rx) * rx, 1e-30))),
                lo,
                hi,
            );
        } else if t1 <= 0.0 && py > ry {
            z = clamp(
                inv_pm1 * (log2(max((py - ry) * ry, 1e-30)) - log2(max(px * rx, 1e-30))),
                lo,
                hi,
            );
        }
    } else if !is_interior {
        if max(px, py) > 4.0 * max(rx, ry) {
            z = z_far;
        } else if u_norm < 1.1 {
            z = z_rad;
        }
    }

    var ev: ProjEval;
    var best_ev: ProjEval;
    var best_abs_f = 1e30;
    var dx_old = hi - lo;
    var dx = dx_old;
    var prev_f = 0.0;
    let max_evals = min(13u, u_vp.params.x);
    for (var it: u32 = 0u; it < max_evals; it = it + 1u) {
        ev = eval_proj_z2(z, px, py, rx, ry, p);
        let abs_f = abs(ev.f);
        if it == 0u || abs_f < best_abs_f {
            best_abs_f = abs_f;
            best_ev = ev;
        }
        let tol = 1e-6 * max(1.0, abs(z));
        if it + 1u >= max_evals || (abs(ev.df) > 1e-20 && abs(ev.f / ev.df) <= tol) {
            break;
        }
        if ev.f < 0.0 {
            lo = z;
        } else {
            hi = z;
        }
        if hi - lo <= tol {
            break;
        }
        var z_next = 0.5 * (lo + hi);
        var used_newton = false;
        if ev.df > 1e-20 {
            let cand = z - ev.f / ev.df;
            let mono_decay = (ev.f * prev_f) > 0.0 && abs_f < abs(prev_f);
            let small_step = abs(cand - z) <= 1e-3 * max(1.0, abs(z));
            if cand > lo && cand < hi
                && (abs(2.0 * ev.f) <= abs(dx_old * ev.df) || mono_decay || small_step)
            {
                z_next = cand;
                used_newton = true;
            }
        }
        prev_f = ev.f;
        dx_old = dx;
        dx = select(0.5 * (hi - lo), abs(z_next - z), used_newton);
        z = z_next;
    }
    ev = best_ev;

    let vd = exp2(-inv_p);
    let use_u = ev.v > vd;
    let oct_len = se_arc_octant(
        select(rx, ry, use_u),
        select(ry, rx, use_u),
        p,
        select(ev.v, ev.u, use_u),
    );
    let s_in = select(oct_len, max(full_in_len - oct_len, 0.0), use_u);
    let phi = safe_atan2(ev.ny, ev.nx);

    // 精确 Steiner 解析梯度 `||∇ s_off|| = (1 + (w/2)*κ) / (1 + d*κ)`（`1 < p < 2` 用曲率半径 `ρ` 保持全非负指数）。
    let u_pm1 = select(0.0, safe_pow_pos(ev.u, p - 1.0), ev.u > 1e-30);
    let v_pm1 = select(0.0, safe_pow_pos(ev.v, p - 1.0), ev.v > 1e-30);
    let gx = u_pm1 / max(rx, 1e-6);
    let gy = v_pm1 / max(ry, 1e-6);
    let gt = max(sqrt(gx * gx + gy * gy), 1e-30);
    let a_gt = rx * gt;
    let b_gt = ry * gt;
    let ab2 = (a_gt * b_gt) * (a_gt * b_gt);
    let uv = ev.u * ev.v;
    var grad_s = 1.0;
    if p >= 2.0 {
        let uv_pm2 = select(
            1.0,
            select(0.0, safe_pow_pos(uv, p - 2.0), uv > 1e-30),
            p > 2.0001,
        );
        let kappa = ((p - 1.0) * uv_pm2 * gt) / max(ab2, 1e-30);
        let d_safe = max(ev.d_signed, -0.5);
        grad_s = (1.0 + half * kappa) / max(1.0 + d_safe * kappa, 0.25);
    } else {
        let uv_2mp = select(0.0, safe_pow_pos(uv, 2.0 - p), uv > 1e-30);
        let rho = (ab2 * uv_2mp) / max(gt * (p - 1.0), 1e-30);
        let d_safe = max(ev.d_signed, 0.0);
        grad_s = (rho + half) / max(rho + d_safe, 1e-4);
    }

    return vec2<f32>(s_in + half * phi, grad_s);
}

// 精确判断像素是否应由当前曲线角认领（返回有符号超量 `>= -1.0` 表示认领，防止对角叶形劫持）。
fn corner_claim_excess(dx: f32, dy: f32, rx: f32, ry: f32, p: f32) -> f32 {
    if dx < 0.0 || dy < 0.0 {
        return -1e9;
    }
    if rx <= 1e-5 || ry <= 1e-5 {
        return max(dx, dy) + 10.0;
    }
    let ux = dx / rx;
    let uy = dy / ry;
    if ux >= 1.0 || uy >= 1.0 {
        return max(dx - rx, dy - ry) + 10.0;
    }
    let inv_p = 1.0 / p;
    let dx_need = rx * safe_pow_pos(max(1.0 - safe_pow_pos(uy, p), 0.0), inv_p);
    let dy_need = ry * safe_pow_pos(max(1.0 - safe_pow_pos(ux, p), 0.0), inv_p);
    return max(dx - dx_need, dy - dy_need);
}

fn rect_overlap_area(
    px0: f32,
    px1: f32,
    py0: f32,
    py1: f32,
    rx0: f32,
    rx1: f32,
    ry0: f32,
    ry1: f32,
) -> f32 {
    let w = max(min(px1, rx1) - max(px0, rx0), 0.0);
    let h = max(min(py1, ry1) - max(py0, ry0), 0.0);
    return w * h;
}

fn corner_dash_crosses(s_corner: f32, period: f32, dash_len: f32, seam_eps: f32) -> bool {
    let ph = s_corner - floor(s_corner / period) * period;
    return ph > seam_eps && ph < dash_len - seam_eps;
}

// 计算 1D 查询区间 `[u_lo, u_hi]` 与单条直边虚线集合的交集总长度（精确闭式，O(1) 至多 3 段）。
fn straight_edge_dash_len_1d(
    u_lo: f32,
    u_hi: f32,
    edge_len: f32,
    s_edge_start: f32,
    start_is_rounded: bool,
    end_is_rounded: bool,
    total_perim: f32,
    dash_len: f32,
    period: f32,
    seam_fused: bool,
    end_phase: f32,
) -> f32 {
    if u_hi <= u_lo {
        return 0.0;
    }
    let dom_lo = select(0.0, -0.5, start_is_rounded);
    let dom_hi = select(edge_len, edge_len + 0.5, end_is_rounded);
    let q0 = max(u_lo, dom_lo);
    let q1 = min(u_hi, dom_hi);
    if q1 <= q0 {
        return 0.0;
    }

    let is_loop_start = s_edge_start <= 1e-4;
    let is_loop_end = (s_edge_start + edge_len) >= total_perim - 1e-4;
    let s_mid = s_edge_start + 0.5 * (q0 + q1);
    let k0 = floor(s_mid / period);
    var acc = 0.0;
    let dk_n = i32(min(3u, u_vp.params.x));

    for (var di: i32 = 0; di < dk_n; di = di + 1) {
        let dk = di - 1;
        let k = k0 + f32(dk);
        let k_start = k * period;
        if k < 0.0 {
            if k > -1.5 && start_is_rounded && is_loop_start && !seam_fused {
                let s_last = floor(max(total_perim - 1e-4, 0.0) / period) * period;
                let a = s_last - total_perim;
                let b = min(s_last + dash_len, total_perim) - total_perim;
                acc = acc + max(min(q1, b) - max(q0, a), 0.0);
            }
            continue;
        }
        if k_start >= total_perim - 1e-4 {
            if k_start < total_perim + period - 1e-4 && end_is_rounded && is_loop_end && !seam_fused {
                let a = edge_len;
                let b = edge_len + dash_len;
                acc = acc + max(min(q1, b) - max(q0, a), 0.0);
            }
            continue;
        }
        let s_a = k_start;
        let s_b = min(k_start + dash_len, total_perim);
        var a = s_a - s_edge_start;
        var b = s_b - s_edge_start;
        if start_is_rounded && is_loop_start && seam_fused && k < 0.5 {
            a = min(a, -end_phase);
        }
        if end_is_rounded && is_loop_end && seam_fused && s_b >= total_perim - 1e-4 {
            b = max(b, edge_len + dash_len);
        }
        acc = acc + max(min(q1, b) - max(q0, a), 0.0);
    }
    return clamp(acc, 0.0, q1 - q0);
}

// 精确点态虚线归属判断：`s_val ∈ [0, total_perim)` 时直接按 `period` 取余并与 `dash_len` 比较；
// 仅在闭环末端 `s_val >= total_perim` 按与 `seam_fused` 一致的 `seam_eps` 左极限判断（整周期闭环归属间隙，
// 恰好落在 `k * period + dash_len` 或融合尾段归属实线，绝不提前截断 `s_val < total_perim` 的内部采样）。
fn dash_point_on(s_val: f32, total_perim: f32, dash_len: f32, period: f32) -> bool {
    if total_perim <= 0.0 {
        return false;
    }
    if s_val >= total_perim {
        let seam_eps = min(1e-4, 0.002 * period);
        if total_perim <= dash_len + seam_eps {
            return true;
        }
        let ph_end = total_perim - floor(total_perim / period) * period;
        return ph_end > seam_eps && ph_end <= dash_len + seam_eps;
    }
    let s = max(s_val, 0.0);
    let ph = s - floor(s / period) * period;
    return ph >= 0.0 && ph < dash_len;
}

// 精确判断子像素点 `q` 是否落于圆角/凸超椭圆边界内（`q` 已通过矩形外盒校验）。
fn point_in_superellipse_box(
    q: vec2<f32>,
    rect: vec4<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
    corner_p: vec4<f32>,
) -> bool {
    if q.x < rect.x || q.x > rect.z || q.y < rect.y || q.y > rect.w {
        return false;
    }
    if rx.x > 1e-5 && ry.x > 1e-5 && corner_p.x > 0.5 {
        let dx = rect.x + rx.x - q.x;
        let dy = rect.y + ry.x - q.y;
        if dx > 0.0 && dy > 0.0
            && (safe_pow_pos(dx / rx.x, corner_p.x) + safe_pow_pos(dy / ry.x, corner_p.x)) > 1.0
        {
            return false;
        }
    }
    if rx.y > 1e-5 && ry.y > 1e-5 && corner_p.y > 0.5 {
        let dx = q.x - (rect.z - rx.y);
        let dy = rect.y + ry.y - q.y;
        if dx > 0.0 && dy > 0.0
            && (safe_pow_pos(dx / rx.y, corner_p.y) + safe_pow_pos(dy / ry.y, corner_p.y)) > 1.0
        {
            return false;
        }
    }
    if rx.z > 1e-5 && ry.z > 1e-5 && corner_p.z > 0.5 {
        let dx = q.x - (rect.z - rx.z);
        let dy = q.y - (rect.w - ry.z);
        if dx > 0.0 && dy > 0.0
            && (safe_pow_pos(dx / rx.z, corner_p.z) + safe_pow_pos(dy / ry.z, corner_p.z)) > 1.0
        {
            return false;
        }
    }
    if rx.w > 1e-5 && ry.w > 1e-5 && corner_p.w > 0.5 {
        let dx = rect.x + rx.w - q.x;
        let dy = q.y - (rect.w - ry.w);
        if dx > 0.0 && dy > 0.0
            && (safe_pow_pos(dx / rx.w, corner_p.w) + safe_pow_pos(dy / ry.w, corner_p.w)) > 1.0
        {
            return false;
        }
    }
    return true;
}

// 闭式椭圆/凸超椭圆等宽虚线像素覆盖面积 `cov_bd ∈ [0, cov_ring]`：
// - 曲线角平滑内部、2 角点单调包络短路与 4×4 拉丁超立方 2D 条件积分共用单一 `superellipse_corner_steiner` 调用点，
//   杜绝 DXC 多份内联膨胀导致 WARP JIT 退化；
// - 纯直边与尖角走四条带 2D 精确容斥面积 + 外角 `half × half` 斜切方块。
fn dashed_border_coverage(
    pos: vec2<f32>,
    bounds: vec4<f32>,
    clip_rect: vec4<f32>,
    outer_rx: vec4<f32>,
    outer_ry: vec4<f32>,
    inner_rx: vec4<f32>,
    inner_ry: vec4<f32>,
    corner_p: vec4<f32>,
    corner_arclens: vec4<f32>,
    w: f32,
    cov_ring: f32,
) -> f32 {
    let half = 0.5 * w;
    let mx0 = bounds.x + half;
    let my0 = bounds.y + half;
    let mx1 = bounds.z - half;
    let my1 = bounds.w - half;
    let mw = max(mx1 - mx0, 0.0);
    let mh = max(my1 - my0, 0.0);
    if mw <= 1e-4 || mh <= 1e-4 {
        return cov_ring;
    }

    let r_tl = outer_rx.x > 1e-5 && outer_ry.x > 1e-5 && corner_p.x > 0.5;
    let r_tr = outer_rx.y > 1e-5 && outer_ry.y > 1e-5 && corner_p.y > 0.5;
    let r_br = outer_rx.z > 1e-5 && outer_ry.z > 1e-5 && corner_p.z > 0.5;
    let r_bl = outer_rx.w > 1e-5 && outer_ry.w > 1e-5 && corner_p.w > 0.5;

    let in_x0 = bounds.x + w;
    let in_y0 = bounds.y + w;
    let in_x1 = bounds.z - w;
    let in_y1 = bounds.w - w;

    // 曲线角切点锚定于内切点 `bounds + w + inner_r`，尖角锚定于中线角点 `bounds + half`。
    let ax_tl = select(mx0, in_x0 + inner_rx.x, r_tl);
    let ay_tl = select(my0, in_y0 + inner_ry.x, r_tl);
    let ax_tr = select(mx1, in_x1 - inner_rx.y, r_tr);
    let ay_tr = select(my0, in_y0 + inner_ry.y, r_tr);
    let ax_br = select(mx1, in_x1 - inner_rx.z, r_br);
    let ay_br = select(my1, in_y1 - inner_ry.z, r_br);
    let ax_bl = select(mx0, in_x0 + inner_rx.w, r_bl);
    let ay_bl = select(my1, in_y1 - inner_ry.w, r_bl);

    let steiner_turn = half * DASH_HALF_PI;
    let a_tl = select(0.0, corner_arclens.x + steiner_turn, r_tl);
    let a_tr = select(0.0, corner_arclens.y + steiner_turn, r_tr);
    let a_br = select(0.0, corner_arclens.z + steiner_turn, r_br);
    let a_bl = select(0.0, corner_arclens.w + steiner_turn, r_bl);

    let l_top = max(ax_tr - ax_tl, 0.0);
    let l_right = max(ay_br - ay_tr, 0.0);
    let l_bot = max(ax_br - ax_bl, 0.0);
    let l_left = max(ay_bl - ay_tl, 0.0);

    let s_tr = l_top;
    let s_right = s_tr + a_tr;
    let s_br = s_right + l_right;
    let s_bot = s_br + a_br;
    let s_bl = s_bot + l_bot;
    let s_left = s_bl + a_bl;
    let s_tl = s_left + l_left;
    let total_perim = s_tl + a_tl;
    if total_perim <= 1e-6 {
        return cov_ring;
    }

    let period = 5.0 * w;
    let dash_len = 3.0 * w;
    let seam_eps = min(1e-4, 0.01 * w);
    let end_phase = total_perim - floor(total_perim / period) * period;
    let seam_fused = end_phase > seam_eps && end_phase <= dash_len + seam_eps;
    let miter_tl = !r_tl && seam_fused;
    let miter_tr = !r_tr && corner_dash_crosses(s_tr, period, dash_len, seam_eps);
    let miter_br = !r_br && corner_dash_crosses(s_br, period, dash_len, seam_eps);
    let miter_bl = !r_bl && corner_dash_crosses(s_bl, period, dash_len, seam_eps);

    // 1. 曲线角象限认领（取最大正超量，彻底消除对角叶形劫持，并统一到单个投影求积调用点）。
    var best_k = -1;
    var best_ex = -1.0;
    if r_tl && pos.x <= ax_tl && pos.y <= ay_tl {
        let ex = corner_claim_excess(ax_tl - pos.x, ay_tl - pos.y, inner_rx.x, inner_ry.x, corner_p.x);
        if ex > best_ex {
            best_ex = ex;
            best_k = 0;
        }
    }
    if r_tr && pos.x >= ax_tr && pos.y <= ay_tr {
        let ex = corner_claim_excess(pos.x - ax_tr, ay_tr - pos.y, inner_rx.y, inner_ry.y, corner_p.y);
        if ex > best_ex {
            best_ex = ex;
            best_k = 1;
        }
    }
    if r_br && pos.x >= ax_br && pos.y >= ay_br {
        let ex = corner_claim_excess(pos.x - ax_br, pos.y - ay_br, inner_rx.z, inner_ry.z, corner_p.z);
        if ex > best_ex {
            best_ex = ex;
            best_k = 2;
        }
    }
    if r_bl && pos.x <= ax_bl && pos.y >= ay_bl {
        let ex = corner_claim_excess(ax_bl - pos.x, pos.y - ay_bl, inner_rx.w, inner_ry.w, corner_p.w);
        if ex > best_ex {
            best_ex = ex;
            best_k = 3;
        }
    }
    let near_curved_corner = best_k < 0
        && ((r_tl && pos.x < ax_tl + 0.55 && pos.y < ay_tl + 0.55)
            || (r_tr && pos.x > ax_tr - 0.55 && pos.y < ay_tr + 0.55)
            || (r_br && pos.x > ax_br - 0.55 && pos.y > ay_br - 0.55)
            || (r_bl && pos.x < ax_bl + 0.55 && pos.y > ay_bl - 0.55));
    if best_k >= 0 || near_curved_corner {
        let full_ring = cov_ring >= 0.99999;
        let inner_rect = vec4<f32>(in_x0, in_y0, in_x1, in_y1);
        var c_px = 0.0;
        var c_py = 0.0;
        var c_rx = 1.0;
        var c_ry = 1.0;
        var c_p = 2.0;
        var c_s0 = 0.0;
        var c_len = 0.0;
        var c_span = 0.0;
        var opp_near = false;
        if best_k == 0 {
            c_px = ax_tl - pos.x;
            c_py = ay_tl - pos.y;
            c_rx = inner_rx.x;
            c_ry = inner_ry.x;
            c_p = corner_p.x;
            c_s0 = s_tl;
            c_len = corner_arclens.x;
            c_span = a_tl;
            opp_near = r_br && pos.x >= ax_br - 0.55 && pos.y >= ay_br - 0.55;
        } else if best_k == 1 {
            c_px = ay_tr - pos.y;
            c_py = pos.x - ax_tr;
            c_rx = inner_ry.y;
            c_ry = inner_rx.y;
            c_p = corner_p.y;
            c_s0 = s_tr;
            c_len = corner_arclens.y;
            c_span = a_tr;
            opp_near = r_bl && pos.x <= ax_bl + 0.55 && pos.y >= ay_bl - 0.55;
        } else if best_k == 2 {
            c_px = pos.x - ax_br;
            c_py = pos.y - ay_br;
            c_rx = inner_rx.z;
            c_ry = inner_ry.z;
            c_p = corner_p.z;
            c_s0 = s_br;
            c_len = corner_arclens.z;
            c_span = a_br;
            opp_near = r_tl && pos.x <= ax_tl + 0.55 && pos.y <= ay_tl + 0.55;
        } else if best_k == 3 {
            c_px = pos.y - ay_bl;
            c_py = ax_bl - pos.x;
            c_rx = inner_ry.w;
            c_ry = inner_rx.w;
            c_p = corner_p.w;
            c_s0 = s_bl;
            c_len = corner_arclens.w;
            c_span = a_bl;
            opp_near = r_tr && pos.x >= ax_tr - 0.55 && pos.y <= ay_tr + 0.55;
        }
        let sole_corner = best_k >= 0 && c_px >= 0.55 && c_py >= 0.55 && !opp_near;
        // 统一状态机（共享唯一 `superellipse_corner_steiner` 调用点，最大循环深度 2）：
        // - step 0：平滑角单次 1D 评估（`sg.y <= 1.35` 直接返回）；
        // - step 1..2：单一角内整像素 2 角点单调包络短路（~97% 非切口像素 2 次求值返回）；
        // - step 3..18：4×4 拉丁超立方 2D 条件积分；step 19：全漏采像素中心回退。
        var step = 3u;
        if sole_corner && c_p > 1.25 {
            step = 0u;
        } else if full_ring && sole_corner {
            step = 1u;
        }

        let loop20 = min(20u, u_vp.params.x + 4u);
        var s_lo = 0.0;
        var in_ring_sum = 0.0;
        var on_sum = 0.0;
        for (var iter: u32 = 0u; iter < loop20; iter = iter + 1u) {
            if step >= 20u {
                break;
            }
            var eval_px = c_px;
            var eval_py = c_py;
            var eval_rx = c_rx;
            var eval_ry = c_ry;
            var eval_p = c_p;
            var eval_s0 = c_s0;
            var eval_len = c_len;
            if step == 1u {
                eval_px = c_px + 0.5;
                eval_py = c_py - 0.5;
            } else if step == 2u {
                eval_px = c_px - 0.5;
                eval_py = c_py + 0.5;
            } else if step >= 3u {
                if step == 19u && in_ring_sum > 0.5 {
                    break;
                }
                var q = pos;
                if step < 19u {
                    let tap = step - 3u;
                    let sx = tap & 3u;
                    let sy = tap >> 2u;
                    let px_sub = (sy * 3u + 1u) & 3u;
                    let py_sub = (sx * 3u + 2u) & 3u;
                    let ox = (f32(sx) + (f32(px_sub) + 0.5) * 0.25) * 0.25 - 0.5;
                    let oy = (f32(sy) + (f32(py_sub) + 0.5) * 0.25) * 0.25 - 0.5;
                    q = pos + vec2<f32>(ox, oy);
                }
                if !full_ring {
                    var in_ring = q.x >= clip_rect.x && q.x <= clip_rect.z
                        && q.y >= clip_rect.y && q.y <= clip_rect.w
                        && point_in_superellipse_box(q, bounds, outer_rx, outer_ry, corner_p);
                    if in_ring && inner_rect.z > inner_rect.x && inner_rect.w > inner_rect.y {
                        if point_in_superellipse_box(q, inner_rect, inner_rx, inner_ry, corner_p) {
                            in_ring = false;
                        }
                    }
                    if !in_ring {
                        step = step + 1u;
                        continue;
                    }
                }
                var bk = select(-1, best_k, sole_corner);
                if bk < 0 {
                    var bex = -1e-4;
                    if r_tl && q.x <= ax_tl && q.y <= ay_tl {
                        let ex = corner_claim_excess(ax_tl - q.x, ay_tl - q.y, inner_rx.x, inner_ry.x, corner_p.x);
                        if ex > bex {
                            bex = ex;
                            bk = 0;
                        }
                    }
                    if r_tr && q.x >= ax_tr && q.y <= ay_tr {
                        let ex = corner_claim_excess(q.x - ax_tr, ay_tr - q.y, inner_rx.y, inner_ry.y, corner_p.y);
                        if ex > bex {
                            bex = ex;
                            bk = 1;
                        }
                    }
                    if r_br && q.x >= ax_br && q.y >= ay_br {
                        let ex = corner_claim_excess(q.x - ax_br, q.y - ay_br, inner_rx.z, inner_ry.z, corner_p.z);
                        if ex > bex {
                            bex = ex;
                            bk = 2;
                        }
                    }
                    if r_bl && q.x <= ax_bl && q.y >= ay_bl {
                        let ex = corner_claim_excess(ax_bl - q.x, q.y - ay_bl, inner_rx.w, inner_ry.w, corner_p.w);
                        if ex > bex {
                            bex = ex;
                            bk = 3;
                        }
                    }
                }
                if bk < 0 {
                    var on = false;
                    if q.y <= in_y0 && q.x >= ax_tl && q.x <= ax_tr {
                        on = dash_point_on(q.x - ax_tl, total_perim, dash_len, period);
                    }
                    if !on && q.y > in_y0 && q.y >= in_y1 && q.x >= ax_bl && q.x <= ax_br {
                        on = dash_point_on(s_bot + (ax_br - q.x), total_perim, dash_len, period);
                    }
                    if !on && q.x <= in_x0 && q.y >= ay_tl && q.y <= ay_bl {
                        on = dash_point_on(s_left + (ay_bl - q.y), total_perim, dash_len, period);
                    }
                    if !on && q.x > in_x0 && q.x >= in_x1 && q.y >= ay_tr && q.y <= ay_br {
                        on = dash_point_on(s_right + (q.y - ay_tr), total_perim, dash_len, period);
                    }
                    if !on {
                        if (miter_tl && q.x <= mx0 && q.y <= my0)
                            || (miter_tr && q.x >= mx1 && q.y <= my0)
                            || (miter_br && q.x >= mx1 && q.y >= my1)
                            || (miter_bl && q.x <= mx0 && q.y >= my1)
                        {
                            on = true;
                        }
                    }
                    in_ring_sum = in_ring_sum + 1.0;
                    on_sum = on_sum + select(0.0, 1.0, on);
                    step = step + 1u;
                    continue;
                }
                if bk == 0 {
                    eval_px = ax_tl - q.x;
                    eval_py = ay_tl - q.y;
                    eval_rx = inner_rx.x;
                    eval_ry = inner_ry.x;
                    eval_p = corner_p.x;
                    eval_s0 = s_tl;
                    eval_len = corner_arclens.x;
                } else if bk == 1 {
                    eval_px = ay_tr - q.y;
                    eval_py = q.x - ax_tr;
                    eval_rx = inner_ry.y;
                    eval_ry = inner_rx.y;
                    eval_p = corner_p.y;
                    eval_s0 = s_tr;
                    eval_len = corner_arclens.y;
                } else if bk == 2 {
                    eval_px = q.x - ax_br;
                    eval_py = q.y - ay_br;
                    eval_rx = inner_rx.z;
                    eval_ry = inner_ry.z;
                    eval_p = corner_p.z;
                    eval_s0 = s_br;
                    eval_len = corner_arclens.z;
                } else {
                    eval_px = q.y - ay_bl;
                    eval_py = ax_bl - q.x;
                    eval_rx = inner_ry.w;
                    eval_ry = inner_rx.w;
                    eval_p = corner_p.w;
                    eval_s0 = s_bl;
                    eval_len = corner_arclens.w;
                }
            }

            let sg = superellipse_corner_steiner(eval_px, eval_py, eval_rx, eval_ry, eval_p, w, eval_len);
            if step == 0u {
                if sg.y <= 1.35 {
                    return cov_ring * dash_1d_cov(eval_s0 + sg.x, sg.y, total_perim, dash_len, period);
                }
                step = select(3u, 1u, full_ring && sole_corner);
            } else if step == 1u {
                s_lo = eval_s0 + sg.x;
                step = 2u;
            } else if step == 2u {
                let s_hi = eval_s0 + sg.x;
                let lo_m = max(min(s_lo, s_hi) - 0.05, c_s0);
                let hi_m = min(max(s_lo, s_hi) + 0.05, c_s0 + c_span);
                let box_cov = dash_1d_cov(
                    0.5 * (lo_m + hi_m),
                    max(hi_m - lo_m, 1e-4),
                    total_perim,
                    dash_len,
                    period,
                );
                if box_cov <= 1e-6 {
                    return 0.0;
                }
                if box_cov >= 1.0 - 1e-6 {
                    return cov_ring;
                }
                step = 3u;
            } else {
                let on = dash_point_on(eval_s0 + sg.x, total_perim, dash_len, period);
                in_ring_sum = in_ring_sum + 1.0;
                on_sum = on_sum + select(0.0, 1.0, on);
                step = step + 1u;
            }
        }
        if in_ring_sum > 0.5 {
            return clamp(cov_ring * (on_sum / in_ring_sum), 0.0, cov_ring);
        }
        return 0.0;
    }

    // 2. 四条正交直边及尖角区域的精确 2D 容斥面积（对边条带与四个外角斜切方块两两严格互不相交）。
    let px0 = max(pos.x - 0.5, max(bounds.x, clip_rect.x));
    let px1 = min(pos.x + 0.5, min(bounds.z, clip_rect.z));
    let py0 = max(pos.y - 0.5, max(bounds.y, clip_rect.y));
    let py1 = min(pos.y + 0.5, min(bounds.w, clip_rect.w));
    if px1 <= px0 || py1 <= py0 {
        return 0.0;
    }

    let top_y0 = max(py0, bounds.y);
    let top_y1 = min(py1, bounds.y + w);
    let hy_top = max(top_y1 - top_y0, 0.0);

    let bot_y0 = max(py0, bounds.w - w);
    let bot_y1 = min(py1, bounds.w);
    let hy_bot = max(bot_y1 - bot_y0, 0.0);

    let lft_x0 = max(px0, bounds.x);
    let lft_x1 = min(px1, bounds.x + w);
    let vx_lft = max(lft_x1 - lft_x0, 0.0);

    let rgt_x0 = max(px0, bounds.z - w);
    let rgt_x1 = min(px1, bounds.z);
    let vx_rgt = max(rgt_x1 - rgt_x0, 0.0);

    let loop4 = min(4u, u_vp.params.x);
    let loop2 = min(2u, u_vp.params.x);
    var area = 0.0;
    for (var edge_idx: u32 = 0u; edge_idx < loop4; edge_idx = edge_idx + 1u) {
        var w_orth = 0.0;
        var u_lo = 0.0;
        var u_hi = 0.0;
        var elen = 0.0;
        var s_start = 0.0;
        var r_start = false;
        var r_end = false;
        if edge_idx == 0u {
            w_orth = hy_top;
            u_lo = px0 - ax_tl;
            u_hi = px1 - ax_tl;
            elen = l_top;
            s_start = 0.0;
            r_start = r_tl;
            r_end = r_tr;
        } else if edge_idx == 1u {
            w_orth = hy_bot;
            u_lo = ax_br - px1;
            u_hi = ax_br - px0;
            elen = l_bot;
            s_start = s_bot;
            r_start = r_br;
            r_end = r_bl;
        } else if edge_idx == 2u {
            w_orth = vx_lft;
            u_lo = ay_bl - py1;
            u_hi = ay_bl - py0;
            elen = l_left;
            s_start = s_left;
            r_start = r_bl;
            r_end = r_tl;
        } else {
            w_orth = vx_rgt;
            u_lo = py0 - ay_tr;
            u_hi = py1 - ay_tr;
            elen = l_right;
            s_start = s_right;
            r_start = r_tr;
            r_end = r_br;
        }
        if w_orth > 0.0 {
            let d = straight_edge_dash_len_1d(
                u_lo,
                u_hi,
                elen,
                s_start,
                r_start,
                r_end,
                total_perim,
                dash_len,
                period,
                seam_fused,
                end_phase,
            );
            area = area + d * w_orth;
        }
    }

    for (var c: u32 = 0u; c < loop4; c = c + 1u) {
        let is_bot = (c & 2u) != 0u;
        let is_rgt = (c & 1u) != 0u;
        let corner_active = select(hy_top, hy_bot, is_bot) > 0.0 && select(vx_lft, vx_rgt, is_rgt) > 0.0;
        if !corner_active {
            continue;
        }
        let cx0 = select(lft_x0, rgt_x0, is_rgt);
        let cx1 = select(lft_x1, rgt_x1, is_rgt);
        let cy0 = select(top_y0, bot_y0, is_bot);
        let cy1 = select(top_y1, bot_y1, is_bot);
        var ox = 0.0;
        var oy = 0.0;
        for (var axis: u32 = 0u; axis < loop2; axis = axis + 1u) {
            var u_lo = 0.0;
            var u_hi = 0.0;
            var elen = 0.0;
            var s_start = 0.0;
            var r_start = false;
            var r_end = false;
            if axis == 0u {
                if !is_bot {
                    u_lo = cx0 - ax_tl;
                    u_hi = cx1 - ax_tl;
                    elen = l_top;
                    s_start = 0.0;
                    r_start = r_tl;
                    r_end = r_tr;
                } else {
                    u_lo = ax_br - cx1;
                    u_hi = ax_br - cx0;
                    elen = l_bot;
                    s_start = s_bot;
                    r_start = r_br;
                    r_end = r_bl;
                }
            } else if !is_rgt {
                u_lo = ay_bl - cy1;
                u_hi = ay_bl - cy0;
                elen = l_left;
                s_start = s_left;
                r_start = r_bl;
                r_end = r_tl;
            } else {
                u_lo = cy0 - ay_tr;
                u_hi = cy1 - ay_tr;
                elen = l_right;
                s_start = s_right;
                r_start = r_tr;
                r_end = r_br;
            }
            let d = straight_edge_dash_len_1d(
                u_lo,
                u_hi,
                elen,
                s_start,
                r_start,
                r_end,
                total_perim,
                dash_len,
                period,
                seam_fused,
                end_phase,
            );
            if axis == 0u {
                ox = d;
            } else {
                oy = d;
            }
        }
        area = area - ox * oy;
    }

    if miter_tl {
        area = area + rect_overlap_area(px0, px1, py0, py1, bounds.x, mx0, bounds.y, my0);
    }
    if miter_tr {
        area = area + rect_overlap_area(px0, px1, py0, py1, mx1, bounds.z, bounds.y, my0);
    }
    if miter_br {
        area = area + rect_overlap_area(px0, px1, py0, py1, mx1, bounds.z, my1, bounds.w);
    }
    if miter_bl {
        area = area + rect_overlap_area(px0, px1, py0, py1, bounds.x, mx0, my1, bounds.w);
    }

    return clamp(area, 0.0, cov_ring);
}

@fragment
fn fs_quad(in: QuadVsOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    let cc_start = in.shape_clip.x;
    let cc_count = in.shape_clip.y;
    let clip_m = active_clip_mask_coverage(pos);
    if clip_m <= 0.0 {
        discard;
    }
    let corner_p = unpack_corner_p(in.shape_clip.zw);
    let cov_outer = shape_coverage_with_clip_chain(
        pos,
        in.bounds,
        in.clip_rect,
        in.radii,
        in.radii_y,
        corner_p,
        cc_start,
        cc_count,
    );
    if cov_outer <= 0.0 {
        discard;
    }

    let mode = in.extra.x;
    let bw = in.border_widths;
    let has_border = (bw.x + bw.y + bw.z + bw.w) > 0.0 && in.border_or_bg2.a > 0.0;
    let bg_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);

    if !has_border {
        return bg_pm * (cov_outer * clip_m);
    }

    let inner_rect = vec4<f32>(
        in.bounds.x + bw.w,
        in.bounds.y + bw.x,
        in.bounds.z - bw.y,
        in.bounds.w - bw.z,
    );
    let inner_r = compute_inner_radii(in.bounds, in.radii, in.radii_y, bw, corner_p);
    let inner_rx = inner_r[0];
    let inner_ry = inner_r[1];
    let cov_inner = inner_coverage_with_clip_chain(
        pos,
        in.bounds,
        inner_rect,
        in.clip_rect,
        in.radii,
        in.radii_y,
        inner_rx,
        inner_ry,
        corner_p,
        cc_start,
        cc_count,
    );
    let cov_ring = clamp(cov_outer - cov_inner, 0.0, 1.0);

    // 三块严格互不相交区域（`outer = bd ⊔ gap ⊔ inner`）：
    // - Mode 0.0 / 3.0（`border-box`）：边框叠于背景之上，间断与内盒露出纯背景；
    // - Mode 1.0 / 4.0（`padding-box`）：边框区与间断不绘制背景，仅内盒保留背景。
    let bd_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
    var cov_bd = cov_ring;
    if mode > 2.5 && cov_ring > 0.0 {
        cov_bd = dashed_border_coverage(
            pos,
            in.bounds,
            in.clip_rect,
            in.radii,
            in.radii_y,
            inner_rx,
            inner_ry,
            corner_p,
            in.corner_arclens,
            bw.x,
            cov_ring,
        );
    }
    let is_padding_box = (mode > 0.5 && mode < 1.5) || mode > 3.5;
    if is_padding_box {
        return (bd_pm * cov_bd + bg_pm * cov_inner) * clip_m;
    }
    return (bd_pm * cov_bd + bg_pm * (cov_outer - bd_pm.a * cov_bd)) * clip_m;
}
