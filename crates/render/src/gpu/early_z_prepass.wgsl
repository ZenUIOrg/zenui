// 根级纯深度整数内切核 Early-Z 预通着色器（零片元着色器、零 `discard`，保全硬件 Hi-Z）。
//
// 每个实例承载单个经整数向内取整 `[ceil(x0), ceil(y0), floor(x1), floor(y1)]` 的 100% 不透明矩形核
// 与单调零碰撞深度 `z(k) = (65535 - k) / 65535.0`；顶点直接输出像素对齐 NDC 与 `depth_z`。

struct EarlyZViewport {
    // [2.0 / target_w, 2.0 / target_h, target_w, target_h]
    scale_size: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_ez_vp: EarlyZViewport;

struct EarlyZVsIn {
    @builtin(vertex_index) vi: u32,
    // 严格向内取整整数物理像素核 [x0, y0, x1, y1]
    @location(0) rect: vec4<f32>,
    // [z(k) = (65535 - k) / 65535.0, 0.0, 0.0, 0.0]
    @location(1) depth_pad: vec4<f32>,
};

@vertex
fn vs_early_z(in: EarlyZVsIn) -> @builtin(position) vec4<f32> {
    if in.rect.z <= in.rect.x || in.rect.w <= in.rect.y {
        return vec4<f32>(-2.0, -2.0, 1.0, 1.0);
    }
    let u = f32(in.vi & 1u);
    let v = f32((in.vi >> 1u) & 1u);
    let px = vec2<f32>(mix(in.rect.x, in.rect.z, u), mix(in.rect.y, in.rect.w, v));
    let ndc_x = px.x * u_ez_vp.scale_size.x - 1.0;
    let ndc_y = 1.0 - px.y * u_ez_vp.scale_size.y;
    return vec4<f32>(ndc_x, ndc_y, in.depth_pad.x, 1.0);
}
