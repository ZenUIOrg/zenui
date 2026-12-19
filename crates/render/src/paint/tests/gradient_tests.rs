use super::*;

#[test]
fn axis_tiles_seamless_preserves_space_gaps_and_collapses_truncated_x_with_seamless_y() {
    // `Space` with tile=1000, origin=2001 has a real 1px gap (coverage = 0.999001) and must NOT be marked seamless.
    let spaced = tile_positions(
        0.0,
        1000.0,
        0.0,
        2001.0,
        0.0,
        2001.0,
        BackgroundRepeatAxis::Space,
    );
    assert!(
        !spaced.seamless,
        "Space axis with 1px gap must not be seamless"
    );
    assert!(!spaced.truncated);
    assert_eq!(spaced.spans.len(), 2);
    assert!((spaced.spans[1].0 - 1001.0).abs() < 1e-6);

    let mut scene = vello_gpu::Scene::new(100, 100);
    let mut budget = 1000usize;
    let full_y = AxisTiles::full(0.0, 100.0);
    fill_solid_bands(
        &mut scene,
        AlphaColor::<Srgb>::new([1.0, 0.0, 0.0, 1.0]),
        &spaced,
        &full_y,
        KurboRect::new(0.0, 0.0, 2001.0, 100.0),
        PaintScale::IDENTITY,
        Affine::IDENTITY,
        &mut budget,
    );
    // Must emit 2 distinct vertical strips (preserving the 1px gap), NOT collapse to 1 rect!
    assert_eq!(budget, 998);

    // Truncated X + seamless Y (200 spans) must collapse to a single rect (budget -= 1, not 200).
    let trunc_x = AxisTiles {
        spans: vec![(0.0, 100.0)],
        truncated: true,
        seamless: true,
        coverage: 1.0,
    };
    let seamless_y = AxisTiles {
        spans: (0..200).map(|i| (i as f64, 1.0)).collect(),
        truncated: false,
        seamless: true,
        coverage: 1.0,
    };
    let mut budget2 = 1000usize;
    fill_solid_bands(
        &mut scene,
        AlphaColor::<Srgb>::new([0.0, 0.0, 1.0, 1.0]),
        &trunc_x,
        &seamless_y,
        KurboRect::new(0.0, 0.0, 100.0, 200.0),
        PaintScale::IDENTITY,
        Affine::IDENTITY,
        &mut budget2,
    );
    assert_eq!(
        budget2, 999,
        "truncated X + seamless Y must collapse to 1 rect"
    );

    // Scale-invariant `tile_positions`: tiny logical tile `2^-20` under huge composed scale
    // must still emit valid tiles instead of being discarded by `<= 1e-9` or `<= 1e-6`!
    let tiny_sz = 2.0_f64.powi(-20);
    let tiny_tiles = tile_positions(
        0.0,
        tiny_sz,
        0.0,
        5.0 * tiny_sz,
        0.0,
        5.0 * tiny_sz,
        BackgroundRepeatAxis::Repeat,
    );
    assert_eq!(tiny_tiles.spans.len(), 5);
    assert!(!tiny_tiles.truncated && tiny_tiles.seamless);

    // Cluster C1: `anchor_tile_repeat_xf` translates huge negative origin into O(1) distance from cull_center.
    let anchored_id = anchor_tile_repeat_xf(Affine::IDENTITY, -33_554_432.0, 10.0, 400.0, true);
    let mapped = anchored_id.inverse() * vello_gpu::kurbo::Point::new(400.0, 0.0);
    assert!(
        (mapped.x - (-33_554_432.0)).abs() <= 10.0,
        "identity tile_repeat_gradient must anchor within 1 period of cull center, got {}",
        mapped.x + 33_554_432.0
    );
    let rescaled_xf = Affine::translate((-33_554_432.0, 0.0)) * Affine::scale(1e-4);
    let anchored_rs = anchor_tile_repeat_xf(rescaled_xf, -33_554_432.0, 1e-4, 400.0, true);
    let local_u = (anchored_rs.inverse() * vello_gpu::kurbo::Point::new(400.0, 0.0)).x;
    assert!(
        (0.0..=1.0).contains(&local_u),
        "rescaled tile_repeat_gradient must land in [0, 1] at cull center, got {local_u}"
    );

    // Cluster F4: `tile_positions` avoids i64 saturation on 1e20+ ratios for both Space and Repeat.
    let space_huge = tile_positions(
        0.0,
        1e-30,
        0.0,
        100.0,
        0.0,
        100.0,
        BackgroundRepeatAxis::Space,
    );
    assert!(
        space_huge.truncated && space_huge.seamless && (space_huge.coverage - 1.0).abs() < 1e-6,
        "Space with 1e32 visible tiles must truncate with seamless=true, coverage=1.0, got trunc={} seamless={} cov={}",
        space_huge.truncated,
        space_huge.seamless,
        space_huge.coverage
    );
    let space_large_origin =
        tile_positions(0.0, 1.0, 0.0, 1e20, 0.0, 100.0, BackgroundRepeatAxis::Space);
    assert!(
        !space_large_origin.truncated
            && space_large_origin.seamless
            && (space_large_origin.coverage - 1.0).abs() < 1e-6
            && space_large_origin.spans.len() == 100
    );
    let rep_huge = tile_positions(
        -1e20,
        1.0,
        -1e20,
        100.0,
        0.0,
        100.0,
        BackgroundRepeatAxis::Repeat,
    );
    assert!(rep_huge.truncated && rep_huge.seamless);
}

