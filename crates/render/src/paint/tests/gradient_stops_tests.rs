use super::*;

fn srgb(r: f32, g: f32, b: f32) -> DynamicColor {
    DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new([r, g, b, 1.0]))
}

fn p3(r: f32, g: f32, b: f32) -> DynamicColor {
    DynamicColor {
        cs: ColorSpaceTag::DisplayP3,
        flags: Flags::from_missing(Missing::EMPTY),
        components: [r, g, b, 1.0],
    }
}

#[test]
fn polar_longer_lowers_losslessly_in_declared_color_space_without_srgb_clamping() {
    let entries = vec![
        ResolvedEntry {
            pos: 0.0,
            color: p3(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: p3(0.0, 1.0, 0.0),
            hint_before: None,
        },
    ];
    let (stops, cs, hue) = materialize_stops_for_range(
        &entries,
        0.0,
        1.0,
        ColorSpaceTag::Oklch,
        HueDirection::Longer,
        true,
        true,
    );
    assert_eq!(cs, ColorSpaceTag::Oklch);
    assert_eq!(hue, HueDirection::Shorter);
    assert!(stops.len() >= 9, "expected >= 9 stops, got {}", stops.len());
    for stop in stops.iter() {
        assert_eq!(stop.color.cs, ColorSpaceTag::Oklch);
    }
    let srgb_green_c = srgb(0.0, 1.0, 0.0).convert(ColorSpaceTag::Oklch).components[1];
    let last_c = stops.last().expect("last").color.components[1];
    assert!(
        last_c > srgb_green_c + 0.02,
        "DisplayP3 chroma {last_c} should exceed sRGB green chroma {srgb_green_c}"
    );
    for win in stops.windows(2) {
        let dh = (win[1].color.components[2] - win[0].color.components[2]).abs();
        assert!(dh <= 46.0, "step hue delta {dh} exceeded 45deg");
    }
}

#[test]
fn extreme_color_hint_hits_exact_midpoint_at_1_percent() {
    let entries = vec![
        ResolvedEntry {
            pos: 0.0,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: Some(0.01),
        },
    ];
    let (stops, _, _) = materialize_stops_for_range(
        &entries,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        true,
        true,
    );
    let at_hint = stops
        .iter()
        .find(|s| (s.offset - 0.01).abs() < 1e-4)
        .expect("exact hint midpoint stop at offset 0.01");
    assert!(
        (at_hint.color.components[0] - 0.5).abs() < 0.02
            && (at_hint.color.components[2] - 0.5).abs() < 0.02,
        "expected ~0.5 purple at 1% hint, got {:?}",
        at_hint.color.components
    );
}

#[test]
fn average_1d_and_diagonal_2d_handle_visible_domains_tiny_spans_and_narrow_bands() {
    let entries = vec![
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
        ResolvedEntry {
            pos: 1.0,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 2.0,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        },
    ];
    // Visible [0, 16.97] covers ~8.5 red/blue periods -> ~50/50 purple.
    let multi = average_1d_interval(
        &entries,
        true,
        0.0,
        16.97,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (multi.components[0] - 0.5).abs() < 0.08 && (multi.components[2] - 0.5).abs() < 0.08,
        "expected balanced purple over [0, 16.97], got {:?}",
        multi.components
    );

    // Visible [0, 1] with span = 2.0 stays strictly inside red half -> 100% red.
    let red_only = average_1d_interval(
        &entries,
        true,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        red_only.components[0] > 0.99 && red_only.components[2] < 0.01,
        "expected pure red over [0, 1], got {:?}",
        red_only.components
    );

    // Tiny positive repeating periods (2.54e-7 and 5e-10) must average ~50/50 purple, not blue or transparent.
    for tiny_span in [2.54e-7_f64, 5e-10_f64] {
        let tiny_entries = vec![
            ResolvedEntry {
                pos: 0.0,
                color: srgb(1.0, 0.0, 0.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: tiny_span,
                color: srgb(0.0, 0.0, 1.0),
                hint_before: None,
            },
        ];
        let tiny_avg = average_1d_interval(
            &tiny_entries,
            true,
            0.0,
            1.0,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
        );
        assert!(
            (tiny_avg.components[0] - 0.5).abs() < 0.02
                && (tiny_avg.components[2] - 0.5).abs() < 0.02
                && tiny_avg.components[3] > 0.99,
            "tiny repeating span {tiny_span} must average ~50/50 purple, got {:?}",
            tiny_avg.components
        );
    }

    // 16 narrow 1% red bands centered at (i + 0.5)/16 on blue background:
    // both 1D axis-aligned AND 45deg diagonal 2D integration must yield exact 16% red / 84% blue.
    let mut narrow = Vec::new();
    let mut cursor = 0.0_f64;
    for i in 0..16 {
        let center = (i as f64 + 0.5) / 16.0;
        let lo = center - 0.005;
        let hi = center + 0.005;
        narrow.push(ResolvedEntry {
            pos: cursor,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        });
        narrow.push(ResolvedEntry {
            pos: lo,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        });
        narrow.push(ResolvedEntry {
            pos: lo,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        });
        narrow.push(ResolvedEntry {
            pos: hi,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        });
        narrow.push(ResolvedEntry {
            pos: hi,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        });
        cursor = hi;
    }
    narrow.push(ResolvedEntry {
        pos: 1.0,
        color: srgb(0.0, 0.0, 1.0),
        hint_before: None,
    });
    let narrow_avg = average_1d_interval(
        &narrow,
        false,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (narrow_avg.components[0] - 0.16).abs() < 0.01
            && (narrow_avg.components[2] - 0.84).abs() < 0.01,
        "expected exact 16% red / 84% blue for 16x1% narrow bands, got {:?}",
        narrow_avg.components
    );

    let d45 = std::f64::consts::FRAC_1_SQRT_2;
    let axis_len = 0.2 * d45 + 0.2 * d45;
    let diag_avg = average_linear_tile_2d(
        &narrow,
        false,
        0.2,
        0.2,
        d45,
        -d45,
        axis_len,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        (diag_avg.components[0] - 0.16).abs() < 0.01
            && (diag_avg.components[2] - 0.84).abs() < 0.01,
        "expected exact 16% red / 84% blue for 45deg diagonal narrow bands (no 8x8 aliasing), got {:?}",
        diag_avg.components
    );

    // Single 1% red band at center (t=0.5) has ~2x area weight vs 1D (triangular PDF peak = 2.0),
    // while at corner (t=0.05) it has ~0.2x weight (triangular PDF = 0.2).
    let band_at = |center: f64| {
        vec![
            ResolvedEntry {
                pos: 0.0,
                color: srgb(0.0, 0.0, 1.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: center - 0.005,
                color: srgb(0.0, 0.0, 1.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: center - 0.005,
                color: srgb(1.0, 0.0, 0.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: center + 0.005,
                color: srgb(1.0, 0.0, 0.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: center + 0.005,
                color: srgb(0.0, 0.0, 1.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: 1.0,
                color: srgb(0.0, 0.0, 1.0),
                hint_before: None,
            },
        ]
    };
    let center_red = average_linear_tile_2d(
        &band_at(0.5),
        false,
        0.2,
        0.2,
        d45,
        -d45,
        axis_len,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    )
    .components[0];
    let corner_red = average_linear_tile_2d(
        &band_at(0.05),
        false,
        0.2,
        0.2,
        d45,
        -d45,
        axis_len,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    )
    .components[0];
    assert!(
        (center_red - 0.0199).abs() < 0.002 && (corner_red - 0.002).abs() < 0.001,
        "45deg triangular PDF must weight center ~0.0199 vs corner ~0.002, got center={center_red} corner={corner_red}"
    );
}

#[test]
fn materialize_stops_for_range_is_scale_invariant_for_sub_nanoscale_spans() {
    let span = 5e-10_f64;
    let entries = vec![
        ResolvedEntry {
            pos: 0.0,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 0.5 * span,
            color: srgb(0.0, 1.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: span,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        },
    ];
    let (stops, _, _) = materialize_stops_for_range(
        &entries,
        0.0,
        span,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        false,
        false,
    );
    assert_eq!(
        stops.len(),
        3,
        "expected exact 3 stops at 0/0.5/1, got {stops:?}"
    );
    assert!((stops[0].offset - 0.0).abs() < 1e-6);
    assert!((stops[1].offset - 0.5).abs() < 1e-6);
    assert!((stops[2].offset - 1.0).abs() < 1e-6);

    // Pure zero-span hard stop `[(0.25, red), (0.25, blue)]` must absorb f64 rounding ULPs on both sides.
    let zero_span_hard = vec![
        ResolvedEntry {
            pos: 0.25,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 0.25,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        },
    ];
    let right_c = eval_entries_at(
        &zero_span_hard,
        0.25 - 1e-15,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        true,
    );
    let left_c = eval_entries_at(
        &zero_span_hard,
        0.25 + 1e-15,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        false,
    );
    assert!(
        right_c.components[2] > 0.99 && left_c.components[0] > 0.99,
        "zero-span hard stop must honor tie direction across f64 ULPs: right={:?} left={:?}",
        right_c.components,
        left_c.components
    );

    // 3. Large normalized stop position (P = 28203328 / 3 = 9.4e6, ULP = 1.86e-9 > 1e-9):
    //    `eval_entries_at` must scale `tie_eps` upward with `pos_scale` so ±1 ULP still hits the hard-stop cluster!
    let p_huge = 28_203_328.0_f64 / 3.0;
    let huge_entries = vec![
        ResolvedEntry {
            pos: 0.0,
            color: srgb(1.0, 0.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: p_huge,
            color: srgb(0.0, 1.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: p_huge,
            color: srgb(0.0, 0.0, 1.0),
            hint_before: None,
        },
    ];
    let t_ulp_below = p_huge - 1.862645149230957e-9;
    let huge_right = eval_entries_at(
        &huge_entries,
        t_ulp_below,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        true,
    );
    let huge_left = eval_entries_at(
        &huge_entries,
        t_ulp_below,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        false,
    );
    assert!(
        huge_right.components[2] > 0.99 && huge_left.components[1] > 0.99,
        "huge normalized hard stop (P={p_huge}) must honor tie direction across f64 ULP: right={:?} left={:?}",
        huge_right.components,
        huge_left.components
    );

    // 4. Degenerate 0%/100% hint with CSS Color 4 `none` missing component carries forward from neighbor!
    let missing_c = DynamicColor {
        cs: ColorSpaceTag::Srgb,
        flags: Flags::from_missing(Missing::single(0)),
        components: [0.0, 0.2, 0.4, 1.0],
    };
    let solid_c = srgb(0.8, 0.2, 0.4);
    let carry_0 = degenerate_hint_color(
        solid_c,
        missing_c,
        Some(0.0),
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    )
    .expect("0% degenerate hint");
    assert!(
        (carry_0.components[0] - 0.8).abs() < 1e-4,
        "0% hint on Missing stop must carry forward red=0.8 from neighbor, got {:?}",
        carry_0.components
    );
    let carry_100 = degenerate_hint_color(
        missing_c,
        solid_c,
        Some(1.0),
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    )
    .expect("100% degenerate hint");
    assert!(
        (carry_100.components[0] - 0.8).abs() < 1e-4,
        "100% hint on Missing stop must carry forward red=0.8 from neighbor, got {:?}",
        carry_100.components
    );
}

#[test]
fn r11_srgb_missing_carry_forward_outer_pad_and_macroscopic_polar_seam_fallback() {
    // 1. Cluster A: `linear-gradient(in srgb, rgb(255 0 0), color(srgb none 0 0))` resolves missing red to 1.0!
    let red = srgb(1.0, 0.0, 0.0);
    let blue = srgb(0.0, 0.0, 1.0);
    let missing_r = DynamicColor {
        cs: ColorSpaceTag::Srgb,
        flags: Flags::from_missing(Missing::single(0)),
        components: [0.0, 0.0, 0.0, 1.0],
    };
    let pair = vec![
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
    let (stops_pair, cs_pair, _) = materialize_stops_for_range(
        &pair,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        false,
        false,
    );
    assert_eq!(cs_pair, ColorSpaceTag::Srgb);
    for st in stops_pair.iter() {
        assert_eq!(
            st.color.flags.missing(),
            Missing::EMPTY,
            "sRGB materialized stop must clear resolved Missing bit"
        );
        let rgba = st.color.to_alpha_color::<Srgb>().components;
        assert!(
            rgba[0] > 0.99 && rgba[1] < 0.01 && rgba[2] < 0.01,
            "sRGB none red must carry forward from red stop, got {rgba:?}"
        );
    }

    // 2. Cluster A: 3-stop `red 0%, color(srgb none 0 0) 50%, blue 100%` splits cleanly at 0.5 into red | black.
    let triple = vec![
        ResolvedEntry {
            pos: 0.0,
            color: red,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 0.5,
            color: missing_r,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: blue,
            hint_before: None,
        },
    ];
    let (stops_tri, _, _) = materialize_stops_for_range(
        &triple,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        false,
        false,
    );
    let at_half: Vec<[f32; 4]> = stops_tri
        .iter()
        .filter(|s| (s.offset - 0.5).abs() < 1e-5)
        .map(|s| s.color.to_alpha_color::<Srgb>().components)
        .collect();
    assert!(
        at_half.len() == 2 && at_half[0][0] > 0.99 && at_half[1][0] < 0.01 && at_half[1][2] < 0.01,
        "triple sRGB missing stop at 0.5 must split into red | black, got {at_half:?}"
    );

    // 3. Cluster A: Outer pad in sRGB & Oklch carries forward resolved neighbor color, while zero-width edge hard stop / single stop stays 0.
    let (stops_pad, _, _) = materialize_stops_for_range(
        &pair,
        0.0,
        256.0 / 255.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        false,
        true,
    );
    let pad_rgba = stops_pad
        .last()
        .unwrap()
        .color
        .to_alpha_color::<Srgb>()
        .components;
    assert!(
        pad_rgba[0] > 0.99 && pad_rgba[1] < 0.01,
        "trailing pad of [red 0%, srgb(none 0 0) 100%] must carry red, got {pad_rgba:?}"
    );
    let oklch_missing = DynamicColor {
        cs: ColorSpaceTag::Oklch,
        flags: Flags::from_missing(Missing::single(0)),
        components: [0.0, 0.0, 0.0, 1.0],
    };
    let oklch_pair = vec![
        ResolvedEntry {
            pos: 0.0,
            color: red,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: oklch_missing,
            hint_before: None,
        },
    ];
    let oklch_pad = resolve_edge_pad_color(&oklch_pair, false, ColorSpaceTag::Oklch)
        .to_alpha_color::<Srgb>()
        .components;
    assert!(
        oklch_pad[0] > 0.45 && oklch_pad[1] > 0.45 && oklch_pad[2] > 0.45,
        "Oklch trailing pad with missing L must carry red's lightness (~gray, not black), got {oklch_pad:?}"
    );
    let edge_hard = vec![
        ResolvedEntry {
            pos: 0.0,
            color: red,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: red,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: missing_r,
            hint_before: None,
        },
    ];
    let edge_hard_pad = resolve_edge_pad_color(&edge_hard, false, ColorSpaceTag::Srgb)
        .to_alpha_color::<Srgb>()
        .components;
    assert!(
        edge_hard_pad[0] < 0.01 && edge_hard_pad[1] < 0.01 && edge_hard_pad[2] < 0.01,
        "zero-width edge hard stop with missing red must resolve exterior pad to black, got {edge_hard_pad:?}"
    );
    let single = vec![ResolvedEntry {
        pos: 0.5,
        color: missing_r,
        hint_before: None,
    }];
    let single_pad = resolve_edge_pad_color(&single, true, ColorSpaceTag::Srgb)
        .to_alpha_color::<Srgb>()
        .components;
    assert!(single_pad[0] < 0.01 && single_pad[1] < 0.01 && single_pad[2] < 0.01);

    // 4. Cluster E4: Macroscopic repeating `oklch longer hue` with sub-1e-7 dropped stop falls back to Oklab (NOT None/Solid).
    let macro_entries = vec![
        ResolvedEntry {
            pos: 0.0,
            color: red,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1e-6,
            color: srgb(0.0, 1.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 5e-6,
            color: blue,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 40.0,
            color: srgb(1.0, 1.0, 0.0),
            hint_before: None,
        },
    ];
    let projected = project_nonlinear_stops_1d(
        &macro_entries,
        true,
        ColorSpaceTag::Oklch,
        HueDirection::Longer,
        &[2.5e-7],
        false,
        false,
        0.5,
        &[],
        |u| 20.0 * u,
    );
    let (stops_macro, cs_macro) =
        projected.expect("macroscopic repeating polar must NOT collapse to None");
    assert_eq!(cs_macro, ColorSpaceTag::Oklab);
    assert!(stops_macro.len() >= 10);

    // 5. Cluster E4: `resample_nonlinear_1d_bounded` on conic crossing 0deg/360deg seam bisects the seam cleanly.
    let seam_entries = vec![
        ResolvedEntry {
            pos: 0.0,
            color: red,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 0.5,
            color: srgb(0.0, 1.0, 0.0),
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: blue,
            hint_before: None,
        },
    ];
    let (seam_stops, seam_cs) = resample_nonlinear_1d_bounded(
        &seam_entries,
        false,
        ColorSpaceTag::Oklch,
        HueDirection::Longer,
        true,
        &[],
        &[],
        &|u| (0.98 + 0.04 * u).rem_euclid(1.0),
    );
    assert_eq!(seam_cs, ColorSpaceTag::Oklab);
    // Seam is at u = 0.5: no stop should pick up green (0.5) from backwards 359-deg complement averaging!
    for st in &seam_stops {
        let rgba = st.color.to_alpha_color::<Srgb>().components;
        assert!(
            rgba[1] < 0.25,
            "conic seam bisection must never average backwards through green at 50%, got {rgba:?} at u={}",
            st.offset
        );
    }
}

#[test]
fn c18_exact_hint_curve_1e6_and_hint_feature_span() {
    use super::super::PaintScale;
    use super::super::gradient_subdiv::{far_radial_sagitta_ok, min_feature_span_in_range};

    // 1. Near-zero hint 1e-6 (0.0001%) follows exact CSS curve x^(ln(0.5)/ln(1e-6)), NOT degenerate 1.0!
    let u_10 = eval_hint_progress(0.1, Some(1e-6));
    let expect_10 = 0.1_f64.powf((0.5_f64).ln() / (1e-6_f64).ln());
    assert!(
        (u_10 - expect_10).abs() < 1e-12 && (u_10 - 0.8908987).abs() < 1e-4,
        "h=1e-6 at x=0.1 must evaluate to ~0.8909 (not 1.0), got {u_10}"
    );
    assert_eq!(eval_hint_progress(0.1, Some(0.0)), 1.0);
    assert_eq!(eval_hint_progress(0.9, Some(1.0)), 0.0);

    // 2. Materialized steep hints (h = 1e-6 and h = 1 - 1e-6) stay within 2.5/255 across [0.001..0.999].
    let red = srgb(1.0, 0.0, 0.0);
    let blue = srgb(0.0, 0.0, 1.0);
    for h in [1e-6_f64, 1.0 - 1e-6_f64] {
        let entries = [
            ResolvedEntry {
                pos: 0.0,
                color: red,
                hint_before: None,
            },
            ResolvedEntry {
                pos: 1.0,
                color: blue,
                hint_before: Some(h),
            },
        ];
        let (stops, _, _) = materialize_stops_for_range(
            &entries,
            0.0,
            1.0,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
            false,
            false,
        );
        let mut max_err = 0.0_f64;
        for step in 1..1000 {
            let x = f64::from(step) / 1000.0;
            let expected_u = eval_hint_progress(x, Some(h));
            let xf = x as f32;
            let idx = stops
                .partition_point(|s| s.offset < xf)
                .clamp(1, stops.len() - 1);
            let s0 = stops[idx - 1];
            let s1 = stops[idx];
            let frac = if s1.offset > s0.offset {
                f64::from((xf - s0.offset) / (s1.offset - s0.offset)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let b0 = f64::from(s0.color.to_alpha_color::<Srgb>().components[2]);
            let b1 = f64::from(s1.color.to_alpha_color::<Srgb>().components[2]);
            let interp_b = b0 + (b1 - b0) * frac;
            max_err = max_err.max((interp_b - expected_u).abs());
        }
        assert!(
            max_err <= 2.5 / 255.0,
            "materialized steep hint h={h} max error {:.3}/255 exceeded 2.5/255",
            max_err * 255.0
        );
    }

    // 3. min_feature_span_in_range folds steep hint knee locally without over-shrinking gentle tail.
    let hint_entries = [
        ResolvedEntry {
            pos: 0.0,
            color: red,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 10.0 / 360.0,
            color: blue,
            hint_before: Some(0.001 / 360.0),
        },
    ];
    let knee_span = min_feature_span_in_range(&hint_entries, 0.0, 0.01 / 360.0).expect("knee");
    assert!(
        knee_span <= 6e-6,
        "knee range [0deg, 0.01deg] with 0.001deg hint must report tight feature span <= 6e-6, got {knee_span}"
    );
    let tail_span =
        min_feature_span_in_range(&hint_entries, 2.0 / 360.0, 10.0 / 360.0).expect("tail");
    assert!(
        (tail_span - 10.0 / 360.0).abs() < 1e-6,
        "gentle tail [2deg, 10deg] must keep full segment span ~10/360, got {tail_span}"
    );

    // 4. far_radial_sagitta_ok rejects repeating radial with steep 0.001% hint when sagitta exceeds knee.
    let rep_hint_entries = [
        ResolvedEntry {
            pos: 0.0,
            color: red,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 0.5,
            color: blue,
            hint_before: Some(0.00001),
        },
        ResolvedEntry {
            pos: 1.0,
            color: red,
            hint_before: None,
        },
    ];
    assert!(
        !far_radial_sagitta_ok(
            0.005,
            1.0,
            400.0,
            400.0,
            1.0,
            0.0,
            true,
            &rep_hint_entries,
            0.0,
            1.0,
            PaintScale::IDENTITY,
        ),
        "far_radial_sagitta_ok must reject repeating radial whose sagitta (2px) blows past a 0.001% hint knee"
    );
}

#[test]
fn c19_hint_error_under_2_u8_across_full_domain() {
    let red = DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new([1.0, 0.0, 0.0, 1.0]));
    let blue = DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new([0.0, 0.0, 1.0, 1.0]));

    for (h, bound) in [
        (1e-6_f64, 2.0 / 255.0),
        (1e-4, 2.0 / 255.0),
        (1e-3, 2.0 / 255.0),
        (0.01, 2.0 / 255.0),
        (0.05, 2.0 / 255.0),
        (0.15, 2.0 / 255.0),
        (0.25, 2.0 / 255.0),
        (0.35, 2.0 / 255.0),
        (0.65, 2.0 / 255.0),
        (0.85, 2.0 / 255.0),
        (0.999, 2.0 / 255.0),
        (0.9999, 2.0 / 255.0),
        // `1 - 1e-6` sits at the irreducible `f32` `ColorStop.offset` ULP floor near 1.0 (~4.3/255).
        (1.0 - 1e-6, 5.0 / 255.0),
    ] {
        let entries = [
            ResolvedEntry {
                pos: 0.0,
                color: red,
                hint_before: None,
            },
            ResolvedEntry {
                pos: 1.0,
                color: blue,
                hint_before: Some(h),
            },
        ];
        let (stops, _, _) = materialize_stops_for_range(
            &entries,
            0.0,
            1.0,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
            false,
            false,
        );
        let p = (0.5_f64).ln() / h.ln();
        let mut max_err = 0.0_f64;
        for w in stops.windows(2) {
            let x0 = f64::from(w[0].offset);
            let x1 = f64::from(w[1].offset);
            if x1 <= x0 + 1e-12 {
                continue;
            }
            let y0 = f64::from(w[0].color.to_alpha_color::<Srgb>().components[2]);
            let y1 = f64::from(w[1].color.to_alpha_color::<Srgb>().components[2]);
            let slope = (y1 - y0) / (x1 - x0);
            // Analytical extremum of x^p - lerp on [x0, x1] occurs at p * x^(p-1) = slope.
            let x_star = if (p - 1.0).abs() > 1e-9 && slope > 0.0 {
                (slope / p).powf(1.0 / (p - 1.0)).clamp(x0, x1)
            } else {
                0.5 * (x0 + x1)
            };
            for x in [x0, x_star, 0.5 * (x0 + x1), x1] {
                let exact = x.powf(p);
                let approx = y0 + slope * (x - x0);
                max_err = max_err.max((exact - approx).abs());
            }
        }
        assert!(
            max_err < bound,
            "CSS hint h={h} analytical max error {:.3}/255 exceeded {:.1}/255",
            max_err * 255.0,
            bound * 255.0
        );
    }
}
