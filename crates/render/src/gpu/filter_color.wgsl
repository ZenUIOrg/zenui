struct ColorOp {
    row0: vec4<f32>,
    row1: vec4<f32>,
    row2: vec4<f32>,
    alpha_pad: vec4<f32>,
};

struct ColorChainUniform {
    header: SlotHeader,
    op_count: vec4<u32>,
    ops: array<ColorOp, 16>,
};

@group(0) @binding(0)
var<uniform> u_color: ColorChainUniform;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_color.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dst_xy = vec2<i32>(floor(frag_pos.xy));
    let off = vec2<i32>(round(u_color.header.params.xy));
    let p = load_texel(src_tex, dst_xy + off, u_color.header.src_rect, 0.0);
    if p.a <= 1e-6 {
        return vec4<f32>(0.0);
    }
    var rgb = clamp(p.rgb / p.a, vec3<f32>(0.0), vec3<f32>(1.0));
    var alpha = clamp(p.a, 0.0, 1.0);
    let count = min(u_color.op_count.x, 16u);
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let op = u_color.ops[i];
        let nr = dot(op.row0.xyz, rgb) + op.row0.w;
        let ng = dot(op.row1.xyz, rgb) + op.row1.w;
        let nb = dot(op.row2.xyz, rgb) + op.row2.w;
        rgb = clamp(vec3<f32>(nr, ng, nb), vec3<f32>(0.0), vec3<f32>(1.0));
        alpha = clamp(alpha * op.alpha_pad.x, 0.0, 1.0);
    }
    return vec4<f32>(rgb * alpha, alpha);
}