#[test]
fn r12_emit_adaptive_conic_subdivs_exact_quad_count_and_strict_budget_invariant() {
    use super::super::gradient_subdiv::AdaptivePlan;
    use zenui_style::cascade::{
        ColorRgba, FixedDeg, FixedPx, GradientColorInterpolation, GradientStopColor,
        GradientStopItem, GradientStopPos, ObjectPositionVal,
    };
    let image = BackgroundImageLayer::ConicGradient {
        repeating: true,
        from_angle: FixedDeg::ZERO,
        center: ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-715_797.5)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(400.0)),
        },
        interpolation: GradientColorInterpolation::default(),
        stops: vec![
            GradientStopItem::ColorStop {
                color: GradientStopColor::srgb(ColorRgba([255, 0, 0, 255])),
                position: Some(GradientStopPos::Percent(FixedPercent::from_f64_percent(
                    0.0011,
                ))),
            },
            GradientStopItem::ColorStop {
                color: GradientStopColor::srgb(ColorRgba([0, 0, 255, 255])),
                position: Some(GradientStopPos::Angle(FixedDeg::from_f64_deg(0.004))),
            },
        ]
        .into(),
    };
    let mut scene = vello_gpu::Scene::new(800, 800);
    let mut budget = 10_000usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::RepeatingConic,
        &image,
        1.0,
        PaintScale::IDENTITY,
        (1, 1),
        KurboRect::new(0.0, 0.0, 800.0, 800.0),
        &[(0.0, 1600.0)],
        &[(0.0, 1600.0)],
        &mut budget,
    );
    // Left half x < 400 crosses below the 0.5px Nyquist line so [0,200] quadrants fold early to Solid,
    // while resolvable right-half quads split cleanly to depth 3 (100x100, phase_err <= 0.01): 52 draws total.
    assert_eq!(
        10_000 - budget,
        52,
        "800x800 Step 5 #1 tiny conic must fold sub-Nyquist left cells and split resolvable cells to 52 draws"
    );

    // Tight budget cap must never exceed tile_cap and must emit strictly <= 10 draws with zero drops.
    let mut tight_budget = 10usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::RepeatingConic,
        &image,
        1.0,
        PaintScale::IDENTITY,
        (1, 1),
        KurboRect::new(0.0, 0.0, 800.0, 800.0),
        &[(0.0, 1600.0)],
        &[(0.0, 1600.0)],
        &mut tight_budget,
    );
    assert!(
        10 - tight_budget <= 10 && 10 - tight_budget >= 4,
        "tight budget BFS subdivision must respect tile_cap=10, emitted {}",
        10 - tight_budget
    );

    // Fair-share tile budget: 4 identical high-curvature tiles with total budget 40 gives 10 draws each (no starvation).
    let mut fair_budget = 40usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::RepeatingConic,
        &image,
        1.0,
        PaintScale::IDENTITY,
        (1, 1),
        KurboRect::new(0.0, 0.0, 1600.0, 1600.0),
        &[(0.0, 800.0), (800.0, 800.0)],
        &[(0.0, 800.0), (800.0, 800.0)],
        &mut fair_budget,
    );
    assert!(
        40 - fair_budget >= 28 && 40 - fair_budget <= 40,
        "fair-share budget across 4 tiles must distribute evenly without starving tiles 1..3, used {}",
        40 - fair_budget
    );
}

