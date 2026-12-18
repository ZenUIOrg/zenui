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
        false,
        false,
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

    // Pathological 2,000-stop repeating radial gradient cleanly collapses to solid average.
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
    assert!(
        matches!(built, BuiltGradient::Solid(_)),
        "pathological 2000-stop repeating radial must cleanly collapse to solid average"
    );

    // Pathological 3000-stop non-repeating radial must remain bounded AND span full [0.0, 1.0].
    let mut huge_nonrep = Vec::with_capacity(3000);
    for i in 0..3000 {
        let c = if i % 2 == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        huge_nonrep.push(solid_stop(c, (i as f64) * (100.0 / 2999.0)));
    }
    let built_nonrep = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(50.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &huge_nonrep,
        KurboRect::new(0.0, 0.0, 100.0, 0.1),
        repeat_both,
        1.0,
    )
    .expect("built_nonrep");
    let BuiltGradient::Gradient {
        gradient: nonrep_grad,
        ..
    } = built_nonrep
    else {
        panic!("expected bounded resampled gradient for 3000-stop non-repeating radial");
    };
    assert!(nonrep_grad.stops.len() <= MAX_NONLINEAR_PROJ_STOPS);
    assert_eq!(nonrep_grad.stops.first().unwrap().offset, 0.0);
    assert_eq!(nonrep_grad.stops.last().unwrap().offset, 1.0);
}

#[test]
fn subpixel_projection_covers_full_tile_for_101_polar_stops_70_periods_and_collinear_seam() {
    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);

    // 1. 101-stop non-repeating oklch longer hue radial must never truncate before offset 1.0.
    let mut stops_101 = Vec::with_capacity(101);
    for i in 0..=100 {
        let c = if i % 2 == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 255, 255, 255]
        };
        stops_101.push(solid_stop(c, i as f64));
    }
    let polar_101 = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(50.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation {
            color_space: GradientColorSpace::Oklch,
            hue_direction: GradientHueDirection::Longer,
        },
        &stops_101,
        KurboRect::new(0.0, 0.0, 100.0, 0.1),
        repeat_both,
        1.0,
    )
    .expect("polar_101");
    let BuiltGradient::Gradient {
        gradient: p101_grad,
        ..
    } = polar_101
    else {
        panic!("expected projected gradient for 101-stop oklch longer radial");
    };
    assert!(p101_grad.stops.len() <= MAX_NONLINEAR_PROJ_STOPS);
    assert_eq!(p101_grad.stops.first().unwrap().offset, 0.0);
    assert_eq!(p101_grad.stops.last().unwrap().offset, 1.0);

    // 2. 70-period 10px repeating radial on 700x0.1px tile must stay striped (not collapse at 64 cycles).
    let stripes_70 = build_radial(
        true,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(10.0)),
        ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::ZERO),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
        },
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([255, 0, 0, 255], 50.0),
            solid_stop([0, 0, 255, 255], 50.0),
            solid_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 700.0, 0.1),
        repeat_both,
        1.0,
    )
    .expect("stripes_70");
    let BuiltGradient::Gradient {
        gradient: s70_grad, ..
    } = stripes_70
    else {
        panic!("70 crisp 10px radial stripes must not collapse to solid average");
    };
    assert_eq!(s70_grad.stops.first().unwrap().offset, 0.0);
    assert_eq!(s70_grad.stops.last().unwrap().offset, 1.0);
    assert!(s70_grad.stops.len() >= 140);

    // 3. 20-period oklch (shorter) repeating radial on 100x0.1px must span full [0.0, 1.0].
    let rep_oklch = build_radial(
        true,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(2.5)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation {
            color_space: GradientColorSpace::Oklch,
            hue_direction: GradientHueDirection::Shorter,
        },
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 0.1),
        repeat_both,
        1.0,
    )
    .expect("rep_oklch");
    let BuiltGradient::Gradient {
        gradient: rep_oklch_grad,
        ..
    } = rep_oklch
    else {
        panic!("expected projected gradient for 20-period oklch repeating radial");
    };
    assert_eq!(rep_oklch_grad.stops.first().unwrap().offset, 0.0);
    assert_eq!(rep_oklch_grad.stops.last().unwrap().offset, 1.0);

    // 4. Vertical collinear conic at 0deg/360deg seam averages 1.0^- and 0.0^+ (purple, not pure red),
    //    for both non-repeating and non-divisor repeating conics.
    let col_v_nonrep = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([0, 0, 255, 255], 360.0),
        ],
        KurboRect::new(0.0, 0.0, 0.1, 60.0),
        repeat_both,
        1.0,
    )
    .expect("col_v_nonrep");
    let top_rgb = match col_v_nonrep {
        BuiltGradient::Solid(c) => c.components,
        BuiltGradient::Gradient { gradient, .. } => {
            gradient.stops[0].color.to_alpha_color::<Srgb>().components
        }
    };
    assert!(
        (top_rgb[0] - 0.5).abs() < 0.05 && (top_rgb[2] - 0.5).abs() < 0.05,
        "vertical collinear conic 0deg/360deg top ray must blend red+blue to purple, got {top_rgb:?}"
    );

    let col_v_rep = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([255, 0, 0, 255], 50.0),
            angle_stop([0, 0, 255, 255], 50.0),
            angle_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 0.1, 60.0),
        repeat_both,
        1.0,
    )
    .expect("col_v_rep");
    let rep_top_rgb = match col_v_rep {
        BuiltGradient::Solid(c) => c.components,
        BuiltGradient::Gradient { gradient, .. } => {
            gradient.stops[0].color.to_alpha_color::<Srgb>().components
        }
    };
    assert!(
        (rep_top_rgb[0] - 0.5).abs() < 0.05 && (rep_top_rgb[2] - 0.5).abs() < 0.05,
        "non-divisor repeating collinear conic top ray must wrap 360deg^- to blue (purple avg), got {rep_top_rgb:?}"
    );
}

