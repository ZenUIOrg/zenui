// ZenUI 原生 GPU 实例化 SDF 公共几何与闭式覆盖率模块。
//
// 颜色输入按渲染目标双轨（`u_vp.params.w` bit 0）区分：8-bit `LegacySrgb8` 目标直通 sRGB `[0..1]`，
// `LinearExtendedFP16`（`Rgba16Float`）目标承载扩展线性 BT.709/sRGB 原色（含 Display P3 负值与 HDR > 1.0）；
// 片段统一输出预乘 RGBA，与 Tier-1 原生矢量管线共享同一目标视图语义及 `PREMULTIPLIED_ALPHA_BLENDING` 管线状态。

struct ViewportUniform {
    // [2.0 / target_w, 2.0 / target_h, target_w, target_h]
    scale_size: vec4<f32>,
    // [cap_steps (=16u), clip_mask_enabled (0u/1u), lut_tex_width_bits, flags (bit 0 = is_linear_fp16)]
    params: vec4<u32>,
    // 预乘背景清屏色，供零 scratch 局部裁剪清屏管线直接复用同一视口 UBO。
    clear_color: vec4<f32>,
    // [layer_origin_x, layer_origin_y, clip_offset_x, clip_offset_y]
    // 其中 clip_offset = clip_slot_origin - clip_screen_origin
    origin_clip_offset: vec4<f32>,
    // 当前激活 R8Unorm 裁剪掩码在目标坐标系中的有效矩形 [cx0, cy0, cx1, cy1]
    clip_mask_rect: vec4<f32>,
    // [early_z_depth (默认 0.0；条件 Early-Z Pass 2 为 (65535 - k) / 65535.0), 0.0, 0.0, 0.0]
    depth_params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_vp: ViewportUniform;

@group(0) @binding(1)
var t_clip_mask: texture_2d<f32>;

@group(0) @binding(2)
var<storage, read> clip_chain_nodes: array<vec4<f32>>;

// 读取当前激活的嵌套 R8Unorm 裁剪掩码覆盖率；未激活时零纹理采样直接返回 1.0。
// `textureLoad` 无隐式导数依赖，在任意分支内均满足 WGSL 一致控制流且零采样器槽位占用。
fn active_clip_mask_coverage(pos: vec2<f32>) -> f32 {
    if u_vp.params.y == 0u {
        return 1.0;
    }
    let r = u_vp.clip_mask_rect;
    if pos.x < r.x || pos.y < r.y || pos.x >= r.z || pos.y >= r.w {
        return 0.0;
    }
    let tex_xy = vec2<i32>(floor(pos + u_vp.origin_clip_offset.zw));
    return clamp(textureLoad(t_clip_mask, tex_xy, 0).r, 0.0, 1.0);
}

fn px_to_ndc(px: vec2<f32>) -> vec4<f32> {
    let ndc_x = px.x * u_vp.scale_size.x - 1.0;
    let ndc_y = 1.0 - px.y * u_vp.scale_size.y;
    return vec4<f32>(ndc_x, ndc_y, u_vp.depth_params.x, 1.0);
}

// 轴对齐精确像素盒覆盖率（在任意整数与小数 DPI 下保持解析面积一致）。
fn box_pixel_coverage(pos: vec2<f32>, rect: vec4<f32>) -> f32 {
    let cx = clamp(min(pos.x + 0.5, rect.z) - max(pos.x - 0.5, rect.x), 0.0, 1.0);
    let cy = clamp(min(pos.y + 0.5, rect.w) - max(pos.y - 0.5, rect.y), 0.0, 1.0);
    return cx * cy;
}

// 单圆角外角弓形（spandrel）与裁剪子盒的闭式精确面积（零数组、零循环、零动态索引）。
//
// 输入：
// - `(s0, s1)` / `(t0, t1)`：子盒距当前角两条外边的内缩距离区间（均落在 `[0, r]`）；
// - `u0` / `v0`：子盒内侧角距圆心的水平/垂直距离，保证在大半径（如 `r = 50_000`）下零有效位抵消；
// - 经八分象限对称交换使圆弧斜率 `|dt/du| <= 1`，再用有理化 `a^2 / (r + sqrt((r-a)(r+a)))`
//   及小弦长 4 项泰勒展开计算梯形减弓形面积，在全半径域（含 1x1 圆与 `r = 50_000`）误差 < 0.25 LSB。
fn corner_spandrel_area(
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
    let u1 = min(u0 + (s1 - s0), r);
    let v1 = min(v0 + (t1 - t0), r);

    let swap = (s0 + s1) < (t0 + t1);
    let cu0 = select(u0, v0, swap);
    let cu1 = select(u1, v1, swap);
    let ct0 = select(t0, s0, swap);
    let ct1 = select(t1, s1, swap);
    if cu1 <= cu0 || ct1 <= ct0 {
        return 0.0;
    }

    let a_raw = sqrt(max(ct0 * (2.0 * r - ct0), 0.0));
    if cu1 <= a_raw {
        return 0.0;
    }
    let b_raw = sqrt(max(ct1 * (2.0 * r - ct1), 0.0));
    let sub_area = (cu1 - cu0) * (ct1 - ct0);
    if cu0 >= b_raw {
        return sub_area;
    }

    let a = clamp(a_raw, cu0, cu1);
    let b = clamp(b_raw, cu0, cu1);
    var area = (cu1 - b) * (ct1 - ct0);

    if b > a {
        let ta = clamp(
            (a * a) / max(r + sqrt(max((r - a) * (r + a), 0.0)), 1e-6),
            ct0,
            ct1,
        );
        let tb = clamp(
            (b * b) / max(r + sqrt(max((r - b) * (r + b), 0.0)), 1e-6),
            ct0,
            ct1,
        );
        let du = b - a;
        let dt = tb - ta;
        let trap = du * 0.5 * ((ta - ct0) + (tb - ct0));
        let chord = sqrt(du * du + dt * dt);
        let w = chord / (2.0 * r);
        var seg: f32;
        if w < 0.25 {
            let w2 = w * w;
            seg = ((chord * chord * chord) / (8.0 * r))
                * (0.66666667 + w2 * (0.2 + w2 * (0.10714286 + 0.06944444 * w2)));
        } else {
            let wc = min(w, 1.0);
            seg = r * r * (asin(wc) - wc * sqrt(max(1.0 - wc * wc, 0.0)));
        }
        area = area + max(trap - seg, 0.0);
    }

    return clamp(area, 0.0, sub_area);
}

// 任意裁剪子盒 `[xlo, xhi] × [ylo, yhi]`（已落入 `rect` 内部）与四角独立圆角矩形的精确面积。
//
// 依据 CSS 叠角缩减不变量（相邻半径和不超过边长），四个角的外侧弓形两两严格不相交
// （包含对角叶形 `100px 0 100px 0` 及 1x1/2x2 多角共存像素），因此精确交集面积严格等于
// 子盒面积减去四角弓形面积之和，无需任何局部数组、交点排序或数值求积。
fn shape_box_area(
    xlo: f32,
    xhi: f32,
    ylo: f32,
    yhi: f32,
    rect: vec4<f32>,
    radii: vec4<f32>,
) -> f32 {
    if xhi <= xlo || yhi <= ylo {
        return 0.0;
    }
    let box_area = (xhi - xlo) * (yhi - ylo);
    if max(max(radii.x, radii.y), max(radii.z, radii.w)) <= 1e-6 {
        return clamp(box_area, 0.0, 1.0);
    }

    var cut = 0.0;
    if radii.x > 1e-6 {
        let r = radii.x;
        cut = cut + corner_spandrel_area(
            max(xlo - rect.x, 0.0),
            min(xhi - rect.x, r),
            max((rect.x + r) - xhi, 0.0),
            max(ylo - rect.y, 0.0),
            min(yhi - rect.y, r),
            max((rect.y + r) - yhi, 0.0),
            r,
        );
    }
    if radii.y > 1e-6 {
        let r = radii.y;
        cut = cut + corner_spandrel_area(
            max(rect.z - xhi, 0.0),
            min(rect.z - xlo, r),
            max(xlo - (rect.z - r), 0.0),
            max(ylo - rect.y, 0.0),
            min(yhi - rect.y, r),
            max((rect.y + r) - yhi, 0.0),
            r,
        );
    }
    if radii.z > 1e-6 {
        let r = radii.z;
        cut = cut + corner_spandrel_area(
            max(rect.z - xhi, 0.0),
            min(rect.z - xlo, r),
            max(xlo - (rect.z - r), 0.0),
            max(rect.w - yhi, 0.0),
            min(rect.w - ylo, r),
            max(ylo - (rect.w - r), 0.0),
            r,
        );
    }
    if radii.w > 1e-6 {
        let r = radii.w;
        cut = cut + corner_spandrel_area(
            max(xlo - rect.x, 0.0),
            min(xhi - rect.x, r),
            max((rect.x + r) - xhi, 0.0),
            max(rect.w - yhi, 0.0),
            min(rect.w - ylo, r),
            max(ylo - (rect.w - r), 0.0),
            r,
        );
    }

    return clamp(box_area - cut, 0.0, 1.0);
}

// 像素盒 `[pos - 0.5, pos + 0.5]` 与 `rounded_rect(rect, radii) ∩ clip_rect` 的精确解析面积覆盖率。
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
    return shape_box_area(xlo, xhi, ylo, yhi, rect, radii);
}

