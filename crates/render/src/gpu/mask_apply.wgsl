struct ApplyMaskUniform {
    header: SlotHeader,
    mask_rect: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_apply: ApplyMaskUniform;

@group(1) @binding(0)
var content_tex: texture_2d<f32>;

@group(1) @binding(1)
var mask_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_apply.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dst_xy = vec2<i32>(floor(frag_pos.xy));
    let c_off = vec2<i32>(round(u_apply.header.params.xy));
    let m_off = vec2<i32>(round(u_apply.header.params.zw));
    let c = load_texel(content_tex, dst_xy + c_off, u_apply.header.src_rect, 0.0);
    // `mask_tex` 为 `R8Unorm` 累积结果，单通道覆盖率存于 `.r`。
    let m = clamp(load_texel(mask_tex, dst_xy + m_off, u_apply.mask_rect, 0.0).r, 0.0, 1.0);
    return c * m;
}