#[test]
fn r7_tiny_repeating_period_5k_radial_stripes_and_near_center_conic_precision() {
    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);

    // 1. Positive tiny repeating period (0.0167px on 65535px tile -> span ~2.54e-7) averages ~50/50 purple.
    let px_stop = |rgba: [u8; 4], px: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(px),
        ))),
    };
    let tiny_lin = build_linear(
        true,
        LinearGradientDirection::ToRight,
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 1.0 / 60.0),
        ],
        KurboRect::new(0.0, 0.0, 65535.0, 20.0),
        repeat_both,
        1.0,
    )
    .expect("tiny_lin");
    let BuiltGradient::Solid(tiny_lin_c) = tiny_lin else {
        panic!("expected super-Nyquist solid average for tiny positive repeating period");
    };
    assert!(
        (tiny_lin_c.components[0] - 0.5).abs() < 0.03
            && (tiny_lin_c.components[2] - 0.5).abs() < 0.03,
        "tiny positive repeating linear period must average purple (not last-stop blue), got {:?}",
        tiny_lin_c.components
    );

    // 2. 5000px x 0.1px tile with 9px repeating radial (4 entries, 2 unique positions/period -> ~1111 knots):
    //    must NOT falsely overflow to Solid; preserves striped 1D gradient across [0.0, 1.0].
    let rad_5k = build_radial(
        true,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(9.0)),
        ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::ZERO),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
        },
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([255, 0, 0, 255], 50.0),
            solid_stop([0, 0, 255, 255], 50.0),
            solid_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 5000.0, 0.1),
        repeat_both,
        1.0,
    )
    .expect("rad_5k");
    let BuiltGradient::Gradient {
        gradient: rad_5k_grad,
        ..
    } = rad_5k
    else {
        panic!(
            "5000px 9px repeating radial (1111 unique knots <= 2048) must stay striped Gradient"
        );
    };
    assert_eq!(rad_5k_grad.stops.first().unwrap().offset, 0.0);
    assert_eq!(rad_5k_grad.stops.last().unwrap().offset, 1.0);
    assert!(rad_5k_grad.stops.len() <= MAX_NONLINEAR_PROJ_STOPS);

    // 3. Near-center non-collinear conic `at 50% 0%` on 100x0.1px tile anchors perpendicular foot & scale knots
    //    so u=0.495 (x=49.5px) resolves near t=0.734 (b ~0.73) and u=0.505 (x=50.5px) near t=0.266 (r ~0.73).
    let near_conic = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
            y: LengthPercentage::Percent(FixedPercent::ZERO),
        },
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([0, 0, 255, 255], 360.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 0.1),
        repeat_both,
        1.0,
    )
    .expect("near_conic");
    let BuiltGradient::Gradient {
        gradient: nc_grad, ..
    } = near_conic
    else {
        panic!("expected projected gradient for near-center conic");
    };
    let sample_ramp = |u: f32| -> [f32; 4] {
        for win in nc_grad.stops.windows(2) {
            if u >= win[0].offset && u <= win[1].offset {
                let d = win[1].offset - win[0].offset;
                let t = if d <= 1e-7 {
                    0.0
                } else {
                    (u - win[0].offset) / d
                };
                let c0 = win[0].color.to_alpha_color::<Srgb>().components;
                let c1 = win[1].color.to_alpha_color::<Srgb>().components;
                return [
                    c0[0] + (c1[0] - c0[0]) * t,
                    c0[1] + (c1[1] - c0[1]) * t,
                    c0[2] + (c1[2] - c0[2]) * t,
                    c0[3] + (c1[3] - c0[3]) * t,
                ];
            }
        }
        panic!("offset {u} out of stops");
    };
    let left_c = sample_ramp(0.495);
    let right_c = sample_ramp(0.505);
    assert!(
        (left_c[2] - 0.734).abs() < 0.04 && (right_c[0] - 0.734).abs() < 0.04,
        "near-center conic must track sharp atan2 transition (left blue ~0.734, right red ~0.734), got left={left_c:?} right={right_c:?}"
    );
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
