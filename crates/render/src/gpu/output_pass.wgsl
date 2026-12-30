// ZenUI Stage 4B-1 双轨宽色域/HDR/EDR/PQ 输出 Pass 着色器（Shader #25）。
//
// 严格契约（ADR-0097 与 ADR-0098）：
// - 输入 `src_tex` 为 `PersistentTarget`（`Rgba16Float` 扩展线性 BT.709/sRGB 原色，预乘，`1.0 = SDR white`）；
// - 全程使用 `textureLoad` 做精确 1:1 物理像素读取（零采样器占用、零滤波模糊）；
// - 局部更新仅覆盖 `dst_rect` 对应区域，调用方以 `LoadOp::Load` 绑定后备缓冲，绝不触碰 `R_cur` 之外任何像素；
// - 5 种输出变换模式（`mode = u_out.mode_params.x`）：
//   * `0`: 恒等输出（`LinearScRgb` 在 `Sdr` / `WideColorGamutSdr` 下防中灰过曝，与 `LegacySrgb8` 直通）；
//   * `1`: Windows HDR `LinearScRgb`（仅缩放 `.rgb * (sdr_white_nits / 80.0)`，严格保持 `.a` 不变）；
//   * `2`: macOS `LinearEdr`（`1.0 = SDR white` 保持 `1.0 -> 1.0` 不动，仅对 `> 1.0` 高光按 `edr_headroom` 做 C¹ 软肩压缩）；
//   * `3`: Windows 不透明 HDR10 `PqBt2020`（BT.709→BT.2020 矩阵保留 P3 负通道 → nits 缩放 → 高光软肩 → ST 2084 PQ OETF，`.a = 1.0`）；
//   * `4`: FP16 线性回退 `Bgra8Unorm` 时的 IEC 61966-2-1 线性→sRGB OETF 编码。

struct OutputPassUniform {
    // 目标物理像素写入框 `[x0, y0, x1, y1]`（全帧或单块 `R_cur` 脏矩形）。
    dst_rect: vec4<f32>,
    // `[1.0 / dst_w, 1.0 / dst_h, dst_w, dst_h]`。
    dst_inv_size: vec4<f32>,
    // `[mode_f, sdr_white_nits, max_nits_or_edr_headroom, reserved]`。
    mode_params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_out: OutputPassUniform;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let u = f32(vi & 1u);
    let v = f32((vi >> 1u) & 1u);
    let px = mix(u_out.dst_rect.x, u_out.dst_rect.z, u);
    let py = mix(u_out.dst_rect.y, u_out.dst_rect.w, v);
    let ndc_x = px * u_out.dst_inv_size.x * 2.0 - 1.0;
    let ndc_y = 1.0 - py * u_out.dst_inv_size.y * 2.0;
    return vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
}

fn safe_pow_pos(x: f32, e: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    return exp2(clamp(e * log2(max(x, 1e-30)), -126.0, 126.0));
}

fn linear_to_srgb_ch(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    if x <= 0.0031308 {
        return x * 12.92;
    }
    return 1.055 * safe_pow_pos(x, 1.0 / 2.4) - 0.055;
}

fn encode_pq_st2084_ch(y_norm: f32) -> f32 {
    let y = clamp(y_norm, 0.0, 1.0);
    if y <= 0.0 {
        return 0.0;
    }
    let m1 = 0.1593017578125;
    let m2 = 78.84375;
    let c1 = 0.8359375;
    let c2 = 18.8515625;
    let c3 = 18.6875;
    let ym1 = safe_pow_pos(y, m1);
    let ratio = clamp((c1 + c2 * ym1) / (1.0 + c3 * ym1), 0.0, 1.0);
    return safe_pow_pos(ratio, m2);
}

