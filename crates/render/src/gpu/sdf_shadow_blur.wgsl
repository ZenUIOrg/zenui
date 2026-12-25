// ============================================================================
// Pipeline 3: 解析高斯误差函数模糊圆角外阴影（含元素自身边框盒闭式精确挖空）
// ============================================================================

struct ShadowVsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) shadow_bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) cutout_bounds: vec4<f32>,
    @location(3) cutout_radii: vec4<f32>,
    @location(4) color: vec4<f32>,
    // [shadow_radius, sigma, pad_px, 0.0]
    @location(5) params: vec4<f32>,
};

struct ShadowVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) shadow_bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) cutout_bounds: vec4<f32>,
    @location(3) cutout_radii: vec4<f32>,
    @location(4) color: vec4<f32>,
    @location(5) params: vec4<f32>,
};

@vertex
fn vs_shadow(in: ShadowVsIn) -> ShadowVsOut {
    let pad = in.params.z;
    let x0 = max(floor(in.shadow_bounds.x - pad), floor(in.clip_rect.x)) - 1.0;
    let y0 = max(floor(in.shadow_bounds.y - pad), floor(in.clip_rect.y)) - 1.0;
    let x1 = min(ceil(in.shadow_bounds.z + pad), ceil(in.clip_rect.z)) + 1.0;
    let y1 = min(ceil(in.shadow_bounds.w + pad), ceil(in.clip_rect.w)) + 1.0;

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
    return out;
}

// Abramowitz & Stegun 7.1.26 高精度 `erf(x)` 近似（最大绝对误差 < 1.5e-7）。
fn erf_vec2(x: vec2<f32>) -> vec2<f32> {
    let s = sign(x);
    let a = abs(x);
    let t = 1.0 / (1.0 + 0.3275911 * a);
    let poly = ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t;
    return s * (1.0 - poly * exp(-(a * a)));
}

fn erf_f32(x: f32) -> f32 {
    let s = sign(x);
    let a = abs(x);
    let t = 1.0 / (1.0 + 0.3275911 * a);
    let poly = ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t;
    return s * (1.0 - poly * exp(-(a * a)));
}

fn gauss_1d_interval(p: f32, half_extent: f32, inv_sqrt2_sigma: f32) -> f32 {
    let e = erf_vec2(vec2<f32>(p + half_extent, p - half_extent) * inv_sqrt2_sigma);
    return 0.5 * (e.x - e.y);
}

// 采用 `u = sqrt(r - dy)` 变量代换消除圆角尖端 `sqrt(r^2 - dy^2)` 导数奇点，
// 迭代段数从 uniform `u_vp.params.x`（默认 16）读取，保持全 `(r, sigma)` 域 < 1 LSB 精度
// 同时阻止 FXC 将循环静态展开为 96 份内联 `erf` 链。
fn integrate_rounded_cap(
    py: f32,
    px: f32,
    hx: f32,
    hy: f32,
    r: f32,
    y_lo: f32,
    y_hi: f32,
    is_bottom: bool,
    inv_sqrt2_sigma: f32,
) -> f32 {
    if y_hi <= y_lo {
        return 0.0;
    }
    let flat_x = hx - r;
    let d_lo = select(max(hy + y_lo, 0.0), max(hy - y_hi, 0.0), is_bottom);
    let d_hi = select(max(hy + y_hi, 0.0), max(hy - y_lo, 0.0), is_bottom);
    let u0 = sqrt(d_lo);
    let u1 = sqrt(d_hi);
    if u1 <= u0 {
        return 0.0;
    }
    let steps = max(u_vp.params.x, 1u);
    let step = (u1 - u0) / f32(steps);
    let y_start = select(-hy + u0 * u0, hy - u0 * u0, is_bottom);
    var ey_prev = erf_f32((y_start - py) * inv_sqrt2_sigma);
    var acc = 0.0;
    for (var i: u32 = 0u; i < steps; i = i + 1u) {
        let ua = u0 + f32(i) * step;
        let ub = u0 + f32(i + 1u) * step;
        let um = 0.5 * (ua + ub);
        let y_cur = select(-hy + ub * ub, hy - ub * ub, is_bottom);
        let ey_cur = erf_f32((y_cur - py) * inv_sqrt2_sigma);
        let wy = 0.5 * abs(ey_cur - ey_prev);
        ey_prev = ey_cur;
        let half_w = flat_x + um * sqrt(max(2.0 * r - um * um, 0.0));
        let ix = gauss_1d_interval(px, half_w, inv_sqrt2_sigma);
        acc = acc + ix * wy;
    }
    return acc;
}

fn blurred_rounded_box_alpha(p: vec2<f32>, half_size: vec2<f32>, r_raw: f32, sigma: f32) -> f32 {
    let hx = half_size.x;
    let hy = half_size.y;
    let r = clamp(r_raw, 0.0, min(hx, hy));
    let inv_sqrt2_sigma = 0.70710678 / max(sigma, 1e-4);

    if r <= 1e-4 {
        let ax = gauss_1d_interval(p.x, hx, inv_sqrt2_sigma);
        let ay = gauss_1d_interval(p.y, hy, inv_sqrt2_sigma);
        return ax * ay;
    }

    let reach = 3.5 * sigma;
    let low = max(-hy, p.y - reach);
    let high = min(hy, p.y + reach);
    if high <= low {
        return 0.0;
    }

    let flat_y = hy - r;
    var acc = 0.0;

    // 1. 中段平直带：水平半宽恒为 `hx`，直接闭式乘积无任何求积误差。
    let mid_lo = max(low, -flat_y);
    let mid_hi = min(high, flat_y);
    if mid_hi > mid_lo {
        let ix = gauss_1d_interval(p.x, hx, inv_sqrt2_sigma);
        let ey = erf_vec2(vec2<f32>(mid_hi - p.y, mid_lo - p.y) * inv_sqrt2_sigma);
        acc = acc + ix * 0.5 * (ey.x - ey.y);
    }

    // 2. 上下圆角冠：统一一次循环调用避免双份展开。
    for (var cap: u32 = 0u; cap < 2u; cap = cap + 1u) {
        let is_bot = cap == 1u;
        let cap_lo = select(low, max(low, flat_y), is_bot);
        let cap_hi = select(min(high, -flat_y), high, is_bot);
        acc = acc + integrate_rounded_cap(
            p.y,
            p.x,
            hx,
            hy,
            r,
            cap_lo,
            cap_hi,
            is_bot,
            inv_sqrt2_sigma,
        );
    }
    return clamp(acc, 0.0, 1.0);
}

@fragment
fn fs_shadow_blur(in: ShadowVsOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    let clip_cov = box_pixel_coverage(pos, in.clip_rect);
    if clip_cov <= 0.0 {
        discard;
    }
    let cutout_cov = shape_coverage_clipped(pos, in.cutout_bounds, in.clip_rect, in.cutout_radii);
    let unmasked_clip_cov = max(clip_cov - cutout_cov, 0.0);
    if unmasked_clip_cov <= 0.0 {
        discard;
    }
    let center = 0.5 * (in.shadow_bounds.xy + in.shadow_bounds.zw);
    let half_size = 0.5 * (in.shadow_bounds.zw - in.shadow_bounds.xy);
    let cov = blurred_rounded_box_alpha(pos - center, half_size, in.params.x, in.params.y);
    let alpha = cov * unmasked_clip_cov * in.color.a;
    if alpha <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb * alpha, alpha);
}
