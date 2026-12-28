struct BlurUniform {
    header: SlotHeader,
    // `[dir_x, dir_y, w0, edge_mode]`
    dir_w0_edge: vec4<f32>,
    // `[pair_count, 0, 0, 0]`
    pair_count_pad: vec4<u32>,
    // 最多 24 个线性配对偏移（覆盖离散半径 <= 48）
    offsets: array<vec4<f32>, 6>,
    // 对应 24 个配对权重（满足 w0 + 2 * sum(weights) == 1）
    weights: array<vec4<f32>, 6>,
};

@group(0) @binding(0)
var<uniform> u_blur: BlurUniform;

@group(0) @binding(1)
var lin_sampler: sampler;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_blur.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let base_pos = frag_pos.xy + u_blur.header.params.xy;
    let dir = u_blur.dir_w0_edge.xy;
    let w0 = u_blur.dir_w0_edge.z;
    let edge_mode = u_blur.dir_w0_edge.w;
    let pair_count = min(u_blur.pair_count_pad.x, 24u);

    // 对称线性配对硬件双线性高斯核（CPU 侧以 f64 预计算）：采样次数近减半，边界由槽位安全夹紧与脚印遮罩保证零串槽。
    var acc = load_texel(src_tex, vec2<i32>(floor(base_pos)), u_blur.header.src_rect, edge_mode) * w0;
    for (var j: u32 = 0u; j < pair_count; j = j + 1u) {
        let vec_idx = j >> 2u;
        let lane = j & 3u;
        let off = u_blur.offsets[vec_idx][lane];
        let w = u_blur.weights[vec_idx][lane];
        let delta = dir * off;
        let cp = sample_bilinear(src_tex, lin_sampler, base_pos + delta, u_blur.header.src_rect, edge_mode);
        let cm = sample_bilinear(src_tex, lin_sampler, base_pos - delta, u_blur.header.src_rect, edge_mode);
        acc = acc + (cp + cm) * w;
    }
    return acc;
}
