// ZenUI 统一 WGSL 效果与滤镜后处理共享辅助函数（S05 CSS `filter`，预留 S09 `EdgeMode::Clamp`）。
//
// 所有输入/输出纹理均采用预乘 RGBA（格式与 `RenderTargetConfig::format` 保持一致）。
// 每个 pass 仅光栅化目标图集内对应 slot 的矩形区域，避免同深度相邻 slot 互相覆盖或渗色。

struct SlotHeader {
    // 目标纹理内当前 slot 矩形 `[x0, y0, x1, y1]`（物理像素）。
    dst_rect: vec4<f32>,
    // `[1.0 / dst_tex_w, 1.0 / dst_tex_h, dst_tex_w, dst_tex_h]`。
    dst_inv_size: vec4<f32>,
    // 源纹理内当前 slot 的合法采样范围 `[x0, y0, x1, y1]`（整数边界）。
    src_rect: vec4<f32>,
    // `[src_x0 - dst_x0, src_y0 - dst_y0, extra0, extra1]`。
    params: vec4<f32>,
};

fn slot_vertex_pos(header: SlotHeader, vi: u32) -> vec4<f32> {
    let u = f32(vi & 1u);
    let v = f32((vi >> 1u) & 1u);
    let px = mix(header.dst_rect.x, header.dst_rect.z, u);
    let py = mix(header.dst_rect.y, header.dst_rect.w, v);
    let ndc_x = px * header.dst_inv_size.x * 2.0 - 1.0;
    let ndc_y = 1.0 - py * header.dst_inv_size.y * 2.0;
    return vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
}

fn load_texel(tex: texture_2d<f32>, coord: vec2<i32>, rect: vec4<f32>, edge_mode: f32) -> vec4<f32> {
    let min_c = vec2<i32>(i32(rect.x), i32(rect.y));
    let max_c = vec2<i32>(i32(rect.z) - 1, i32(rect.w) - 1);
    if max_c.x < min_c.x || max_c.y < min_c.y {
        return vec4<f32>(0.0);
    }
    if edge_mode > 0.5 {
        return textureLoad(tex, clamp(coord, min_c, max_c), 0);
    }
    if coord.x < min_c.x || coord.y < min_c.y || coord.x > max_c.x || coord.y > max_c.y {
        return vec4<f32>(0.0);
    }
    return textureLoad(tex, coord, 0);
}

fn sample_bilinear(tex: texture_2d<f32>, pos: vec2<f32>, rect: vec4<f32>, edge_mode: f32) -> vec4<f32> {
    let shifted = pos - vec2<f32>(0.5, 0.5);
    let base = vec2<i32>(floor(shifted));
    let frac = shifted - vec2<f32>(base);
    let s00 = load_texel(tex, base + vec2<i32>(0, 0), rect, edge_mode);
    let s10 = load_texel(tex, base + vec2<i32>(1, 0), rect, edge_mode);
    let s01 = load_texel(tex, base + vec2<i32>(0, 1), rect, edge_mode);
    let s11 = load_texel(tex, base + vec2<i32>(1, 1), rect, edge_mode);
    return mix(mix(s00, s10, frac.x), mix(s01, s11, frac.x), frac.y);
}
