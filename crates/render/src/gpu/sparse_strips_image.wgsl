@group(2) @binding(0)
var t_brush_image: texture_2d<f32>;

@group(2) @binding(1)
var s_brush_nearest: sampler;

@group(2) @binding(2)
var s_brush_linear: sampler;

@group(2) @binding(3)
var s_brush_trilinear: sampler;

@fragment
fn fs_sparse_strip_image(in: StripVsOut) -> @location(0) vec4<f32> {
    let pidx = in.paint_idx_and_kind & 0x0fffffffu;
    let scene_px = in.position.xy + u_vp.origin_clip_offset.xy;
    let v0 = ss_paints[pidx];
    let v1 = ss_paints[pidx + 1u];
    let v2 = ss_paints[pidx + 2u];

    let uv_raw = ss_apply_affine(v0, v1, scene_px);
    let clamp_min = vec2<f32>(bitcast<f32>(v2.x), bitcast<f32>(v2.y));
    let clamp_max = vec2<f32>(bitcast<f32>(v2.z), bitcast<f32>(v2.w));
    let uv = clamp(uv_raw, clamp_min, clamp_max);

    // 三条采样均在一致控制流内执行，满足 WGSL 隐式导数一致性要求；
    // `Nearest`（低质量画刷）与带裁剪区画刷均固定走 mip 0，杜绝降采样均色与跨裁剪区 mip 渗色。
    let s_near = textureSampleLevel(t_brush_image, s_brush_nearest, uv, 0.0);
    let s_lin0 = textureSampleLevel(t_brush_image, s_brush_linear, uv, 0.0);
    let s_tri = textureSample(t_brush_image, s_brush_trilinear, uv);
    let use_linear = (v1.w & 1u) != 0u;
    let use_trilinear = (v1.w & 16u) != 0u;
    let texel = select(
        s_near,
        select(s_lin0, s_tri, use_trilinear),
        use_linear,
    );

    let cov = ss_eval_strip_and_clip_cov(in);
    if cov <= 0.0 {
        discard;
    }

    let alpha_mode = (v1.w >> 1u) & 3u;
    let decode_srgb = target_is_linear_fp16() && (((v1.w >> 3u) & 1u) != 0u);
    var pm: vec4<f32>;
    if alpha_mode == 0u {
        pm = select(texel, premul_srgb_to_linear(texel), decode_srgb);
    } else if alpha_mode == 1u {
        let rgb = select(texel.rgb, srgb_to_linear_vec3(texel.rgb), decode_srgb);
        pm = vec4<f32>(rgb * texel.a, texel.a);
    } else {
        let rgb = select(texel.rgb, srgb_to_linear_vec3(texel.rgb), decode_srgb);
        pm = vec4<f32>(rgb, 1.0);
    }
    let opacity = bitcast<f32>(v1.z);
    let out_pm = pm * (opacity * cov);
    if out_pm.a <= 0.0 && max(out_pm.r, max(out_pm.g, out_pm.b)) <= 0.0 {
        discard;
    }
    return out_pm;
}
