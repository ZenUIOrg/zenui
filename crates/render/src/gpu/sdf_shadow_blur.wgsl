// ============================================================================
// Pipeline 3: Spandrel 卷积分解模糊圆角阴影（96×96×32 R16Float 3D LUT + 八分象限交换 GL10）
// 支持四角独立圆形圆角与外阴影 / `inset` 内阴影单遍精确求值（零局部数组、零非一致 textureSample）。
// ============================================================================

struct ShadowVsIn {
    @builtin(vertex_index) vi: u32,
    // 外阴影为模糊盒 `shadow_rect`；`inset` 内阴影为透空洞 `hole_rect`。
    @location(0) shadow_bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    // 外阴影为挖空边框盒 `border_rect`；`inset` 内阴影为裁剪内边距盒 `padding_rect`。
    @location(2) cutout_bounds: vec4<f32>,
    @location(3) cutout_radii: vec4<f32>,
    @location(4) color: vec4<f32>,
    // [sigma, pad_px, flags (0.0 = 外阴影, 1.0 = inset 内阴影), 0.0]
    @location(5) params: vec4<f32>,
    // 四角独立圆形阴影半径 [tl, tr, br, bl]（外阴影对应 shadow_corners，inset 对应 hole_corners）。
    @location(6) shadow_radii: vec4<f32>,
    // [clip_chain_start, clip_chain_count, 0, 0]
    @location(7) clip_chain: vec4<u32>,
};

struct ShadowVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) shadow_bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) cutout_bounds: vec4<f32>,
    @location(3) cutout_radii: vec4<f32>,
    @location(4) color: vec4<f32>,
    @location(5) params: vec4<f32>,
    @location(6) shadow_radii: vec4<f32>,
    @interpolate(flat)
    @location(7) clip_chain: vec4<u32>,
};

@vertex
fn vs_shadow(in: ShadowVsIn) -> ShadowVsOut {
    let is_inset = in.params.z > 0.5;
    let base_rect = select(in.shadow_bounds, in.cutout_bounds, is_inset);
    let pad = select(in.params.y, 0.0, is_inset);
    let x0 = max(floor(base_rect.x - pad), floor(in.clip_rect.x)) - 1.0;
    let y0 = max(floor(base_rect.y - pad), floor(in.clip_rect.y)) - 1.0;
    let x1 = min(ceil(base_rect.z + pad), ceil(in.clip_rect.z)) + 1.0;
    let y1 = min(ceil(base_rect.w + pad), ceil(in.clip_rect.w)) + 1.0;

    var out: ShadowVsOut;
    if x1 <= x0 || y1 <= y0 {
        out.position = vec4<f32>(-2.0, -2.0, 0.0, 1.0);
    } else {
        let u = f32(in.vi & 1u);
        let v = f32((in.vi >> 1u) & 1u);
        let px = vec2<f32>(mix(x0, x1, u), mix(y0, y1, v));
        out.position = px_to_ndc(px);
    }
    out.shadow_bounds = in.shadow_bounds;
    out.clip_rect = in.clip_rect;
    out.cutout_bounds = in.cutout_bounds;
    out.cutout_radii = in.cutout_radii;
    out.color = in.color;
    out.params = in.params;
    out.shadow_radii = in.shadow_radii;
    out.clip_chain = in.clip_chain;
    return out;
}

// Abramowitz & Stegun 7.1.26 `erfc(x)` 近似（`x >= 0`，最大绝对误差 < 1.5e-7），
// 直接求 `erfc` 避免尾域 `1.0 - 1.0` 有效位抵消。
fn erfc_pos(x: f32) -> f32 {
    let a = max(x, 0.0);
    let t = 1.0 / (1.0 + 0.3275911 * a);
    let poly = ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t;
    return max(poly * exp(-(a * a)), 0.0);
}

