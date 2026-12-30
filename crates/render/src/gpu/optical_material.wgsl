// ZenUI Stage 4B-1 现代光学材质与 2^k 相位锁定连续 Dual Kawase 着色器（Shader #26，拼装于 `filter.wgsl` 之后）。
//
// 4 个片元入口共享同一套槽位安全双线性基础设施：
// 1. `fs_kawase_prefilter_down`：13-tap Jiménez/Karis 抗闪烁预滤首次降采样（`1× -> 1/2×`），消除 1px 细笔画滚动闪烁；
// 2. `fs_kawase_down`：5-tap 固定核 Dual Kawase 降采样（按内容空间 `2^k` 相位锁定原点）；
// 3. `fs_kawase_up`：8-tap 帐篷核 Dual Kawase 升采样；
// 4. `fs_optical_composite`：单 Pass 合成连续 Dual Kawase / 多阶连续 Progressive Blur / Liquid Glass / Acrylic / Mica。

struct OpticalUniform {
    header: SlotHeader,
    // Kawase 降/升采样：`[scale_x, scale_y, phase_x, phase_y]`；
    // Composite：`src_rect1`（`tex_hi` 合法采样边界 `[x0, y0, x1, y1]`）。
    aux_rect: vec4<f32>,
    // Kawase：`[offset_x, offset_y, edge_mode, karis_hdr_flag]`；
    // Composite：`[mode_f, blend_or_refract_cap_or_band_floor, edge_mode, mix_alpha]`。
    //   mode_f: 0=DualKawase, 1=ProgressiveBlur, 2=LiquidGlass, 3=Acrylic, 4=Mica
    optical_params0: vec4<f32>,
    // ProgressiveBlur：`[start_x, start_y, dir_x, dir_y]`（`t = dot(local - start, dir)`）；
    // LiquidGlass：`[bezel_width, refract_px, dispersion, specular]`；
    // Acrylic/Mica：`[luminosity_opacity, noise_strength, corner_radius, reserved]`。
    optical_params1: vec4<f32>,
    // 材质色调与覆盖率 `[r, g, b, tint_opacity]`（位于目标工作空间）。
    tint_rgba: vec4<f32>,
    // Composite：`[corner_radius, smooth_flag, inv_stride0, inv_stride1]`。
    shape_params: vec4<f32>,
    // Composite：`[phase0_x, phase0_y, phase1_x, phase1_y]`。
    phase_params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_opt: OpticalUniform;

@group(0) @binding(1)
var lin_sampler: sampler;

@group(1) @binding(0)
var src_tex0: texture_2d<f32>;

@group(1) @binding(1)
var src_tex1: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return slot_vertex_pos(u_opt.header, vi);
}

fn opt_luma(rgb: vec3<f32>) -> f32 {
    return max(dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0);
}

fn opt_ign_tpdf(px: vec2<f32>) -> f32 {
    let f1 = fract(52.9829189 * fract(dot(px, vec2<f32>(0.06711056, 0.00583715))));
    let f2 = fract(52.9829189 * fract(dot(px.yx + vec2<f32>(17.0, 31.0), vec2<f32>(0.06711056, 0.00583715))));
    return f1 - f2;
}