#[test]
fn r13_far_radial_tangential_splits_and_conic_seam_leaves() {
    use super::super::gradient_subdiv::AdaptivePlan;
    use zenui_style::cascade::{
        ColorRgba, FixedDeg, FixedPx, GradientColorInterpolation, GradientStopColor,
        GradientStopItem, GradientStopPos, ObjectPositionVal, RadialShape, RadialSize,
    };
    let px_stop = |rgba: [u8; 4], px: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(px),
        ))),
    };
    let deg_stop = |rgba: [u8; 4], deg: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Angle(FixedDeg::from_f64_deg(deg))),
    };
    let mut scene = vello_gpu::Scene::new(800, 800);

    // 1. All 4 far-radial repros converge in 2..=4 leaves via tangential Y-splits.
    let cases = [
        (
            BackgroundImageLayer::RadialGradient {
                repeating: true,
                shape: RadialShape::Ellipse,
                size: RadialSize::EllipseRadii(
                    LengthPercentage::Px(FixedPx::from_f64_px(2.0)),
                    LengthPercentage::Px(FixedPx::from_f64_px(0.1)),
                ),
                center: ObjectPositionVal {
                    x: LengthPercentage::Px(FixedPx::from_f64_px(-30_000_000.0)),
                    y: LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
                },
                interpolation: GradientColorInterpolation::default(),
                stops: vec![
                    px_stop([255, 0, 0, 255], 0.0),
                    px_stop([0, 0, 255, 255], 2.0),
                ]
                .into(),
            },
            200.0,
            200.0,
            2usize,
        ),
        (
            BackgroundImageLayer::RadialGradient {
                repeating: true,
                shape: RadialShape::Circle,
                size: RadialSize::CircleRadius(FixedPx::from_f64_px(0.6)),
                center: ObjectPositionVal {
                    x: LengthPercentage::Px(FixedPx::from_f64_px(-12_000_000.0)),
                    y: LengthPercentage::Px(FixedPx::from_f64_px(400.0)),
                },
                interpolation: GradientColorInterpolation::default(),
                stops: vec![
                    px_stop([255, 0, 0, 255], 0.0),
                    px_stop([0, 0, 255, 255], 0.6),
                ]
                .into(),
            },
            800.0,
            800.0,
            2usize,
        ),
        (
            BackgroundImageLayer::RadialGradient {
                repeating: true,
                shape: RadialShape::Ellipse,
                size: RadialSize::EllipseRadii(
                    LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
                    LengthPercentage::Px(FixedPx::from_f64_px(2.0)),
                ),
                center: ObjectPositionVal {
                    x: LengthPercentage::Px(FixedPx::from_f64_px(-20_000_000.0)),
                    y: LengthPercentage::Px(FixedPx::from_f64_px(50.0)),
                },
                interpolation: GradientColorInterpolation::default(),
                stops: vec![
                    px_stop([255, 0, 0, 255], 0.0),
                    px_stop([0, 0, 255, 255], 2.0),
                ]
                .into(),
            },
            100.0,
            100.0,
            4usize,
        ),
        (
            BackgroundImageLayer::RadialGradient {
                repeating: false,
                shape: RadialShape::Ellipse,
                size: RadialSize::EllipseRadii(
                    LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
                    LengthPercentage::Px(FixedPx::from_f64_px(1.0)),
                ),
                center: ObjectPositionVal {
                    x: LengthPercentage::Px(FixedPx::from_f64_px(-33_554_428.0)),
                    y: LengthPercentage::Px(FixedPx::from_f64_px(50.0)),
                },
                interpolation: GradientColorInterpolation::default(),
                stops: vec![
                    px_stop([255, 0, 0, 255], 33_554_428.0),
                    px_stop([0, 0, 255, 255], 33_554_432.0),
                ]
                .into(),
            },
            100.0,
            100.0,
            4usize,
        ),
    ];
    for (idx, (img, w, h, expected_leaves)) in cases.iter().enumerate() {
        let mut b = 1000usize;
        emit_adaptive_tiles(
            &mut scene,
            AdaptivePlan::FarRadial,
            img,
            1.0,
            PaintScale::IDENTITY,
            (1, 1),
            KurboRect::new(0.0, 0.0, *w, *h),
            &[(0.0, *w)],
            &[(0.0, *h)],
            &mut b,
        );
        assert_eq!(
            1000 - b,
            *expected_leaves,
            "far-radial repro #{idx} must converge in exactly {expected_leaves} tangential leaves"
        );
    }

    // 2. Axis-aligned (from 0deg) and diagonal (from 45deg) repeating conic seams split into exactly 2 leaves.
    for (deg, cx, cy, w, h) in [
        (0.0, 400.0, 200_000.0, 800.0, 400.0),
        (45.0, -100_000.0, 100_400.0, 400.0, 400.0),
    ] {
        let img = BackgroundImageLayer::ConicGradient {
            repeating: true,
            from_angle: FixedDeg::from_f64_deg(deg),
            center: ObjectPositionVal {
                x: LengthPercentage::Px(FixedPx::from_f64_px(cx)),
                y: LengthPercentage::Px(FixedPx::from_f64_px(cy)),
            },
            interpolation: GradientColorInterpolation::default(),
            stops: vec![
                deg_stop([255, 0, 0, 255], 0.0),
                deg_stop([0, 0, 255, 255], 1.08),
            ]
            .into(),
        };
        let mut b = 1000usize;
        emit_adaptive_tiles(
            &mut scene,
            AdaptivePlan::RepeatingConic,
            &img,
            1.0,
            PaintScale::IDENTITY,
            (1, 1),
            KurboRect::new(0.0, 0.0, w, h),
            &[(0.0, w)],
            &[(0.0, h)],
            &mut b,
        );
        assert_eq!(
            1000 - b,
            2,
            "repeating conic seam at from={deg}deg must emit exactly 2 clean leaves"
        );
    }
}

