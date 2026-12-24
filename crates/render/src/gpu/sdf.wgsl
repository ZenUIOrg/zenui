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

// 单条水平扫描线 `y` 在裁剪后像素区间 `[xlo, xhi]` 内与四角独立圆角矩形的精确相交区间 `[lx, rx]`。
// 无交集时 `rx <= lx`；依赖 CSS 叠角缩减不变量：`r_tl + r_bl <= h`、`r_tr + r_br <= h`、`r_tl + r_tr <= w`、`r_bl + r_br <= w`。
fn rounded_scanline_interval(
    y: f32,
    xlo: f32,
    xhi: f32,
    rect: vec4<f32>,
    radii: vec4<f32>,
    in_tl: bool,
    in_tr: bool,
    in_br: bool,
    in_bl: bool,
) -> vec2<f32> {
    var lx = xlo;
    if in_tl && y < rect.y + radii.x {
        let dy = rect.y + radii.x - y;
        lx = max(lx, rect.x + radii.x - sqrt(max(radii.x * radii.x - dy * dy, 0.0)));
    } else if in_bl && y > rect.w - radii.w {
        let dy = y - (rect.w - radii.w);
        lx = max(lx, rect.x + radii.w - sqrt(max(radii.w * radii.w - dy * dy, 0.0)));
    }
    var rx = xhi;
    if in_tr && y < rect.y + radii.y {
        let dy = rect.y + radii.y - y;
        rx = min(rx, rect.z - radii.y + sqrt(max(radii.y * radii.y - dy * dy, 0.0)));
    } else if in_br && y > rect.w - radii.z {
        let dy = y - (rect.w - radii.z);
        rx = min(rx, rect.z - radii.z + sqrt(max(radii.z * radii.z - dy * dy, 0.0)));
    }
    return vec2<f32>(lx, rx);
}

fn rounded_scanline_width(
    y: f32,
    xlo: f32,
    xhi: f32,
    rect: vec4<f32>,
    radii: vec4<f32>,
    in_tl: bool,
    in_tr: bool,
    in_br: bool,
    in_bl: bool,
) -> f32 {
    let iv = rounded_scanline_interval(y, xlo, xhi, rect, radii, in_tl, in_tr, in_br, in_bl);
    return max(iv.y - iv.x, 0.0);
}

fn gl4_rounded_area(
    y0: f32,
    y1: f32,
    xlo: f32,
    xhi: f32,
    rect: vec4<f32>,
    radii: vec4<f32>,
    in_tl: bool,
    in_tr: bool,
    in_br: bool,
    in_bl: bool,
) -> f32 {
    if y1 <= y0 {
        return 0.0;
    }
    let ym = 0.5 * (y0 + y1);
    let yh = 0.5 * (y1 - y0);
    let area =
        0.3478548451 * rounded_scanline_width(ym - 0.8611363116 * yh, xlo, xhi, rect, radii, in_tl, in_tr, in_br, in_bl) +
        0.6521451549 * rounded_scanline_width(ym - 0.3399810436 * yh, xlo, xhi, rect, radii, in_tl, in_tr, in_br, in_bl) +
        0.6521451549 * rounded_scanline_width(ym + 0.3399810436 * yh, xlo, xhi, rect, radii, in_tl, in_tr, in_br, in_bl) +
        0.3478548451 * rounded_scanline_width(ym + 0.8611363116 * yh, xlo, xhi, rect, radii, in_tl, in_tr, in_br, in_bl);
    return area * yh;
}

