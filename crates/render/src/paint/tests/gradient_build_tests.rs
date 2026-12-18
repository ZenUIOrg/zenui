use super::*;
use vello_gpu::color::{Flags, Missing};
use zenui_style::cascade::{
    ColorRgba, FixedDeg, FixedPercent, FixedPx, GradientColorSpace, GradientHueDirection,
    GradientStopColor, GradientStopPos, LengthPercentage, ObjectPositionVal,
};

fn solid_stop(rgba: [u8; 4], pct: f64) -> GradientStopItem {
    GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Percent(FixedPercent::from_f64_percent(
            pct,
        ))),
    }
}

fn angle_stop(rgba: [u8; 4], deg: f64) -> GradientStopItem {
    GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Angle(FixedDeg::from_f64_deg(deg))),
    }
}

#[test]
fn subpixel_radial_preserves_exact_hard_stop_colliding_with_base_grid() {
    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);
    // `radial-gradient(circle, red 25%, blue 25%)` on 100x0.1px tile:
    // right hard stop sits at u = 0.6250000625 right next to base 20/32 = 0.625.
    let tile = KurboRect::new(0.0, 0.0, 100.0, f64::from(0.1_f32));
    let built = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::Extent(RadialExtent::FarthestCorner),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 25.0),
            solid_stop([0, 0, 255, 255], 25.0),
        ],
        tile,
        repeat_both,
        1.0,
    )
    .expect("built");
    let BuiltGradient::Gradient { gradient, .. } = built else {
        panic!("expected projected gradient");
    };
    let has_right_hard_stop = gradient.stops.windows(2).any(|w| {
        (w[0].offset - 0.625).abs() < 1e-4
            && (w[1].offset - w[0].offset).abs() <= 1e-6
            && w[0].color.components[0] > 0.99
            && w[1].color.components[2] > 0.99
    });
    assert!(
        has_right_hard_stop,
        "expected crisp hard stop at right u ≈ 0.625, got stops: {:?}",
        gradient.stops
    );
}

#[test]
fn project_nonlinear_preserves_none_flag_hard_stop_and_caps_pathological_stop_lists() {
    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);
    let mut missing_l = Missing::EMPTY;
    missing_l.insert(0);
    let mut missing_a = Missing::EMPTY;
    missing_a.insert(1);
    let c_missing_l = DynamicColor {
        cs: ColorSpaceTag::Oklab,
        flags: Flags::from_missing(missing_l),
        components: [0.0, 0.0, 0.0, 1.0],
    };
    let c_missing_a = DynamicColor {
        cs: ColorSpaceTag::Oklab,
        flags: Flags::from_missing(missing_a),
        components: [0.0, 0.0, 0.0, 1.0],
    };
    let c_white = DynamicColor {
        cs: ColorSpaceTag::Oklab,
        flags: Flags::from_missing(Missing::EMPTY),
        components: [1.0, 0.0, 0.0, 1.0],
    };
    let entries = vec![
        ResolvedEntry {
            pos: 0.0,
            color: c_missing_l,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 0.5,
            color: c_missing_l,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 0.5,
            color: c_missing_a,
            hint_before: None,
        },
        ResolvedEntry {
            pos: 1.0,
            color: c_white,
            hint_before: None,
        },
    ];
    let tile = KurboRect::new(0.0, 0.0, 200.0, 0.1);
    let BuiltGradient::Gradient { gradient, .. } = project_nonlinear_to_1d(
        tile,
        true,
        true,
        &entries,
        false,
        ColorSpaceTag::Oklab,
        HueDirection::Shorter,
        || AlphaColor::<Srgb>::BLACK,
        &[0.5],
        1.0,
        |u| u,
    ) else {
        panic!("expected projected gradient");
    };
    let has_flag_discontinuity = gradient.stops.windows(2).any(|w| {
        (w[0].offset - 0.5).abs() < 1e-4
            && (w[1].offset - w[0].offset).abs() <= 1e-6
            && w[0].color != w[1].color
            && w[1].color.flags.missing() == Missing::EMPTY
    });
    assert!(
        has_flag_discontinuity,
        "expected preserved none-flag hard stop at 0.5, got {:?}",
        gradient.stops
    );

    // Pathological 2,000-stop repeating radial gradient is cleanly bounded <= MAX_NONLINEAR_PROJ_STOPS.
    let mut huge_stops = Vec::with_capacity(2000);
    for i in 0..2000 {
        let c = if i % 2 == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        huge_stops.push(solid_stop(c, (i as f64) * 0.05));
    }
    let built = build_radial(
        true,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(10.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &huge_stops,
        KurboRect::new(0.0, 0.0, 100.0, 0.1),
        repeat_both,
        1.0,
    )
    .expect("built");
    if let BuiltGradient::Gradient { gradient, .. } = built {
        assert!(gradient.stops.len() <= MAX_NONLINEAR_PROJ_STOPS);
    }
}

#[test]
fn off_tile_radial_and_conic_centers_do_not_trigger_false_nyquist_collapse() {
    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);
    let tile = KurboRect::new(0.0, 0.0, 100.0, 0.1);

    // Off-tile radial center at x = -1000px with 10px period -> 10 visible periods, NOT 110!
    let radial = build_radial(
        true,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(10.0)),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-1000.0)),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
        },
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 100.0),
        ],
        tile,
        repeat_both,
        1.0,
    )
    .expect("radial");
    assert!(
        matches!(radial, BuiltGradient::Gradient { .. }),
        "off-tile radial with 10 visible periods must not collapse to solid"
    );

    // In-tile radial center traversing 1 -> 0 -> 1 twice with span = 0.03 (~66.7 periods) MUST collapse!
    let dense_in_tile = build_radial(
        true,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(10.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 3.0),
        ],
        KurboRect::new(0.0, 0.0, 20.0, 0.1),
        repeat_both,
        1.0,
    )
    .expect("dense_in_tile");
    assert!(
        matches!(dense_in_tile, BuiltGradient::Solid(_)),
        "in-tile radial with 2x symmetric 66.7 sub-pixel periods must collapse to solid average"
    );

    // Off-tile non-collinear conic center at (50px, -5000px) with 1deg period -> ~1.15deg visible!
    let conic = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(50.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(-5000.0)),
        },
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([0, 0, 255, 255], 1.0),
        ],
        tile,
        repeat_both,
        1.0,
    )
    .expect("conic");
    assert!(
        matches!(conic, BuiltGradient::Gradient { .. }),
        "off-tile conic sweeping ~1.15deg must not collapse to solid"
    );

    // Collinear centered conic hard stop at 90deg emits <= 4 stops (zero sawtooth).
    let collinear = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation {
            color_space: GradientColorSpace::Hsl,
            hue_direction: GradientHueDirection::Increasing,
        },
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([255, 0, 0, 255], 90.0),
            angle_stop([0, 0, 255, 255], 90.0),
            angle_stop([0, 0, 255, 255], 360.0),
        ],
        tile,
        repeat_both,
        1.0,
    )
    .expect("collinear");
    if let BuiltGradient::Gradient { gradient, .. } = collinear {
        assert!(
            gradient.stops.len() <= 4,
            "collinear conic must emit <= 4 stops, got {}",
            gradient.stops.len()
        );
    }
}
