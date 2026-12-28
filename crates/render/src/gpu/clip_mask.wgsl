// ZenUI `R8Unorm` 裁剪掩码货架图集光栅化着色器（无 `arrayLength()`，零采样器槽位占用）。
//
// 输入与 `sparse_strips.wgsl` 完全相同的 24 字节紧凑 `GpuStrip` 实例布局，将经 CPU SIMD
// 裁剪栈精确求交后的稀疏带覆盖率写入目标 `R8Unorm` 掩码槽位（`ColorWrites::RED`）。

struct ClipMaskViewport {
    // [2.0 / dst_w, 2.0 / dst_h, dst_w, dst_h]
    scale_size: vec4<f32>,
    // [dst_slot_x - screen_x, dst_slot_y - screen_y, 0.0, 0.0]
    dst_offset_pad: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_cm: ClipMaskViewport;

@group(1) @binding(0)
var<storage, read> cm_alphas: array<u32>;

const STRIP_FLAG_DENSE: u32 = 1u;

struct ClipStripVsIn {
    @builtin(vertex_index) vi: u32,
    // [xy (u16x2), wh (u16x2), alpha_offset, paint_idx_and_kind]
    @location(0) packed0: vec4<u32>,
    // [clip_slot_and_flags, layer_meta]
    @location(1) packed1: vec2<u32>,
};

struct ClipStripVsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local_xy: vec2<f32>,
    @interpolate(flat)
    @location(1) alpha_offset: u32,
    @interpolate(flat)
    @location(2) flags_and_max_lx: vec2<u32>,
};

@vertex
fn vs_clip_strip(in: ClipStripVsIn) -> ClipStripVsOut {
    let sx = f32(in.packed0.x & 0xffffu);
    let sy = f32((in.packed0.x >> 16u) & 0xffffu);
    let sw_u = in.packed0.y & 0xffffu;
    let sw = f32(sw_u);
    let sh = f32((in.packed0.y >> 16u) & 0xffffu);

    let cx = f32(in.vi & 1u);
    let cy = f32((in.vi >> 1u) & 1u);
    let local_xy = vec2<f32>(cx * sw, cy * sh);
    let dst_xy = vec2<f32>(sx, sy) + local_xy + u_cm.dst_offset_pad.xy;

    var out: ClipStripVsOut;
    out.position = vec4<f32>(
        dst_xy.x * u_cm.scale_size.x - 1.0,
        1.0 - dst_xy.y * u_cm.scale_size.y,
        0.0,
        1.0,
    );
    out.local_xy = local_xy;
    out.alpha_offset = in.packed0.z;
    let flags = (in.packed1.x >> 16u) & 0xffffu;
    out.flags_and_max_lx = vec2<u32>(flags, select(0u, sw_u - 1u, sw_u > 0u));
    return out;
}

@fragment
fn fs_clip_strip(in: ClipStripVsOut) -> @location(0) vec4<f32> {
    var cov = 1.0;
    if (in.flags_and_max_lx.x & STRIP_FLAG_DENSE) == 0u {
        let lx = min(u32(max(floor(in.local_xy.x), 0.0)), in.flags_and_max_lx.y);
        let ly = min(u32(max(floor(in.local_xy.y), 0.0)), 3u);
        let word = cm_alphas[in.alpha_offset + lx];
        cov = f32((word >> (ly * 8u)) & 0xffu) * (1.0 / 255.0);
    }
    return vec4<f32>(clamp(cov, 0.0, 1.0), 0.0, 0.0, 1.0);
}
