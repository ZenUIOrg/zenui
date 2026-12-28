// ============================================================================
// Pipeline 7: 纯 SDF 隔离不透明度组离屏图层贴回管线
// ============================================================================

@group(1) @binding(0)
var t_layer: texture_2d<f32>;

@group(1) @binding(1)
var s_layer: sampler;

struct LayerBlitVsIn {
    @builtin(vertex_index) vi: u32,
    // 目标物理像素盒 [x0, y0, x1, y1]
    @location(0) dst_rect: vec4<f32>,
    // 离屏图层归一化 UV [u0, v0, u1, v1]
    @location(1) uv_rect: vec4<f32>,
    // 物理像素裁剪盒 [x0, y0, x1, y1]
    @location(2) clip_rect: vec4<f32>,
    // [opacity, 0, 0, 0]
    @location(3) params: vec4<f32>,
};

struct LayerBlitVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) clip_rect: vec4<f32>,
    @location(2) opacity: f32,
};

@vertex
fn vs_layer_blit(in: LayerBlitVsIn) -> LayerBlitVsOut {
    let u = f32(in.vi & 1u);
    let v = f32((in.vi >> 1u) & 1u);
    let px = vec2<f32>(
        mix(in.dst_rect.x, in.dst_rect.z, u),
        mix(in.dst_rect.y, in.dst_rect.w, v),
    );
    var out: LayerBlitVsOut;
    out.position = px_to_ndc(px);
    out.uv = mix(in.uv_rect.xy, in.uv_rect.zw, vec2<f32>(u, v));
    out.clip_rect = in.clip_rect;
    out.opacity = in.params.x;
    return out;
}

@fragment
fn fs_layer_blit(in: LayerBlitVsOut) -> @location(0) vec4<f32> {
    let src = textureSample(t_layer, s_layer, in.uv);
    let factor = in.opacity
        * box_pixel_coverage(in.position.xy, in.clip_rect)
        * active_clip_mask_coverage(in.position.xy);
    let out_pm = src * factor;
    if out_pm.a <= 0.0 {
        discard;
    }
    return out_pm;
}
