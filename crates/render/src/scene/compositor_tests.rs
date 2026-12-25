use super::compositor::blend_opacity_group_effective_tint;

/// 验证单一隔离不透明度组精确代数恒等式（8 位量化误差 ≤ 1 LSB）：
/// 对全部 6 种典型 shadcn 按钮内部背景（含透明、半透明 destructive 与不透明深色）
/// 以及全部 256 级抗锯齿覆盖率 `S_a ∈ 0..=255`，合成器直接以 `(C_eff * S_a, S_a)`
/// 对未含图标的主交换链像素 `M` 执行 `SrcOver`，与 CSS Compositing 1 隔离组合成严格 ≤ 1 LSB。
#[test]
fn opacity_group_effective_tint_matches_css_isolated_group_within_one_lsb() {
    let backdrop_p = [255_u8, 255, 255, 255]; // bg-card (light)
    let dark_backdrop_p = [24_u8, 24, 27, 255]; // bg-card (dark)
    let button_bgs: [[u8; 4]; 6] = [
        [24, 24, 27, 255],    // Default (opaque dark)
        [255, 255, 255, 255], // Outline
        [244, 244, 245, 255], // Secondary
        [0, 0, 0, 0],         // Ghost (transparent)
        [239, 68, 68, 26],    // Destructive (translucent bg-destructive/10)
        [0, 0, 0, 0],         // Link (transparent)
    ];
    let icon_colors: [[u8; 4]; 3] = [
        [250, 250, 250, 255], // primary-foreground
        [24, 24, 27, 255],    // foreground
        [239, 68, 68, 200],   // translucent destructive icon
    ];
    let alpha = 0.5_f64;

    for p in [backdrop_p, dark_backdrop_p] {
        for b in button_bgs {
            let bg_alpha = f64::from(b[3]) / 255.0;
            let b_premul = [
                (f64::from(b[0]) / 255.0) * bg_alpha,
                (f64::from(b[1]) / 255.0) * bg_alpha,
                (f64::from(b[2]) / 255.0) * bg_alpha,
            ];
            let p_f = [
                f64::from(p[0]) / 255.0,
                f64::from(p[1]) / 255.0,
                f64::from(p[2]) / 255.0,
            ];
            // 主交换链不含图标时的精确像素 `M = α·B_premul + (1 - α·B_a)·P`
            let m = [
                alpha * b_premul[0] + (1.0 - alpha * bg_alpha) * p_f[0],
                alpha * b_premul[1] + (1.0 - alpha * bg_alpha) * p_f[1],
                alpha * b_premul[2] + (1.0 - alpha * bg_alpha) * p_f[2],
            ];

            for s in icon_colors {
                let c_eff = blend_opacity_group_effective_tint(s, alpha as f32, p);
                assert_eq!(c_eff[3], s[3]);
                let c_f = [
                    f64::from(c_eff[0]) / 255.0,
                    f64::from(c_eff[1]) / 255.0,
                    f64::from(c_eff[2]) / 255.0,
                ];
                let s_f = [
                    f64::from(s[0]) / 255.0,
                    f64::from(s[1]) / 255.0,
                    f64::from(s[2]) / 255.0,
                ];
                let s_tint_a = f64::from(s[3]) / 255.0;

                for cov in 0_u16..=255 {
                    let sa = (f64::from(cov) / 255.0) * s_tint_a;
                    for ch in 0..3 {
                        // CSS 隔离组精确真值
                        let g_rgb = s_f[ch] * sa + (1.0 - sa) * b_premul[ch];
                        let g_a = sa + (1.0 - sa) * bg_alpha;
                        let expected = alpha * g_rgb + (1.0 - alpha * g_a) * p_f[ch];
                        // DComp SrcOver 合成结果
                        let actual = c_f[ch] * sa + (1.0 - sa) * m[ch];
                        let diff_lsb = ((expected - actual) * 255.0).abs();
                        assert!(
                            diff_lsb <= 0.6,
                            "LSB error {diff_lsb} exceeded 0.6 for P={p:?} B={b:?} S={s:?} cov={cov} ch={ch}"
                        );
                    }
                }
            }
        }
    }
}