// ============================================================================
// Stage 4A-2 扩展解析几何：椭圆圆角雅可比约化、凸超椭圆 GL4 与共享 ClipChain 解析求交
// ============================================================================

const SE_GL4_X0: f32 = 0.33998104;
const SE_GL4_X1: f32 = 0.86113631;
const SE_GL4_W0: f32 = 0.65214515;
const SE_GL4_W1: f32 = 0.34785485;

// 解包 4.12 定点打包的四角凸超椭圆幂次 `[tl, tr, br, bl]`（0.0 表示直角/square；1/2/4/8 比特精确）。
fn unpack_corner_p(packed: vec2<u32>) -> vec4<f32> {
    let scale = 1.0 / 4096.0;
    return vec4<f32>(
        f32((packed.x >> 16u) & 0xffffu) * scale,
        f32(packed.x & 0xffffu) * scale,
        f32((packed.y >> 16u) & 0xffffu) * scale,
        f32(packed.y & 0xffffu) * scale,
    );
}

// 与 `paint::superellipse::corner_inset_radius_factor` 严格同源的边框法向内缩系数（有界于 `[0, 1]`，
// 保证未叠角缩减的原始内缩结果 `inner_raw ⊆ outer`；叠角缩减后的外凸情形由 CPU 规划层守卫或外裁剪处理）。
fn corner_inset_radius_factor(p: f32) -> f32 {
    if p <= 0.0 {
        return 0.0;
    }
    if abs(p - 2.0) < 1e-4 {
        return 1.0;
    }
    let h = 1.0 - pow(2.0, -1.0 / p);
    if h <= 1e-6 {
        return 0.0;
    }
    return clamp((1.0 - 0.70710678) / h, 0.0, 1.0);
}

// 凸超椭圆正向内缩 `t(u) = r * (1 - (1 - (u/r)^p)^(1/p))`（`p = 1` 精确直线、`p = 2` 有理化圆弧、
// `p = 4` 无相消代数有理化、一般 `p ∈ [1, 8]` 在 `w < 1e-2` 启用 4 项 Horner 泰勒防大半径抵消）。
fn se_t_of_u(u: f32, r: f32, p: f32) -> f32 {
    if abs(p - 1.0) < 1e-4 {
        return u;
    }
    if abs(p - 2.0) < 1e-4 {
        let root = sqrt(max((r - u) * (r + u), 0.0));
        return (u * u) / max(r + root, 1e-6);
    }
    let un = clamp(u / max(r, 1e-6), 0.0, 1.0);
    if abs(p - 4.0) < 1e-4 {
        let u2 = un * un;
        let w = u2 * u2;
        let omw = max(1.0 - w, 0.0);
        let s2 = sqrt(omw);
        let s4 = sqrt(s2);
        return r * w / ((1.0 + s2) * (1.0 + s4));
    }
    let w = select(0.0, pow(un, p), un > 0.0);
    let inv_p = 1.0 / p;
    if w < 1e-2 {
        let c1 = (1.0 - inv_p) * 0.5;
        let c2 = (1.0 - inv_p) * (2.0 - inv_p) * (1.0 / 6.0);
        let c3 = (1.0 - inv_p) * (2.0 - inv_p) * (3.0 - inv_p) * (1.0 / 24.0);
        return r * (inv_p * w) * (1.0 + w * (c1 + w * (c2 + w * c3)));
    }
    return r * (1.0 - pow(max(1.0 - w, 0.0), inv_p));
}

