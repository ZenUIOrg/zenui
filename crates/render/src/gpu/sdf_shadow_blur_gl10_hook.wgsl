fn spandrel_phi_eval(un: f32, vn: f32, rn: f32) -> f32 {
    return spandrel_phi_gl10(un, vn, rn, rn <= 4.0);
}
