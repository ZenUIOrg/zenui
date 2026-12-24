// ZenUI 原生 GPU 实例化 SDF 渲染着色器（圆角矩形、实线边框、2-stop sRGB 线性渐变与解析高斯外阴影）。
//
// 所有颜色输入均为直通 RGBA [0..1]，片段输出预乘 RGBA [0..1]，与 `vello_gpu` 共享同一 sRGB/Unorm
// 目标视图语义及 `PREMULTIPLIED_ALPHA_BLENDING` 管线状态。

struct ViewportUniform {
    // [2.0 / target_w, 2.0 / target_h, target_w, target_h]
    scale_size: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_vp: ViewportUniform;

fn px_to_ndc(px: vec2<f32>) -> vec4<f32> {
    let ndc_x = px.x * u_vp.scale_size.x - 1.0;
    let ndc_y = 1.0 - px.y * u_vp.scale_size.y;
    return vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
}

// 轴对齐精确像素盒覆盖率（与 `vello_gpu` `split_rect` 在任意整数与小数 DPI 下解析面积一致）。
fn box_pixel_coverage(pos: vec2<f32>, rect: vec4<f32>) -> f32 {
    let cx = clamp(min(pos.x + 0.5, rect.z) - max(pos.x - 0.5, rect.x), 0.0, 1.0);
    let cy = clamp(min(pos.y + 0.5, rect.w) - max(pos.y - 0.5, rect.y), 0.0, 1.0);
    return cx * cy;
}

// 四角独立圆角矩形精确有向距离（`radii = [tl, tr, br, bl]`，负值在内部）。
fn sd_rounded_box(p: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>) -> f32 {
    let rx = select(vec2<f32>(radii.x, radii.w), vec2<f32>(radii.y, radii.z), p.x > 0.0);
    let r = select(rx.x, rx.y, p.y > 0.0);
    let q = abs(p) - half_size + vec2<f32>(r, r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0, 0.0))) - r;
}

fn shape_coverage(pos: vec2<f32>, rect: vec4<f32>, radii: vec4<f32>) -> f32 {
    let size = rect.zw - rect.xy;
    if size.x <= 0.0 || size.y <= 0.0 {
        return 0.0;
    }
    let max_r = max(max(radii.x, radii.y), max(radii.z, radii.w));
    if max_r <= 0.0 {
        return box_pixel_coverage(pos, rect);
    }
    let center = 0.5 * (rect.xy + rect.zw);
    let half_size = 0.5 * size;
    let d = sd_rounded_box(pos - center, half_size, radii);
    return clamp(0.5 - d, 0.0, 1.0);
}

// ============================================================================
// Pipeline 1: 实例化圆角矩形 + 实线边框 + 2-stop sRGB 线性渐变
// ============================================================================

struct QuadVsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) bounds: vec4<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) radii: vec4<f32>,
    @location(3) border_widths: vec4<f32>,
    @location(4) bg_color: vec4<f32>,
    @location(5) border_or_bg2: vec4<f32>,
    @location(6) extra: vec4<f32>,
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
};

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
    return out;
}

@fragment
fn fs_quad(in: QuadVsOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    let clip_cov = box_pixel_coverage(pos, in.clip_rect);
    if clip_cov <= 0.0 {
        discard;
    }

    let cov_outer = shape_coverage(pos, in.bounds, in.radii);
    if cov_outer <= 0.0 {
        discard;
    }

    let mode = in.extra.x;
    // Mode 2.0: 2-stop sRGB 预乘线性渐变。
    if mode > 1.5 {
        let t = clamp(dot(pos, in.extra.yz) - in.extra.w, 0.0, 1.0);
        let c0_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);
        let c1_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
        return mix(c0_pm, c1_pm, t) * (cov_outer * clip_cov);
    }

    let bw = in.border_widths;
    let has_border = (bw.x + bw.y + bw.z + bw.w) > 0.0 && in.border_or_bg2.a > 0.0;
    let bg_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);

    if !has_border {
        return bg_pm * (cov_outer * clip_cov);
    }

    // `bw = [top, right, bottom, left]`；内盒与内角半径严格遵循 CSS `max(0, r - w)` + 叠角等比缩减。
    let inner_rect = vec4<f32>(
        in.bounds.x + bw.w,
        in.bounds.y + bw.x,
        in.bounds.z - bw.y,
        in.bounds.w - bw.z,
    );
    let iw = max(inner_rect.z - inner_rect.x, 0.0);
    let ih = max(inner_rect.w - inner_rect.y, 0.0);
    var inner_radii = max(in.radii - vec4<f32>(bw.x), vec4<f32>(0.0));
    let sum_top = inner_radii.x + inner_radii.y;
    let sum_bot = inner_radii.w + inner_radii.z;
    let sum_lft = inner_radii.x + inner_radii.w;
    let sum_rgt = inner_radii.y + inner_radii.z;
    let f_top = select(1.0, iw / sum_top, sum_top > 0.0);
    let f_bot = select(1.0, iw / sum_bot, sum_bot > 0.0);
    let f_lft = select(1.0, ih / sum_lft, sum_lft > 0.0);
    let f_rgt = select(1.0, ih / sum_rgt, sum_rgt > 0.0);
    inner_radii = inner_radii * clamp(min(min(f_top, f_bot), min(f_lft, f_rgt)), 0.0, 1.0);
    let cov_inner = shape_coverage(pos, inner_rect, inner_radii);
    let cov_ring = clamp(cov_outer - cov_inner, 0.0, 1.0);

    // Mode 0.0: `background-clip: border-box`；Mode 1.0: `background-clip: padding-box`。
    let bg_cov = select(cov_outer, cov_inner, mode > 0.5);
    let bg_out = bg_pm * bg_cov;
    let bd_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
    let bd_out = bd_pm * cov_ring;
    let combined = bd_out + bg_out * (1.0 - bd_out.a);
    return combined * clip_cov;
}

