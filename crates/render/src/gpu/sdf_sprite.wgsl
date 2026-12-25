// ============================================================================
// Pipeline 5: 实例化 R8Unorm 单色字形与仿射旋转图标精灵管线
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
    // [axis_y.x, axis_y.y, use_linear (> 0.5 启用双线性，否则最近邻), 0.0]
    @location(1) axis_y_flags: vec4<f32>,
    // [u0, v0, u1, v1]（1024x1024 图集归一化 UV）
    @location(2) uv_rect: vec4<f32>,
    // 物理像素裁剪盒 [x0, y0, x1, y1]
    @location(3) clip_rect: vec4<f32>,
    // 直通 RGBA 颜色 [0..1]
    @location(4) color: vec4<f32>,
};

struct SpriteVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) use_linear: f32,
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
    out.use_linear = in.axis_y_flags.z;
    return out;
}

@fragment
fn fs_sprite(in: SpriteVsOut) -> @location(0) vec4<f32> {
    // 两条采样均位于一致控制流内，满足 WGSL 隐式导数一致性校验。
    let cov_nearest = textureSample(t_atlas, s_nearest, in.uv).r;
    let cov_linear = textureSample(t_atlas, s_linear, in.uv).r;
    let cov = select(cov_nearest, cov_linear, in.use_linear > 0.5);
    let clip_cov = box_pixel_coverage(in.position.xy, in.clip_rect);
    let a = in.color.a * cov * clip_cov;
    if a <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb * a, a);
}