// 凸超椭圆逆向映射 `u(t) = r * (1 - (1 - t/r)^p)^(1/p)`（无大半径 `1 - t_n` 相消）。
fn se_u_of_t(t: f32, r: f32, p: f32) -> f32 {
    if abs(p - 1.0) < 1e-4 {
        return t;
    }
    if abs(p - 2.0) < 1e-4 {
        return sqrt(max(t * (2.0 * r - t), 0.0));
    }
    let tn = clamp(t / max(r, 1e-6), 0.0, 1.0);
    if abs(p - 4.0) < 1e-4 {
        let poly = tn * (4.0 + tn * (-6.0 + tn * (4.0 - tn)));
        return r * sqrt(sqrt(max(poly, 0.0)));
    }
    let inv_p = 1.0 / p;
    if tn < 1e-2 {
        let c1 = (1.0 - p) * 0.5;
        let c2 = (p - 1.0) * (p - 2.0) * (1.0 / 6.0);
        let c3 = -(p - 1.0) * (p - 2.0) * (p - 3.0) * (1.0 / 24.0);
        let poly = p * tn * (1.0 + tn * (c1 + tn * (c2 + tn * c3)));
        return r * pow(max(poly, 0.0), inv_p);
    }
    let om = max(1.0 - tn, 0.0);
    return r * pow(max(1.0 - pow(om, p), 0.0), inv_p);
}

// 单个斜率有界八分象限子盒（`cu1 <= ud, ct1 <= td`）上的凸超椭圆弓形面积（`p=1` 精确梯形，其余 GL4）。
fn se_octant_area(cu0: f32, cu1: f32, ct0: f32, ct1: f32, r: f32, p: f32) -> f32 {
    if cu1 <= cu0 || ct1 <= ct0 {
        return 0.0;
    }
    let a_raw = se_u_of_t(ct0, r, p);
    if cu1 <= a_raw {
        return 0.0;
    }
    let b_raw = se_u_of_t(ct1, r, p);
    let sub = (cu1 - cu0) * (ct1 - ct0);
    if cu0 >= b_raw {
        return sub;
    }
    let a = clamp(a_raw, cu0, cu1);
    let b = clamp(b_raw, cu0, cu1);
    var area = (cu1 - b) * (ct1 - ct0);
    if b > a {
        let dt = ct1 - ct0;
        if abs(p - 1.0) < 1e-4 {
            let ha = clamp(a - ct0, 0.0, dt);
            let hb = clamp(b - ct0, 0.0, dt);
            area = area + 0.5 * (b - a) * (ha + hb);
        } else {
            let mid = 0.5 * (a + b);
            let half = 0.5 * (b - a);
            // 用 uniform 上界阻止 DXC 静态展开膨胀 DXIL 体积与 WARP 编译耗时；`u_vp.params.x` 恒为 16。
            let loop4 = min(4u, u_vp.params.x);
            var gl_sum = 0.0;
            for (var gi = 0u; gi < loop4; gi = gi + 1u) {
                let xk = select(SE_GL4_X0, SE_GL4_X1, gi >= 2u);
                let wk = select(SE_GL4_W0, SE_GL4_W1, gi >= 2u);
                let sgn = select(-1.0, 1.0, (gi & 1u) != 0u);
                let h = clamp(se_t_of_u(mid + sgn * half * xk, r, p) - ct0, 0.0, dt);
                gl_sum = gl_sum + wk * h;
            }
            area = area + half * gl_sum;
        }
    }
    return clamp(area, 0.0, sub);
}

// 椭圆圆角（`rx != ry`）及凸超椭圆（`p ∈ [1, 8]`）外角弓形精确面积：
// 先按雅可比缩放约化为半径 `r = max(rx, ry)` 的等向超椭圆，再对 `p = 2` 走既有零误差闭式圆弧，
// 其余按对角线 `u_d = r * 2^(-1/p)` 拆分至两个 `|dt/du| <= 1` 八分象限以 GL4 求积。
fn corner_superellipse_spandrel_area(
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
    var r: f32;
    var jac: f32;
    var es0: f32;
    var es1: f32;
    var eu0: f32;
    var et0: f32;
    var et1: f32;
    var ev0: f32;
    if rx >= ry {
        r = rx;
        let k = rx / ry;
        jac = ry / rx;
        es0 = s0;
        es1 = s1;
        eu0 = u0;
        et0 = min(t0 * k, r);
        et1 = min(t1 * k, r);
        ev0 = min(v0 * k, r);
    } else {
        r = ry;
        let k = ry / rx;
        jac = rx / ry;
        es0 = min(s0 * k, r);
        es1 = min(s1 * k, r);
        eu0 = min(u0 * k, r);
        et0 = t0;
        et1 = t1;
        ev0 = v0;
    }
    if abs(p - 2.0) < 1e-4 {
        return jac * corner_spandrel_area(es0, es1, eu0, et0, et1, ev0, r);
    }
    let u1 = min(eu0 + (es1 - es0), r);
    let v1 = min(ev0 + (et1 - et0), r);
    let ud = r * pow(2.0, -1.0 / p);
    var area = 0.0;
    var p0_u0 = 0.0;
    var p0_u1 = 0.0;
    var p0_t0 = 0.0;
    var p0_t1 = 0.0;
    var p1_u0 = 0.0;
    var p1_u1 = 0.0;
    var p1_t0 = 0.0;
    var p1_t1 = 0.0;
    if u1 <= ud {
        p0_u0 = eu0;
        p0_u1 = u1;
        p0_t0 = et0;
        p0_t1 = et1;
    } else if v1 <= ud {
        p1_u0 = ev0;
        p1_u1 = v1;
        p1_t0 = es0;
        p1_t1 = es1;
    } else {
        let td = r - ud;
        area = max(u1 - max(eu0, ud), 0.0) * max(v1 - max(ev0, ud), 0.0);
        p0_u0 = eu0;
        p0_u1 = min(u1, ud);
        p0_t0 = et0;
        p0_t1 = min(et1, td);
        p1_u0 = ev0;
        p1_u1 = min(v1, ud);
        p1_t0 = es0;
        p1_t1 = min(es1, td);
    }
    let loop2 = min(2u, u_vp.params.x);
    for (var oi = 0u; oi < loop2; oi = oi + 1u) {
        let oct_u0 = select(p1_u0, p0_u0, oi == 0u);
        let oct_u1 = select(p1_u1, p0_u1, oi == 0u);
        let oct_t0 = select(p1_t0, p0_t0, oi == 0u);
        let oct_t1 = select(p1_t1, p0_t1, oi == 0u);
        if oct_u1 > oct_u0 && oct_t1 > oct_t0 {
            area = area + se_octant_area(oct_u0, oct_u1, oct_t0, oct_t1, r, p);
        }
    }
    return jac * area;
}

