// ============================================================================
// Pipeline 10: 分轨能量守恒双源混合 LCD 亚像素文本管线 + 极性感知 Stem Darkening LUT
// ============================================================================

@group(1) @binding(0)
var t_atlas: texture_2d<f32>;

@group(1) @binding(1)
var s_nearest: sampler;

@group(1) @binding(2)
var s_linear: sampler;

struct LcdVsIn {
    @builtin(vertex_index) vi: u32,
    // [origin_x, origin_y, axis_x.x, axis_x.y]（物理像素）
    @location(0) origin_axis_x: vec4<f32>,
    // [axis_y.x, axis_y.y, use_linear (>0.5), mode_bits]
    // mode_bits: bit 0 = is_bgr, bit 1 = is_linear_fp16, bit 2 = stem_darkening_contrast
    @location(1) axis_y_flags: vec4<f32>,
    // [u0, v0, u1, v1]（1024x1024 物理左->右 LCD 图集归一化 UV）
    @location(2) uv_rect: vec4<f32>,
    // 物理像素裁剪盒 [x0, y0, x1, y1]
    @location(3) clip_rect: vec4<f32>,
    // 非预乘前景色 RGBA（LegacySrgb8 为 sRGB [0..1]；LinearExtendedFP16 为扩展线性色域，支持 P3 负通道与 HDR >1；
    // BGR 屏下严格保持 (R, G, B) 色道顺序不变）
    @location(4) color: vec4<f32>,
    // [clip_chain_start, clip_chain_count, 0, 0]
    @location(5) clip_chain: vec4<u32>,
};

struct LcdVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) flags: vec2<f32>,
    @interpolate(flat)
    @location(4) clip_chain: vec4<u32>,
};

struct LcdFragOut {
    @location(0) @blend_src(0) color0: vec4<f32>,
    @location(0) @blend_src(1) color1: vec4<f32>,
};

fn safe_pow_vec3(base: vec3<f32>, exp_v: vec3<f32>) -> vec3<f32> {
    let p = pow(max(base, vec3<f32>(1e-7)), exp_v);
    return select(p, vec3<f32>(0.0), base <= vec3<f32>(0.0));
}

// 极性感知 Stem Darkening 与对比度覆盖率曲线：
// - 严格保持端点不变式：`cov == 0 -> 0`、`cov == 1 -> 1`，全区间严格单调且落于 [0, 1]^3；
// - LinearExtendedFP16 轨（γ=1.45）：深色前景（f_srgb->0）增强笔画覆盖防线性洗白（Stem Darkening），
//   浅色前景（f_srgb->1）收敛覆盖防暗底白字光晕，中灰（0.5）精确对称 0.5；
// - LegacySrgb8 轨（γ=1.15）：轻度平衡暗底亮字与亮底暗字在 sRGB 帧缓冲混合下的视觉字重差异。
fn lcd_contrast_adjust(cov_rgb: vec3<f32>, f_srgb: vec3<f32>, is_linear_fp16: bool) -> vec3<f32> {
    let c = clamp(cov_rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let f = clamp(f_srgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let inv_c = vec3<f32>(1.0) - c;
    if is_linear_fp16 {
        let gamma_lin = vec3<f32>(1.45);
        let dark_curve = vec3<f32>(1.0) - safe_pow_vec3(inv_c, gamma_lin);
        let light_curve = safe_pow_vec3(c, gamma_lin);
        return clamp(mix(dark_curve, light_curve, f), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let gamma_srgb = vec3<f32>(1.15);
    let dark_curve = safe_pow_vec3(c, gamma_srgb);
    let light_curve = vec3<f32>(1.0) - safe_pow_vec3(inv_c, gamma_srgb);
    return clamp(mix(dark_curve, light_curve, f), vec3<f32>(0.0), vec3<f32>(1.0));
}

@vertex
fn vs_lcd_text(in: LcdVsIn) -> LcdVsOut {
    let u = f32(in.vi & 1u);
    let v = f32((in.vi >> 1u) & 1u);
    let origin = in.origin_axis_x.xy;
    let axis_x = in.origin_axis_x.zw;
    let axis_y = in.axis_y_flags.xy;
    let px = origin + u * axis_x + v * axis_y;

    var out: LcdVsOut;
    out.position = px_to_ndc(px);
    out.uv = mix(in.uv_rect.xy, in.uv_rect.zw, vec2<f32>(u, v));
    out.clip_rect = in.clip_rect;
    out.color = in.color;
    out.flags = in.axis_y_flags.zw;
    out.clip_chain = in.clip_chain;
    return out;
}

@fragment
fn fs_lcd_text(in: LcdVsOut) -> LcdFragOut {
    let s_near = textureSample(t_atlas, s_nearest, in.uv).rgb;
    let s_lin = textureSample(t_atlas, s_linear, in.uv).rgb;
    let raw_cov = select(s_near, s_lin, in.flags.x > 0.5);
    let mode_bits = u32(max(round(in.flags.y), 0.0));
    let is_bgr = (mode_bits & 1u) != 0u;
    let is_linear_fp16 = (mode_bits & 2u) != 0u;
    let contrast_enabled = (mode_bits & 4u) != 0u;

    // 共享 LCD 图集按物理左->右 (left, center, right) 存入 .rgb；
    // BGR 条纹屏仅将空间覆盖率重排为 .bgr 对应至帧缓冲 (R, G, B)，绝不重排前景色。
    let cov_rgb = select(raw_cov, raw_cov.bgr, is_bgr);

    var c_adj = cov_rgb;
    if contrast_enabled {
        let f_clamped = clamp(in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let f_srgb = select(f_clamped, linear_to_srgb_vec3(f_clamped), is_linear_fp16);
        c_adj = lcd_contrast_adjust(cov_rgb, f_srgb, is_linear_fp16);
    }

    let clip_cov = clip_chain_only_coverage(
        in.position.xy,
        in.clip_rect,
        in.clip_chain.x,
        in.clip_chain.y,
    ) * active_clip_mask_coverage(in.position.xy);
    let fg_alpha = clamp(in.color.a, 0.0, 1.0);
    let alpha_rgb = clamp(c_adj * (fg_alpha * clip_cov), vec3<f32>(0.0), vec3<f32>(1.0));
    if max(alpha_rgb.r, max(alpha_rgb.g, alpha_rgb.b)) <= 0.0 {
        discard;
    }

    var out: LcdFragOut;
    out.color0 = vec4<f32>(in.color.rgb * alpha_rgb, 1.0);
    out.color1 = vec4<f32>(alpha_rgb, 1.0);
    return out;
}
