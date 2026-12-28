// ZenUI 原生 GPU 实例化 SDF 公共几何与闭式覆盖率模块。
//
// 所有颜色输入均为直通 RGBA [0..1]，片段输出预乘 RGBA [0..1]，与 `vello_gpu` 共享同一 sRGB/Unorm
// 目标视图语义及 `PREMULTIPLIED_ALPHA_BLENDING` 管线状态。

struct ViewportUniform {
    // [2.0 / target_w, 2.0 / target_h, target_w, target_h]
    scale_size: vec4<f32>,
    // [cap_steps (=16u), clip_mask_enabled (0u/1u), lut_tex_width_bits, 0]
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

// 轴对齐精确像素盒覆盖率（与 `vello_gpu` `split_rect` 在任意整数与小数 DPI 下解析面积一致）。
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