// 任意裁剪子盒 `[xlo, xhi] × [ylo, yhi]` 与四角独立椭圆凸超椭圆盒的精确面积。
fn shape_box_area_se(
    xlo: f32,
    xhi: f32,
    ylo: f32,
    yhi: f32,
    rect: vec4<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
    cp: vec4<f32>,
) -> f32 {
    if xhi <= xlo || yhi <= ylo {
        return 0.0;
    }
    let box_area = (xhi - xlo) * (yhi - ylo);
    let max_p = max(max(cp.x, cp.y), max(cp.z, cp.w));
    if max_p <= 0.0 {
        return clamp(box_area, 0.0, 1.0);
    }
    var cut = 0.0;
    let loop4 = min(4u, u_vp.params.x);
    for (var ci = 0u; ci < loop4; ci = ci + 1u) {
        let crx = select(select(rx.z, rx.w, ci == 3u), select(rx.x, rx.y, ci == 1u), ci < 2u);
        let cry = select(select(ry.z, ry.w, ci == 3u), select(ry.x, ry.y, ci == 1u), ci < 2u);
        let ccp = select(select(cp.z, cp.w, ci == 3u), select(cp.x, cp.y, ci == 1u), ci < 2u);
        if crx <= 1e-6 || cry <= 1e-6 || ccp <= 0.0 {
            continue;
        }
        let is_right = (ci == 1u) || (ci == 2u);
        let is_bot = (ci == 2u) || (ci == 3u);
        let s0 = select(max(xlo - rect.x, 0.0), max(rect.z - xhi, 0.0), is_right);
        let s1 = select(min(xhi - rect.x, crx), min(rect.z - xlo, crx), is_right);
        let u0 = select(max((rect.x + crx) - xhi, 0.0), max(xlo - (rect.z - crx), 0.0), is_right);
        let t0 = select(max(ylo - rect.y, 0.0), max(rect.w - yhi, 0.0), is_bot);
        let t1 = select(min(yhi - rect.y, cry), min(rect.w - ylo, cry), is_bot);
        let v0 = select(max((rect.y + cry) - yhi, 0.0), max(ylo - (rect.w - cry), 0.0), is_bot);
        if s1 > s0 && t1 > t0 {
            cut = cut + corner_superellipse_spandrel_area(s0, s1, u0, t0, t1, v0, crx, cry, ccp);
        }
    }
    return clamp(box_area - cut, 0.0, 1.0);
}

fn shape_coverage_clipped_se(
    pos: vec2<f32>,
    rect: vec4<f32>,
    clip_rect: vec4<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
    cp: vec4<f32>,
) -> f32 {
    if rect.z <= rect.x || rect.w <= rect.y {
        return 0.0;
    }
    let xlo = max(pos.x - 0.5, max(rect.x, clip_rect.x));
    let xhi = min(pos.x + 0.5, min(rect.z, clip_rect.z));
    let ylo = max(pos.y - 0.5, max(rect.y, clip_rect.y));
    let yhi = min(pos.y + 0.5, min(rect.w, clip_rect.w));
    return shape_box_area_se(xlo, xhi, ylo, yhi, rect, rx, ry, cp);
}

// 计算单位超椭圆隐函数 `u^p + v^p`（`p = 1/2/4` 走与求积器同口径 `< 1e-4` 的无 `pow` 精确快路径）。
fn se_eval_unit(u: f32, v: f32, p: f32) -> f32 {
    if p <= 1.0 + 1e-4 {
        return u + v;
    }
    if abs(p - 2.0) < 1e-4 {
        return u * u + v * v;
    }
    if abs(p - 4.0) < 1e-4 {
        let u2 = u * u;
        let v2 = v * v;
        return u2 * u2 + v2 * v2;
    }
    return pow(u, p) + pow(v, p);
}

// 计算超椭圆梯度幂项 `x^(p - 1)`（`p = 1/2/4` 走 `< 1e-4` 无 `pow` 快路径）。
fn se_grad_pow(x: f32, p: f32) -> f32 {
    if p <= 1.0 + 1e-4 {
        return 1.0;
    }
    if abs(p - 2.0) < 1e-4 {
        return x;
    }
    if abs(p - 4.0) < 1e-4 {
        return x * x * x;
    }
    return pow(x, p - 1.0);
}

