use super::*;
use vello_gpu::color::{Flags, Missing};

fn srgb(r: f32, g: f32, b: f32) -> DynamicColor {
    DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new([r, g, b, 1.0]))
}

fn hard_pair(split: f64, span: f64) -> Vec<ResolvedEntry> {
    vec![
        ResolvedEntry {
            pos: 0.0,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: split,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: split,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: span,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        },
    ]
}

fn reference_2d_quad(
    entries: &[ResolvedEntry],
    repeating: bool,
    n: usize,
    eval_t: impl Fn(f64, f64) -> f64,
) -> [f32; 4] {
    let w = 1.0 / ((n * n) as f64);
    let mut acc = [0.0_f64; 4];
    for row in 0..n {
        let v = (row as f64 + 0.5) / (n as f64);
        for col in 0..n {
            let u = (col as f64 + 0.5) / (n as f64);
            let t = eval_t(u, v);
            let pm = eval_wrapped_entries_at(
                entries,
                repeating,
                t,
                ColorSpaceTag::Srgb,
                HueDirection::Shorter,
                true,
            )
            .to_alpha_color::<Srgb>()
            .premultiply();
            for (slot, &comp) in acc.iter_mut().zip(&pm.components) {
                *slot += f64::from(comp) * w;
            }
        }
    }
    unpremultiply_srgb(acc[0], acc[1], acc[2], acc[3]).components
}