#[test]
fn c18_cost_budget_fan_wide_seam_and_skew_subdiv() {
    use super::super::gradient_subdiv::AdaptivePlan;
    use zenui_style::cascade::{
        ColorRgba, FixedDeg, FixedPx, GradientColorInterpolation, GradientStopColor,
        GradientStopItem, GradientStopPos, LengthPercentage, ObjectPositionVal,
    };

    let deg_stop = |rgba: [u8; 4], deg: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Angle(FixedDeg::from_f64_deg(deg))),
    };

    let mut scene = vello_gpu::Scene::new(4000, 4000);
    let repeat_both = BackgroundRepeatLayer {
        x: BackgroundRepeatAxis::Repeat,
        y: BackgroundRepeatAxis::Repeat,
    };

    // 1. Cost-per-tile pre-check prevents mid-grid truncation for RadialCore (cost=2) and ConicWedge (cost=3).
    for cost in [2usize, 3usize] {
        let mut budget = 150usize;
        let admitted = prepare_2d_tiles(
            &mut scene,
            || AlphaColor::<Srgb>::new([1.0, 0.0, 0.0, 1.0]),
            KurboRect::new(0.0, 0.0, 100.0, 100.0),
            KurboRect::new(0.0, 0.0, 10.0, 10.0),
            repeat_both,
            KurboRect::new(0.0, 0.0, 100.0, 100.0),
            10.0,
            10.0,
            true,
            true,
            PaintScale::IDENTITY,
            Affine::IDENTITY,
            cost,
            &mut budget,
        );
        assert!(
            admitted.is_none(),
            "10x10 grid with cost_per_tile={cost} and budget=150 must fall back up front"
        );
        assert_eq!(
            budget, 149,
            "fallback solid band must spend exactly 1 budget unit (no mid-grid truncation)"
        );
    }

    // 2. RepeatingConicSweepFan on centered 4000x4000 0.1deg emits <= 31 draws (not 16,384!).
    let fan_img = BackgroundImageLayer::ConicGradient {
        repeating: true,
        from_angle: FixedDeg::ZERO,
        center: ObjectPositionVal::CENTER,
        interpolation: GradientColorInterpolation::default(),
        stops: vec![
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([0, 0, 255, 255], 0.1),
        ]
        .into(),
    };
    let mut b_fan = 10_000usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::RepeatingConicSweepFan { sectors: 32 },
        &fan_img,
        1.0,
        PaintScale::IDENTITY,
        (1, 1),
        KurboRect::new(0.0, 0.0, 4000.0, 4000.0),
        &[(0.0, 4000.0)],
        &[(0.0, 4000.0)],
        &mut b_fan,
    );
    let used_fan = 10_000 - b_fan;
    assert!(
        (20..=33).contains(&used_fan),
        "centered 4000x4000 0.1deg fan must emit 32 wedges + 1 central K-gon (<= 33 draws), got {used_fan}"
    );

    // 3. Wide off-center non-repeating conic converges cleanly in < 1000 leaves; seam-crossing in exact 2 leaves.
    let wide_img = BackgroundImageLayer::ConicGradient {
        repeating: false,
        from_angle: FixedDeg::ZERO,
        center: ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-500.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(1000.0)),
        },
        interpolation: GradientColorInterpolation::default(),
        stops: vec![
            deg_stop([255, 0, 0, 255], 134.98),
            deg_stop([0, 0, 255, 255], 135.02),
        ]
        .into(),
    };
    let mut b_wide = 10_000usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::NonRepeatingConic,
        &wide_img,
        1.0,
        PaintScale::IDENTITY,
        (1, 1),
        KurboRect::new(0.0, 0.0, 2400.0, 2400.0),
        &[(0.0, 2400.0)],
        &[(0.0, 2400.0)],
        &mut b_wide,
    );
    let used_wide = 10_000 - b_wide;
    assert!(
        used_wide > 1 && used_wide < 1000,
        "wide off-center 134.98..135.02deg conic must converge in < 1000 leaves, got {used_wide}"
    );

    let seam_img = BackgroundImageLayer::ConicGradient {
        repeating: false,
        from_angle: FixedDeg::ZERO,
        center: ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(50.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(100_000.0)),
        },
        interpolation: GradientColorInterpolation::default(),
        stops: vec![
            deg_stop([255, 0, 0, 255], 359.999),
            deg_stop([0, 0, 255, 255], 360.0),
        ]
        .into(),
    };
    let mut b_seam = 1000usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::NonRepeatingConic,
        &seam_img,
        1.0,
        PaintScale::IDENTITY,
        (1, 1),
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        &[(0.0, 100.0)],
        &[(0.0, 100.0)],
        &mut b_seam,
    );
    assert_eq!(
        1000 - b_seam,
        2,
        "seam-crossing 359.999..360deg conic must converge in exact 2 leaves"
    );

    // 4. Skewed stopping uses axis_x/y (not crushed perp_scale_x/y): 10x1 strip under skewX(85deg) still subdivides
    //    (on old perp_scale_x = 0.0872, 10 * 0.0872 = 0.872 < 1.5 && 1.0 < 1.5 yielded strictly 1 leaf!).
    let skew_xf = Affine::new([1.0, 0.0, 11.43, 1.0, 0.0, 0.0]);
    let skew_scale = PaintScale::from_affine(skew_xf);
    let skew_img = BackgroundImageLayer::ConicGradient {
        repeating: false,
        from_angle: FixedDeg::ZERO,
        center: ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-1.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(0.5)),
        },
        interpolation: GradientColorInterpolation::default(),
        stops: vec![
            deg_stop([255, 0, 0, 255], 89.99),
            deg_stop([0, 0, 255, 255], 90.01),
        ]
        .into(),
    };
    let mut b_skew = 1000usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::NonRepeatingConic,
        &skew_img,
        1.0,
        skew_scale,
        (1, 1),
        KurboRect::new(0.0, 0.0, 10.0, 1.0),
        &[(0.0, 10.0)],
        &[(0.0, 1.0)],
        &mut b_skew,
    );
    assert!(
        1000 - b_skew > 4,
        "skewX(85deg) 10x1 conic must still subdivide using axis_x/y (perp_scale_x={}), got {} leaves",
        skew_scale.perp_scale_x(),
        1000 - b_skew
    );
}