// 解析圆角矩形带符号距离（内负外正）及外向单位法线，供 Liquid Glass 折射与边缘高光使用。
fn opt_rrect_sdf(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> vec3<f32> {
    let r = clamp(radius, 0.0, min(half_size.x, half_size.y));
    let q = abs(p) - (half_size - vec2<f32>(r, r));
    let out_q = max(q, vec2<f32>(0.0, 0.0));
    let out_len = length(out_q);
    let in_d = min(max(q.x, q.y), 0.0);
    let sd = out_len + in_d - r;
    let sgn = vec2<f32>(select(-1.0, 1.0, p.x >= 0.0), select(-1.0, 1.0, p.y >= 0.0));
    var n = vec2<f32>(0.0, 0.0);
    if out_len > 1e-5 {
        n = (out_q / out_len) * sgn;
    } else if q.x > q.y {
        n = vec2<f32>(sgn.x, 0.0);
    } else {
        n = vec2<f32>(0.0, sgn.y);
    }
    return vec3<f32>(sd, n.x, n.y);
}

// 1. 13-tap Jiménez / Karis 抗闪烁预滤首次降采样（`1× -> 1/2×`），支持内容空间 2^1 相位锁定。
@fragment
fn fs_kawase_prefilter_down(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let local_dst = frag_pos.xy - u_opt.header.dst_rect.xy;
    let base = u_opt.header.src_rect.xy + local_dst * u_opt.aux_rect.xy + u_opt.aux_rect.zw;
    let dx = u_opt.optical_params0.x;
    let dy = u_opt.optical_params0.y;
    let edge = u_opt.optical_params0.z;
    let use_karis = u_opt.optical_params0.w > 0.5;
    let rect = u_opt.header.src_rect;

    let a = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(-2.0 * dx, -2.0 * dy), rect, edge);
    let b = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(0.0, -2.0 * dy), rect, edge);
    let c = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(2.0 * dx, -2.0 * dy), rect, edge);
    let d = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(-2.0 * dx, 0.0), rect, edge);
    let e = sample_bilinear(src_tex0, lin_sampler, base, rect, edge);
    let f = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(2.0 * dx, 0.0), rect, edge);
    let g = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(-2.0 * dx, 2.0 * dy), rect, edge);
    let h = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(0.0, 2.0 * dy), rect, edge);
    let i = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(2.0 * dx, 2.0 * dy), rect, edge);

    let j = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(-dx, -dy), rect, edge);
    let k = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(dx, -dy), rect, edge);
    let l = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(-dx, dy), rect, edge);
    let m = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(dx, dy), rect, edge);

    let g0 = (j + k + l + m) * 0.25;
    let g1 = (a + b + d + e) * 0.25;
    let g2 = (b + c + e + f) * 0.25;
    let g3 = (d + e + g + h) * 0.25;
    let g4 = (e + f + h + i) * 0.25;

    if use_karis {
        let w0 = 0.5 / (1.0 + opt_luma(g0.rgb));
        let w1 = 0.125 / (1.0 + opt_luma(g1.rgb));
        let w2 = 0.125 / (1.0 + opt_luma(g2.rgb));
        let w3 = 0.125 / (1.0 + opt_luma(g3.rgb));
        let w4 = 0.125 / (1.0 + opt_luma(g4.rgb));
        let inv_w = 1.0 / max(w0 + w1 + w2 + w3 + w4, 1e-6);
        return (g0 * w0 + g1 * w1 + g2 * w2 + g3 * w3 + g4 * w4) * inv_w;
    }
    return g0 * 0.5 + (g1 + g2 + g3 + g4) * 0.125;
}

// 2. 5-tap Dual Kawase 降采样（`1/2^(k-1) -> 1/2^k`，相位锁定至内容空间 `2^k` 格点）。
@fragment
fn fs_kawase_down(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let local_dst = frag_pos.xy - u_opt.header.dst_rect.xy;
    let base = u_opt.header.src_rect.xy + local_dst * u_opt.aux_rect.xy + u_opt.aux_rect.zw;
    let off = u_opt.optical_params0.xy;
    let edge = u_opt.optical_params0.z;
    let rect = u_opt.header.src_rect;

    let c0 = sample_bilinear(src_tex0, lin_sampler, base, rect, edge);
    let c1 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(-off.x, -off.y), rect, edge);
    let c2 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(off.x, -off.y), rect, edge);
    let c3 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(-off.x, off.y), rect, edge);
    let c4 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(off.x, off.y), rect, edge);
    return c0 * 0.5 + (c1 + c2 + c3 + c4) * 0.125;
}

// 3. 8-tap 帐篷核 Dual Kawase 升采样（`1/2^k -> 1/2^(k-1)`）。
@fragment
fn fs_kawase_up(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let local_dst = frag_pos.xy - u_opt.header.dst_rect.xy;
    let base = u_opt.header.src_rect.xy + local_dst * u_opt.aux_rect.xy + u_opt.aux_rect.zw;
    let off = u_opt.optical_params0.xy;
    let edge = u_opt.optical_params0.z;
    let rect = u_opt.header.src_rect;

    let t0 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(-2.0 * off.x, 0.0), rect, edge);
    let t1 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(2.0 * off.x, 0.0), rect, edge);
    let t2 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(0.0, -2.0 * off.y), rect, edge);
    let t3 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(0.0, 2.0 * off.y), rect, edge);
    let d0 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(-off.x, -off.y), rect, edge);
    let d1 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(off.x, -off.y), rect, edge);
    let d2 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(-off.x, off.y), rect, edge);
    let d3 = sample_bilinear(src_tex0, lin_sampler, base + vec2<f32>(off.x, off.y), rect, edge);
    return ((t0 + t1 + t2 + t3) + (d0 + d1 + d2 + d3) * 2.0) * (1.0 / 12.0);
}

