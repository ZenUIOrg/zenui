@fragment
fn fs_sparse_strip(in: StripVsOut) -> @location(0) vec4<f32> {
    let cov = ss_eval_strip_and_clip_cov(in);
    if cov <= 0.0 {
        discard;
    }
    let color_pm = ss_eval_non_image_paint(in);
    let out_pm = color_pm * cov;
    if out_pm.a <= 0.0 && max(out_pm.r, max(out_pm.g, out_pm.b)) <= 0.0 {
        discard;
    }
    return out_pm;
}
