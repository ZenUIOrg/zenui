struct ScaleUniform {
    header: SlotHeader,
    scale_edge_mode: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_scale: ScaleUniform;

@group(0) @binding(1)
var lin_sampler: sampler;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_scale.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let local_dst = frag_pos.xy - u_scale.header.dst_rect.xy;
    let src_pos = u_scale.header.src_rect.xy + local_dst * u_scale.scale_edge_mode.xy;
    let edge_mode = u_scale.scale_edge_mode.z;
    if u_scale.scale_edge_mode.w > 0.5 {
        let a = sample_bilinear(src_tex, lin_sampler, src_pos + vec2<f32>(-0.5, -0.5), u_scale.header.src_rect, edge_mode);
        let b = sample_bilinear(src_tex, lin_sampler, src_pos + vec2<f32>(0.5, -0.5), u_scale.header.src_rect, edge_mode);
        let c = sample_bilinear(src_tex, lin_sampler, src_pos + vec2<f32>(-0.5, 0.5), u_scale.header.src_rect, edge_mode);
        let d = sample_bilinear(src_tex, lin_sampler, src_pos + vec2<f32>(0.5, 0.5), u_scale.header.src_rect, edge_mode);
        return (a + b + c + d) * 0.25;
    }
    return sample_bilinear(src_tex, lin_sampler, src_pos, u_scale.header.src_rect, edge_mode);
}
