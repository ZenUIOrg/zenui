// ============================================================================
// Pipeline 11: 公有领域 Slug GPU 二次贝塞尔直接矢量文本管线
//
// 依据 Eric Lengyel 于 2026-03-17 经 USPTO Form SB/43 奉献至公有领域的美国专利 US10373352
// 水平/垂直分带二次贝塞尔解析绕数覆盖率算法洁净室实现（零采样器、零 arrayLength()、全三后端 AOT）：
// - `@group(0)` 与全部 Tier-0/Tier-1 共享 96 B `ViewportUniform` + `t_clip_mask`，可在同一有序 `RenderPass` 内联绘制；
// - `@group(1) @binding(0)` 为只读曲线存储缓冲（每条二次贝塞尔占 2 个 `vec4<f32>`：`[p0.xy, p1.xy]` 与 `[p2.xy, 0, 0]`）；
// - `@group(1) @binding(1)` 为只读分带索引存储缓冲（前 `band_count` 个 `vec4<u32>` 存 `[h_off, h_cnt, v_off, v_cnt]`，
//   其后按每 `vec4<u32>` 打包 4 条按 `max_x` / `max_y` 降序排列的曲线索引，支持早期跳出）。
// ============================================================================

@group(1) @binding(0)
var<storage, read> slug_curves: array<vec4<f32>>;

@group(1) @binding(1)
var<storage, read> slug_bands: array<vec4<u32>>;

struct SlugVsIn {
    @builtin(vertex_index) vi: u32,
    // [origin_x, origin_y, axis_x.x, axis_x.y]（已含 1px 抗锯齿外扩的物理像素四边形）
    @location(0) origin_axis_x: vec4<f32>,
    // [axis_y.x, axis_y.y, 0.0, 0.0]（物理像素）
    @location(1) axis_y_pad: vec4<f32>,
    // [em_x0, em_y0, em_x1, em_y1]（外扩四边形对应的字形 em 坐标范围）
    @location(2) em_bounds: vec4<f32>,
    // 物理像素裁剪盒 [cx0, cy0, cx1, cy1]
    @location(3) clip_rect: vec4<f32>,
    // 非预乘前景色 RGBA（支持常规 sRGB 与 FP16 扩展线性色域）
    @location(4) color: vec4<f32>,
    // [band_scale_x, band_scale_y, band_bias_x, band_bias_y]（将 em 坐标映射到 [0, band_count)）
    @location(5) band_xform: vec4<f32>,
    // [band_table_base, band_count, clip_chain_start, clip_chain_count]
    @location(6) band_meta: vec4<u32>,
};

struct SlugVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) em_pos: vec2<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) color: vec4<f32>,
    @interpolate(flat)
    @location(3) band_xform: vec4<f32>,
    @interpolate(flat)
    @location(4) band_meta: vec4<u32>,
};

@vertex
fn vs_slug_text(in: SlugVsIn) -> SlugVsOut {
    let u = f32(in.vi & 1u);
    let v = f32((in.vi >> 1u) & 1u);
    let origin = in.origin_axis_x.xy;
    let axis_x = in.origin_axis_x.zw;
    let axis_y = in.axis_y_pad.xy;
    let px = origin + u * axis_x + v * axis_y;

    var out: SlugVsOut;
    out.position = px_to_ndc(px);
    out.em_pos = mix(in.em_bounds.xy, in.em_bounds.zw, vec2<f32>(u, v));
    out.clip_rect = in.clip_rect;
    out.color = in.color;
    out.band_xform = in.band_xform;
    out.band_meta = in.band_meta;
    return out;
}

// 8 态二次贝塞尔射线求根资格查表（位掩码 0x2E74）：
// 使用严格半开 `y < 0.0` 判定消除 `-0.0` 与共享端点重复计数；
// 返回值低 8 位（bit 0）置位表示存在向下穿过根 `t1`（贡献 -），高 8 位（bit 8）置位表示存在向上穿过根 `t2`（贡献 +）。
fn slug_root_code(y1: f32, y2: f32, y3: f32) -> u32 {
    let b0 = select(0u, 1u, y1 < 0.0);
    let b1 = select(0u, 2u, y2 < 0.0);
    let b2 = select(0u, 4u, y3 < 0.0);
    let shift = b0 | b1 | b2;
    return (0x2E74u >> shift) & 0x0101u;
}

