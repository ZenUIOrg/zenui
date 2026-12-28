struct MaskCompositeUniform {
    header: SlotHeader,
    mode_op_pad: vec4<u32>,
};

@group(0) @binding(0)
var<uniform> u_mask: MaskCompositeUniform;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@group(1) @binding(1)
var accum_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_mask.header, vi);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dst_xy = vec2<i32>(floor(frag_pos.xy));
    let src_off = vec2<i32>(round(u_mask.header.params.xy));
    let p = load_texel(src_tex, dst_xy + src_off, u_mask.header.src_rect, 0.0);
    var s: f32;
    if u_mask.mode_op_pad.x == 1u {
        // 预乘 sRGB 亮度：dot(unpremul_rgb, luma) * a == dot(premul_rgb, luma)，无除零奇点。
        s = clamp(dot(p.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    } else {
        s = clamp(p.a, 0.0, 1.0);
    }
    let op = u_mask.mode_op_pad.y;
    var cov: f32;
    if op == 0u {
        cov = s;
    } else {
        // `mask_accum_a/b` 为 `R8Unorm`，覆盖率存储在 `.r` 通道（采样 `.a` 恒返 1.0）。
        let d = clamp(load_texel(accum_tex, dst_xy, u_mask.header.dst_rect, 0.0).r, 0.0, 1.0);
        if op == 1u {
            cov = s + d * (1.0 - s);
        } else if op == 2u {
            cov = s * (1.0 - d);
        } else if op == 3u {
            cov = s * d;
        } else {
            cov = s * (1.0 - d) + d * (1.0 - s);
        }
    }
    cov = clamp(cov, 0.0, 1.0);
    return vec4<f32>(cov, 0.0, 0.0, 1.0);
}