// 判定像素盒 `[pos - 0.5, pos + 0.5]` 是否需要某凸超椭圆盒的任一角求值：
// 若像素最靠近外角顶点的点仍严格落在超椭圆曲线内部（`u_max^p + v_max^p < 1 - 1e-5`），则整像素 100% 位于该角内部，直接跳过。
fn pixel_touches_shape_corner(
    pos: vec2<f32>,
    rect: vec4<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
    cp: vec4<f32>,
) -> bool {
    let px0 = pos.x - 0.5;
    let py0 = pos.y - 0.5;
    let px1 = pos.x + 0.5;
    let py1 = pos.y + 0.5;
    let loop4 = min(4u, u_vp.params.x);
    for (var ci = 0u; ci < loop4; ci = ci + 1u) {
        let crx = select(select(rx.z, rx.w, ci == 3u), select(rx.x, rx.y, ci == 1u), ci < 2u);
        let cry = select(select(ry.z, ry.w, ci == 3u), select(ry.x, ry.y, ci == 1u), ci < 2u);
        let ccp = select(select(cp.z, cp.w, ci == 3u), select(cp.x, cp.y, ci == 1u), ci < 2u);
        if crx <= 1e-6 || cry <= 1e-6 || ccp <= 0.0 {
            continue;
        }
        let is_right = (ci == 1u) || (ci == 2u);
        let is_bot = (ci == 2u) || (ci == 3u);
        let hit_x = select((px0 < rect.x + crx), (px1 > rect.z - crx), is_right);
        let hit_y = select((py0 < rect.y + cry), (py1 > rect.w - cry), is_bot);
        if !(hit_x && hit_y) {
            continue;
        }
        let dx_min = max(select(px0 - rect.x, rect.z - px1, is_right), 0.0);
        let dy_min = max(select(py0 - rect.y, rect.w - py1, is_bot), 0.0);
        let u_max = clamp(1.0 - dx_min / crx, 0.0, 1.0);
        let v_max = clamp(1.0 - dy_min / cry, 0.0, 1.0);
        if se_eval_unit(u_max, v_max, ccp) >= 1.0 - 1e-5 {
            return true;
        }
    }
    return false;
}

// 给定距角水平外边的垂直内缩 `dy ∈ [0, ry]`，计算凸超椭圆在水平方向的内缩距离 `s(dy) = rx - u_x(dy)`（无抵消）。
fn se_corner_x_inset_at_dy(rx: f32, ry: f32, p: f32, dy: f32) -> f32 {
    if dy >= ry {
        return 0.0;
    }
    let cy = clamp(dy, 0.0, ry);
    // `vn = (ry - cy) / ry`：靠近水平切线（`vn > 2^(-1/p)`，`cy` 极小）用 `rx - se_u_of_t(t_iso)` 消除 `1 - vn^p` 抵消；
    // 靠近垂直切线（`vn <= 2^(-1/p)`，`vn` 极小）用 `se_t_of_u(vn * rx)` 消除 `rx - u` 抵消。
    let vn = clamp((ry - cy) / max(ry, 1e-6), 0.0, 1.0);
    if vn > pow(0.5, 1.0 / p) {
        return rx - se_u_of_t(cy * (rx / max(ry, 1e-6)), rx, p);
    }
    return se_t_of_u(vn * rx, rx, p);
}

// 计算水平扫描线 `y` 与单个轴对齐椭圆凸超椭圆盒在 `[xlo, xhi]` 内的精确交集区间 `[lx, rx]`。
fn se_scanline_x_interval(
    y: f32,
    xlo: f32,
    xhi: f32,
    rect: vec4<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
    cp: vec4<f32>,
) -> vec2<f32> {
    if y < rect.y || y > rect.w {
        return vec2<f32>(xlo, xlo);
    }
    var lx = max(xlo, rect.x);
    var ux = min(xhi, rect.z);
    if lx >= ux {
        return vec2<f32>(lx, lx);
    }
    let loop4 = min(4u, u_vp.params.x);
    for (var ci = 0u; ci < loop4; ci = ci + 1u) {
        let crx = select(select(rx.z, rx.w, ci == 3u), select(rx.x, rx.y, ci == 1u), ci < 2u);
        let cry = select(select(ry.z, ry.w, ci == 3u), select(ry.x, ry.y, ci == 1u), ci < 2u);
        let ccp = select(select(cp.z, cp.w, ci == 3u), select(cp.x, cp.y, ci == 1u), ci < 2u);
        if crx <= 1e-6 || cry <= 1e-6 || ccp <= 0.0 {
            continue;
        }
        let is_bot = (ci == 2u) || (ci == 3u);
        let dy = select(y - rect.y, rect.w - y, is_bot);
        if dy < cry {
            let ins = se_corner_x_inset_at_dy(crx, cry, ccp, dy);
            let is_right = (ci == 1u) || (ci == 2u);
            if is_right {
                ux = min(ux, rect.z - ins);
            } else {
                lx = max(lx, rect.x + ins);
            }
        }
    }
    return vec2<f32>(lx, max(lx, ux));
}

// 计算单条扫描线 `y` 上图元 `Q`（与可选 `Q2` 内盒）及整个 `ClipChain` 的精确交集长度（支持自适应轴转置）。
fn clip_chain_scanline_width(
    y: f32,
    xlo: f32,
    xhi: f32,
    transposed: bool,
    q_rect: vec4<f32>,
    q_rx: vec4<f32>,
    q_ry: vec4<f32>,
    q_cp: vec4<f32>,
    has_q2: bool,
    q2_rect: vec4<f32>,
    q2_rx: vec4<f32>,
    q2_ry: vec4<f32>,
    q2_cp: vec4<f32>,
    cc_start: u32,
    cc_count: u32,
) -> f32 {
    var iv = vec2<f32>(xlo, xhi);
    let extra = select(1u, 2u, has_q2);
    let total_shapes = extra + min(cc_count, 8u);
    for (var si = 0u; si < total_shapes; si = si + 1u) {
        var sr: vec4<f32>;
        var srx: vec4<f32>;
        var sry: vec4<f32>;
        var scp: vec4<f32>;
        if si == 0u {
            sr = q_rect;
            srx = q_rx;
            sry = q_ry;
            scp = q_cp;
        } else if has_q2 && si == 1u {
            sr = q2_rect;
            srx = q2_rx;
            sry = q2_ry;
            scp = q2_cp;
        } else {
            let base = (cc_start + (si - extra)) * 4u;
            sr = clip_chain_nodes[base];
            srx = clip_chain_nodes[base + 1u];
            sry = clip_chain_nodes[base + 2u];
            scp = clip_chain_nodes[base + 3u];
            if transposed {
                sr = sr.yxwz;
                let tr_x = sry.xwzy;
                let tr_y = srx.xwzy;
                srx = tr_x;
                sry = tr_y;
                scp = scp.xwzy;
            }
        }
        iv = se_scanline_x_interval(y, iv.x, iv.y, sr, srx, sry, scp);
        if iv.y <= iv.x {
            return 0.0;
        }
    }
    return max(iv.y - iv.x, 0.0);
}

