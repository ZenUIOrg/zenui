// ZenUI A-Tier GPU-Driven 100,000+ 节点无限画布视锥与尺寸门槛计算剔除着色器。
//
// 关键不变量：
// - 零 `arrayLength()`、零函数内动态数组、零循环（嵌套深度 0）；
// - `GpuCanvasQuad` 144 字节布局与 `sdf_quad.wgsl` 的 `QuadVsIn` 逐字节完全同构，
//   计算通道写出的 `out_quads` 经状态屏障后可直接作为实例化顶点缓冲送入 Tier-0 `vs_quad` 绘制；
// - 颜色解包遵循双轨契约（`is_linear_fp16 == 0u` 直通 sRGB `[0..1]`，`1u` 执行 IEC 61966-2-1 解码）。

struct CanvasCullUniform {
    // [cam_x, cam_y, scale_phys (= zoom * dpr), min_size_phys_px]
    cam_scale_min_px: vec4<f32>,
    // [vp_w, vp_h, 0.0, 0.0]
    viewport_phys: vec4<f32>,
    // [node_count, is_linear_fp16 (0u/1u), 0u, 0u]
    counts_flags: vec4<u32>,
};

struct GpuCanvasNode {
    // [world_x, world_y, world_w, world_h]
    world_rect: vec4<f32>,
    // 逻辑圆角半径（世界坐标单位）
    corner_radius: f32,
    // 小端打包 RGBA8：r | (g << 8) | (b << 16) | (a << 24)
    rgba_packed: u32,
    // 确定性 Z-order 排序秩
    z_rank: u32,
    // bit 0 = enabled（1 启用，0 隐藏）
    flags: u32,
};

struct GpuCanvasQuad {
    bounds: vec4<f32>,
    clip_rect: vec4<f32>,
    radii: vec4<f32>,
    border_widths: vec4<f32>,
    bg_color: vec4<f32>,
    border_or_bg2: vec4<f32>,
    extra: vec4<f32>,
    radii_y: vec4<f32>,
    shape_clip: vec4<u32>,
};

@group(0) @binding(0)
var<uniform> u_cull: CanvasCullUniform;

@group(0) @binding(1)
var<storage, read> in_nodes: array<GpuCanvasNode>;

@group(0) @binding(2)
var<storage, read_write> out_vis: array<u32>;

@group(0) @binding(3)
var<storage, read_write> out_quads: array<GpuCanvasQuad>;

fn canvas_srgb_u8_to_linear(c: u32) -> f32 {
    let s = f32(c) / 255.0;
    if s <= 0.04045 {
        return s / 12.92;
    }
    return pow((s + 0.055) / 1.055, 2.4);
}

fn canvas_unpack_color(rgba_packed: u32, is_linear_fp16: bool) -> vec4<f32> {
    let r = rgba_packed & 255u;
    let g = (rgba_packed >> 8u) & 255u;
    let b = (rgba_packed >> 16u) & 255u;
    let a = (rgba_packed >> 24u) & 255u;
    let af = f32(a) / 255.0;
    if is_linear_fp16 {
        return vec4<f32>(
            canvas_srgb_u8_to_linear(r),
            canvas_srgb_u8_to_linear(g),
            canvas_srgb_u8_to_linear(b),
            af,
        );
    }
    return vec4<f32>(f32(r) / 255.0, f32(g) / 255.0, f32(b) / 255.0, af);
}

@compute @workgroup_size(64, 1, 1)
fn cs_cull(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if idx >= u_cull.counts_flags.x {
        return;
    }

    let n = in_nodes[idx];
    let scale = u_cull.cam_scale_min_px.z;
    let x0 = (n.world_rect.x - u_cull.cam_scale_min_px.x) * scale;
    let y0 = (n.world_rect.y - u_cull.cam_scale_min_px.y) * scale;
    let w_phys = n.world_rect.z * scale;
    let h_phys = n.world_rect.w * scale;
    let x1 = x0 + w_phys;
    let y1 = y0 + h_phys;

    let vp_w = u_cull.viewport_phys.x;
    let vp_h = u_cull.viewport_phys.y;
    let min_px = u_cull.cam_scale_min_px.w;

    let enabled = (n.flags & 1u) != 0u;
    let alpha_u8 = (n.rgba_packed >> 24u) & 255u;
    let in_frustum = x1 > 0.0 && y1 > 0.0 && x0 < vp_w && y0 < vp_h;
    let passes_size = w_phys >= min_px && h_phys >= min_px && w_phys > 0.0 && h_phys > 0.0;
    let visible = enabled && alpha_u8 > 0u && in_frustum && passes_size;

    if !visible {
        out_vis[idx] = 0u;
        // 反向负边界使 `sdf_quad::vs_quad` 折叠为退化三角形，实现零像素片元着色开销。
        out_quads[idx] = GpuCanvasQuad(
            vec4<f32>(0.0, 0.0, -10.0, -10.0),
            vec4<f32>(0.0),
            vec4<f32>(0.0),
            vec4<f32>(0.0),
            vec4<f32>(0.0),
            vec4<f32>(0.0),
            vec4<f32>(0.0),
            vec4<f32>(0.0),
            vec4<u32>(0u),
        );
        return;
    }

    let r_phys = clamp(n.corner_radius * scale, 0.0, 0.5 * min(w_phys, h_phys));
    let p_pack = select(0u, 0x20002000u, r_phys > 1e-6);
    let bg = canvas_unpack_color(n.rgba_packed, u_cull.counts_flags.y != 0u);

    out_vis[idx] = 1u;
    out_quads[idx] = GpuCanvasQuad(
        vec4<f32>(x0, y0, x1, y1),
        vec4<f32>(0.0, 0.0, vp_w, vp_h),
        vec4<f32>(r_phys),
        vec4<f32>(0.0),
        bg,
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(r_phys),
        vec4<u32>(0u, 0u, p_pack, p_pack),
    );
}
