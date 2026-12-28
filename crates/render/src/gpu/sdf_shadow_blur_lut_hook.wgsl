@group(1) @binding(0)
var t_spandrel_lut: texture_3d<f32>;

@group(1) @binding(1)
var s_spandrel_lut: sampler;

fn spandrel_phi_eval(un: f32, vn: f32, rn: f32) -> f32 {
    if rn <= 0.0 || un <= -3.5 || un >= rn + 3.5 || vn <= -3.5 || vn >= rn + 3.5 {
        return 0.0;
    }
    if rn <= 4.0 {
        let inv_span = 1.0 / (rn + 7.0);
        let u_n = clamp((un + 3.5) * inv_span, 0.0, 1.0);
        let v_n = clamp((vn + 3.5) * inv_span, 0.0, 1.0);
        let r_n = clamp(rn * 0.25, 0.0, 1.0);
        // 半纹素中心重映射，防止端点切片边界发生 ~2.2 LSB 插值跳变。
        let uvw = vec3<f32>(
            (u_n * 95.0 + 0.5) / 96.0,
            (v_n * 95.0 + 0.5) / 96.0,
            (r_n * 31.0 + 0.5) / 32.0,
        );
        return textureSampleLevel(t_spandrel_lut, s_spandrel_lut, uvw, 0.0).r;
    }
    return spandrel_phi_gl10(un, vn, rn, false);
}