// 评估像素在单个形状中所有触及角的最陡切线方向：返回 `vec2(extremeness_ratio, prefer_transposed)`，
// `extremeness_ratio` 越小说明切线越贴近水平或垂直极值，`prefer_transposed > 0.5` 表示应沿 X 扫描（切线近水平）。
fn shape_touching_axis_hint(
    pos: vec2<f32>,
    rect: vec4<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
    cp: vec4<f32>,
) -> vec2<f32> {
    let px0 = pos.x - 0.5;
    let py0 = pos.y - 0.5;
    let px1 = pos.x + 0.5;
    let py1 = pos.y + 0.5;
    var best_ratio = 2.0;
    var best_trans = 0.0;
    let loop4 = min(4u, u_vp.params.x);
    for (var ci = 0u; ci < loop4; ci = ci + 1u) {
        let crx = select(select(rx.z, rx.w, ci == 3u), select(rx.x, rx.y, ci == 1u), ci < 2u);
        let cry = select(select(ry.z, ry.w, ci == 3u), select(ry.x, ry.y, ci == 1u), ci < 2u);
        let ccp = select(select(cp.z, cp.w, ci == 3u), select(cp.x, cp.y, ci == 1u), ci < 2u);
        if crx <= 1e-6 || cry <= 1e-6 || ccp <= 0.0 {
            continue;
        }
        let is_right = (ci == 1u) || (ci == 2u);
        let is_bot = (ci == 2u) || (ci == 3u);
        let hit_x = select((px0 < rect.x + crx), (px1 > rect.z - crx), is_right);
        let hit_y = select((py0 < rect.y + cry), (py1 > rect.w - cry), is_bot);
        if !(hit_x && hit_y) {
            continue;
        }
        // 仅允许曲边实际切过像素盒的角参与扫描轴投票：整像素在曲边内或曲边外的远角不得劫持切线方向。
        let dx_min = max(select(px0 - rect.x, rect.z - px1, is_right), 0.0);
        let dy_min = max(select(py0 - rect.y, rect.w - py1, is_bot), 0.0);
        let u_max = clamp(1.0 - dx_min / crx, 0.0, 1.0);
        let v_max = clamp(1.0 - dy_min / cry, 0.0, 1.0);
        if se_eval_unit(u_max, v_max, ccp) < 1.0 - 1e-5 {
            continue;
        }
        let dx_max = max(select(px1 - rect.x, rect.z - px0, is_right), 0.0);
        let dy_max = max(select(py1 - rect.y, rect.w - py0, is_bot), 0.0);
        let u_min = clamp(1.0 - dx_max / crx, 0.0, 1.0);
        let v_min = clamp(1.0 - dy_max / cry, 0.0, 1.0);
        if se_eval_unit(u_min, v_min, ccp) > 1.0 + 1e-5 {
            continue;
        }
        let dx = clamp(select(pos.x - rect.x, rect.z - pos.x, is_right), 0.0, crx);
        let dy = clamp(select(pos.y - rect.y, rect.w - pos.y, is_bot), 0.0, cry);
        let u = clamp(1.0 - dx / crx, 1e-4, 1.0);
        let v = clamp(1.0 - dy / cry, 1e-4, 1.0);
        // 精确超椭圆斜率 `|dy/dx| = (u^(p-1) * cry) / (v^(p-1) * crx)`：`a < b` 时切线近水平，须转置沿 X 扫描。
        let a = se_grad_pow(u, ccp) * cry;
        let b = se_grad_pow(v, ccp) * crx;
        let ratio = min(a, b) / max(max(a, b), 1e-6);
        if ratio < best_ratio {
            best_ratio = ratio;
            best_trans = select(0.0, 1.0, a < b);
        }
    }
    return vec2<f32>(best_ratio, best_trans);
}