@fragment
fn fs_main(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(src_tex));
    let max_c = max(dims - vec2<i32>(1, 1), vec2<i32>(0, 0));
    let coord = clamp(vec2<i32>(floor(frag_pos.xy)), vec2<i32>(0, 0), max_c);
    let src = textureLoad(src_tex, coord, 0);
    let mode = u32(round(u_out.mode_params.x));

    // Mode 0: Identity（`LinearScRgb` 在 `Sdr`/`WideColorGamutSdr` 下恒等输出，防中灰过曝）。
    if mode == 0u {
        return src;
    }

    // Mode 1: Windows HDR `LinearScRgb`（仅对 `.rgb` 乘 `sdr_white_nits / 80.0`，严格保持 `.a` 不变）。
    if mode == 1u {
        let scale = max(u_out.mode_params.y, 1.0) * (1.0 / 80.0);
        return vec4<f32>(src.rgb * scale, src.a);
    }

    // Mode 2: macOS `LinearEdr`（`1.0 -> 1.0` 不缩放，仅对直通峰值 `> 1.0` 的高光按 `edr_headroom` 做 C¹ 软肩压缩，保持预乘比例与色相）。
    if mode == 2u {
        let headroom = max(u_out.mode_params.z, 1.0);
        let a = clamp(src.a, 0.0, 1.0);
        let rgb_eval = select(src.rgb, src.rgb / max(a, 1e-5), a > 1e-5);
        let peak = max(rgb_eval.r, max(rgb_eval.g, rgb_eval.b));
        if peak <= 1.0 {
            return src;
        }
        var mapped_peak = 1.0;
        if headroom > 1.0001 {
            let excess = peak - 1.0;
            let span = headroom - 1.0;
            mapped_peak = 1.0 + span * (excess / (excess + span));
        }
        let ratio = mapped_peak / max(peak, 1e-6);
        return vec4<f32>(src.rgb * ratio, src.a);
    }

    // Mode 3: Windows 不透明 HDR10 `PqBt2020`（先转 BT.2020 保留 P3 负通道，再缩放 nits、软肩与 ST 2084 OETF）。
    if mode == 3u {
        let r2020 = 0.6274039 * src.r + 0.3292830 * src.g + 0.0433131 * src.b;
        let g2020 = 0.0690973 * src.r + 0.9195404 * src.g + 0.0113623 * src.b;
        let b2020 = 0.0163914 * src.r + 0.0880133 * src.g + 0.8955953 * src.b;
        let rgb2020 = max(vec3<f32>(r2020, g2020, b2020), vec3<f32>(0.0));
        let sdr_nits = max(u_out.mode_params.y, 1.0);
        let max_nits = clamp(u_out.mode_params.z, sdr_nits, 10000.0);
        var nits = rgb2020 * sdr_nits;
        let peak = max(nits.r, max(nits.g, nits.b));
        let knee = max(sdr_nits, 0.8 * max_nits);
        if peak > knee && max_nits > knee + 1e-3 {
            let excess = peak - knee;
            let span = max_nits - knee;
            let mapped_peak = knee + span * (excess / (excess + span));
            nits = nits * (mapped_peak / max(peak, 1e-6));
        } else if peak > max_nits {
            nits = nits * (max_nits / max(peak, 1e-6));
        }
        let y = nits * (1.0 / 10000.0);
        let pq = vec3<f32>(
            encode_pq_st2084_ch(y.r),
            encode_pq_st2084_ch(y.g),
            encode_pq_st2084_ch(y.b),
        );
        return vec4<f32>(pq, 1.0);
    }

    // Mode 4: FP16 线性回退 `Bgra8Unorm` 时的 IEC 61966-2-1 线性→sRGB OETF（预乘安全）。
    let a = clamp(src.a, 0.0, 1.0);
    if a <= 1e-6 {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let straight = src.rgb / a;
    let srgb = vec3<f32>(
        linear_to_srgb_ch(straight.r),
        linear_to_srgb_ch(straight.g),
        linear_to_srgb_ch(straight.b),
    );
    return vec4<f32>(srgb * a, a);
}