// 无抵消计算 `0.5 * (erf(a) - erf(b))`（`a >= b`）。
fn gauss_cdf_diff(a: f32, b: f32) -> f32 {
    if a <= b {
        return 0.0;
    }
    if a >= 0.0 && b >= 0.0 {
        return 0.5 * (erfc_pos(b) - erfc_pos(a));
    }
    if a <= 0.0 && b <= 0.0 {
        return 0.5 * (erfc_pos(-a) - erfc_pos(-b));
    }
    return 1.0 - 0.5 * (erfc_pos(a) + erfc_pos(-b));
}

fn spandrel_gl10_sample(t: f32, su: f32, su_s2: f32, sv: f32, rn: f32) -> f32 {
    let d = rn - t;
    let rad = sqrt(max(t, 0.0)) * sqrt(max(2.0 * rn - t, 0.0));
    let x_max = (d / max(rn + rad, 1e-6)) * d;
    let dv = sv - t;
    let gy = 0.39894228 * exp(-0.5 * dv * dv);
    let ix = gauss_cdf_diff(su_s2, (su - x_max) * 0.70710678);
    return gy * ix;
}

fn spandrel_gl10_pair_direct(
    mid: f32,
    half: f32,
    node: f32,
    weight: f32,
    su: f32,
    su_s2: f32,
    sv: f32,
    rn: f32,
) -> f32 {
    let dx = half * node;
    let a = spandrel_gl10_sample(mid - dx, su, su_s2, sv, rn);
    let b = spandrel_gl10_sample(mid + dx, su, su_s2, sv, rn);
    return weight * (a + b);
}

fn spandrel_gl10_pair_sqrt(
    mid: f32,
    half: f32,
    node: f32,
    weight: f32,
    su: f32,
    su_s2: f32,
    sv: f32,
    rn: f32,
) -> f32 {
    let dx = half * node;
    let sa = mid - dx;
    let sb = mid + dx;
    let a = 2.0 * sa * spandrel_gl10_sample(sa * sa, su, su_s2, sv, rn);
    let b = 2.0 * sb * spandrel_gl10_sample(sb * sb, su, su_s2, sv, rn);
    return weight * (a + b);
}

// 八分象限对称交换局部 10 点 Gauss-Legendre 求积（`r / σ > 4.0`；`use_sqrt_sub = true` 用于无 LUT 时 `r / σ <= 4.0` 回退）。
fn spandrel_phi_gl10(un: f32, vn: f32, rn: f32, use_sqrt_sub: bool) -> f32 {
    if rn <= 0.0 || un <= -3.5 || un >= rn + 3.5 || vn <= -3.5 || vn >= rn + 3.5 {
        return 0.0;
    }
    let swap_uv = un > vn;
    let su = select(un, vn, swap_uv);
    let sv = select(vn, un, swap_uv);
    let t_lo = max(0.0, sv - 3.5);
    let t_hi = min(rn, sv + 3.5);
    if t_hi <= t_lo {
        return 0.0;
    }

    let su_s2 = su * 0.70710678;

    if use_sqrt_sub {
        let s_lo = sqrt(t_lo);
        let s_hi = sqrt(t_hi);
        let mid = 0.5 * (s_lo + s_hi);
        let half = 0.5 * (s_hi - s_lo);
        var acc = spandrel_gl10_pair_sqrt(mid, half, 0.14887434, 0.29552422, su, su_s2, sv, rn);
        acc = acc + spandrel_gl10_pair_sqrt(mid, half, 0.43339540, 0.26926672, su, su_s2, sv, rn);
        acc = acc + spandrel_gl10_pair_sqrt(mid, half, 0.67940956, 0.21908636, su, su_s2, sv, rn);
        acc = acc + spandrel_gl10_pair_sqrt(mid, half, 0.86506337, 0.14945135, su, su_s2, sv, rn);
        acc = acc + spandrel_gl10_pair_sqrt(mid, half, 0.97390650, 0.06667134, su, su_s2, sv, rn);
        return clamp(half * acc, 0.0, 1.0);
    }

    let mid = 0.5 * (t_lo + t_hi);
    let half = 0.5 * (t_hi - t_lo);
    var acc = spandrel_gl10_pair_direct(mid, half, 0.14887434, 0.29552422, su, su_s2, sv, rn);
    acc = acc + spandrel_gl10_pair_direct(mid, half, 0.43339540, 0.26926672, su, su_s2, sv, rn);
    acc = acc + spandrel_gl10_pair_direct(mid, half, 0.67940956, 0.21908636, su, su_s2, sv, rn);
    acc = acc + spandrel_gl10_pair_direct(mid, half, 0.86506337, 0.14945135, su, su_s2, sv, rn);
    acc = acc + spandrel_gl10_pair_direct(mid, half, 0.97390650, 0.06667134, su, su_s2, sv, rn);
    return clamp(half * acc, 0.0, 1.0);
}