// 2-panel 复合 GL4（8 条扫描线）精确求交 `Q (∩ Q2) ∩ ClipChain`（零双倍变暗，重叠同角 0.0000 LSB）。
fn clip_chain_intersect_area_gl8(
    pos_in: vec2<f32>,
    clip_in: vec4<f32>,
    q_rect_in: vec4<f32>,
    q_rx_in: vec4<f32>,
    q_ry_in: vec4<f32>,
    q_cp_in: vec4<f32>,
    has_q2: bool,
    q2_rect_in: vec4<f32>,
    q2_rx_in: vec4<f32>,
    q2_ry_in: vec4<f32>,
    q2_cp_in: vec4<f32>,
    cc_start: u32,
    cc_count: u32,
) -> f32 {
    // 遍历全部实际触及 `pos_in` 的角（图元外盒、内盒及全部活跃 `ClipChain` 节点），按最极端切线选扫描轴。
    var best = vec2<f32>(2.0, 0.0);
    let extra = select(1u, 2u, has_q2);
    let total_shapes = extra + min(cc_count, 8u);
    for (var si = 0u; si < total_shapes; si = si + 1u) {
        var sr: vec4<f32>;
        var srx: vec4<f32>;
        var sry: vec4<f32>;
        var scp: vec4<f32>;
        if si == 0u {
            sr = q_rect_in;
            srx = q_rx_in;
            sry = q_ry_in;
            scp = q_cp_in;
        } else if has_q2 && si == 1u {
            sr = q2_rect_in;
            srx = q2_rx_in;
            sry = q2_ry_in;
            scp = q2_cp_in;
        } else {
            let base = (cc_start + (si - extra)) * 4u;
            sr = clip_chain_nodes[base];
            srx = clip_chain_nodes[base + 1u];
            sry = clip_chain_nodes[base + 2u];
            scp = clip_chain_nodes[base + 3u];
        }
        let h = shape_touching_axis_hint(pos_in, sr, srx, sry, scp);
        if h.x < best.x {
            best = h;
        }
    }
    let transposed = best.y > 0.5;

    var pos = pos_in;
    var clip_rect = clip_in;
    var q_rect = q_rect_in;
    var q_rx = q_rx_in;
    var q_ry = q_ry_in;
    var q_cp = q_cp_in;
    var q2_rect = q2_rect_in;
    var q2_rx = q2_rx_in;
    var q2_ry = q2_ry_in;
    var q2_cp = q2_cp_in;
    if transposed {
        pos = pos.yx;
        clip_rect = clip_rect.yxwz;
        q_rect = q_rect.yxwz;
        let t_rx = q_ry.xwzy;
        let t_ry = q_rx.xwzy;
        q_rx = t_rx;
        q_ry = t_ry;
        q_cp = q_cp.xwzy;
        if has_q2 {
            q2_rect = q2_rect.yxwz;
            let t2_rx = q2_ry.xwzy;
            let t2_ry = q2_rx.xwzy;
            q2_rx = t2_rx;
            q2_ry = t2_ry;
            q2_cp = q2_cp.xwzy;
        }
    }

    var xlo = max(pos.x - 0.5, max(q_rect.x, clip_rect.x));
    var xhi = min(pos.x + 0.5, min(q_rect.z, clip_rect.z));
    var ylo = max(pos.y - 0.5, max(q_rect.y, clip_rect.y));
    var yhi = min(pos.y + 0.5, min(q_rect.w, clip_rect.w));
    if has_q2 {
        xlo = max(xlo, q2_rect.x);
        xhi = min(xhi, q2_rect.z);
        ylo = max(ylo, q2_rect.y);
        yhi = min(yhi, q2_rect.w);
    }
    if xhi <= xlo || yhi <= ylo {
        return 0.0;
    }

    let panel_h = 0.5 * (yhi - ylo);
    let half = 0.5 * panel_h;
    let loop8 = min(8u, u_vp.params.x);
    var total = 0.0;
    for (var k = 0u; k < loop8; k = k + 1u) {
        let p_idx = k >> 2u;
        let gi = k & 3u;
        let mid = ylo + (f32(p_idx) + 0.5) * panel_h;
        let xk = select(SE_GL4_X0, SE_GL4_X1, gi >= 2u);
        let wk = select(SE_GL4_W0, SE_GL4_W1, gi >= 2u);
        let sgn = select(-1.0, 1.0, (gi & 1u) != 0u);
        let w = clip_chain_scanline_width(
            mid + sgn * half * xk,
            xlo,
            xhi,
            transposed,
            q_rect,
            q_rx,
            q_ry,
            q_cp,
            has_q2,
            q2_rect,
            q2_rx,
            q2_ry,
            q2_cp,
            cc_start,
            cc_count,
        );
        total = total + half * wk * w;
    }
    return clamp(total, 0.0, 1.0);
}

// 统一解析覆盖率入口：`shape(rect, rx, ry, cp) ∩ clip_rect ∩ ClipChain(cc_start..+cc_count)`。
// - 无活跃裁剪链或像素未触及任何裁剪角时直通零开销闭式快路径；
// - 仅单个裁剪角触及且自身无角触及时直通单角闭式快路径；
// - 仅在像素同时触及多条曲边时执行 2-panel GL4 精确集合求交，彻底杜绝双倍变暗接缝。
fn shape_coverage_with_clip_chain(
    pos: vec2<f32>,
    rect: vec4<f32>,
    clip_rect: vec4<f32>,
    rx: vec4<f32>,
    ry: vec4<f32>,
    cp: vec4<f32>,
    cc_start: u32,
    cc_count: u32,
) -> f32 {
    if rect.z <= rect.x || rect.w <= rect.y {
        return 0.0;
    }
    if cc_count == 0u {
        return shape_coverage_clipped_se(pos, rect, clip_rect, rx, ry, cp);
    }
    let count = min(cc_count, 8u);
    var hits = 0u;
    var hit_idx = 0u;
    for (var i = 0u; i < count; i = i + 1u) {
        let base = (cc_start + i) * 4u;
        let cr = clip_chain_nodes[base];
        let crx = clip_chain_nodes[base + 1u];
        let cry = clip_chain_nodes[base + 2u];
        let ccp = clip_chain_nodes[base + 3u];
        if pixel_touches_shape_corner(pos, cr, crx, cry, ccp) {
            hits = hits + 1u;
            hit_idx = i;
        }
    }
    if hits == 0u {
        return shape_coverage_clipped_se(pos, rect, clip_rect, rx, ry, cp);
    }
    if hits == 1u && !pixel_touches_shape_corner(pos, rect, rx, ry, cp) {
        let base = (cc_start + hit_idx) * 4u;
        let eff_clip = vec4<f32>(
            max(rect.x, clip_rect.x),
            max(rect.y, clip_rect.y),
            min(rect.z, clip_rect.z),
            min(rect.w, clip_rect.w),
        );
        return shape_coverage_clipped_se(
            pos,
            clip_chain_nodes[base],
            eff_clip,
            clip_chain_nodes[base + 1u],
            clip_chain_nodes[base + 2u],
            clip_chain_nodes[base + 3u],
        );
    }
    return clip_chain_intersect_area_gl8(
        pos,
        clip_rect,
        rect,
        rx,
        ry,
        cp,
        false,
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        cc_start,
        count,
    );
}