#[test]
fn c19_linear_bands_emission_and_solid_space_collapse() {
    use super::super::gradient_subdiv::AdaptivePlan;
    use zenui_style::cascade::{
        ColorRgba, FixedDeg, FixedPx, GradientColorInterpolation, GradientStopColor,
        GradientStopItem, GradientStopPos, LinearGradientDirection, ObjectPositionVal,
    };

    let px_stop = |rgba: [u8; 4], px: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(px),
        ))),
    };
    let pct_stop = |rgba: [u8; 4], pct: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Percent(FixedPercent::from_f64_percent(
            pct,
        ))),
    };
    let deg_stop = |rgba: [u8; 4], deg: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Angle(FixedDeg::from_f64_deg(deg))),
    };

    let mut scene = vello_gpu::Scene::new(800, 100);

    // 1. Step 5 #1 #1 (2M px tile at pos 100px 0 on 800x100): clamps per visible tile -> exact 2 leaves!
    let huge_2m = BackgroundImageLayer::LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        interpolation: GradientColorInterpolation::default(),
        stops: vec![
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 100.0),
            pct_stop([0, 0, 255, 255], 100.0),
        ]
        .into(),
    };
    let mut b_2m = 1000usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::LinearBands {
            axis: Some(LinearAxis::Horizontal),
        },
        &huge_2m,
        1.0,
        PaintScale::IDENTITY,
        (1, 1),
        KurboRect::new(0.0, 0.0, 800.0, 100.0),
        &[(-1_999_900.0, 2_000_000.0), (100.0, 2_000_000.0)],
        &[(0.0, 100.0)],
        &mut b_2m,
    );
    assert_eq!(
        1000 - b_2m,
        3,
        "2M px multi-tile linear gradient on 800x100 must clamp to exact 3 LUT-safe leaves (Tile -1 solid blue + Tile 0 [100,200] 256-texel ramp + [200,800] solid blue)"
    );

    // 2. Single 8000x100 tile with 0..1px..8000px splits cleanly into exact 2 bands.
    let single_8k = BackgroundImageLayer::LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        interpolation: GradientColorInterpolation::default(),
        stops: vec![
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 1.0),
            px_stop([0, 0, 255, 255], 8000.0),
        ]
        .into(),
    };
    let mut b_8k = 1000usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::LinearBands {
            axis: Some(LinearAxis::Horizontal),
        },
        &single_8k,
        1.0,
        PaintScale::IDENTITY,
        (1, 1),
        KurboRect::new(0.0, 0.0, 8000.0, 100.0),
        &[(0.0, 8000.0)],
        &[(0.0, 100.0)],
        &mut b_8k,
    );
    assert_eq!(
        1000 - b_8k,
        2,
        "8000px linear gradient with 1px leading ramp must split into exact 2 bands"
    );

    // 3. Dense sub-Nyquist `space` in `fill_solid_bands` collapses to 1 rect (NOT 6400 SrcOver rects!),
    //    while `space no-repeat` collapses only X and preserves exact single-tile NoRepeat Y bounds.
    let dense_x = tile_positions(0.0, 0.2, 0.0, 20.0, 0.0, 20.0, BackgroundRepeatAxis::Space);
    let dense_y = tile_positions(0.0, 0.2, 0.0, 20.0, 0.0, 20.0, BackgroundRepeatAxis::Space);
    let mut b_dense = 10_000usize;
    fill_solid_bands(
        &mut scene,
        AlphaColor::<Srgb>::new([1.0, 0.0, 0.0, 1.0]),
        &dense_x,
        &dense_y,
        KurboRect::new(0.0, 0.0, 20.0, 20.0),
        PaintScale::IDENTITY,
        Affine::IDENTITY,
        &mut b_dense,
    );
    assert_eq!(
        10_000 - b_dense,
        1,
        "dense sub-Nyquist 2D space grid must collapse to 1 coverage-weighted rect"
    );

    let single_y = tile_positions(
        0.0,
        0.2,
        0.0,
        20.0,
        0.0,
        20.0,
        BackgroundRepeatAxis::NoRepeat,
    );
    let mut b_mixed = 10_000usize;
    fill_solid_bands(
        &mut scene,
        AlphaColor::<Srgb>::new([1.0, 0.0, 0.0, 1.0]),
        &dense_x,
        &single_y,
        KurboRect::new(0.0, 0.0, 20.0, 20.0),
        PaintScale::IDENTITY,
        Affine::IDENTITY,
        &mut b_mixed,
    );
    assert_eq!(
        10_000 - b_mixed,
        1,
        "space no-repeat must collapse only X and preserve single NoRepeat Y span"
    );

    // 4. Centered 4000x4000 non-repeating conic (134.98..135.02deg) emits <= 16 convex wedges (NOT 1 Solid or 7462 quads!).
    let centered_135 = BackgroundImageLayer::ConicGradient {
        repeating: false,
        from_angle: FixedDeg::ZERO,
        center: ObjectPositionVal::CENTER,
        interpolation: GradientColorInterpolation::default(),
        stops: vec![
            deg_stop([255, 0, 0, 255], 134.98),
            deg_stop([0, 0, 255, 255], 135.02),
        ]
        .into(),
    };
    let mut b_cen = 10_000usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::NonRepeatingConic,
        &centered_135,
        1.0,
        PaintScale::IDENTITY,
        (1, 1),
        KurboRect::new(0.0, 0.0, 4000.0, 4000.0),
        &[(0.0, 4000.0)],
        &[(0.0, 4000.0)],
        &mut b_cen,
    );
    let used_cen = 10_000 - b_cen;
    assert!(
        (6..=16).contains(&used_cen),
        "centered 4000x4000 134.98..135.02deg conic must emit 6..=16 convex wedges, got {used_cen}"
    );
}