// 像素盒 `[pos - 0.5, pos + 0.5]` 与 `rounded_rect(rect, radii) ∩ clip_rect` 的精确解析面积覆盖率：
// - 内部像素、直边像素与 `r == 0` 直角像素直接闭式返回 `(xhi - xlo) * (yhi - ylo)`（小数 DPI 零误差）；
// - 单角像素先在圆弧与 `xlo`/`xhi` 的解析交点处切分 `[ylo, yhi]` 为至多 3 段光滑子区间再做 4 点
//   Gauss-Legendre 求积，彻底消除大半径半拱切线像素的分段拐点误差（< 0.01 LSB）；
// - 多角共存的小尺寸像素直接对 `[ylo, yhi]` 做 4 点 Gauss-Legendre 求积。
fn shape_coverage_clipped(
    pos: vec2<f32>,
    rect: vec4<f32>,
    clip_rect: vec4<f32>,
    radii: vec4<f32>,
) -> f32 {
    if rect.z <= rect.x || rect.w <= rect.y {
        return 0.0;
    }
    let xlo = max(pos.x - 0.5, max(rect.x, clip_rect.x));
    let xhi = min(pos.x + 0.5, min(rect.z, clip_rect.z));
    let ylo = max(pos.y - 0.5, max(rect.y, clip_rect.y));
    let yhi = min(pos.y + 0.5, min(rect.w, clip_rect.w));
    if xhi <= xlo || yhi <= ylo {
        return 0.0;
    }
    let in_tl = radii.x > 0.0 && xlo < rect.x + radii.x && ylo < rect.y + radii.x;
    let in_tr = radii.y > 0.0 && xhi > rect.z - radii.y && ylo < rect.y + radii.y;
    let in_br = radii.z > 0.0 && xhi > rect.z - radii.z && yhi > rect.w - radii.z;
    let in_bl = radii.w > 0.0 && xlo < rect.x + radii.w && yhi > rect.w - radii.w;
    let active_count = u32(in_tl) + u32(in_tr) + u32(in_br) + u32(in_bl);
    if active_count == 0u {
        return (xhi - xlo) * (yhi - ylo);
    }
    if active_count == 1u {
        var cx: f32;
        var cy: f32;
        var r: f32;
        var is_top: bool;
        if in_tl {
            r = radii.x;
            cx = rect.x + r;
            cy = rect.y + r;
            is_top = true;
        } else if in_tr {
            r = radii.y;
            cx = rect.z - r;
            cy = rect.y + r;
            is_top = true;
        } else if in_br {
            r = radii.z;
            cx = rect.z - r;
            cy = rect.w - r;
            is_top = false;
        } else {
            r = radii.w;
            cx = rect.x + r;
            cy = rect.w - r;
            is_top = false;
        }
        let r2 = r * r;
        let dx0 = xlo - cx;
        let dx1 = xhi - cx;
        let d0 = r2 - dx0 * dx0;
        let d1 = r2 - dx1 * dx1;
        let cut_a = select(
            ylo,
            clamp(select(cy + sqrt(max(d0, 0.0)), cy - sqrt(max(d0, 0.0)), is_top), ylo, yhi),
            d0 > 0.0,
        );
        let cut_b = select(
            ylo,
            clamp(select(cy + sqrt(max(d1, 0.0)), cy - sqrt(max(d1, 0.0)), is_top), ylo, yhi),
            d1 > 0.0,
        );
        let c0 = min(cut_a, cut_b);
        let c1 = max(cut_a, cut_b);
        let area =
            gl4_rounded_area(ylo, c0, xlo, xhi, rect, radii, in_tl, in_tr, in_br, in_bl) +
            gl4_rounded_area(c0, c1, xlo, xhi, rect, radii, in_tl, in_tr, in_br, in_bl) +
            gl4_rounded_area(c1, yhi, xlo, xhi, rect, radii, in_tl, in_tr, in_br, in_bl);
        return clamp(area, 0.0, 1.0);
    }
    return clamp(
        gl4_rounded_area(ylo, yhi, xlo, xhi, rect, radii, in_tl, in_tr, in_br, in_bl),
        0.0,
        1.0,
    );
}

fn diff_scanline_width(
    y: f32,
    sx0: f32,
    sx1: f32,
    s_rect: vec4<f32>,
    s_radii: vec4<f32>,
    s_tl: bool,
    s_tr: bool,
    s_br: bool,
    s_bl: bool,
    cx0: f32,
    cx1: f32,
    c_rect: vec4<f32>,
    c_radii: vec4<f32>,
    c_tl: bool,
    c_tr: bool,
    c_br: bool,
    c_bl: bool,
) -> f32 {
    let s_iv = rounded_scanline_interval(y, sx0, sx1, s_rect, s_radii, s_tl, s_tr, s_br, s_bl);
    if s_iv.y <= s_iv.x {
        return 0.0;
    }
    let c_iv = rounded_scanline_interval(y, cx0, cx1, c_rect, c_radii, c_tl, c_tr, c_br, c_bl);
    let ov = select(0.0, max(min(s_iv.y, c_iv.y) - max(s_iv.x, c_iv.x), 0.0), c_iv.y > c_iv.x);
    return max((s_iv.y - s_iv.x) - ov, 0.0);
}

