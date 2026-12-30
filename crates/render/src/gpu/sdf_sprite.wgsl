// ============================================================================
// Pipeline 5: 多页实例化字形/图标/彩色字形精灵管线（R8Unorm 掩码 + Rgba8Unorm 预乘彩色）
// ============================================================================

@group(1) @binding(0)
var t_atlas: texture_2d<f32>;

@group(1) @binding(1)
var s_nearest: sampler;

@group(1) @binding(2)
var s_linear: sampler;

struct SpriteVsIn {
    @builtin(vertex_index) vi: u32,
    // [origin_x, origin_y, axis_x.x, axis_x.y]（物理像素）
    @location(0) origin_axis_x: vec4<f32>,
    // [axis_y.x, axis_y.y, use_linear (> 0.5 双线性), sprite_mode (0.0 = R8 掩码着色, 1.0 = RGBA 预乘彩色)]
    @location(1) axis_y_flags: vec4<f32>,
    // [u0, v0, u1, v1]（1024x1024 图集归一化 UV）
    @location(2) uv_rect: vec4<f32>,
    // 物理像素裁剪盒 [x0, y0, x1, y1]
    @location(3) clip_rect: vec4<f32>,
    // R8 模式：直通 RGBA 着色；RGBA 模式：color.a 为不透明度调制因子
    @location(4) color: vec4<f32>,
    // [clip_chain_start, clip_chain_count, 0, 0]
    @location(5) clip_chain: vec4<u32>,
};

struct SpriteVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) flags: vec2<f32>,
    @interpolate(flat)
    @location(4) clip_chain: vec4<u32>,
};

@vertex
fn vs_sprite(in: SpriteVsIn) -> SpriteVsOut {
    let u = f32(in.vi & 1u);
    let v = f32((in.vi >> 1u) & 1u);
    let origin = in.origin_axis_x.xy;
    let axis_x = in.origin_axis_x.zw;
    let axis_y = in.axis_y_flags.xy;
    let px = origin + u * axis_x + v * axis_y;

    var out: SpriteVsOut;
    out.position = px_to_ndc(px);
    out.uv = mix(in.uv_rect.xy, in.uv_rect.zw, vec2<f32>(u, v));
    out.clip_rect = in.clip_rect;
    out.color = in.color;
    out.flags = in.axis_y_flags.zw;
    out.clip_chain = in.clip_chain;
    return out;
}

@fragment
fn fs_sprite(in: SpriteVsOut) -> @location(0) vec4<f32> {
    // 两条采样均位于一致控制流内，满足 WGSL 隐式导数一致性校验。
    let s_nearest_val = textureSample(t_atlas, s_nearest, in.uv);
    let s_linear_val = textureSample(t_atlas, s_linear, in.uv);
    let texel = select(s_nearest_val, s_linear_val, in.flags.x > 0.5);
    let clip_cov = clip_chain_only_coverage(
        in.position.xy,
        in.clip_rect,
        in.clip_chain.x,
        in.clip_chain.y,
    ) * active_clip_mask_coverage(in.position.xy);
    if in.flags.y >= 0.5 {
        let color_pm = select(texel, premul_srgb_to_linear(texel), target_is_linear_fp16());
        let out_rgba = color_pm * (in.color.a * clip_cov);
        if out_rgba.a <= 0.0 && max(out_rgba.r, max(out_rgba.g, out_rgba.b)) <= 0.0 {
            discard;
        }
        return out_rgba;
    }
    let a = in.color.a * texel.r * clip_cov;
    if a <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb * a, a);
}