fn sample_level0(local_pos: vec2<f32>, edge: f32) -> vec4<f32> {
    let p0 = u_opt.header.src_rect.xy + (local_pos + u_opt.phase_params.xy) * u_opt.shape_params.z;
    return sample_bilinear(src_tex0, lin_sampler, p0, u_opt.header.src_rect, edge);
}

fn sample_level1(local_pos: vec2<f32>, edge: f32) -> vec4<f32> {
    let p1 = u_opt.aux_rect.xy + (local_pos + u_opt.phase_params.zw) * u_opt.shape_params.w;
    return sample_bilinear(src_tex1, lin_sampler, p1, u_opt.aux_rect, edge);
}

fn sample_blended(local_pos: vec2<f32>, edge: f32, alpha: f32) -> vec4<f32> {
    let c0 = sample_level0(local_pos, edge);
    if alpha <= 1e-4 {
        return c0;
    }
    let c1 = sample_level1(local_pos, edge);
    return mix(c0, c1, alpha);
}

// 4. 光学材质合成（Dual Kawase / 多阶连续 Progressive Blur / Liquid Glass / Acrylic / Mica）。
@fragment
fn fs_optical_composite(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let local_dst = frag_pos.xy - u_opt.header.dst_rect.xy;
    let dst_size = u_opt.header.dst_rect.zw - u_opt.header.dst_rect.xy;
    let mode = u32(round(u_opt.optical_params0.x));
    let blend_or_cap = u_opt.optical_params0.y;
    let edge = u_opt.optical_params0.z;
    let mix_alpha = clamp(u_opt.optical_params0.w, 0.0, 1.0);
    let corner_r = u_opt.shape_params.x;

    // 圆角容器解析抗锯齿覆盖率与外向单位法线。
    let half_size = dst_size * 0.5;
    let centered = local_dst - half_size;
    let sdf_n = opt_rrect_sdf(centered, half_size, corner_r);
    let sd = sdf_n.x;
    let normal = sdf_n.yz;
    let cov = clamp(0.5 - sd, 0.0, 1.0);
    if cov <= 0.0 {
        discard;
    }

    // Mode 0: 连续 Dual Kawase（按 `blend_or_cap ∈ [0, 1]` 在严格独立的 `recon(lo)` 与 `recon(hi)` 间平滑插值，C⁰ 无跳变）。
    if mode == 0u {
        return sample_blended(local_dst, edge, clamp(blend_or_cap, 0.0, 1.0)) * cov;
    }

    // Mode 1: Progressive Blur（单 RenderPass 逐像素连续层级 `c(t) = mix(c_min, c_max, t)`，
    //         每个整数区间 `[band_lo, band_hi)` 严格互斥覆盖并精确混合 `recon(b)` 与 `recon(b + 1)`）。
    if mode == 1u {
        let p0 = u_opt.optical_params1.xy;
        let dir = u_opt.optical_params1.zw;
        var t = clamp(dot(local_dst - p0, dir), 0.0, 1.0);
        if u_opt.shape_params.y > 0.5 {
            t = t * t * (3.0 - 2.0 * t);
        }
        let c = mix(u_opt.header.params.x, u_opt.header.params.y, t);
        let band_lo = u_opt.header.params.z;
        let band_hi = u_opt.header.params.w;
        if c < band_lo || c >= band_hi {
            discard;
        }
        let frac = clamp(c - blend_or_cap, 0.0, 1.0);
        return sample_blended(local_dst, edge, frac) * cov;
    }

    // Mode 2: Liquid Glass（曲面斜边 Snell 折射 + 色散 + Fresnel 边缘高光 + 槽位保护带内严格夹紧）。
    if mode == 2u {
        let bezel = max(u_opt.optical_params1.x, 1.0);
        let refract_px = min(max(u_opt.optical_params1.y, 0.0), max(blend_or_cap, 0.0));
        let disp = clamp(u_opt.optical_params1.z, 0.0, 0.35);
        let spec_k = clamp(u_opt.optical_params1.w, 0.0, 1.0);

        let depth = clamp(-sd / bezel, 0.0, 1.0);
        let rim = 1.0 - depth;
        // 凸透镜曲面高度导数在边缘 `rim -> 1` 处最大、内部平坦区平滑归零。
        let bend = rim * rim * (3.0 - 2.0 * rim);
        let offset = -normal * (refract_px * bend);

        var refracted: vec4<f32>;
        if disp > 1e-4 {
            let r_c = sample_blended(local_dst + offset * (1.0 - disp), edge, mix_alpha);
            let g_c = sample_blended(local_dst + offset, edge, mix_alpha);
            let b_c = sample_blended(local_dst + offset * (1.0 + disp), edge, mix_alpha);
            let max_a = clamp(max(r_c.a, max(g_c.a, b_c.a)), 0.0, 1.0);
            refracted = vec4<f32>(r_c.r, g_c.g, b_c.b, max_a);
        } else {
            refracted = sample_blended(local_dst + offset, edge, mix_alpha);
        }
        let tint_a = clamp(u_opt.tint_rgba.a, 0.0, 1.0);
        let tinted_rgb = u_opt.tint_rgba.rgb * tint_a + refracted.rgb * (1.0 - tint_a);
        let out_a = clamp(tint_a + refracted.a * (1.0 - tint_a), 0.0, 1.0);
        // 方向性 Fresnel 边缘高光以预乘 SrcOver 叠加，严格保持预乘 alpha 合法（绝不产出 rgb > 0 且 a == 0）。
        let light_dir = normalize(vec2<f32>(-0.7071068, -0.7071068));
        let fresnel = rim * rim * rim;
        let rim_lit = max(dot(normal, light_dir), 0.0) * 0.85 + max(dot(normal, -light_dir), 0.0) * 0.25;
        let spec_band = smoothstep(0.0, 1.0, rim) * (0.25 + 0.75 * rim_lit) * fresnel * spec_k;
        let spec_a = clamp(spec_band, 0.0, 1.0);
        let final_rgb = tinted_rgb * (1.0 - spec_a) + vec3<f32>(spec_band);
        let final_a = clamp(out_a + spec_a * (1.0 - out_a), 0.0, 1.0);
        return vec4<f32>(final_rgb, final_a) * cov;
    }

    // Mode 3 / 4: Acrylic（光度调和 + 色调层 + 时域稳定微噪点）与 Mica（大半径环境漫反射 + 低对比光度调和）。
    let base_col = sample_blended(local_dst, edge, mix_alpha);
    let lum_op = clamp(u_opt.optical_params1.x, 0.0, 1.0);
    let noise_k = max(u_opt.optical_params1.y, 0.0);
    let tint_a = clamp(u_opt.tint_rgba.a, 0.0, 1.0);
    let base_a = clamp(base_col.a, 0.0, 1.0);
    let straight = select(vec3<f32>(0.0), base_col.rgb / max(base_a, 1e-6), base_a > 1e-5);

    // 光度调和（将背景饱和度柔和拉向中性亮度以保障前景文字对比度），再按预乘 SrcOver 叠加色调层。
    let luma = opt_luma(straight);
    let lum_target = mix(straight, vec3<f32>(luma), select(0.45, 0.65, mode == 4u));
    let lum_premul = mix(straight, lum_target, lum_op) * base_a;
    var out_rgb = u_opt.tint_rgba.rgb * tint_a + lum_premul * (1.0 - tint_a);
    let out_a = clamp(tint_a + base_a * (1.0 - tint_a), 0.0, 1.0);
    if mode == 3u && noise_k > 1e-5 {
        let grain = opt_ign_tpdf(floor(frag_pos.xy)) * noise_k * out_a;
        let lo_bound = min(out_rgb, vec3<f32>(0.0));
        let hi_bound = max(out_rgb, vec3<f32>(out_a));
        out_rgb = clamp(out_rgb + vec3<f32>(grain), lo_bound, hi_bound);
    }
    return vec4<f32>(out_rgb, out_a) * cov;
}