// 实线边框内盒与外盒及 `ClipChain` 的精确交集覆盖率（数学上恒满足 `cov_inner <= cov_outer`）。
fn inner_coverage_with_clip_chain(
    pos: vec2<f32>,
    outer_rect: vec4<f32>,
    inner_rect: vec4<f32>,
    clip_rect: vec4<f32>,
    outer_rx: vec4<f32>,
    outer_ry: vec4<f32>,
    inner_rx: vec4<f32>,
    inner_ry: vec4<f32>,
    cp: vec4<f32>,
    cc_start: u32,
    cc_count: u32,
) -> f32 {
    if inner_rect.z <= inner_rect.x || inner_rect.w <= inner_rect.y {
        return 0.0;
    }
    let inner_clip = vec4<f32>(
        max(clip_rect.x, inner_rect.x),
        max(clip_rect.y, inner_rect.y),
        min(clip_rect.z, inner_rect.z),
        min(clip_rect.w, inner_rect.w),
    );
    var hits = 0u;
    let count = min(cc_count, 8u);
    for (var i = 0u; i < count; i = i + 1u) {
        let base = (cc_start + i) * 4u;
        if pixel_touches_shape_corner(
            pos,
            clip_chain_nodes[base],
            clip_chain_nodes[base + 1u],
            clip_chain_nodes[base + 2u],
            clip_chain_nodes[base + 3u],
        ) {
            hits = hits + 1u;
        }
    }
    if hits == 0u {
        let cov_outer_in_inner = shape_coverage_clipped_se(pos, outer_rect, inner_clip, outer_rx, outer_ry, cp);
        let cov_inner_only = shape_coverage_clipped_se(pos, inner_rect, clip_rect, inner_rx, inner_ry, cp);
        return min(cov_inner_only, cov_outer_in_inner);
    }
    return clip_chain_intersect_area_gl8(
        pos,
        clip_rect,
        outer_rect,
        outer_rx,
        outer_ry,
        cp,
        true,
        inner_rect,
        inner_rx,
        inner_ry,
        cp,
        cc_start,
        count,
    );
}

// 纯裁剪链覆盖率（供精灵/LCD 文本/Slug 文本/仿射矩形/阴影共用；`cc_count == 0` 零开销退化为 `box_pixel_coverage`）。
fn clip_chain_only_coverage(
    pos: vec2<f32>,
    clip_rect: vec4<f32>,
    cc_start: u32,
    cc_count: u32,
) -> f32 {
    if cc_count == 0u {
        return box_pixel_coverage(pos, clip_rect);
    }
    return shape_coverage_with_clip_chain(
        pos,
        clip_rect,
        clip_rect,
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        cc_start,
        cc_count,
    );
}

// 当前渲染目标是否为 `LinearExtendedFP16`（`Rgba16Float`）线性工作空间。
fn target_is_linear_fp16() -> bool {
    return (u_vp.params.w & 1u) != 0u;
}

// 精确 IEC 61966-2-1 扩展 sRGB -> 线性传递函数（对称保号，完整保留 Display P3 负值与 HDR > 1.0）。
fn srgb_to_linear_channel(x: f32) -> f32 {
    let ax = abs(x);
    let lin = select(pow((ax + 0.055) / 1.055, 2.4), ax / 12.92, ax <= 0.04045);
    return select(lin, -lin, x < 0.0);
}

fn srgb_to_linear_vec3(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_channel(v.r),
        srgb_to_linear_channel(v.g),
        srgb_to_linear_channel(v.b),
    );
}

// 将 sRGB 编码预乘像素转为线性工作空间预乘像素（仅用于 `Rgba16Float` 目标消费 8-bit sRGB 源）。
fn premul_srgb_to_linear(pm: vec4<f32>) -> vec4<f32> {
    if pm.a <= 1e-6 {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let straight = pm.rgb / pm.a;
    return vec4<f32>(srgb_to_linear_vec3(straight) * pm.a, pm.a);
}

// 精确 IEC 61966-2-1 线性 -> sRGB 传递函数（输入已夹紧至 [0, 1]）。
fn linear_to_srgb_channel(x: f32) -> f32 {
    let c = clamp(x, 0.0, 1.0);
    if c <= 0.0031308 {
        return c * 12.92;
    }
    return 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

fn linear_to_srgb_vec3(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linear_to_srgb_channel(v.r),
        linear_to_srgb_channel(v.g),
        linear_to_srgb_channel(v.b),
    );
}

// 时域稳定场景空间 IGN -> 精确对称零均值 TPDF（三角分布）8-bit 抖动，严格落于 [-0.5/255, +0.5/255]。
//
// 对单个 IGN 均匀样本 `u ∈ [0, 1)` 做精确逆 CDF 三角重映射，避免平移 IGN 相位线性相关导致的双峰退化；
// 仅依赖场景空间整数像素坐标 `floor(scene_px)`（无帧序种子），保证静态帧零闪烁且全帧/局部提交 0-LSB 一致。
fn tpdf_dither_8bit(scene_px: vec2<f32>) -> f32 {
    let p = floor(scene_px);
    let u = fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
    let tri = select(
        1.0 - sqrt(max(2.0 * (1.0 - u), 0.0)),
        sqrt(max(2.0 * u, 0.0)) - 1.0,
        u < 0.5,
    );
    return tri * (0.5 / 255.0);
}

// 仅对 8-bit UNORM 目标上平滑渐变内部非端点通道施加 ±0.5 LSB 时域稳定 TPDF 抖动：
// - 自动跳过 `LinearExtendedFP16`（`Rgba16Float`）目标，防止向线性暗部注入放大后的 sRGB 噪点；
// - 显式排除抗锯齿细边（`cov < 0.999`）、纯透明像素与文本管线；
// - 保护 0 与 `a` 端点不被扰动，同时严格保持预乘不变量 `0 <= rgb <= a`。
fn apply_gradient_tpdf_dither(pm: vec4<f32>, scene_px: vec2<f32>, cov: f32) -> vec4<f32> {
    if target_is_linear_fp16() || cov < 0.999 || pm.a <= 1e-4 {
        return pm;
    }
    let d = tpdf_dither_8bit(scene_px);
    let eps = 1e-4;
    let hi = pm.a - eps;
    let r = select(pm.r, clamp(pm.r + d, 0.0, pm.a), pm.r > eps && pm.r < hi);
    let g = select(pm.g, clamp(pm.g + d, 0.0, pm.a), pm.g > eps && pm.g < hi);
    let b = select(pm.b, clamp(pm.b + d, 0.0, pm.a), pm.b > eps && pm.b < hi);
    return vec4<f32>(r, g, b, pm.a);
}