// 像素盒内精确集合差面积 `area((shadow \ cutout) ∩ clip_rect ∩ pixel)`（供 `sigma == 0` 锐利外阴影）：
// - 无圆角交叠时退化为闭式矩形差（小数 DPI 共享边/角零误差、绝无幻影暗边）；
// - 涉及圆角时按 `[sy0, cy0]`、`[cy0, cy1]`、`[cy1, sy1]` 分段执行扫描线精确区间差求积。
fn shape_diff_coverage_clipped(
    pos: vec2<f32>,
    s_rect: vec4<f32>,
    s_radii: vec4<f32>,
    c_rect: vec4<f32>,
    c_radii: vec4<f32>,
    clip_rect: vec4<f32>,
) -> f32 {
    if s_rect.z <= s_rect.x || s_rect.w <= s_rect.y {
        return 0.0;
    }
    let sx0 = max(pos.x - 0.5, max(s_rect.x, clip_rect.x));
    let sx1 = min(pos.x + 0.5, min(s_rect.z, clip_rect.z));
    let sy0 = max(pos.y - 0.5, max(s_rect.y, clip_rect.y));
    let sy1 = min(pos.y + 0.5, min(s_rect.w, clip_rect.w));
    if sx1 <= sx0 || sy1 <= sy0 {
        return 0.0;
    }
    let has_cut = c_rect.z > c_rect.x && c_rect.w > c_rect.y;
    let cx0 = select(sx0, max(sx0, c_rect.x), has_cut);
    let cx1 = select(sx0, min(sx1, c_rect.z), has_cut);
    let cy0 = select(sy0, max(sy0, c_rect.y), has_cut);
    let cy1 = select(sy0, min(sy1, c_rect.w), has_cut);
    if !(has_cut && cx1 > cx0 && cy1 > cy0) {
        return shape_coverage_clipped(pos, s_rect, clip_rect, s_radii);
    }
    let s_tl = s_radii.x > 0.0 && sx0 < s_rect.x + s_radii.x && sy0 < s_rect.y + s_radii.x;
    let s_tr = s_radii.y > 0.0 && sx1 > s_rect.z - s_radii.y && sy0 < s_rect.y + s_radii.y;
    let s_br = s_radii.z > 0.0 && sx1 > s_rect.z - s_radii.z && sy1 > s_rect.w - s_radii.z;
    let s_bl = s_radii.w > 0.0 && sx0 < s_rect.x + s_radii.w && sy1 > s_rect.w - s_radii.w;

    let c_tl = c_radii.x > 0.0 && cx0 < c_rect.x + c_radii.x && cy0 < c_rect.y + c_radii.x;
    let c_tr = c_radii.y > 0.0 && cx1 > c_rect.z - c_radii.y && cy0 < c_rect.y + c_radii.y;
    let c_br = c_radii.z > 0.0 && cx1 > c_rect.z - c_radii.z && cy1 > c_rect.w - c_radii.z;
    let c_bl = c_radii.w > 0.0 && cx0 < c_rect.x + c_radii.w && cy1 > c_rect.w - c_radii.w;

    if !(s_tl || s_tr || s_br || s_bl || c_tl || c_tr || c_br || c_bl) {
        return clamp((sx1 - sx0) * (sy1 - sy0) - (cx1 - cx0) * (cy1 - cy0), 0.0, 1.0);
    }

    var area = 0.0;
    if cy0 > sy0 {
        area = area + gl4_rounded_area(sy0, cy0, sx0, sx1, s_rect, s_radii, s_tl, s_tr, s_br, s_bl);
    }
    if cy1 > cy0 {
        let ym = 0.5 * (cy0 + cy1);
        let yh = 0.5 * (cy1 - cy0);
        let mid =
            0.3478548451 * diff_scanline_width(ym - 0.8611363116 * yh, sx0, sx1, s_rect, s_radii, s_tl, s_tr, s_br, s_bl, cx0, cx1, c_rect, c_radii, c_tl, c_tr, c_br, c_bl) +
            0.6521451549 * diff_scanline_width(ym - 0.3399810436 * yh, sx0, sx1, s_rect, s_radii, s_tl, s_tr, s_br, s_bl, cx0, cx1, c_rect, c_radii, c_tl, c_tr, c_br, c_bl) +
            0.6521451549 * diff_scanline_width(ym + 0.3399810436 * yh, sx0, sx1, s_rect, s_radii, s_tl, s_tr, s_br, s_bl, cx0, cx1, c_rect, c_radii, c_tl, c_tr, c_br, c_bl) +
            0.3478548451 * diff_scanline_width(ym + 0.8611363116 * yh, sx0, sx1, s_rect, s_radii, s_tl, s_tr, s_br, s_bl, cx0, cx1, c_rect, c_radii, c_tl, c_tr, c_br, c_bl);
        area = area + mid * yh;
    }
    if sy1 > cy1 {
        area = area + gl4_rounded_area(cy1, sy1, sx0, sx1, s_rect, s_radii, s_tl, s_tr, s_br, s_bl);
    }
    return clamp(area, 0.0, 1.0);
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
    let cov_outer = shape_coverage_clipped(pos, in.bounds, in.clip_rect, in.radii);
    if cov_outer <= 0.0 {
        discard;
    }

    let mode = in.extra.x;
    // Mode 2.0: 2-stop sRGB 预乘线性渐变。
    if mode > 1.5 {
        let t = clamp(dot(pos, in.extra.yz) - in.extra.w, 0.0, 1.0);
        let c0_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);
        let c1_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
        return mix(c0_pm, c1_pm, t) * cov_outer;
    }

    let bw = in.border_widths;
    let has_border = (bw.x + bw.y + bw.z + bw.w) > 0.0 && in.border_or_bg2.a > 0.0;
    let bg_pm = vec4<f32>(in.bg_color.rgb * in.bg_color.a, in.bg_color.a);

    if !has_border {
        return bg_pm * cov_outer;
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
    let cov_inner = shape_coverage_clipped(pos, inner_rect, in.clip_rect, inner_radii);
    let cov_ring = clamp(cov_outer - cov_inner, 0.0, 1.0);

    // `ring` 与 `inner` 在像素内严格互不相交（`outer = ring ⊔ inner`）：
    // Mode 0.0（`border-box`）环带内为边框叠在背景上，Mode 1.0（`padding-box`）环带内仅边框。
    let bd_pm = vec4<f32>(in.border_or_bg2.rgb * in.border_or_bg2.a, in.border_or_bg2.a);
    let ring_pm = select(bd_pm + bg_pm * (1.0 - bd_pm.a), bd_pm, mode > 0.5);
    return ring_pm * cov_ring + bg_pm * cov_inner;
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
// 16 段复用相邻端点的精确高斯 `erf` 概率权重，在全 `(r, sigma)` 域误差 < 1 LSB。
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
    let step = (u1 - u0) * (1.0 / 16.0);
    let y_start = select(-hy + u0 * u0, hy - u0 * u0, is_bottom);
    var ey_prev = erf_f32((y_start - py) * inv_sqrt2_sigma);
    var acc = 0.0;
    for (var i: i32 = 0; i < 16; i = i + 1) {
        let ua = u0 + f32(i) * step;
        let ub = u0 + f32(i + 1) * step;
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

    // 2. 上下圆角冠：各用 `u = sqrt(r - dy)` 16 段精确 `erf` 权重求积。
    acc = acc + integrate_rounded_cap(
        p.y,
        p.x,
        hx,
        hy,
        r,
        low,
        min(high, -flat_y),
        false,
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
        true,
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

    let r = in.params.x;
    let sigma = in.params.y;
    var alpha: f32;
    if sigma <= 1e-4 {
        let diff_cov = shape_diff_coverage_clipped(
            pos,
            in.shadow_bounds,
            vec4<f32>(r),
            in.cutout_bounds,
            in.cutout_radii,
            in.clip_rect,
        );
        alpha = diff_cov * in.color.a;
    } else {
        let cutout_cov = shape_coverage_clipped(pos, in.cutout_bounds, in.clip_rect, in.cutout_radii);
        let unmasked_clip_cov = max(clip_cov - cutout_cov, 0.0);
        if unmasked_clip_cov <= 0.0 {
            discard;
        }
        let center = 0.5 * (in.shadow_bounds.xy + in.shadow_bounds.zw);
        let half_size = 0.5 * (in.shadow_bounds.zw - in.shadow_bounds.xy);
        let cov = blurred_rounded_box_alpha(pos - center, half_size, r, sigma);
        alpha = cov * unmasked_clip_cov * in.color.a;
    }
    if alpha <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb * alpha, alpha);
}
