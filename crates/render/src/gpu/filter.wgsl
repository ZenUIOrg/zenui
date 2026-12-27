// ZenUI 统一 WGSL 效果与滤镜后处理共享辅助函数（S05 CSS `filter` / S09 `backdrop-filter` / `mask`）。
//
// 所有输入/输出纹理均采用预乘 RGBA（格式与 `RenderTargetConfig::format` 保持一致；
// `mask_accum_a/b` 为 `R8Unorm`，单通道覆盖率存于 `.r`）。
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

// 槽位安全硬件双线性采样（单次 `textureSampleLevel(..., 0.0)` 替代 4 次手动 `textureLoad`）：
// - `EdgeMode::Clamp`（`edge_mode > 0.5`）：将采样点夹紧至 `[rect.xy + 0.5, rect.zw - 0.5] / tex_size`；
// - `EdgeMode::Transparent`（`edge_mode <= 0.5`）：在 1-texel 零值保护带外直接归零，
//   在槽边半纹素过渡带按可分离脚印权重 `wx * wy` 精确缩放并保持硬件采样点严格落于槽内，
//   在图集相邻槽、页边缘及多级降采样金字塔复用 `ScratchB`/`ScratchC` 时均保持零串槽与零脏 gutter 渗入。
fn sample_bilinear(
    tex: texture_2d<f32>,
    lin_sampler: sampler,
    pos: vec2<f32>,
    rect: vec4<f32>,
    edge_mode: f32,
) -> vec4<f32> {
    if rect.z <= rect.x || rect.w <= rect.y {
        return vec4<f32>(0.0);
    }
    let min_pos = rect.xy + vec2<f32>(0.5, 0.5);
    let max_pos = max(min_pos, rect.zw - vec2<f32>(0.5, 0.5));
    let tex_size = max(vec2<f32>(textureDimensions(tex)), vec2<f32>(1.0, 1.0));
    if edge_mode > 0.5 {
        let uv = clamp(pos, min_pos, max_pos) / tex_size;
        return textureSampleLevel(tex, lin_sampler, uv, 0.0);
    }
    let wx = clamp(min(pos.x - (rect.x - 0.5), (rect.z + 0.5) - pos.x), 0.0, 1.0);
    let wy = clamp(min(pos.y - (rect.y - 0.5), (rect.w + 0.5) - pos.y), 0.0, 1.0);
    let footprint = wx * wy;
    if footprint <= 0.0 {
        return vec4<f32>(0.0);
    }
    let uv = clamp(pos, min_pos, max_pos) / tex_size;
    return textureSampleLevel(tex, lin_sampler, uv, 0.0) * footprint;
}
