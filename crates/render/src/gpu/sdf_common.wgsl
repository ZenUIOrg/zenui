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
};

@group(0) @binding(0)
var<uniform> u_vp: ViewportUniform;

@group(0) @binding(1)
var t_clip_mask: texture_2d<f32>;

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
    return vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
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