// 校验二次曲线在当前射线方向上是否存在真实穿过交点：
// - 单根情形（`code != 0x0101u`）两端点异号，数学上必有实根；
// - 双根候选（`code == 0x0101u`，两端同号、中控点越线）仅在 `disc > 0` 时真正穿过射线，
//   无实根或仅相切时跳过计算，防止向 `xwgt`/`ywgt` 注入虚假权重污染真实边缘覆盖率。
fn slug_has_real_roots(p0: vec2<f32>, p1: vec2<f32>, p2: vec2<f32>, code: u32) -> bool {
    if code != 0x0101u {
        return true;
    }
    let a_y = p0.y - 2.0 * p1.y + p2.y;
    let b_y = p0.y - p1.y;
    return (b_y * b_y - a_y * p0.y) > 0.0;
}

// 解水平射线 `y(t) = a*t^2 - 2*b*t + c = 0`，返回两个根处的 x 坐标 `(x1, x2)`（已转换到像素宽度单位前）。
// 使用尺度无关的相对线性退化门限（`|a.y| <= 1e-4 * |b.y|` 或 `|a.y| < 1e-12`）与 Citardauq 数值稳定求根，
// 避免极浅二次曲线误入线性分支或遭遇 `b - sqrt(b^2 - ac)` 有效位抵消。
fn slug_solve_horiz_poly(p0: vec2<f32>, p1: vec2<f32>, p2: vec2<f32>) -> vec2<f32> {
    let a = p0 - 2.0 * p1 + p2;
    let b = p0 - p1;
    let c = p0;
    let disc = max(b.y * b.y - a.y * c.y, 0.0);
    let d = sqrt(disc);
    var t1: f32;
    var t2: f32;
    if abs(a.y) <= 1e-4 * abs(b.y) || abs(a.y) < 1e-12 {
        let denom = select(2.0 * b.y, 1.0, abs(b.y) < 1e-12);
        let t_lin = c.y / denom;
        t1 = t_lin;
        t2 = t_lin;
    } else if b.y >= 0.0 {
        let q = b.y + d;
        t2 = q / a.y;
        t1 = select(c.y / q, 0.0, abs(q) < 1e-12);
    } else {
        let q = b.y - d;
        t1 = q / a.y;
        t2 = select(c.y / q, 0.0, abs(q) < 1e-12);
    }
    let x1 = (a.x * t1 - 2.0 * b.x) * t1 + c.x;
    let x2 = (a.x * t2 - 2.0 * b.x) * t2 + c.x;
    return vec2<f32>(x1, x2);
}

// 从打包的 `slug_bands` 存储缓冲按 4-lane 索引读出曲线槽号。
fn slug_read_curve_idx(entry_idx: u32) -> u32 {
    let word = slug_bands[entry_idx >> 2u];
    let lane = entry_idx & 3u;
    if lane == 0u {
        return word.x;
    }
    if lane == 1u {
        return word.y;
    }
    if lane == 2u {
        return word.z;
    }
    return word.w;
}