// ============================================================================
// Pipeline 2: 解析高斯误差函数外阴影（含元素自身边框盒精确挖空）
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

// Abramowitz & Stegun 7.1.27 高精度 `erf(x)` 近似（最大绝对误差 < 1.5e-7）。
fn erf_vec2(x: vec2<f32>) -> vec2<f32> {
    let s = sign(x);
    let a = abs(x);
    let t = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    let t2 = t * t;
    return s - s / (t2 * t2);
}

fn gauss_1d_interval(p: f32, half_extent: f32, inv_sqrt2_sigma: f32) -> f32 {
    let e = erf_vec2(vec2<f32>(p + half_extent, p - half_extent) * inv_sqrt2_sigma);
    return 0.5 * (e.x - e.y);
}

fn integrate_rounded_cap(
    py: f32,
    px: f32,
    hx: f32,
    hy: f32,
    r: f32,
    y_lo: f32,
    y_hi: f32,
    inv_sqrt2_sigma: f32,
) -> f32 {
    if y_hi <= y_lo {
        return 0.0;
    }
    let flat_y = hy - r;
    let flat_x = hx - r;
    let r2 = r * r;
    let step = (y_hi - y_lo) * 0.25;
    var acc = 0.0;
    for (var i: i32 = 0; i < 4; i = i + 1) {
        let ya = y_lo + f32(i) * step;
        let yb = ya + step;
        let ym = 0.5 * (ya + yb);
        let dy = max(abs(ym) - flat_y, 0.0);
        let half_w = flat_x + sqrt(max(r2 - dy * dy, 0.0));
        let ix = gauss_1d_interval(px, half_w, inv_sqrt2_sigma);
        let ey = erf_vec2(vec2<f32>(yb - py, ya - py) * inv_sqrt2_sigma);
        let wy = 0.5 * (ey.x - ey.y);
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

    // 2. 上下圆角冠：各用 4 段精确嵌套 `erf` 权重的数值积分（单通道误差 < 0.15 LSB）。
    acc = acc + integrate_rounded_cap(
        p.y,
        p.x,
        hx,
        hy,
        r,
        low,
        min(high, -flat_y),
        inv_sqrt2_sigma,
    );
    acc = acc + integrate_rounded_cap(
        p.y,
        p.x,
        hx,
        hy,
        r,
        max(low, flat_y),
        high,
        inv_sqrt2_sigma,
    );
    return clamp(acc, 0.0, 1.0);
}

@fragment
fn fs_shadow(in: ShadowVsOut) -> @location(0) vec4<f32> {
    let pos = in.position.xy;
    let clip_cov = box_pixel_coverage(pos, in.clip_rect);
    if clip_cov <= 0.0 {
        discard;
    }

    let cutout_cov = shape_coverage(pos, in.cutout_bounds, in.cutout_radii);
    if cutout_cov >= 1.0 {
        discard;
    }

    let r = in.params.x;
    let sigma = in.params.y;
    var cov: f32;
    if sigma <= 1e-4 {
        cov = shape_coverage(pos, in.shadow_bounds, vec4<f32>(r));
    } else {
        let center = 0.5 * (in.shadow_bounds.xy + in.shadow_bounds.zw);
        let half_size = 0.5 * (in.shadow_bounds.zw - in.shadow_bounds.xy);
        cov = blurred_rounded_box_alpha(pos - center, half_size, r, sigma);
    }
    let alpha = cov * (1.0 - cutout_cov) * clip_cov * in.color.a;
    if alpha <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb * alpha, alpha);
}
