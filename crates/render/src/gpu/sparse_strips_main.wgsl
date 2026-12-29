@fragment
fn fs_sparse_strip(in: StripVsOut) -> @location(0) vec4<f32> {
    let cov = ss_eval_strip_and_clip_cov(in);
    if cov <= 0.0 {
        discard;
    }
    let kind = (in.paint_idx_and_kind >> 28u) & 0xfu;
    let pidx = in.paint_idx_and_kind & 0x0fffffffu;
    let color_pm = ss_eval_non_image_paint(in);
    var shaded = color_pm;
    if kind == SS_PAINT_LINEAR_GRAD
        || kind == SS_PAINT_RADIAL_GRAD
        || kind == SS_PAINT_SWEEP_GRAD
    {
        let v1 = ss_paints[pidx + 1u];
        if (v1.w & SS_GRAD_FLAG_CONSTANT) == 0u {
            var dither_off = vec2<f32>(0.0);
            if kind == SS_PAINT_LINEAR_GRAD {
                let v2 = ss_paints[pidx + 2u];
                dither_off = vec2<f32>(bitcast<f32>(v2.x), bitcast<f32>(v2.y));
            } else if kind == SS_PAINT_RADIAL_GRAD {
                let v3 = ss_paints[pidx + 3u];
                dither_off = vec2<f32>(bitcast<f32>(v3.x), bitcast<f32>(v3.y));
            } else {
                let v2 = ss_paints[pidx + 2u];
                dither_off = vec2<f32>(bitcast<f32>(v2.z), bitcast<f32>(v2.w));
            }
            shaded = apply_gradient_tpdf_dither(
                color_pm,
                in.position.xy + u_vp.origin_clip_offset.xy + dither_off,
                cov,
            );
        }
    }
    let out_pm = shaded * cov;
    if out_pm.a <= 0.0 && max(out_pm.r, max(out_pm.g, out_pm.b)) <= 0.0 {
        discard;
    }
    return out_pm;
}
