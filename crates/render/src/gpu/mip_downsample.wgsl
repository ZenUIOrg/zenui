// 全屏三角形 2×2 双线性盒式降采样管线（用于常驻 2D 图像 GPU Mipmap 链生成）。

@group(0) @binding(0)
var t_src: texture_2d<f32>;

@group(0) @binding(1)
var s_linear: sampler;

struct MipVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_mip_down(@builtin(vertex_index) vi: u32) -> MipVsOut {
    let x = f32((vi & 1u) << 1u);
    let y = f32(vi & 2u);
    var out: MipVsOut;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@fragment
fn fs_mip_down(in: MipVsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(t_src, s_linear, in.uv, 0.0);
}
