// ============================================================================
// Pipeline 10: 物理空间 (left, center, right) 双源混合 LCD 亚像素文本管线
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
    // [axis_y.x, axis_y.y, use_linear (>0.5), is_bgr (>0.5 => BGR 条纹屏)]
    @location(1) axis_y_flags: vec4<f32>,
    // [u0, v0, u1, v1]（1024x1024 LCD 图集归一化 UV）
    @location(2) uv_rect: vec4<f32>,
    // 物理像素裁剪盒 [x0, y0, x1, y1]
    @location(3) clip_rect: vec4<f32>,
    // 直通前景色 RGBA [0..1]（BGR 屏下严格保持 (R, G, B) 色道顺序不变）
    @location(4) color: vec4<f32>,
};

struct LcdVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) flags: vec2<f32>,
};

struct LcdFragOut {
    @location(0) @blend_src(0) color0: vec4<f32>,
    @location(0) @blend_src(1) color1: vec4<f32>,
};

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
    return out;
}

@fragment
fn fs_lcd_text(in: LcdVsOut) -> LcdFragOut {
    let s_near = textureSample(t_atlas, s_nearest, in.uv).rgb;
    let s_lin = textureSample(t_atlas, s_linear, in.uv).rgb;
    let raw_cov = select(s_near, s_lin, in.flags.x > 0.5);
    // 共享 LCD 图集按物理左->右 (left, center, right) 存入 .rgb；
    // BGR 条纹屏仅将空间覆盖率重排为 .bgr 对应至帧缓冲 (R, G, B)，绝不重排前景色。
    let cov_rgb = select(raw_cov, raw_cov.bgr, in.flags.y > 0.5);
    let clip_cov = box_pixel_coverage(in.position.xy, in.clip_rect)
        * active_clip_mask_coverage(in.position.xy);
    let alpha_rgb = clamp(cov_rgb * (in.color.a * clip_cov), vec3<f32>(0.0), vec3<f32>(1.0));
    if max(alpha_rgb.r, max(alpha_rgb.g, alpha_rgb.b)) <= 0.0 {
        discard;
    }

    var out: LcdFragOut;
    out.color0 = vec4<f32>(in.color.rgb * alpha_rgb, 1.0);
    out.color1 = vec4<f32>(alpha_rgb, 1.0);
    return out;
}
