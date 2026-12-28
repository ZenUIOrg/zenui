struct DropShadowUniform {
    header: SlotHeader,
    blurred_rect: vec4<f32>,
    blurred_offset_shift: vec4<f32>,
    shadow_color: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_shadow: DropShadowUniform;

@group(0) @binding(1)
var lin_sampler: sampler;

@group(1) @binding(0)
var orig_tex: texture_2d<f32>;

@group(1) @binding(1)
var blurred_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_shadow.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dst_xy = vec2<i32>(floor(frag_pos.xy));
    let orig_off = vec2<i32>(round(u_shadow.header.params.xy));
    let edge_mode = u_shadow.header.params.z;
    let orig = load_texel(orig_tex, dst_xy + orig_off, u_shadow.header.src_rect, edge_mode);

    let blur_pos = frag_pos.xy + u_shadow.blurred_offset_shift.xy - u_shadow.blurred_offset_shift.zw;
    let blurred = sample_bilinear(blurred_tex, lin_sampler, blur_pos, u_shadow.blurred_rect, edge_mode);
    let sa = clamp(blurred.a * u_shadow.shadow_color.a, 0.0, 1.0);
    let shadow = vec4<f32>(u_shadow.shadow_color.rgb * sa, sa);
    return orig + shadow * (1.0 - orig.a);
}
