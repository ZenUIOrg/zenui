struct AffineSampleUniform {
    header: SlotHeader,
    mat_ab_cd: vec4<f32>,
    trans_edge: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_aff: AffineSampleUniform;

@group(0) @binding(1)
var lin_sampler: sampler;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_aff.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let local_dst = frag_pos.xy - u_aff.header.dst_rect.xy;
    let src_pos = vec2<f32>(
        u_aff.mat_ab_cd.x * local_dst.x + u_aff.mat_ab_cd.z * local_dst.y + u_aff.trans_edge.x,
        u_aff.mat_ab_cd.y * local_dst.x + u_aff.mat_ab_cd.w * local_dst.y + u_aff.trans_edge.y,
    );
    return sample_bilinear(src_tex, lin_sampler, src_pos, u_aff.header.src_rect, u_aff.trans_edge.z);
}