fn blurred_rounded_box_alpha(
    pos: vec2<f32>,
    b: vec4<f32>,
    radii: vec4<f32>,
    sigma_raw: f32,
) -> f32 {
    if b.z <= b.x || b.w <= b.y {
        return 0.0;
    }
    let sigma = max(sigma_raw, 1e-4);
    let inv_sigma = 1.0 / sigma;
    let inv_s2 = 0.70710678 * inv_sigma;
    let ax = gauss_cdf_diff((pos.x - b.x) * inv_s2, (pos.x - b.z) * inv_s2);
    let ay = gauss_cdf_diff((pos.y - b.y) * inv_s2, (pos.y - b.w) * inv_s2);
    var alpha = ax * ay;

    if radii.x > 1e-4 {
        alpha = alpha - spandrel_phi_eval(
            (pos.x - b.x) * inv_sigma,
            (pos.y - b.y) * inv_sigma,
            radii.x * inv_sigma,
        );
    }
    if radii.y > 1e-4 {
        alpha = alpha - spandrel_phi_eval(
            (b.z - pos.x) * inv_sigma,
            (pos.y - b.y) * inv_sigma,
            radii.y * inv_sigma,
        );
    }
    if radii.z > 1e-4 {
        alpha = alpha - spandrel_phi_eval(
            (b.z - pos.x) * inv_sigma,
            (b.w - pos.y) * inv_sigma,
            radii.z * inv_sigma,
        );
    }
    if radii.w > 1e-4 {
        alpha = alpha - spandrel_phi_eval(
            (pos.x - b.x) * inv_sigma,
            (b.w - pos.y) * inv_sigma,
            radii.w * inv_sigma,
        );
    }
    return clamp(alpha, 0.0, 1.0);
}

@fragment
fn fs_shadow_blur(in: ShadowVsOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    let cc_start = in.clip_chain.x;
    let cc_count = in.clip_chain.y;
    let is_inset = in.params.z > 0.5;
    if is_inset {
        let mask_cov = shape_coverage_with_clip_chain(
            pos,
            in.cutout_bounds,
            in.clip_rect,
            in.cutout_radii,
            in.cutout_radii,
            vec4<f32>(2.0),
            cc_start,
            cc_count,
        );
        if mask_cov <= 0.0 {
            discard;
        }
        let hole_cov = blurred_rounded_box_alpha(pos, in.shadow_bounds, in.shadow_radii, in.params.x);
        let alpha = clamp(1.0 - hole_cov, 0.0, 1.0) * mask_cov * active_clip_mask_coverage(pos) * in.color.a;
        if alpha <= 0.0 {
            discard;
        }
        return vec4<f32>(in.color.rgb * alpha, alpha);
    }

    let clip_cov = clip_chain_only_coverage(pos, in.clip_rect, cc_start, cc_count);
    if clip_cov <= 0.0 {
        discard;
    }
    let cutout_cov = shape_coverage_with_clip_chain(
        pos,
        in.cutout_bounds,
        in.clip_rect,
        in.cutout_radii,
        in.cutout_radii,
        vec4<f32>(2.0),
        cc_start,
        cc_count,
    );
    let unmasked_clip_cov = max(clip_cov - cutout_cov, 0.0);
    if unmasked_clip_cov <= 0.0 {
        discard;
    }
    let cov = blurred_rounded_box_alpha(pos, in.shadow_bounds, in.shadow_radii, in.params.x);
    let alpha = cov * unmasked_clip_cov * active_clip_mask_coverage(pos) * in.color.a;
    if alpha <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb * alpha, alpha);
}