#[test]
fn c20_singular_guard_strict_wedge_budget_subpixel_folding_and_hint_cap() {
    use std::sync::Arc;

    use super::super::gradient_overlay::collect_centered_non_repeating_conic_wedges;
    use super::super::gradient_stops::{
        ResolvedEntry, materialize_stops_for_range, resolve_author_entries,
    };
    use super::super::gradient_subdiv::{LeafPaint, LeafShape};
    use vello_gpu::kurbo::PathEl;
    use zenui_style::cascade::{
        BackgroundLayers, ColorRgba, FixedDeg, FixedPx, GradientColorInterpolation,
        GradientStopColor, GradientStopItem, GradientStopPos, LinearGradientDirection,
        ObjectPositionVal,
    };

    let px_stop = |rgba: [u8; 4], px: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(px),
        ))),
    };

    // 1. Singular transforms (`scaleX(0)`, `scaleY(0)`, `matrix(1, 2, 2, 4, 0, 0)`) leave `*tile_budget` untouched
    //    and `build_gradient_paint` returns `None`.
    let linear_img = BackgroundImageLayer::LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        interpolation: GradientColorInterpolation::default(),
        stops: vec![
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 1.0),
            px_stop([0, 0, 255, 255], 10_000.0),
        ]
        .into(),
    };
    let singular_affines = [
        Affine::scale_non_uniform(0.0, 1.0),
        Affine::scale_non_uniform(1.0, 0.0),
        Affine::new([1.0, 2.0, 2.0, 4.0, 0.0, 0.0]),
    ];
    let visuals = PaintVisuals {
        bg_layers: Some(Arc::new(BackgroundLayers {
            images: Some(Arc::from([linear_img.clone()])),
            ..BackgroundLayers::default()
        })),
        ..PaintVisuals::default()
    };
    let mut scene = vello_gpu::Scene::new(200, 200);
    for xf in singular_affines {
        let ps = PaintScale::from_affine(xf);
        assert!(!ps.is_invertible());
        assert!(
            build_gradient_paint(
                &linear_img,
                KurboRect::new(0.0, 0.0, 100.0, 100.0),
                BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat),
                1.0,
                ps,
                None,
            )
            .is_none(),
            "singular transform must short-circuit build_gradient_paint to None"
        );
        let mut budget = MAX_FRAME_BG_TILES;
        paint_background_layers(
            &mut scene,
            KurboRect::new(0.0, 0.0, 100.0, 100.0),
            [0.0; 4],
            [0.0; 4],
            crate::paint::shape::CornerRadii::ZERO,
            None,
            ResolvedStyle::initial(),
            Some(&visuals),
            None,
            ps,
            xf,
            false,
            KurboRect::new(0.0, 0.0, 100.0, 100.0),
            &mut budget,
            |_| {},
        );
        assert_eq!(
            budget, MAX_FRAME_BG_TILES,
            "singular transform must charge 0 tile_budget"
        );
    }

    // 2. `collect_centered_non_repeating_conic_wedges` strictly obeys `leaves.len() <= tile_cap` for all caps
    //    including `tile_cap ∈ {1, 3, 5, 6, 7, 12, 32}`, isolates pads when `cap >= 12`, and keeps radial ratio <= 1.09.
    let pct_stop = |rgba: [u8; 4], pct: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Percent(
            zenui_style::cascade::FixedPercent::from_f64_percent(pct),
        )),
    };
    let tiny_span_stops = [
        pct_stop([255, 0, 0, 255], 37.5000),
        pct_stop([0, 0, 255, 255], 37.5001),
    ];
    let tiny_entries = resolve_author_entries(&tiny_span_stops, 1.0, false, 1.0).expect("tiny");
    let tile_big = KurboRect::new(0.0, 0.0, 20_000.0, 20_000.0);
    for cap in [1usize, 3, 5, 6, 7, 12, 32] {
        let leaves = collect_centered_non_repeating_conic_wedges(
            tile_big,
            tile_big,
            10_000.0,
            10_000.0,
            0.0,
            &tiny_entries,
            vello_gpu::color::ColorSpaceTag::Srgb,
            vello_gpu::color::HueDirection::Shorter,
            PaintScale::IDENTITY,
            cap,
        );
        assert!(
            !leaves.is_empty() && leaves.len() <= cap,
            "centered wedges must strictly obey 1 <= len <= {cap}, got {}",
            leaves.len()
        );
        if cap >= 12 {
            // Sector containing [1/3, 1/2] must isolate red & blue pads around the 1e-6 ramp instead of collapsing!
            assert!(
                leaves.len() >= 8,
                "cap={cap} must isolate edge pads around tiny 1e-6 ramp (got {} leaves)",
                leaves.len()
            );
        }
    }

    // Verify radial band ratio <= 1.09 on zoomed centered wedge when budget allows (arc_phys ≈ 0.89px > 0.25px).
    let zoomed_leaves = collect_centered_non_repeating_conic_wedges(
        KurboRect::new(0.0, 0.0, 2000.0, 2000.0),
        KurboRect::new(0.0, 0.0, 2000.0, 2000.0),
        1000.0,
        1000.0,
        0.0,
        &tiny_entries,
        vello_gpu::color::ColorSpaceTag::Srgb,
        vello_gpu::color::HueDirection::Shorter,
        PaintScale::from_affine(Affine::scale(100.0)),
        64,
    );
    assert!(zoomed_leaves.len() <= 64);
    let mut checked_radial_bands = 0usize;
    for leaf in &zoomed_leaves {
        if let LeafShape::Poly(path) = &leaf.shape
            && matches!(leaf.paint, LeafPaint::Gradient(_, _))
        {
            let mut r_min = f64::INFINITY;
            let mut r_max = 0.0_f64;
            for el in path.elements() {
                if let PathEl::MoveTo(p) | PathEl::LineTo(p) = el {
                    let r = (p.x - 1000.0).hypot(p.y - 1000.0);
                    r_min = r_min.min(r);
                    r_max = r_max.max(r);
                }
            }
            if r_min > 1.0 {
                checked_radial_bands += 1;
                assert!(
                    r_max / r_min <= 1.095,
                    "log-spaced radial band ratio must stay <= 1.09, got {}",
                    r_max / r_min
                );
            }
        }
    }
    assert!(
        checked_radial_bands >= 2,
        "zoomed 1e-6 conic wedge must actually emit log-spaced radial bands, got {checked_radial_bands}"
    );

    // 3. Multi-tile `emit_adaptive_tiles` on 200 visible tiles with `limit = 600` covers all 200 tiles (`emitted <= 600`).
    let xs_200: Vec<(f64, f64)> = (0..200).map(|i| (i as f64 * 10.0, 10.0)).collect();
    let mut b_200 = 600usize;
    emit_adaptive_tiles(
        &mut scene,
        AdaptivePlan::NonRepeatingConic,
        &BackgroundImageLayer::ConicGradient {
            repeating: false,
            from_angle: FixedDeg::ZERO,
            center: ObjectPositionVal::CENTER,
            interpolation: GradientColorInterpolation::default(),
            stops: tiny_span_stops.to_vec().into(),
        },
        1.0,
        PaintScale::IDENTITY,
        (2, 1),
        KurboRect::new(0.0, 0.0, 2000.0, 10.0),
        &xs_200,
        &[(0.0, 10.0)],
        &mut b_200,
    );
    let used_200 = 600 - b_200;
    assert!(
        (200..=600).contains(&used_200),
        "200 visible tiles under limit=600 must cover every tile within budget, got {used_200}"
    );

    // 4. `AdaptivePlan::LinearBands` on `0.2px x 100px` repeat tile folds to 1 solid draw via `try_fold_subpixel_linear_axis`.
    let vis_fold = PaintVisuals {
        bg_layers: Some(Arc::new(BackgroundLayers {
            images: Some(Arc::from([BackgroundImageLayer::LinearGradient {
                repeating: false,
                direction: LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
                interpolation: GradientColorInterpolation::default(),
                stops: vec![
                    px_stop([255, 0, 0, 255], 0.0),
                    px_stop([0, 0, 255, 255], 0.05),
                    px_stop([0, 0, 255, 255], 0.2),
                ]
                .into(),
            }])),
            sizes: Some(Arc::from([BackgroundSizeLayer::Explicit(
                LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_f64_px(0.2))),
                LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_f64_px(100.0))),
            )])),
            repeats: Some(Arc::from([BackgroundRepeatLayer::both(
                BackgroundRepeatAxis::Repeat,
            )])),
            ..BackgroundLayers::default()
        })),
        ..PaintVisuals::default()
    };
    let mut b_fold = 1000usize;
    paint_background_layers(
        &mut scene,
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        [0.0; 4],
        [0.0; 4],
        crate::paint::shape::CornerRadii::ZERO,
        None,
        ResolvedStyle::initial(),
        Some(&vis_fold),
        None,
        PaintScale::IDENTITY,
        Affine::IDENTITY,
        false,
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        &mut b_fold,
        |_| {},
    );
    assert_eq!(
        1000 - b_fold,
        1,
        "sub-0.5px seamless repeating linear tile must fold to 1 solid draw"
    );

    // 5. `materialize_stops_for_range` with 500 extreme-hinted segments stays <= 3,000 stops.
    let mut hinted: Vec<ResolvedEntry> = Vec::with_capacity(501);
    for i in 0..=500 {
        let pos = i as f64 / 500.0;
        let color = if i % 2 == 0 {
            vello_gpu::color::DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new([
                1.0, 0.0, 0.0, 1.0,
            ]))
        } else {
            vello_gpu::color::DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new([
                0.0, 0.0, 1.0, 1.0,
            ]))
        };
        let hint_before = (i > 0).then(|| ((i - 1) as f64 + 0.01) / 500.0);
        hinted.push(ResolvedEntry {
            pos,
            color,
            hint_before,
        });
    }
    let (h_stops, _, _) = materialize_stops_for_range(
        &hinted,
        0.0,
        1.0,
        vello_gpu::color::ColorSpaceTag::Srgb,
        vello_gpu::color::HueDirection::Shorter,
        false,
        false,
    );
    assert!(
        h_stops.len() <= 3_000,
        "500 extreme-hinted segments must stay bounded <= 3000 stops, got {}",
        h_stops.len()
    );
}