@fragment
fn fs_slug_text(in: SlugVsOut) -> @location(0) vec4<f32> {
    // 导数必须在一致控制流内计算，避免提前 discard 破坏 2×2 quad 导数。
    let em_dx = dpdx(in.em_pos);
    let em_dy = dpdy(in.em_pos);
    let span_x = max(length(vec2<f32>(em_dx.x, em_dy.x)), 1e-6);
    let span_y = max(length(vec2<f32>(em_dx.y, em_dy.y)), 1e-6);
    let pixels_per_em = vec2<f32>(1.0 / span_x, 1.0 / span_y);

    let clip_cov = clip_chain_only_coverage(
        in.position.xy,
        in.clip_rect,
        in.band_meta.z,
        in.band_meta.w,
    ) * active_clip_mask_coverage(in.position.xy);
    if clip_cov <= 0.0 || in.band_meta.y == 0u {
        discard;
    }

    let band_table_base = in.band_meta.x;
    let band_count = in.band_meta.y;
    let max_band = band_count - 1u;

    let hb_f = floor(in.em_pos.y * in.band_xform.y + in.band_xform.w);
    let vb_f = floor(in.em_pos.x * in.band_xform.x + in.band_xform.z);
    let hb = min(u32(max(hb_f, 0.0)), max_band);
    let vb = min(u32(max(vb_f, 0.0)), max_band);

    let h_header = slug_bands[band_table_base + hb];
    let v_header = slug_bands[band_table_base + vb];

    // 1. 水平 +x 射线绕数积分（曲线已按 max_x 降序排列，遇到完全位于像素左侧的曲线即刻早退）。
    var xcov = 0.0;
    var xwgt = 0.0;
    let h_off = h_header.x;
    let h_cnt = h_header.y;
    for (var i = 0u; i < h_cnt; i = i + 1u) {
        let cidx = slug_read_curve_idx(h_off + i);
        let c01 = slug_curves[cidx * 2u];
        let c2 = slug_curves[cidx * 2u + 1u];
        let p0 = c01.xy - in.em_pos;
        let p1 = c01.zw - in.em_pos;
        let p2 = c2.xy - in.em_pos;
        if max(p0.x, max(p1.x, p2.x)) * pixels_per_em.x < -0.5 {
            break;
        }
        let code = slug_root_code(p0.y, p1.y, p2.y);
        if code != 0u && slug_has_real_roots(p0, p1, p2, code) {
            let r = slug_solve_horiz_poly(p0, p1, p2) * pixels_per_em.x;
            if (code & 1u) != 0u {
                xcov = xcov - clamp(r.x + 0.5, 0.0, 1.0);
                xwgt = max(xwgt, clamp(1.0 - abs(r.x) * 2.0, 0.0, 1.0));
            }
            if code > 0x00ffu {
                xcov = xcov + clamp(r.y + 0.5, 0.0, 1.0);
                xwgt = max(xwgt, clamp(1.0 - abs(r.y) * 2.0, 0.0, 1.0));
            }
        }
    }

    // 2. 垂直 +y 射线绕数积分（交换 xy 分量复用同一求根器，符号取反以与水平方向保持同号绕数）。
    var ycov = 0.0;
    var ywgt = 0.0;
    let v_off = v_header.z;
    let v_cnt = v_header.w;
    for (var j = 0u; j < v_cnt; j = j + 1u) {
        let cidx = slug_read_curve_idx(v_off + j);
        let c01 = slug_curves[cidx * 2u];
        let c2 = slug_curves[cidx * 2u + 1u];
        let q0 = (c01.xy - in.em_pos).yx;
        let q1 = (c01.zw - in.em_pos).yx;
        let q2 = (c2.xy - in.em_pos).yx;
        if max(q0.x, max(q1.x, q2.x)) * pixels_per_em.y < -0.5 {
            break;
        }
        let code = slug_root_code(q0.y, q1.y, q2.y);
        if code != 0u && slug_has_real_roots(q0, q1, q2, code) {
            let r = slug_solve_horiz_poly(q0, q1, q2) * pixels_per_em.y;
            if (code & 1u) != 0u {
                ycov = ycov + clamp(r.x + 0.5, 0.0, 1.0);
                ywgt = max(ywgt, clamp(1.0 - abs(r.x) * 2.0, 0.0, 1.0));
            }
            if code > 0x00ffu {
                ycov = ycov - clamp(r.y + 0.5, 0.0, 1.0);
                ywgt = max(ywgt, clamp(1.0 - abs(r.y) * 2.0, 0.0, 1.0));
            }
        }
    }

    let cov_weighted = abs(xcov * xwgt + ycov * ywgt) / max(xwgt + ywgt, 1.0 / 65536.0);
    let cov = clamp(max(cov_weighted, min(abs(xcov), abs(ycov))), 0.0, 1.0);
    let alpha = clamp(in.color.a, 0.0, 1.0) * cov * clip_cov;
    if alpha <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb * alpha, alpha);
}