#[test]
fn linear_2d_repeating_preserves_exact_triangular_and_trapezoidal_pdf_for_all_spans() {
    let d45 = std::f64::consts::FRAC_1_SQRT_2;

    // 1. 45deg square, repeating span = 0.22 (red [0, 0.11], blue [0.11, 0.22]):
    //    triangular PDF peak at t=0.5 sits inside red [0.44, 0.55], lifting red well above uniform 1D mean!
    let entries_22 = hard_pair(0.11, 0.22);
    let axis_len = 0.2 * d45 + 0.2 * d45;
    let avg_22 = average_linear_tile_2d(
        &entries_22,
        true,
        0.2,
        0.2,
        d45,
        -d45,
        axis_len,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    let ref_22 = reference_2d_quad(&entries_22, true, 256, |u, v| 0.5 * (u + (1.0 - v)));
    let avg_1d_22 = average_1d_interval(
        &entries_22,
        true,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (avg_22.components[0] - ref_22[0]).abs() < 0.004,
        "45deg repeating span=0.22 mismatch: got {:?} vs 256x256 ref {ref_22:?}",
        avg_22.components
    );
    assert!(
        (avg_22.components[0] - avg_1d_22.components[0]).abs() > 0.02,
        "45deg repeating span=0.22 must differ from uniform 1D average ({:?}), got {:?}",
        avg_1d_22.components,
        avg_22.components
    );

    // 2. Non-square trapezoidal PDF (p=0.1, q=0.9), repeating span=0.25, 10% red duty -> exact 0.0868056 red.
    let entries_10 = hard_pair(0.025, 0.25);
    let avg_trap = average_linear_tile_2d(
        &entries_10,
        true,
        0.1,
        0.9,
        d45,
        -d45,
        0.1 * d45 + 0.9 * d45,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (avg_trap.components[0] - 0.0868056).abs() < 1e-4,
        "trapezoidal PDF (p=0.1, q=0.9, span=0.25) expected ~0.0868056 red, got {:?}",
        avg_trap.components
    );

    // 3. Repeating span=0.20 (5 periods) matches 256x256 2D quadrature.
    let entries_20 = hard_pair(0.05, 0.20);
    let avg_20 = average_linear_tile_2d(
        &entries_20,
        true,
        0.2,
        0.2,
        d45,
        -d45,
        axis_len,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    let ref_20 = reference_2d_quad(&entries_20, true, 256, |u, v| 0.5 * (u + (1.0 - v)));
    assert!(
        (avg_20.components[0] - ref_20[0]).abs() < 0.005,
        "span=0.20 mismatch: got {:?} vs 256x256 ref {ref_20:?}",
        avg_20.components
    );

    // 4. Huge cycle counts (span=1e-6 and span=1e-10) execute in O(1) and converge cleanly to 50/50.
    for tiny in [1e-6_f64, 1e-10_f64] {
        let e = hard_pair(0.5 * tiny, tiny);
        let avg = average_linear_tile_2d(
            &e,
            true,
            0.2,
            0.2,
            d45,
            -d45,
            axis_len,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
        );
        assert!(
            (avg.components[0] - 0.5).abs() < 1e-3 && (avg.components[2] - 0.5).abs() < 1e-3,
            "tiny diagonal span={tiny} expected ~50/50, got {:?}",
            avg.components
        );
    }
}

#[test]
fn radial_2d_repeating_preserves_exact_disk_area_jacobian_and_far_off_tile_stability() {
    // 1. Exact Step 5 #1 repro: closest-side circle on 0.4x0.4px square (rx=ry=0.2),
    //    repeating 0%..2.5% red, 2.5%..25% blue (span=0.25).
    //    Notice corners extend to r = sqrt(2) > 1, so we verify against dense 256x256 quadrature AND
    //    explicitly verify exact red fraction differs substantially from unweighted 1D 10%!
    let tile = KurboRect::new(0.0, 0.0, 0.4, 0.4);
    let entries = hard_pair(0.025, 0.25);
    let avg = average_radial_tile_2d(
        &entries,
        true,
        tile,
        0.2,
        0.2,
        0.2,
        0.2,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    let ref_256 = reference_2d_quad(&entries, true, 256, |u, v| {
        let x = u * 0.4;
        let y = v * 0.4;
        ((x - 0.2) / 0.2).hypot((y - 0.2) / 0.2)
    });
    assert!(
        (avg.components[0] - ref_256[0]).abs() < 0.004,
        "radial 2D area-weighted average mismatch: got {:?} vs 256x256 ref {ref_256:?}",
        avg.components
    );
    // 1b. Farthest-corner circle (`rx = ry = 0.2 * sqrt(2)`, r ∈ [0, 1] strictly inside square):
    //     disk area weight differs strongly from unweighted 1D 10% mean while matching 256x256 quadrature.
    let r_fc = 0.2 * std::f64::consts::SQRT_2;
    let avg_fc = average_radial_tile_2d(
        &entries,
        true,
        tile,
        0.2,
        0.2,
        r_fc,
        r_fc,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    let ref_fc = reference_2d_quad(&entries, true, 256, |u, v| {
        let x = u * 0.4;
        let y = v * 0.4;
        ((x - 0.2) / r_fc).hypot((y - 0.2) / r_fc)
    });
    assert!(
        (avg_fc.components[0] - ref_fc[0]).abs() < 0.004,
        "farthest-corner radial 2D mismatch: got {:?} vs 256x256 ref {ref_fc:?}",
        avg_fc.components
    );
    assert!(
        (avg_fc.components[0] - 0.10).abs() > 0.005,
        "farthest-corner radial 2D (~0.0925) must differ from unweighted 1D 10% mean, got {:?}",
        avg_fc.components
    );

    // 1c. Farthest-corner circle with span=0.25 and 50/50 split (`red 0..12.5%, blue 12.5..25%`,
    //     4 periods across [0, 1]): exact 2D area weighting deviates noticeably from unweighted 50%!
    let entries_50 = hard_pair(0.125, 0.25);
    let avg_fc_50 = average_radial_tile_2d(
        &entries_50,
        true,
        tile,
        0.2,
        0.2,
        r_fc,
        r_fc,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    let ref_fc_50 = reference_2d_quad(&entries_50, true, 256, |u, v| {
        let x = u * 0.4;
        let y = v * 0.4;
        ((x - 0.2) / r_fc).hypot((y - 0.2) / r_fc)
    });
    assert!(
        (avg_fc_50.components[0] - ref_fc_50[0]).abs() < 0.004
            && (avg_fc_50.components[0] - 0.50).abs() > 0.015,
        "farthest-corner 50/50 radial 2D mismatch: got {:?} vs ref {ref_fc_50:?}",
        avg_fc_50.components
    );

    // 2. High-frequency (100 periods) and far-off-tile (cx = -1e7) zero cancellation.
    let entries_100 = hard_pair(0.0025, 0.01);
    let avg_100 = average_radial_tile_2d(
        &entries_100,
        true,
        tile,
        0.2,
        0.2,
        0.2,
        0.2,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (avg_100.components[0] - 0.25).abs() < 0.015,
        "100-period radial expected ~25% red, got {:?}",
        avg_100.components
    );

    let far = average_radial_tile_2d(
        &hard_pair(0.5, 1.0),
        true,
        KurboRect::new(0.0, 0.0, 0.4, 0.4),
        -1e7,
        0.2,
        1.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(far.components[3] > 0.99 && far.components[0].is_finite());
}

#[test]
fn conic_2d_repeating_preserves_exact_wedge_area_weight_and_off_center_accuracy() {
    // 1. Centered square from -22.5deg, red 0..45deg, blue 45..90deg (span=0.25):
    //    corner wedges vs edge wedges give exact tan(22.5deg) = sqrt(2) - 1 = 41.4214% red / 58.5786% blue!
    let tile = KurboRect::new(0.0, 0.0, 0.4, 0.4);
    let entries = hard_pair(0.125, 0.25);
    let avg = average_conic_tile_2d(
        &entries,
        true,
        tile,
        0.2,
        0.2,
        -22.5,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    let expected_red = (std::f64::consts::SQRT_2 - 1.0) as f32;
    assert!(
        (avg.components[0] - expected_red).abs() < 0.003
            && (avg.components[2] - (1.0 - expected_red)).abs() < 0.003,
        "centered square conic from -22.5deg span=0.25 expected exact 41.42% red / 58.58% blue, got {:?}",
        avg.components
    );

    // 2. Off-center `at 1% 50%` and far-off-tile `at -1e6px 50%` match 256x256 quadrature.
    let avg_off = average_conic_tile_2d(
        &entries,
        true,
        tile,
        0.004,
        0.2,
        0.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    let ref_off = reference_2d_quad(&entries, true, 256, |u, v| {
        let x = u * 0.4;
        let y = v * 0.4;
        (x - 0.004).atan2(-(y - 0.2)).to_degrees().rem_euclid(360.0) / 360.0
    });
    assert!(
        (avg_off.components[0] - ref_off[0]).abs() < 0.005,
        "off-center conic 2D mismatch: got {:?} vs ref {ref_off:?}",
        avg_off.components
    );

    let far = average_conic_tile_2d(
        &[
            ResolvedEntry {
                pos: 0.0,
                color: srgb(1.0, 0.0, 0.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: 1.0,
                color: srgb(0.0, 0.0, 1.0),
                hint_before: None,
            },
        ],
        false,
        tile,
        -1e6,
        0.2,
        0.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    // At +X direction (90deg = 0.25 turn), color should be 75% red / 25% blue.
    assert!(
        (far.components[0] - 0.75).abs() < 0.01 && (far.components[2] - 0.25).abs() < 0.01,
        "far-off-tile conic at -1e6 expected ~75% red / 25% blue, got {:?}",
        far.components
    );
}

#[test]
fn line_1d_du_weighted_fallbacks_match_dense_u_integration() {
    // 1. Asymmetric folded radial line: u_center = 0.2, a = 1.0, ds = 5.0 -> s0 = -1.0.
    let entries = hard_pair(0.25, 1.0);
    let rad_1d = average_radial_line_1d(
        &entries,
        true,
        1.0,
        -1.0,
        5.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    let mut ref_rad = [0.0_f64; 4];
    let n = 10_000usize;
    for k in 0..n {
        let u = (k as f64 + 0.5) / (n as f64);
        let t = 1.0_f64.hypot(-1.0 + u * 5.0);
        let pm = eval_wrapped_entries_at(
            &entries,
            true,
            t,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
            true,
        )
        .to_alpha_color::<Srgb>()
        .premultiply();
        for (slot, &comp) in ref_rad.iter_mut().zip(&pm.components) {
            *slot += f64::from(comp) / (n as f64);
        }
    }
    assert!(
        (rad_1d.components[0] - ref_rad[0] as f32).abs() < 0.005,
        "radial 1D du-weighted mismatch: got {:?} vs 10k-pt ref {ref_rad:?}",
        rad_1d.components
    );

    // 2. Near-midline conic (h_off = 0.05px on 100px tile): 99.9% of angular sweep sits near u=0.5,
    //    while 99% of pixel length sits on the flat red/blue tails! Uniform dt average would fail badly.
    let tile = KurboRect::new(0.0, 0.0, 100.0, 0.1);
    let conic_entries = vec![
        ResolvedEntry {
            pos: 0.0,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 0.5,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 0.5,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        },
    ];
    // Center at (10, 0) -> y_mid = 0.05 -> left side (x<10) has angle ~270deg (t~0.75 -> blue),
    // right side (x>10) has angle ~90deg (t~0.25 -> red); off-center cx=10 gives 10% blue / 90% red!
    let conic_1d = average_conic_line_1d(
        &conic_entries,
        false,
        tile,
        true,
        10.0,
        0.0,
        0.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (conic_1d.components[0] - 0.90).abs() < 0.005
            && (conic_1d.components[2] - 0.10).abs() < 0.005,
        "near-midline conic 1D du-weighted expected ~90% red / 10% blue, got {:?}",
        conic_1d.components
    );

    // Ensure no unused warning on Missing/Flags when validating wide-gamut entries.
    let _ = (Flags::from_missing(Missing::EMPTY), Missing::EMPTY);
}

#[test]
fn far_center_tiny_tiles_polar_longer_and_missing_hints_average_accurately() {
    // 1. Step 5 #1 #1 & Neon #2 #3: Far-center tiny conic tile (`at 33554432px 50%`, `1e-6 x 1e-6`)
    //    subtends ~3e-14 turns -> must return opaque ~25% red / 75% blue (NOT transparent!).
    let red_blue = vec![
        ResolvedEntry {
            pos: 0.0,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        },
    ];
    let tiny_conic_tile = KurboRect::new(0.0, 0.0, 1e-6, 1e-6);
    let far_tiny_conic = average_conic_tile_2d(
        &red_blue,
        false,
        tiny_conic_tile,
        33_554_432.0,
        0.5e-6,
        0.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        far_tiny_conic.components[3] > 0.99
            && (far_tiny_conic.components[0] - 0.25).abs() < 0.02
            && (far_tiny_conic.components[2] - 0.75).abs() < 0.02,
        "far-center tiny conic tile must return opaque ~25% red / 75% blue, got {:?}",
        far_tiny_conic.components
    );

    // 2. Far-center tiny radial tile where `t_max == t_min` due to f64 ULP -> opaque exact color!
    let far_tiny_rad = average_radial_tile_2d(
        &red_blue,
        false,
        KurboRect::new(0.0, 0.0, 1e-9, 1e-9),
        -1e8,
        -1e8,
        1.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        far_tiny_rad.components[3] > 0.99 && far_tiny_rad.components[2] > 0.99,
        "far-center tiny radial tile must stay opaque blue (NOT transparent), got {:?}",
        far_tiny_rad.components
    );

    // 3. Neon #1 #1 & Neon #2 #1: Equal-endpoint polar `HueDirection::Longer` traverses full 360deg
    //    rainbow (HSL red->red averages neutral gray 0.5, NOT pure red!), while Shorter/Increasing/Decreasing stay red.
    let red_red = vec![
        ResolvedEntry {
            pos: 0.0,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
    ];
    let lin_longer = average_1d_interval(
        &red_red,
        true,
        0.0,
        1.0,
        ColorSpaceTag::Hsl,
        HueDirection::Longer,
    );
    assert!(
        (lin_longer.components[0] - 0.5).abs() < 0.08
            && (lin_longer.components[1] - 0.5).abs() < 0.08
            && (lin_longer.components[2] - 0.5).abs() < 0.08,
        "HSL longer red->red linear average must integrate 360deg rainbow (~0.5 gray), got {:?}",
        lin_longer.components
    );
    let rad_longer = average_radial_tile_2d(
        &red_red,
        false,
        KurboRect::new(0.0, 0.0, 0.4, 0.4),
        0.2,
        0.2,
        0.2,
        0.2,
        ColorSpaceTag::Hsl,
        HueDirection::Longer,
    );
    assert!(
        rad_longer.components[1] > 0.25 && rad_longer.components[2] > 0.25,
        "HSL longer red->red radial average must integrate 360deg rainbow (not pure red), got {:?}",
        rad_longer.components
    );
    for const_hue in [
        HueDirection::Shorter,
        HueDirection::Increasing,
        HueDirection::Decreasing,
    ] {
        let stayed_red =
            average_1d_interval(&red_red, false, 0.0, 1.0, ColorSpaceTag::Hsl, const_hue);
        assert!(
            stayed_red.components[0] > 0.99 && stayed_red.components[1] < 0.01,
            "HSL {const_hue:?} red->red must remain pure red, got {:?}",
            stayed_red.components
        );
    }

    // 4. Degenerate 0% hint with `Missing` red channel carries forward neighbor red=0.8 in `gradient_avg`.
    let missing_end = DynamicColor {
        cs: ColorSpaceTag::Srgb,
        flags: Flags::from_missing(Missing::single(0)),
        components: [0.0, 0.2, 0.4, 1.0],
    };
    let deg_entries = vec![
        ResolvedEntry {
            pos: 0.0,
            color: srgb(0.8, 0.2, 0.4),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: missing_end,
            hint_before: Some(0.0),
        },
    ];
    let deg_avg = average_1d_interval(
        &deg_entries,
        false,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (deg_avg.components[0] - 0.8).abs() < 0.01,
        "0% hint with Missing component must carry forward red=0.8 in gradient_avg, got {:?}",
        deg_avg.components
    );
}

#[test]
fn r11_conic_far_seam_wrapping_and_radial_missing_outer_pad_average() {
    let red = srgb(1.0, 0.0, 0.0);
    let blue = srgb(0.0, 0.0, 1.0);
    let rb = vec![
        ResolvedEntry {
            pos: 0.0,
            color: red,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: blue,
            hint_before: None,
        },
    ];

    // 1. Cluster E1 Case A: far-center tiny conic straddling 0deg/360deg seam (50/50 purple, NOT red).
    let avg_a = average_conic_tile_2d(
        &rb,
        false,
        KurboRect::new(0.0, 0.0, 4e-5, 2.4e-5),
        2e-5,
        33_554_432.0,
        0.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (avg_a.components[0] - 0.5).abs() < 0.02 && (avg_a.components[2] - 0.5).abs() < 0.02,
        "far conic seam Case A must be 50/50 purple, got {:?}",
        avg_a.components
    );

    // 2. Cluster E1 Case B: asymmetric seam split (20% blue / 80% red, u_min=-9.486e-13, u_max=+3.79e-12).
    let avg_b = average_conic_tile_2d(
        &rb,
        false,
        KurboRect::new(0.0, 0.0, 1e-3, 6e-4),
        2e-4,
        33_554_432.0,
        0.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (avg_b.components[0] - 0.8).abs() < 0.02 && (avg_b.components[2] - 0.2).abs() < 0.02,
        "far conic seam Case B must be 80% red / 20% blue, got {:?}",
        avg_b.components
    );

    // 3. Cluster E1 Ultra-far ULP seam split (`average_conic_unwrapped_range` with -5e-17..+5e-17).
    let avg_ultra = average_conic_unwrapped_range(
        &rb,
        false,
        -5e-17,
        5e-17,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (avg_ultra.components[0] - 0.5).abs() < 0.02
            && (avg_ultra.components[2] - 0.5).abs() < 0.02,
        "ultra-far unwrapped conic range must be 50/50 purple, got {:?}",
        avg_ultra.components
    );

    // 4. Cluster E1 sibling: `average_conic_segment_1d` with dt_turn ~ 4e-13 crossing seam.
    let seg_avg = average_conic_segment_1d(
        &rb,
        false,
        (-4e-5, 0.0),
        (4e-5, 0.0),
        0.0,
        33_554_432.0,
        0.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (seg_avg.components[0] - 0.5).abs() < 0.02 && (seg_avg.components[2] - 0.5).abs() < 0.02,
        "far conic segment crossing 0/360 seam must be 50/50 purple, got {:?}",
        seg_avg.components
    );

    // 5. Cluster A: `average_radial_tile_2d` carries forward missing red on exterior pad (solid red, NOT dark).
    let missing_r = DynamicColor {
        cs: ColorSpaceTag::Srgb,
        flags: Flags::from_missing(Missing::single(0)),
        components: [0.0, 0.0, 0.0, 1.0],
    };
    let rad_missing = vec![
        ResolvedEntry {
            pos: 0.0,
            color: red,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: missing_r,
            hint_before: None,
        },
    ];
    let rad_avg = average_radial_tile_2d(
        &rad_missing,
        false,
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        100.0,
        100.0,
        100.0,
        100.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        rad_avg.components[0] > 0.99
            && rad_avg.components[1] < 0.01
            && rad_avg.components[2] < 0.01,
        "radial 2D average with missing red endpoint must stay solid red across interior + exterior pad, got {:?}",
        rad_avg.components
    );
}
