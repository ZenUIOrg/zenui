@fragment
fn fs_sparse_strip(in: StripVsOut) -> @location(0) vec4<f32> {
    let cov = ss_eval_strip_and_clip_cov(in);
    if cov <= 0.0 {
        discard;
    }
    let kind = (in.paint_idx_and_kind >> 28u) & 0xfu;
    let color_pm = ss_eval_non_image_paint(in);
    let is_grad = kind == SS_PAINT_LINEAR_GRAD
        || kind == SS_PAINT_RADIAL_GRAD
        || kind == SS_PAINT_SWEEP_GRAD;
    let shaded = select(
        color_pm,
        apply_gradient_tpdf_dither(color_pm, in.position.xy + u_vp.origin_clip_offset.xy, cov),
        is_grad,
    );
    let out_pm = shaded * cov;
    if out_pm.a <= 0.0 && max(out_pm.r, max(out_pm.g, out_pm.b)) <= 0.0 {
        discard;
    }
    return out_pm;
}
