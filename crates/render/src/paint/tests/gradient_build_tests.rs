use super::super::gradient_stops::project_nonlinear_stops_1d;
use super::*;
use vello_common::color::{DynamicColor, Flags, Missing};
use vello_common::peniko::ColorStop;
use zenui_style::cascade::{
    BackgroundRepeatAxis, ColorRgba, FixedDeg, FixedPercent, FixedPx, GradientColorSpace,
    GradientHueDirection, GradientStopColor, GradientStopPos, LengthPercentage, ObjectPositionVal,
    RadialExtent,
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
        PaintScale::IDENTITY,
        None,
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
    let (stops, _) = project_nonlinear_stops_1d(
        &entries,
        false,
        ColorSpaceTag::Oklab,
        HueDirection::Shorter,
        &[0.5],
        false,
        false,
        1.0,
        &[],
        &|u| u,
    )
    .expect("projected stops");
    let has_flag_discontinuity = stops.windows(2).any(|w| {
        (w[0].offset - 0.5).abs() < 1e-4
            && (w[1].offset - w[0].offset).abs() <= 1e-6
            && w[0].color != w[1].color
            && w[1].color.flags.missing() == Missing::EMPTY
    });
    assert!(
        has_flag_discontinuity,
        "expected preserved none-flag hard stop at 0.5, got {stops:?}"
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
        PaintScale::IDENTITY,
        None,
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
        PaintScale::IDENTITY,
        None,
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
        PaintScale::IDENTITY,
        None,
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
        PaintScale::IDENTITY,
        None,
    )
    .expect("stripes_70");
    let s70_stops = match &stripes_70 {
        BuiltGradient::Gradient { gradient, .. } => &gradient.stops,
        BuiltGradient::Bands1D { stops, .. } => stops.as_ref(),
        _ => panic!("70 crisp 10px radial stripes must not collapse to solid average"),
    };
    assert_eq!(s70_stops.first().unwrap().offset, 0.0);
    assert_eq!(s70_stops.last().unwrap().offset, 1.0);
    assert!(s70_stops.len() >= 140);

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
        PaintScale::IDENTITY,
        None,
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
        PaintScale::IDENTITY,
        None,
    )
    .expect("col_v_nonrep");
    let top_rgb = match col_v_nonrep {
        BuiltGradient::Solid(c) => c.components,
        BuiltGradient::Gradient { gradient, .. } => {
            gradient.stops[0].color.to_alpha_color::<Srgb>().components
        }
        BuiltGradient::Bands1D { stops, .. } => stops[0].color.to_alpha_color::<Srgb>().components,
        BuiltGradient::AdaptiveSubdiv(_) | BuiltGradient::Layered { .. } => {
            panic!("unexpected AdaptiveSubdiv/Layered")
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
        PaintScale::IDENTITY,
        None,
    )
    .expect("col_v_rep");
    let rep_top_rgb = match col_v_rep {
        BuiltGradient::Solid(c) => c.components,
        BuiltGradient::Gradient { gradient, .. } => {
            gradient.stops[0].color.to_alpha_color::<Srgb>().components
        }
        BuiltGradient::Bands1D { stops, .. } => stops[0].color.to_alpha_color::<Srgb>().components,
        BuiltGradient::AdaptiveSubdiv(_) | BuiltGradient::Layered { .. } => {
            panic!("unexpected AdaptiveSubdiv/Layered")
        }
    };
    assert!(
        (rep_top_rgb[0] - 0.5).abs() < 0.05 && (rep_top_rgb[2] - 0.5).abs() < 0.05,
        "non-divisor repeating collinear conic top ray must wrap 360deg^- to blue (purple avg), got {rep_top_rgb:?}"
    );
}

#[test]
fn tiny_repeating_period_5k_radial_stripes_and_near_center_conic_precision() {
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
        PaintScale::IDENTITY,
        None,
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
        PaintScale::IDENTITY,
        None,
    )
    .expect("rad_5k");
    let BuiltGradient::Bands1D {
        stops: rad_5k_stops,
        ..
    } = rad_5k
    else {
        panic!(
            "5000px 9px repeating radial (1111 unique knots, texel_phys=1.22px > 0.5px) must stay striped Bands1D"
        );
    };
    assert_eq!(rad_5k_stops.first().unwrap().offset, 0.0);
    assert_eq!(rad_5k_stops.last().unwrap().offset, 1.0);
    assert!(rad_5k_stops.len() <= MAX_NONLINEAR_PROJ_STOPS);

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
        PaintScale::IDENTITY,
        None,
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
        PaintScale::IDENTITY,
        None,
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
        PaintScale::IDENTITY,
        None,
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
        PaintScale::IDENTITY,
        None,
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
        PaintScale::IDENTITY,
        None,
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

#[test]
fn physical_nyquist_no_span_cutoff_scale_plumbing_polar_non_starvation_and_conic_dos_cap() {
    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);
    let px_stop = |rgba: [u8; 4], px: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(px),
        ))),
    };

    // 1. Huge 33,554,432px boxes with 20px repeating periods (span = 5.96e-7 <= 1e-6) MUST stay Gradient
    //    (linear 90deg & 270deg with viewport anchor shift, radial circle & ellipse, conic 0.0001% on 1M px).
    let huge_box = KurboRect::new(0.0, 0.0, 33_554_432.0, 40.0);
    let view_clip = Some(KurboRect::new(0.0, 0.0, 800.0, 600.0));
    for dir in [
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(270.0)),
    ] {
        let built = build_linear(
            true,
            dir,
            GradientColorInterpolation::default(),
            &[
                px_stop([255, 0, 0, 255], 0.0),
                px_stop([0, 0, 255, 255], 20.0),
            ],
            huge_box,
            repeat_both,
            1.0,
            PaintScale::IDENTITY,
            view_clip,
        )
        .expect("huge linear");
        let BuiltGradient::Gradient { gradient, .. } = built else {
            panic!("20px repeating linear on 33M px box must NOT collapse to Solid");
        };
        let GradientKind::Linear(lin) = gradient.kind else {
            panic!("expected linear gradient");
        };
        assert!(
            ((lin.end.x - lin.start.x).abs() - 20.0).abs() < 1e-3,
            "expected 20px GPU period, got {lin:?}"
        );
        // Anchor shift keeps start/end inside/near [0, 800] even for 270deg (full f32 precision!).
        assert!(
            lin.start.x.abs() < 1000.0 && lin.end.x.abs() < 1000.0,
            "expected viewport-anchored f32 coordinates, got {lin:?}"
        );
    }

    // Circle AND ellipse radial with 33M px radius and 20px period must keep pixel-scale radii (end - start == 20.0).
    for size in [
        RadialSize::CircleRadius(FixedPx::from_f64_px(33_554_432.0)),
        RadialSize::EllipseRadii(
            LengthPercentage::Px(FixedPx::from_f64_px(33_554_432.0)),
            LengthPercentage::Px(FixedPx::from_f64_px(16_777_216.0)),
        ),
    ] {
        let built = build_radial(
            true,
            RadialShape::Ellipse,
            size,
            ObjectPositionVal::CENTER,
            GradientColorInterpolation::default(),
            &[
                px_stop([255, 0, 0, 255], 0.0),
                px_stop([0, 0, 255, 255], 20.0),
            ],
            KurboRect::new(0.0, 0.0, 480.0, 480.0),
            repeat_both,
            1.0,
            PaintScale::IDENTITY,
            None,
        )
        .expect("huge radial");
        let BuiltGradient::Gradient { gradient, .. } = built else {
            panic!("20px repeating radial on 33M px radius must NOT collapse to Solid");
        };
        let GradientKind::Radial(rad) = gradient.kind else {
            panic!("expected radial");
        };
        assert!(
            ((rad.end_radius - rad.start_radius) - 20.0).abs() < 1e-2,
            "ellipse/circle radial must scale radii by r_ref (~20.0f32), got {rad:?}"
        );
    }

    // Non-repeating huge radial `circle 33554432px, red 0px, blue 20px` avoids LUT texel-0 crush!
    let nonrep_huge_rad = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(33_554_432.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 20.0),
        ],
        KurboRect::new(0.0, 0.0, 480.0, 480.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("nonrep_huge_rad");
    let BuiltGradient::Gradient {
        gradient: nonrep_rad_g,
        ..
    } = nonrep_huge_rad
    else {
        panic!("expected non-repeating radial gradient");
    };
    let GradientKind::Radial(nonrep_pos) = nonrep_rad_g.kind else {
        panic!("expected radial");
    };
    let expected_end = 20.0 * (256.0_f32 / 255.0_f32);
    assert!(
        (nonrep_pos.end_radius - expected_end).abs() < 1e-2,
        "non-repeating radial end_radius should hug 20px + 1/255 trailing pad ({expected_end}), got {}",
        nonrep_pos.end_radius
    );
    assert!(
        nonrep_rad_g
            .stops
            .iter()
            .any(|s| (s.offset - 255.0 / 256.0).abs() < 1e-4),
        "non-repeating radial must reserve unconditional 1/256 trailing pad slot"
    );

    // Repeating conic 0.0001% (span=1e-6) on 1M x 1M tile has ~6.28px arc period -> must stay Gradient!
    let huge_conic = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 0.0001),
        ],
        KurboRect::new(0.0, 0.0, 1_000_000.0, 1_000_000.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("huge_conic");
    assert!(
        matches!(
            huge_conic,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::RepeatingConic)
        ),
        "repeating conic 0.0001% on 1M x 1M tile must NOT collapse to Solid and must route to AdaptivePlan::RepeatingConic"
    );

    // 2. Physical PaintScale plumbing: 0.4px x 100px at scale=1.5 is 0.6 physical px (>= 0.5) -> NOT subpixel!
    let sub_tile = KurboRect::new(0.0, 0.0, 0.4, 100.0);
    assert!(
        single_axis_subpixel_mode(sub_tile, repeat_both, PaintScale::uniform(1.5)).is_none(),
        "0.4px tile at 1.5x scale (0.6 physical px) must not trigger subpixel projection"
    );
    assert!(
        single_axis_subpixel_mode(sub_tile, repeat_both, PaintScale::IDENTITY).is_some(),
        "0.4px tile at 1.0x scale (0.4 physical px) must trigger subpixel projection"
    );
    assert!(
        single_axis_subpixel_mode(
            KurboRect::new(0.0, 0.0, 0.8, 100.0),
            repeat_both,
            PaintScale::uniform(0.5),
        )
        .is_some(),
        "0.8px tile at 0.5x scale (0.4 physical px) must trigger subpixel projection"
    );
    let rot90_15 =
        PaintScale::from_affine(Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(1.5));
    assert!(
        (rot90_15.linear_period_phys(1.0, 0.0, 0.4) - 0.6).abs() < 1e-6,
        "rotated 90deg x 1.5x physical period must equal 0.6px"
    );

    // 3. Polar non-shorter non-starvation: convert stops to gradient's polar `cs` and assert signed modular hue direction!
    let assert_hue_signed = |stops: &[ColorStop],
                             cs: ColorSpaceTag,
                             hue_idx: usize,
                             expect_positive: &dyn Fn(f32) -> bool,
                             label: &str| {
        for win in stops.windows(2) {
            if (win[1].offset - win[0].offset).abs() <= 1e-6 {
                continue; // Period wrap hard stop
            }
            let h0 = win[0].color.convert(cs).components[hue_idx];
            let h1 = win[1].color.convert(cs).components[hue_idx];
            let mid_u = 0.5 * (win[0].offset + win[1].offset);
            let fwd = if expect_positive(mid_u) {
                (h1 - h0).rem_euclid(360.0)
            } else {
                (h0 - h1).rem_euclid(360.0)
            };
            assert!(
                fwd < 179.0 || fwd > 359.5,
                "{label}: reversed/ambiguous signed hue step {fwd}deg ({h0} -> {h1}) at u={}..{}",
                win[0].offset,
                win[1].offset
            );
        }
    };

    let hsl_increasing_rad = build_radial(
        true,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(1.0)),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::ZERO),
            y: LengthPercentage::Px(FixedPx::from_f64_px(-3.0)),
        },
        GradientColorInterpolation {
            color_space: GradientColorSpace::Hsl,
            hue_direction: GradientHueDirection::Increasing,
        },
        &[
            solid_stop([255, 9, 0, 255], 0.0),
            solid_stop([255, 0, 0, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 800.0, 0.1),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("hsl_increasing_rad");
    if let BuiltGradient::Gradient { gradient, .. } = hsl_increasing_rad {
        assert!(gradient.stops.len() <= MAX_NONLINEAR_PROJ_STOPS);
        assert_hue_signed(
            &gradient.stops,
            ColorSpaceTag::Hsl,
            0,
            &|_| true,
            "hsl_increasing_radial_proj",
        );
    }

    let hint_1pct = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(50.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation {
            color_space: GradientColorSpace::Oklch,
            hue_direction: GradientHueDirection::Longer,
        },
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            GradientStopItem::Hint(GradientStopPos::Percent(FixedPercent::from_f64_percent(
                1.0,
            ))),
            solid_stop([255, 0, 0, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 0.1),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("hint_1pct");
    let BuiltGradient::Gradient {
        gradient: hint_grad,
        ..
    } = hint_1pct
    else {
        panic!("expected projected gradient for 1% hint oklch longer");
    };
    // Center at u = 0.5: left half decreases t (decreasing hue), right half increases t (increasing hue).
    assert_hue_signed(
        &hint_grad.stops,
        ColorSpaceTag::Oklch,
        2,
        &|u| u >= 0.5,
        "hint_1pct_oklch_longer",
    );

    // 4. Adversarial conic dead-iteration DoS (33M px, at 100% 49.99%, 1000 stops, 0.0002%):
    //    must complete almost instantaneously (< 50ms) and return valid bounded BuiltGradient.
    let mut adv_stops = Vec::with_capacity(1000);
    adv_stops.push(solid_stop([255, 0, 0, 255], 0.0));
    for i in 1..999 {
        let c = if i % 2 == 0 {
            [0, 255, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        adv_stops.push(GradientStopItem::ColorStop {
            color: GradientStopColor::srgb(ColorRgba(c)),
            position: None,
        });
    }
    adv_stops.push(solid_stop([0, 0, 255, 255], 0.0002));
    let t0 = std::time::Instant::now();
    let adv_conic = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::from_f64_percent(100.0)),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(49.99)),
        },
        GradientColorInterpolation::default(),
        &adv_stops,
        KurboRect::new(0.0, 0.0, 33_554_432.0, 0.1),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("adv_conic");
    let elapsed = t0.elapsed();
    assert!(
        elapsed.as_millis() < 200,
        "adversarial conic knot loop must be O(1)-capped (< 200ms), took {elapsed:?}"
    );
    if let BuiltGradient::Gradient { gradient, .. } = adv_conic {
        assert!(gradient.stops.len() <= MAX_NONLINEAR_PROJ_STOPS);
    }
}

#[test]
fn rescaled_large_transforms_lut_trailing_pad_minor_avg_local_nyquist_and_unwrapping() {
    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);
    let repeat_y_only = BackgroundRepeatLayer {
        x: BackgroundRepeatAxis::NoRepeat,
        y: BackgroundRepeatAxis::Repeat,
    };
    let px_stop = |rgba: [u8; 4], px: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(px),
        ))),
    };

    // 1. Composed scale(4e6) on tiny logical repeating linear (period_log = 2e-6, phys = 8px)
    //    must stay Gradient with O(1) rescaled endpoints + compensating paint_transform!
    let scale_4m = PaintScale::uniform(4_000_000.0);
    let tiny_rep_lin = build_linear(
        true,
        LinearGradientDirection::ToRight,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 0.0001),
            solid_stop([255, 0, 0, 255], 0.0002),
        ],
        KurboRect::new(0.0, 0.0, 1.0, 1.0),
        repeat_both,
        1.0,
        scale_4m,
        None,
    )
    .expect("tiny_rep_lin");
    let BuiltGradient::Gradient {
        gradient: trl_g,
        paint_transform: trl_xf,
        ..
    } = tiny_rep_lin
    else {
        panic!("8px physical repeating linear under scale(4e6) must NOT collapse to Solid");
    };
    let GradientKind::Linear(trl_pos) = trl_g.kind else {
        panic!("expected linear");
    };
    let seg_len = (trl_pos.end.x - trl_pos.start.x).hypot(trl_pos.end.y - trl_pos.start.y);
    assert!(
        (seg_len - 1.0).abs() < 1e-4 && trl_xf != Affine::IDENTITY,
        "tiny logical linear must rescale to unit length + paint_transform, got len={seg_len} xf={trl_xf:?}"
    );

    // 1b. Tiny logical ellipse (rx=1e-4, ry=2e-4 under scale(4e6) -> 400x800px) stays elliptical + rescaled!
    let tiny_ell = build_radial(
        false,
        RadialShape::Ellipse,
        RadialSize::EllipseRadii(
            LengthPercentage::Percent(FixedPercent::from_f64_percent(0.0001)),
            LengthPercentage::Percent(FixedPercent::from_f64_percent(0.0002)),
        ),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        repeat_both,
        1.0,
        scale_4m,
        None,
    )
    .expect("tiny_ell");
    let BuiltGradient::Gradient {
        gradient: te_g,
        paint_transform: te_xf,
        ..
    } = tiny_ell
    else {
        panic!("400x800px physical ellipse under scale(4e6) must stay Gradient");
    };
    let GradientKind::Radial(te_pos) = te_g.kind else {
        panic!("expected radial");
    };
    let [a, _, _, d, _, _] = te_xf.as_coeffs();
    assert!(
        (te_pos.end_radius - 1.0).abs() < 1e-4 && (d / a - 2.0).abs() < 1e-3,
        "tiny logical ellipse must preserve 1:2 aspect ratio & O(1) radius, got pos={te_pos:?} xf={te_xf:?}"
    );

    // 1c. Anisotropic scale(100, 1) on 0.2x20 repeating conic (0.2deg) stays Gradient!
    let aniso_conic = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([0, 0, 255, 255], 0.2),
        ],
        KurboRect::new(0.0, 0.0, 0.2, 20.0),
        repeat_both,
        1.0,
        PaintScale::from_affine(Affine::scale_non_uniform(100.0, 1.0)),
        None,
    )
    .expect("aniso_conic");
    assert!(
        matches!(aniso_conic, BuiltGradient::Gradient { .. }),
        "scale(100, 1) repeating conic with 3.5px physical stripes must NOT collapse to Solid"
    );

    // 1d. Far-center tiny angle_span repeating conic (`0.005deg`..`0.0014%` -> span = 1.11e-7 turn,
    //     angle_span = 6.98e-7 rad <= 1.1e-6, physical arc period = 6.98px) lowers to linear Gradient!
    let far_tiny_sweep = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(0.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(10_000_000.0)),
        },
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.005),
            solid_stop([0, 0, 255, 255], 0.0014),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("far_tiny_sweep");
    assert!(
        matches!(
            far_tiny_sweep,
            BuiltGradient::Gradient { ref gradient, .. } if matches!(gradient.kind, GradientKind::Linear(_))
        ),
        "far-center repeating conic with angle_span <= 1.1e-6 must lower to linear Gradient"
    );

    // 2. Non-repeating radial trailing hard stop within reachable tile domain (<= sqrt(2)*100%) extends hi = last_t * 256/255!
    for last_pct in [100.0_f64, 120.0] {
        let built_pad = build_radial(
            false,
            RadialShape::Circle,
            RadialSize::Extent(RadialExtent::ClosestSide),
            ObjectPositionVal::CENTER,
            GradientColorInterpolation::default(),
            &[
                solid_stop([255, 0, 0, 255], 0.0),
                solid_stop([255, 0, 0, 255], last_pct),
                solid_stop([0, 0, 255, 255], last_pct),
            ],
            KurboRect::new(0.0, 0.0, 200.0, 200.0),
            repeat_both,
            1.0,
            PaintScale::IDENTITY,
            None,
        )
        .expect("radial trailing pad");
        let BuiltGradient::Gradient { gradient, .. } = built_pad else {
            panic!("expected radial gradient");
        };
        let GradientKind::Radial(pos) = gradient.kind else {
            panic!("expected radial");
        };
        let expected_r = (last_pct * (256.0 / 255.0)) as f32;
        assert!(
            (pos.end_radius - expected_r).abs() < 1e-2,
            "trailing hard stop at {last_pct}% must pad end_radius to {expected_r}, got {}",
            pos.end_radius
        );
        let n = gradient.stops.len();
        assert!(n >= 3);
        let penult = gradient.stops[n - 2];
        let last_s = gradient.stops[n - 1];
        assert!(
            (penult.offset - 255.0 / 256.0).abs() < 1e-5
                && last_s.offset == 1.0
                && last_s.color.to_alpha_color::<Srgb>().components[2] > 0.99,
            "trailing LUT pad must reserve [255/256, 1.0] in pure blue, got penult={penult:?} last={last_s:?}"
        );
    }

    // 2b. Diagonal 45deg repeating linear on 33M x 40 anchored at viewport keeps BOTH x & y near anchor!
    let diag_33m = build_linear(
        true,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(45.0)),
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 20.0),
        ],
        KurboRect::new(0.0, 0.0, 33_554_432.0, 40.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 800.0, 40.0)),
    )
    .expect("diag_33m");
    let BuiltGradient::Gradient {
        gradient: d33_g, ..
    } = diag_33m
    else {
        panic!("expected diagonal repeating linear");
    };
    let GradientKind::Linear(d33_pos) = d33_g.kind else {
        panic!("expected linear");
    };
    assert!(
        (d33_pos.start.x - 400.0).abs() <= 21.0 && (d33_pos.start.y - 20.0).abs() <= 21.0,
        "diagonal repeating linear anchor must project orthogonally near (400, 20), got {:?}",
        d33_pos.start
    );

    // 3. Thin ellipse `ellipse 100px 0.1px at center, red, blue` on 100x0.1 averages minor axis
    //    to ~75% red / 25% blue at center u=0.5 (NOT midline 100% red!).
    let thin_ell = build_radial(
        false,
        RadialShape::Ellipse,
        RadialSize::EllipseRadii(
            LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
            LengthPercentage::Px(FixedPx::from_f64_px(0.1)),
        ),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 0.1),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("thin_ell");
    let BuiltGradient::Gradient {
        gradient: te1_g, ..
    } = thin_ell
    else {
        panic!("expected minor-averaged 1D gradient for thin ellipse");
    };
    let mid_stop = te1_g
        .stops
        .iter()
        .min_by(|a, b| (a.offset - 0.5).abs().total_cmp(&(b.offset - 0.5).abs()))
        .unwrap();
    let mid_c = mid_stop.color.to_alpha_color::<Srgb>().components;
    assert!(
        (mid_c[0] - 0.75).abs() < 0.05 && (mid_c[2] - 0.25).abs() < 0.05,
        "thin ellipse minor-axis average at u=0.5 expected ~75% red / 25% blue, got {mid_c:?}"
    );

    // 4. `repeating-conic-gradient(from 0deg at 50% 0%, red 0deg, blue 0.72deg)`
    //    on 100x0.1 must stay Gradient (NOT collapse by harmonic-mean period!).
    let uf2_conic = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
            y: LengthPercentage::Percent(FixedPercent::ZERO),
        },
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([0, 0, 255, 255], 0.72),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 0.1),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("uf2_conic");
    assert!(
        matches!(uf2_conic, BuiltGradient::Gradient { .. }),
        "repeating conic with visible outer stripes must NOT collapse by harmonic mean"
    );

    // 5. Non-repeating 420-stop `oklch longer hue` radial falls back to rectangular `Oklab`
    //    with zero reversed hue!
    let mut stops_420 = Vec::with_capacity(420);
    let palette = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    for i in 0..420 {
        stops_420.push(solid_stop(palette[i % 3], (i as f64 / 419.0) * 100.0));
    }
    let rad_420 = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(50.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation {
            color_space: GradientColorSpace::Oklch,
            hue_direction: GradientHueDirection::Longer,
        },
        &stops_420,
        KurboRect::new(0.0, 0.0, 100.0, 0.1),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rad_420");
    let BuiltGradient::Gradient {
        gradient: r420_g, ..
    } = rad_420
    else {
        panic!("expected Oklab fallback gradient");
    };
    assert_eq!(
        r420_g.interpolation_cs,
        ColorSpaceTag::Oklab,
        "overflowing non-repeating polar non-shorter gradient must emit rectangular Oklab"
    );
    assert_eq!(r420_g.stops.first().unwrap().offset, 0.0);
    assert_eq!(r420_g.stops.last().unwrap().offset, 1.0);

    // 6. `repeating-conic-gradient(from 0deg at 0% 50.1%, red 0deg, blue 90deg)`
    //    on 1000x0.1 stays pure blue across u in [0.19, 1.0] (NO 1e-7 sawtooth wrap to red!).
    let proj_conic_nowrap = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::ZERO),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.1)),
        },
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([0, 0, 255, 255], 90.0),
        ],
        KurboRect::new(0.0, 0.0, 1000.0, 0.1),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("proj_conic_nowrap");
    let BuiltGradient::Gradient {
        gradient: nowrap_g, ..
    } = proj_conic_nowrap
    else {
        panic!("expected projected conic");
    };
    for st in nowrap_g.stops.iter().filter(|s| s.offset >= 0.19) {
        let c = st.color.to_alpha_color::<Srgb>().components;
        assert!(
            c[2] > 0.99 && c[0] < 0.01,
            "u >= 0.19 must stay pure blue (no 1e-7 false period wrap to red), got {c:?} at u={}",
            st.offset
        );
    }

    // 7. `circle 3px at -28193828px 50%` with lime|blue hard stop at 28203328px
    //    on 19000x0.4 repeat-y preserves sharp lime->blue hard stop at u = 0.5!
    let far_proj_rad = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(3.0)),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-28_193_828.0)),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
        },
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 255, 0, 255], 28_203_328.0),
            px_stop([0, 0, 255, 255], 28_203_328.0),
        ],
        KurboRect::new(-9200.0, 0.0, 9800.0, 0.4),
        repeat_y_only,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("far_proj_rad");
    let BuiltGradient::Bands1D {
        stops: far_proj_stops,
        ..
    } = far_proj_rad
    else {
        panic!(
            "19000px projected radial with hard stop (texel_phys=4.64px > 0.5px) must route to Bands1D"
        );
    };
    let has_hard_lime_blue = far_proj_stops.windows(2).any(|w| {
        let c0 = w[0].color.to_alpha_color::<Srgb>().components;
        let c1 = w[1].color.to_alpha_color::<Srgb>().components;
        (w[0].offset - 0.5).abs() < 1e-4
            && (w[1].offset - 0.5).abs() < 1e-4
            && c0[1] > 0.95
            && c1[2] > 0.95
    });
    assert!(
        has_hard_lime_blue,
        "huge normalized radial stop P=9.4e6 must emit crisp lime|blue hard stop at u=0.5"
    );
}

#[test]
fn offtile_lut_clip_tiny_conic_collinear_diagonal_and_axis_invariants() {
    let px_stop = |rgba: [u8; 4], px: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(px),
        ))),
    };
    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);
    let repeat_y_only = BackgroundRepeatLayer {
        x: BackgroundRepeatAxis::NoRepeat,
        y: BackgroundRepeatAxis::Repeat,
    };
    let no_repeat = BackgroundRepeatLayer::both(BackgroundRepeatAxis::NoRepeat);

    // 1. Off-tile stops on non-repeating linear (positive & negative), radial, and conic clip to reachable domain.
    let lin_off = build_linear(
        false,
        LinearGradientDirection::ToRight,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 100.0),
            px_stop([255, 255, 0, 255], 33_554_432.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("lin_off");
    let BuiltGradient::Gradient {
        gradient: g_lin, ..
    } = lin_off
    else {
        panic!("expected linear gradient");
    };
    let GradientKind::Linear(lpos) = g_lin.kind else {
        panic!("expected linear kind");
    };
    assert!(
        (lpos.start.x - 0.0).abs() < 1e-3 && (lpos.end.x - 100.0).abs() < 1e-3,
        "off-tile 33M stop must clip linear span to [0, 100], got {lpos:?}"
    );
    assert!(
        g_lin
            .stops
            .last()
            .unwrap()
            .color
            .to_alpha_color::<Srgb>()
            .components[2]
            > 0.99
    );

    let lin_neg_off = build_linear(
        false,
        LinearGradientDirection::ToRight,
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 255, 0, 255], -33_554_432.0),
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("lin_neg_off");
    let BuiltGradient::Gradient {
        gradient: g_lneg, ..
    } = lin_neg_off
    else {
        panic!("expected linear gradient");
    };
    let GradientKind::Linear(lneg_pos) = g_lneg.kind else {
        panic!("expected linear kind");
    };
    assert!((lneg_pos.start.x - 0.0).abs() < 1e-3 && (lneg_pos.end.x - 100.0).abs() < 1e-3);

    // Tight-hugged leading hard stop `red 50%, blue 50%, green 60%` reserves leading pad slot so lo < 0.5!
    let lin_lead = build_linear(
        false,
        LinearGradientDirection::ToRight,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 50.0),
            solid_stop([0, 0, 255, 255], 50.0),
            solid_stop([0, 255, 0, 255], 60.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("lin_lead");
    let BuiltGradient::Gradient {
        gradient: g_lead, ..
    } = lin_lead
    else {
        panic!("expected leading-pad linear");
    };
    let GradientKind::Linear(lead_pos) = g_lead.kind else {
        panic!("expected linear kind");
    };
    assert!(
        lead_pos.start.x < 50.0 - 1e-3
            && g_lead.stops[0].color.to_alpha_color::<Srgb>().components[0] > 0.99,
        "leading hard stop must reserve leading LUT pad in red, got pos={lead_pos:?} stop0={:?}",
        g_lead.stops[0]
    );

    let rad_off = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(50.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 100.0),
            px_stop([255, 255, 0, 255], 33_554_432.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rad_off");
    let BuiltGradient::Gradient {
        gradient: g_rad, ..
    } = rad_off
    else {
        panic!("expected radial gradient");
    };
    let GradientKind::Radial(rpos) = g_rad.kind else {
        panic!("expected radial kind");
    };
    let expected_corner = (50.0 * std::f64::consts::SQRT_2) as f32;
    assert!(
        (rpos.end_radius - expected_corner).abs() < 0.5,
        "off-tile 33M radial stop must clip end_radius to corner ~{expected_corner}, got {}",
        rpos.end_radius
    );

    let conic_off = build_conic(
        false,
        FixedDeg::from_f64_deg(0.0),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([0, 0, 255, 255], 360.0),
            angle_stop([255, 255, 0, 255], 2_000_000.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("conic_off");
    let BuiltGradient::Gradient {
        gradient: g_conic, ..
    } = conic_off
    else {
        panic!("expected conic gradient");
    };
    let GradientKind::Sweep(spos) = g_conic.kind else {
        panic!("expected sweep kind");
    };
    assert!(
        spos.start_angle.abs() < 1e-4 && (spos.end_angle - std::f32::consts::TAU).abs() < 1e-3,
        "off-domain 2000000deg conic stop must clip to [0, 2pi], got {spos:?}"
    );

    // 2. Tiny-span repeating conic (`0.0011% .. 0.004deg`) on centered 10M x 100 tile:
    //    visible slice [0, 100] x [0, 100] lowers to linear Gradient (~3.49px period), while centered on (5M, 50) collapses to Solid.
    let tiny_stops = [
        solid_stop([255, 0, 0, 255], 0.0011),
        angle_stop([0, 0, 255, 255], 0.004),
    ];
    let big_tile = KurboRect::new(0.0, 0.0, 10_000_000.0, 100.0);
    let edge_vis = build_conic(
        true,
        FixedDeg::from_f64_deg(0.0),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &tiny_stops,
        big_tile,
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 100.0, 100.0)),
    )
    .expect("edge_vis");
    let BuiltGradient::Gradient {
        gradient: g_edge,
        paint_transform: xf_edge,
        ..
    } = edge_vis
    else {
        panic!("visible edge of 10M centered tiny-span conic must linearize, not Solid");
    };
    let GradientKind::Linear(epos) = g_edge.kind else {
        panic!("expected linearized conic");
    };
    let ep0 = xf_edge * epos.start;
    let ep1 = xf_edge * epos.end;
    let period_edge = ep0.distance(ep1);
    assert!(
        (period_edge - 3.49).abs() < 0.05 && (ep1.y - ep0.y) < 0.0,
        "left edge of 10M centered tile must have ~3.49px period pointing -Y, got len={period_edge}, dy={}",
        ep1.y - ep0.y
    );

    let center_vis = build_conic(
        true,
        FixedDeg::from_f64_deg(0.0),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &tiny_stops,
        big_tile,
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(4_999_950.0, 0.0, 5_000_050.0, 100.0)),
    )
    .expect("center_vis");
    assert!(
        matches!(center_vis, BuiltGradient::Solid(_)),
        "visible slice right on conic center (5M, 50) is sub-Nyquist and must collapse to Solid"
    );

    // Straddling two tiles: left tile (-10M..0) has +Y tangent, right tile (0..10M) has -Y tangent.
    let left_tile = KurboRect::new(-10_000_000.0, 0.0, 0.0, 100.0);
    let left_vis = build_conic(
        true,
        FixedDeg::from_f64_deg(0.0),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &tiny_stops,
        left_tile,
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(-50.0, 0.0, 50.0, 100.0)),
    )
    .expect("left_vis");
    let BuiltGradient::Gradient {
        gradient: g_left,
        paint_transform: xf_left,
        ..
    } = left_vis
    else {
        panic!("expected linear on left straddling tile");
    };
    let GradientKind::Linear(lstr) = g_left.kind else {
        panic!("expected linear");
    };
    assert!(
        (xf_left * lstr.end).y - (xf_left * lstr.start).y > 0.0,
        "right edge of left tile must have +Y tangent"
    );

    // 3. `conic-gradient(from 0deg at 100% 0%, red 0 180, blue 180 360)` under scale(1, 0.004)
    //    uses inward limit at u=1.0 -> folds to Solid(BLUE), never outward RED!
    let at_100 = build_conic(
        false,
        FixedDeg::from_f64_deg(0.0),
        ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::from_f64_percent(100.0)),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(0.0)),
        },
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([255, 0, 0, 255], 180.0),
            angle_stop([0, 0, 255, 255], 180.0),
            angle_stop([0, 0, 255, 255], 360.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        repeat_y_only,
        1.0,
        PaintScale::from_affine(Affine::scale_non_uniform(1.0, 0.004)),
        None,
    )
    .expect("at_100");
    match at_100 {
        BuiltGradient::Solid(c) => {
            assert!(
                c.components[2] > 0.99 && c.components[0] < 0.01,
                "conic at 100% 0% must fold to pure blue, got {:?}",
                c.components
            );
        }
        BuiltGradient::Gradient { gradient, .. } => {
            let last_c = gradient
                .stops
                .last()
                .unwrap()
                .color
                .to_alpha_color::<Srgb>()
                .components;
            assert!(
                last_c[2] > 0.99 && last_c[0] < 0.01,
                "u=1.0 stop must use inward blue limit (not outward red), got {last_c:?}"
            );
        }
        BuiltGradient::Bands1D { stops, .. } => {
            let last_c = stops
                .last()
                .unwrap()
                .color
                .to_alpha_color::<Srgb>()
                .components;
            assert!(
                last_c[2] > 0.99 && last_c[0] < 0.01,
                "u=1.0 stop must use inward blue limit (not outward red), got {last_c:?}"
            );
        }
        BuiltGradient::AdaptiveSubdiv(_) | BuiltGradient::Layered { .. } => {
            panic!("unexpected AdaptiveSubdiv/Layered")
        }
    }

    // 4. `33,554,432 x 1/60`, `scale(29)`, `conic-gradient(from 0deg at 3px 50%, red, blue)`
    //    emits centered `Extend::Pad` step at x=3.0 with hard stop at exact offset=0.5!
    let coll_3px = build_conic(
        false,
        FixedDeg::from_f64_deg(0.0),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(3.0)),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
        },
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([0, 0, 255, 255], 360.0),
        ],
        KurboRect::new(0.0, 0.0, 33_554_432.0, 1.0 / 60.0),
        repeat_y_only,
        1.0,
        PaintScale::from_affine(Affine::scale(29.0)),
        None,
    )
    .expect("coll_3px");
    let BuiltGradient::Gradient {
        gradient: g_coll,
        paint_transform: xf_coll,
        ..
    } = coll_3px
    else {
        panic!("near-edge collinear conic at 3px on 33M tile must NOT collapse to Solid");
    };
    assert_eq!(g_coll.extend, Extend::Pad);
    let GradientKind::Linear(cpos) = g_coll.kind else {
        panic!("expected linear step");
    };
    let mid_x = 0.5 * ((xf_coll * cpos.start).x + (xf_coll * cpos.end).x);
    assert!(
        (mid_x - 3.0).abs() < 1e-6,
        "step midpoint must be x=3.0, got {mid_x}"
    );
    assert!(
        g_coll
            .stops
            .windows(2)
            .any(|w| (w[0].offset - 0.5).abs() < 1e-6 && (w[1].offset - 0.5).abs() < 1e-6),
        "near-edge collinear conic must place hard step at exact offset 0.5"
    );

    // 5. `project_diagonal_linear` under `scale(1000, 1)` preserves box-filter edge `pt + 0.5*dt_minor`.
    let diag_scale = build_linear(
        true,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(45.0)),
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([255, 0, 0, 255], 25.0),
            solid_stop([0, 0, 255, 255], 25.0),
            solid_stop([0, 0, 255, 255], 50.0),
        ],
        KurboRect::new(0.0, 0.0, 2000.0, 0.0006),
        repeat_both,
        1.0,
        PaintScale::from_affine(Affine::scale_non_uniform(1000.0, 1.0)),
        None,
    )
    .expect("diag_scale");
    let BuiltGradient::Bands1D {
        stops: ds_stops, ..
    } = diag_scale
    else {
        panic!("2M px scaled diagonal linear with hard stop must route to LUT-safe Bands1D");
    };
    let has_blue_edge = ds_stops.iter().any(|s| {
        s.offset > 0.5 && s.offset < 0.5005 && s.color.to_alpha_color::<Srgb>().components[2] > 0.99
    });
    assert!(
        has_blue_edge,
        "box-filter right edge 0.5 + 3e-7 must be preserved in pure blue (not dropped by 1e-6 dedup)"
    );

    // 6. Thin ellipse (`b_max` vs `b_min`): `rx=100, ry=0.01`, `tile=200x0.2`, `span=0.002`
    //    has `s_min=0, b_min=0, b_max=10`, so true max local period at `(0, b_max)` is ~20px >= 0.5px (NOT Solid!).
    let thin_bmax = build_radial(
        true,
        RadialShape::Ellipse,
        RadialSize::EllipseRadii(
            LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
            LengthPercentage::Px(FixedPx::from_f64_px(0.01)),
        ),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 0.2),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 0.2),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("thin_bmax");
    assert!(
        matches!(thin_bmax, BuiltGradient::Gradient { .. }),
        "thin ellipse with resolvable max local period at b_max must stay Gradient (not collapse via b_min)"
    );

    // 7. `to top right` on extreme aspect ratio `1/60 x 33,554,432` is Diagonal (axis=None),
    //    while exact cardinal angles 0/90/180/270 produce bit-exact unit directions.
    assert_eq!(
        resolve_linear_dir(
            LinearGradientDirection::Angle(FixedDeg::from_f64_deg(0.0)),
            10.0,
            10.0
        ),
        (0.0, -1.0)
    );
    assert_eq!(
        resolve_linear_dir(
            LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
            10.0,
            10.0
        ),
        (1.0, 0.0)
    );
    assert_eq!(
        resolve_linear_dir(
            LinearGradientDirection::Angle(FixedDeg::from_f64_deg(180.0)),
            10.0,
            10.0
        ),
        (0.0, 1.0)
    );
    assert_eq!(
        resolve_linear_dir(
            LinearGradientDirection::Angle(FixedDeg::from_f64_deg(270.0)),
            10.0,
            10.0
        ),
        (-1.0, 0.0)
    );
    let extreme_diag = build_linear(
        false,
        LinearGradientDirection::ToTopRight,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 1.0 / 60.0, 33_554_432.0),
        no_repeat,
        1.0,
        PaintScale::from_affine(Affine::scale_non_uniform(1e9, 1.0)),
        None,
    )
    .expect("extreme_diag");
    assert!(
        matches!(
            extreme_diag,
            BuiltGradient::Gradient {
                linear_fast: None,
                ..
            }
        ),
        "magic-corner ToTopRight on extreme aspect ratio must NOT misclassify as Horizontal"
    );
}

#[test]
fn unconditional_lut_pad_visible_clip_offcenter_conic_tiny_conic_and_far_radial() {
    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);
    let no_repeat = BackgroundRepeatLayer::both(BackgroundRepeatAxis::NoRepeat);
    let space_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Space);
    let solid_stop = |rgba: [u8; 4], pct: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Percent(FixedPercent::from_f64_percent(
            pct,
        ))),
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

    // 1. Unconditional 1/256 leading pad slot for narrow first segment, steep hint, and polar space.
    let narrow_lead = build_linear(
        false,
        LinearGradientDirection::ToRight,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 50.0),
            solid_stop([0, 0, 255, 255], 50.01),
            solid_stop([0, 255, 0, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 40.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("narrow_lead");
    let BuiltGradient::Gradient {
        gradient: g_nl,
        paint_transform: xf_nl,
        ..
    } = narrow_lead
    else {
        panic!("expected linear gradient");
    };
    let GradientKind::Linear(pos_nl) = g_nl.kind else {
        panic!("expected linear kind");
    };
    assert!(
        (xf_nl * pos_nl.start).x < 100.0,
        "start point must shift left for 1/256 pad slot, got {}",
        (xf_nl * pos_nl.start).x
    );
    assert!(
        (g_nl.stops[0].offset - 0.0).abs() < 1e-6
            && (g_nl.stops[1].offset - 1.0 / 256.0).abs() < 1e-4,
        "leading pad slot [0, 1/256] must be unconditionally reserved, got {:?}",
        g_nl.stops
    );
    let c0 = g_nl.stops[0].color.to_alpha_color::<Srgb>().components;
    let c1 = g_nl.stops[1].color.to_alpha_color::<Srgb>().components;
    assert!(c0[0] > 0.99 && c0[2] < 0.01 && c1[0] > 0.99 && c1[2] < 0.01);

    let steep_hint = build_linear(
        false,
        LinearGradientDirection::ToRight,
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 50.0),
            GradientStopItem::Hint(GradientStopPos::Length(LengthPercentage::Percent(
                FixedPercent::from_f64_percent(50.5),
            ))),
            solid_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 40.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("steep_hint");
    let BuiltGradient::Gradient { gradient: g_sh, .. } = steep_hint else {
        panic!("expected linear");
    };
    assert!((g_sh.stops[1].offset - 1.0 / 256.0).abs() < 1e-4);

    let polar_lead = build_linear(
        false,
        LinearGradientDirection::ToRight,
        GradientColorInterpolation {
            color_space: GradientColorSpace::Oklch,
            hue_direction: GradientHueDirection::Longer,
        },
        &[
            solid_stop([255, 0, 0, 255], 50.0),
            solid_stop([0, 0, 255, 255], 50.1),
            solid_stop([0, 255, 0, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 40.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("polar_lead");
    let BuiltGradient::Gradient { gradient: g_pl, .. } = polar_lead else {
        panic!("expected polar linear");
    };
    assert!((g_pl.stops[1].offset - 1.0 / 256.0).abs() < 1e-4);

    // 2. Per-axis visible clip on default-repeat tall boxes + tile_repeat_gradient reuse + off-center conic.
    let vis_800x600 = KurboRect::new(0.0, 0.0, 800.0, 600.0);
    let partial_eval = visible_tile_eval_rect(
        KurboRect::new(0.0, 0.0, 10_000.0, 500.0),
        repeat_both,
        Some(vis_800x600),
    );
    assert_eq!(partial_eval, KurboRect::new(0.0, 0.0, 800.0, 500.0));

    let tall_lin = build_linear(
        false,
        LinearGradientDirection::ToBottom,
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([255, 0, 0, 255], 20.0),
            px_stop([255, 255, 255, 255], 20.0),
            solid_stop([255, 255, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 800.0, 100_000.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(vis_800x600),
    )
    .expect("tall_lin");
    let BuiltGradient::Gradient {
        gradient: g_tl,
        paint_transform: xf_tl,
        linear_fast: Some(lf_tl),
        ..
    } = tall_lin
    else {
        panic!("expected tall linear with linear_fast");
    };
    let GradientKind::Linear(pos_tl) = g_tl.kind else {
        panic!("expected linear");
    };
    assert!(((xf_tl * pos_tl.end).y - 600.0).abs() < 1e-3);
    let (rep_tl, _) = lf_tl.tile_repeat_gradient.as_deref().expect("tile_repeat");
    assert_eq!(rep_tl.extend, Extend::Pad);
    assert!(
        rep_tl
            .stops
            .iter()
            .any(|s| (s.offset - 20.0 / 600.0).abs() < 1e-4),
        "tall repeat linear must preserve 20px stop at offset ~0.0333 inside tile_repeat_gradient"
    );

    let tall_rad = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(50_000.0)),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(400.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
        },
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 10.0),
            px_stop([0, 0, 255, 255], 10.0),
            solid_stop([0, 255, 0, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 800.0, 100_000.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(vis_800x600),
    )
    .expect("tall_rad");
    let BuiltGradient::Gradient { gradient: g_tr, .. } = tall_rad else {
        panic!("expected tall radial");
    };
    let GradientKind::Radial(pos_tr) = g_tr.kind else {
        panic!("expected radial");
    };
    assert!(
        pos_tr.end_radius < 700.0 && pos_tr.start_radius > 5.0 && pos_tr.start_radius < 10.0,
        "tall repeat radial must clip to visible ~640px domain with leading pad slot, got {}..{}",
        pos_tr.start_radius,
        pos_tr.end_radius
    );

    // Off-center non-repeating conic with hard stops at r=50_000px lowers directly to tangent Linear
    // (avoiding GPU xy_to_unit_angle 45deg octant jump), while smooth wide-span off-center stays clamped Sweep.
    let off_conic = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-50_000.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
        },
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([255, 0, 0, 255], 89.95),
            deg_stop([0, 0, 255, 255], 89.95),
            deg_stop([0, 0, 255, 255], 89.98),
            deg_stop([0, 255, 0, 255], 89.98),
            deg_stop([0, 255, 0, 255], 360.0),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("off_conic");
    let BuiltGradient::Gradient {
        gradient: g_oc,
        paint_transform: xf_oc,
        ..
    } = off_conic
    else {
        panic!("expected off-center conic");
    };
    let GradientKind::Linear(pos_oc) = g_oc.kind else {
        panic!("expected tangent Linear for r=50000 hard-stop off-center conic");
    };
    assert_eq!(g_oc.extend, Extend::Pad);
    let p0_oc = xf_oc * pos_oc.start;
    let p1_oc = xf_oc * pos_oc.end;
    let blue_stop_oc = g_oc
        .stops
        .iter()
        .find(|s| s.color.to_alpha_color::<Srgb>().components[2] > 0.99)
        .expect("blue stop");
    let blue_y_oc = p0_oc.y + f64::from(blue_stop_oc.offset) * (p1_oc.y - p0_oc.y);
    assert!(
        (blue_y_oc - 56.28).abs() < 0.5,
        "off-center conic 89.95deg step must land near y=56.28, got {blue_y_oc}"
    );
    let smooth_off_conic = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-50_000.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
        },
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([0, 0, 255, 255], 360.0),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("smooth_off_conic");
    let BuiltGradient::Gradient {
        gradient: g_soc, ..
    } = smooth_off_conic
    else {
        panic!("expected smooth off-center conic");
    };
    let GradientKind::Sweep(sw_oc) = g_soc.kind else {
        panic!("expected clamped Sweep for smooth 0..360deg off-center conic");
    };
    let wedge_deg = (sw_oc.end_angle - sw_oc.start_angle).to_degrees();
    assert!(
        wedge_deg < 0.3 && wedge_deg > 0.2,
        "smooth off-center conic Sweep must clamp to ~0.23deg visible wedge, got {wedge_deg}deg"
    );

    // Far off-center non-repeating conic lowers directly to tangent Extend::Pad Linear.
    let far_conic = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-10_000_000.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
        },
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([255, 0, 0, 255], 24.9999),
            solid_stop([0, 0, 255, 255], 24.9999),
            solid_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("far_conic");
    let BuiltGradient::Gradient {
        gradient: g_fc,
        paint_transform: xf_fc,
        ..
    } = far_conic
    else {
        panic!("expected far off-center conic linear lowering");
    };
    let GradientKind::Linear(pos_fc) = g_fc.kind else {
        panic!(
            "far off-center conic must lower to Linear, got {:?}",
            g_fc.kind
        );
    };
    assert_eq!(g_fc.extend, Extend::Pad);
    let p0_fc = xf_fc * pos_fc.start;
    let p1_fc = xf_fc * pos_fc.end;
    let step_stop = g_fc
        .stops
        .iter()
        .find(|s| s.color.to_alpha_color::<Srgb>().components[2] > 0.99)
        .expect("blue stop");
    let step_y = p0_fc.y + f64::from(step_stop.offset) * (p1_fc.y - p0_fc.y);
    assert!(
        (step_y - 37.168).abs() < 0.25,
        "far conic step at 24.9999% (r=10M) must land near y=37.17, got {step_y}"
    );

    // 3. Exact tiny_conic_phase_err bound, TinyConic dispatch, Space exclusion, anisotropic center-corner.
    let vis_800 = KurboRect::new(0.0, 0.0, 800.0, 800.0);
    let tiny_span = (0.004 / 360.0) - 0.000011;
    let err_root = tiny_conic_phase_err(vis_800, -715_797.5, 400.0, tiny_span).expect("err_root");
    assert!(
        err_root > 0.4 && err_root < 0.5,
        "root phase error should be ~0.447, got {err_root}"
    );
    let err_100 = tiny_conic_phase_err(
        KurboRect::new(700.0, 700.0, 800.0, 800.0),
        -715_797.5,
        400.0,
        tiny_span,
    )
    .expect("err_100");
    assert!(
        err_100 <= TINY_CONIC_MAX_PHASE_ERR,
        "100x100 sub-quad phase error must be <= 0.01, got {err_100}"
    );
    let tiny_curved_conic = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-715_797.5)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(400.0)),
        },
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0011),
            deg_stop([0, 0, 255, 255], 0.004),
        ],
        KurboRect::new(0.0, 0.0, 1600.0, 1600.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        Some(vis_800),
    )
    .expect("tiny_curved_conic");
    assert!(
        matches!(
            tiny_curved_conic,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::RepeatingConic)
        ),
        "high-curvature tiny conic must route to adaptive AdaptivePlan::RepeatingConic"
    );

    assert_eq!(
        single_visible_tile_axes(
            KurboRect::new(0.0, 0.0, 1600.0, 1600.0),
            space_both,
            KurboRect::new(0.0, 0.0, 100.0, 100.0)
        ),
        (false, false),
        "Space repeat must NEVER be treated as single_visible_tile"
    );
    let space_tiny = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-715_797.5)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(400.0)),
        },
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0011),
            deg_stop([0, 0, 255, 255], 0.004),
        ],
        KurboRect::new(0.0, 0.0, 1600.0, 1600.0),
        space_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 100.0, 100.0)),
    )
    .expect("space_tiny");
    assert!(
        matches!(
            space_tiny,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::RepeatingConic)
        ),
        "Space repeat tiny conic must NOT pin to primary_tile"
    );

    let aniso_tiny = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::ZERO),
            y: LengthPercentage::Px(FixedPx::ZERO),
        },
        GradientColorInterpolation::default(),
        &[
            solid_stop([255, 0, 0, 255], 0.0011),
            deg_stop([0, 0, 255, 255], 0.004),
        ],
        KurboRect::new(0.0, 0.0, 0.008, 800.0),
        no_repeat,
        1.0,
        PaintScale::from_affine(Affine::scale_non_uniform(100_000.0, 1.0)),
        Some(KurboRect::new(0.0, 0.0, 0.008, 800.0)),
    )
    .expect("aniso_tiny");
    assert!(
        matches!(
            aniso_tiny,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::RepeatingConic)
        ),
        "anisotropic scale(100000, 1) center-corner tiny conic must route to AdaptivePlan::RepeatingConic"
    );

    // 4. Far-center radial tangent linear lowering (8px + 0.6px/3px + repeating 2px).
    let far_tan_rad = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(3.0)),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-28_193_828.0)),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
        },
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 28_203_328.0),
            px_stop([0, 0, 255, 255], 28_203_336.0),
        ],
        KurboRect::new(-9440.0, 0.0, 9560.0, 20.0),
        BackgroundRepeatLayer {
            x: BackgroundRepeatAxis::NoRepeat,
            y: BackgroundRepeatAxis::Repeat,
        },
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 120.0, 20.0)),
    )
    .expect("far_tan_rad");
    let BuiltGradient::Gradient {
        gradient: g_far_tan,
        paint_transform: xf_far_tan,
        ..
    } = far_tan_rad
    else {
        panic!("expected far-center radial gradient");
    };
    let GradientKind::Linear(pos_far_tan) = g_far_tan.kind else {
        panic!(
            "large r0/dr radial must lower to Linear to avoid f32 cancellation, got {:?}",
            g_far_tan.kind
        );
    };
    assert_eq!(g_far_tan.extend, Extend::Pad);
    let x0_far_tan = (xf_far_tan * pos_far_tan.start).x;
    let x1_far_tan = (xf_far_tan * pos_far_tan.end).x;
    assert!(
        (x0_far_tan - 60.0).abs() < 0.1 && (x1_far_tan - 68.0).abs() < 0.1,
        "far-center radial linear transition must span ~[60, 68], got [{x0_far_tan}, {x1_far_tan}]"
    );

    let far_sub_ulp_rad = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(100.0)),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-33_554_400.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(0.5)),
        },
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 33_554_400.2),
            px_stop([0, 0, 255, 255], 33_554_400.8),
        ],
        KurboRect::new(0.0, 0.0, 1.0, 1.0),
        no_repeat,
        1.0,
        PaintScale::uniform(100.0),
        Some(KurboRect::new(0.0, 0.0, 1.0, 1.0)),
    )
    .expect("far_sub_ulp_rad");
    assert!(
        matches!(
            far_sub_ulp_rad,
            BuiltGradient::Gradient { gradient, .. }
                if matches!(gradient.kind, GradientKind::Linear(_)) && gradient.extend == Extend::Pad
        ),
        "far-center sub-ULP radial under scale(100) must lower to Linear Extend::Pad (not Solid)"
    );

    let far_rep_rad = build_radial(
        true,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(100.0)),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-33_554_400.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
        },
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 2.0),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("far_rep_rad");
    let BuiltGradient::Gradient {
        gradient: g_frr,
        paint_transform: xf_frr,
        ..
    } = far_rep_rad
    else {
        panic!("expected far repeating radial");
    };
    let GradientKind::Linear(pos_frr) = g_frr.kind else {
        panic!("far repeating radial must lower to Linear");
    };
    assert_eq!(g_frr.extend, Extend::Repeat);
    let period_frr = (xf_frr * pos_frr.end).distance(xf_frr * pos_frr.start);
    assert!(
        (period_frr - 2.0).abs() < 1e-4,
        "far repeating radial linear period must be 2.0px, got {period_frr}"
    );
}

#[test]
fn tile_repeat_lut_conic_45_far_radial_adaptive_and_leading_overlay() {
    use super::super::gradient_overlay::OverlayPaint;
    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);
    let no_repeat = BackgroundRepeatLayer::both(BackgroundRepeatAxis::NoRepeat);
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

    // 1. Huge tile with narrow 100px band disables unsafe full-tile Extend::Repeat fast path,
    //    while 2px tile keeps tile_repeat_gradient enabled.
    let huge_tile_lin = build_linear(
        false,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 100.0),
            px_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(100.0, 0.0, 2_000_100.0, 100.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 800.0, 100.0)),
    )
    .expect("huge_tile_lin");
    let BuiltGradient::Gradient {
        linear_fast: Some(lf_huge),
        ..
    } = huge_tile_lin
    else {
        panic!("expected linear gradient with linear_fast");
    };
    assert!(
        lf_huge.tile_repeat_gradient.is_none(),
        "2_000_000px tile with 100px band must NOT build crushed full-tile tile_repeat_gradient"
    );

    let small_tile_lin = build_linear(
        false,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        GradientColorInterpolation::default(),
        &[
            pct_stop([255, 0, 0, 255], 0.0),
            pct_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 2.0, 100.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 800.0, 100.0)),
    )
    .expect("small_tile_lin");
    let BuiltGradient::Gradient {
        linear_fast: Some(lf_small),
        ..
    } = small_tile_lin
    else {
        panic!("expected small linear gradient");
    };
    assert!(
        lf_small.tile_repeat_gradient.is_some(),
        "2px tile must keep single-draw tile_repeat_gradient fast path"
    );

    // 2. Conic 45deg smooth ramp lowers to single-plane Linear; non-integer repeating seam
    //    routes to AdaptiveSubdiv(RepeatingConic); centered 0..10deg stays native Sweep.
    let conic_45 = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-200_000.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(200_200.0)),
        },
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 44.995),
            deg_stop([0, 0, 255, 255], 45.005),
        ],
        KurboRect::new(0.0, 0.0, 400.0, 400.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("conic_45");
    assert!(
        matches!(
            conic_45,
            BuiltGradient::Gradient { gradient, .. }
                if matches!(gradient.kind, GradientKind::Linear(_)) && gradient.extend == Extend::Pad
        ),
        "44.995deg..45.005deg off-center conic must lower to single-plane Linear Extend::Pad"
    );

    let rep_seam = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(400.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(200_000.0)),
        },
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([0, 0, 255, 255], 1.08),
        ],
        KurboRect::new(0.0, 0.0, 800.0, 400.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rep_seam");
    assert!(
        matches!(
            rep_seam,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::RepeatingConic)
        ),
        "non-integer repeating conic crossing 0deg seam at r=200000 must route to RepeatingConic subdiv"
    );

    let centered_10deg = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([0, 0, 255, 255], 10.0),
        ],
        KurboRect::new(0.0, 0.0, 400.0, 400.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("centered_10deg");
    assert!(
        matches!(
            centered_10deg,
            BuiltGradient::Gradient { gradient, .. } if matches!(gradient.kind, GradientKind::Sweep(_))
        ),
        "ordinary centered 0..10deg repeating conic must stay native GPU Sweep"
    );

    // 3. All 4 far-center radial repros with sagitta > 0.01 route to AdaptivePlan::FarRadial.
    let far_cases = [
        (
            true,
            RadialShape::Ellipse,
            RadialSize::EllipseRadii(
                LengthPercentage::Px(FixedPx::from_f64_px(2.0)),
                LengthPercentage::Px(FixedPx::from_f64_px(0.1)),
            ),
            -30_000_000.0,
            100.0,
            vec![
                px_stop([255, 0, 0, 255], 0.0),
                px_stop([0, 0, 255, 255], 2.0),
            ],
            KurboRect::new(0.0, 0.0, 200.0, 200.0),
        ),
        (
            true,
            RadialShape::Circle,
            RadialSize::CircleRadius(FixedPx::from_f64_px(0.6)),
            -12_000_000.0,
            400.0,
            vec![
                px_stop([255, 0, 0, 255], 0.0),
                px_stop([0, 0, 255, 255], 0.6),
            ],
            KurboRect::new(0.0, 0.0, 800.0, 800.0),
        ),
        (
            true,
            RadialShape::Ellipse,
            RadialSize::EllipseRadii(
                LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
                LengthPercentage::Px(FixedPx::from_f64_px(2.0)),
            ),
            -20_000_000.0,
            50.0,
            vec![
                px_stop([255, 0, 0, 255], 0.0),
                px_stop([0, 0, 255, 255], 2.0),
            ],
            KurboRect::new(0.0, 0.0, 100.0, 100.0),
        ),
        (
            false,
            RadialShape::Ellipse,
            RadialSize::EllipseRadii(
                LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
                LengthPercentage::Px(FixedPx::from_f64_px(1.0)),
            ),
            -33_554_428.0,
            50.0,
            vec![
                px_stop([255, 0, 0, 255], 33_554_428.0),
                px_stop([0, 0, 255, 255], 33_554_432.0),
            ],
            KurboRect::new(0.0, 0.0, 100.0, 100.0),
        ),
    ];
    for (idx, (rep, shape, size, cx, cy, stops, rect)) in far_cases.into_iter().enumerate() {
        let built = build_radial(
            rep,
            shape,
            size,
            ObjectPositionVal {
                x: LengthPercentage::Px(FixedPx::from_f64_px(cx)),
                y: LengthPercentage::Px(FixedPx::from_f64_px(cy)),
            },
            GradientColorInterpolation::default(),
            &stops,
            rect,
            no_repeat,
            1.0,
            PaintScale::IDENTITY,
            None,
        )
        .expect("far radial case");
        assert!(
            matches!(
                built,
                BuiltGradient::AdaptiveSubdiv(AdaptivePlan::FarRadial)
            ),
            "far-center radial repro #{idx} with sagitta > 0.01 must route to AdaptivePlan::FarRadial"
        );
    }

    // 4. `conic-gradient(red 0deg, blue 0deg, green 0.01deg)` drops out-of-domain red.
    let conic_0deg = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([0, 0, 255, 255], 0.0),
            deg_stop([0, 255, 0, 255], 0.01),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("conic_0deg");
    let BuiltGradient::Gradient {
        gradient: g_0deg, ..
    } = conic_0deg
    else {
        panic!("expected Gradient for tiny-span 0deg conic");
    };
    let first_c = g_0deg.stops[0].color.to_alpha_color::<Srgb>().components;
    assert!(
        first_c[2] > 0.99 && first_c[0] < 0.01,
        "conic-gradient(red 0deg, blue 0deg, green 0.01deg) must start at blue (no out-of-domain red), got {first_c:?}"
    );

    // 5. Radial and conic `lut[0]` leading overlays.
    let rad_1px = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(5000.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 1.0),
            px_stop([0, 0, 255, 255], 1.0),
            px_stop([0, 255, 0, 255], 5000.0),
        ],
        KurboRect::new(0.0, 0.0, 8192.0, 8192.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rad_1px");
    let BuiltGradient::Layered {
        base_paint,
        overlay,
        ..
    } = rad_1px
    else {
        panic!("expected BuiltGradient::Layered for 1px/5000px radial");
    };
    assert!(
        matches!(
            overlay.as_ref(),
            LeadingOverlay::RadialCore {
                paint: OverlayPaint::Solid(c),
                ..
            } if c.components[0] > 0.99 && c.components[2] < 0.01
        ),
        "radial 1px core overlay must be solid red"
    );
    let OverlayPaint::Gradient(base_grad, _) = base_paint else {
        panic!("expected radial outer base to be Gradient");
    };
    let base_first = base_grad.stops[0].color.to_alpha_color::<Srgb>().components;
    assert!(
        base_first[2] > 0.99 && base_first[0] < 0.01,
        "radial outer base must start at blue, got {base_first:?}"
    );

    let conic_024 = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            pct_stop([255, 0, 0, 255], 0.0),
            pct_stop([0, 0, 255, 255], 0.024),
            pct_stop([0, 255, 0, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 8192.0, 8192.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("conic_024");
    assert!(
        matches!(
            conic_024,
            BuiltGradient::Layered { overlay, .. }
                if matches!(
                    overlay.as_ref(),
                    LeadingOverlay::ConicWedge {
                        wedge_paint: OverlayPaint::Gradient(_, _),
                        left_paint: OverlayPaint::Gradient(_, _),
                        ..
                    }
                )
        ),
        "conic 0%..0.024%..100% on 8192x8192 must build 3-piece rotated LeadingOverlay::ConicWedge"
    );

    // Multi-scale radial (0.3px / 1500px / 500_000px) must cap r_split at 0.3px so inner core never crushes lut[0].
    let rad_multi = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(500_000.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.3),
            px_stop([0, 0, 255, 255], 0.3),
            px_stop([0, 255, 0, 255], 1500.0),
            px_stop([255, 255, 0, 255], 500_000.0),
        ],
        KurboRect::new(0.0, 0.0, 4000.0, 4000.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rad_multi");
    assert!(
        matches!(
            rad_multi,
            BuiltGradient::Layered { overlay, .. }
                if matches!(
                    overlay.as_ref(),
                    LeadingOverlay::RadialCore {
                        rx,
                        r_split,
                        paint: OverlayPaint::Solid(_),
                        ..
                    } if (*rx * *r_split - 0.3).abs() < 0.05
                )
        ),
        "multi-scale radial overlay must cap r_split to 0.3px (not 1500px)"
    );

    // 6. Far-center radial curved hard-stop on wide 4000x100 box (ratio_far = 15000 > 1e4,
    //    sagitta_phase = 0.0052 <= 0.01, but sag_phys = 10.4px > 0.5px) must route to AdaptivePlan::FarRadial.
    let rad_curved_hard = build_radial(
        false,
        RadialShape::Ellipse,
        RadialSize::EllipseRadii(
            LengthPercentage::Px(FixedPx::from_f64_px(10.0)),
            LengthPercentage::Px(FixedPx::from_f64_px(0.02)),
        ),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-30_000_000.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(50.0)),
        },
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 30_001_000.0),
            px_stop([0, 0, 255, 255], 30_001_000.0),
        ],
        KurboRect::new(0.0, 0.0, 4000.0, 100.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rad_curved_hard");
    assert!(
        matches!(
            rad_curved_hard,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::FarRadial)
        ),
        "10.4px-curved hard-stop far radial must route to AdaptivePlan::FarRadial"
    );
}

#[test]
fn tile_repeat_overlay_fan_narrow_radial_and_nyquist() {
    use super::super::gradient_overlay::{LeadingOverlay, OverlayPaint};
    use super::super::gradient_subdiv::AdaptivePlan;
    use zenui_style::cascade::{
        ColorRgba, FixedDeg, FixedPercent, FixedPx, GradientStopColor, GradientStopPos,
        LengthPercentage, ObjectPositionVal,
    };

    let repeat_both = BackgroundRepeatLayer {
        x: BackgroundRepeatAxis::Repeat,
        y: BackgroundRepeatAxis::Repeat,
    };
    let no_repeat = BackgroundRepeatLayer {
        x: BackgroundRepeatAxis::NoRepeat,
        y: BackgroundRepeatAxis::NoRepeat,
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

    // 1. Exact LUT-safe predicate: 300.5px 20%..80% keeps Extend::Repeat, while 2M px 100px band disables it.
    let safe_300 = build_linear(
        false,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        GradientColorInterpolation::default(),
        &[
            pct_stop([255, 0, 0, 255], 20.0),
            pct_stop([0, 0, 255, 255], 80.0),
        ],
        KurboRect::new(0.0, 0.0, 300.5, 100.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 800.0, 100.0)),
    )
    .expect("safe_300");
    let BuiltGradient::Gradient {
        linear_fast: Some(lf_300),
        ..
    } = safe_300
    else {
        panic!("expected LinearFastPath for 300.5px horizontal linear");
    };
    assert!(
        lf_300
            .tile_repeat_gradient
            .as_deref()
            .is_some_and(|(g, _)| g.extend == Extend::Repeat),
        "300.5px 20%..80% tile must retain Extend::Repeat fast path"
    );

    let crushed_2m = build_linear(
        false,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 100.0),
            px_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(100.0, 0.0, 2_000_100.0, 100.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 800.0, 100.0)),
    )
    .expect("crushed_2m");
    let BuiltGradient::Gradient {
        linear_fast: Some(lf_2m),
        ..
    } = crushed_2m
    else {
        panic!("expected LinearFastPath for 2M px horizontal linear");
    };
    assert!(
        lf_2m.tile_repeat_gradient.is_none(),
        "2M px tile with 100px band must disable Extend::Repeat LUT crush"
    );

    // 2. 3-piece rotated-Sweep ConicWedge: from 45deg, full [0..1] vs hi <= 0.5 Solid left_paint.
    let cw_full = build_conic(
        false,
        FixedDeg::from_f64_deg(45.0),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            pct_stop([255, 0, 0, 255], 0.0),
            pct_stop([0, 0, 255, 255], 0.024),
            pct_stop([0, 255, 0, 255], 100.0),
        ],
        KurboRect::new(0.0, 0.0, 8192.0, 8192.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("cw_full");
    let BuiltGradient::Layered {
        base_paint: OverlayPaint::Gradient(br_grad, _),
        overlay,
        ..
    } = cw_full
    else {
        panic!("expected Layered ConicWedge");
    };
    let LeadingOverlay::ConicWedge {
        t_split,
        left_paint: OverlayPaint::Gradient(bl_grad, _),
        ..
    } = overlay.as_ref()
    else {
        panic!("expected ConicWedge with Gradient left_paint for hi=1.0");
    };
    let GradientKind::Sweep(br_pos) = br_grad.kind else {
        panic!("expected Sweep for B_R");
    };
    let GradientKind::Sweep(bl_pos) = bl_grad.kind else {
        panic!("expected Sweep for B_L");
    };
    let expect_br = ((0.25 + *t_split) * 2.0 * PI) as f32;
    let expect_bl = ((*t_split - 0.25) * 2.0 * PI) as f32;
    assert!(
        (br_pos.start_angle - expect_br).abs() < 1e-4
            && (bl_pos.start_angle - expect_bl).abs() < 1e-4,
        "rotated ConicWedge angles must match +-90deg shifts: br={} (exp {expect_br}), bl={} (exp {expect_bl})",
        br_pos.start_angle,
        bl_pos.start_angle
    );

    let cw_half = build_conic(
        false,
        FixedDeg::from_f64_deg(45.0),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            pct_stop([255, 0, 0, 255], 0.0),
            pct_stop([0, 0, 255, 255], 0.01),
            pct_stop([0, 255, 0, 255], 30.0),
        ],
        KurboRect::new(0.0, 0.0, 8192.0, 8192.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("cw_half");
    assert!(
        matches!(
            cw_half,
            BuiltGradient::Layered { overlay, .. }
                if matches!(
                    overlay.as_ref(),
                    LeadingOverlay::ConicWedge {
                        left_paint: OverlayPaint::Solid(c),
                        ..
                    } if c.components[1] > 0.99 && c.components[0] < 0.01
                )
        ),
        "ConicWedge with hi <= 0.5 must emit Solid green left_paint"
    );

    // 3. Centered 4000x4000 repeating conic routes to RepeatingConicSweepFan (not native Sweep or planar BFS).
    for (deg, expect_sectors) in [(0.36, 20u16), (0.1, 32u16)] {
        let fan = build_conic(
            true,
            FixedDeg::ZERO,
            ObjectPositionVal::CENTER,
            GradientColorInterpolation::default(),
            &[
                deg_stop([255, 0, 0, 255], 0.0),
                deg_stop([0, 0, 255, 255], deg),
            ],
            KurboRect::new(0.0, 0.0, 4000.0, 4000.0),
            no_repeat,
            1.0,
            PaintScale::IDENTITY,
            None,
        )
        .expect("fan");
        assert!(
            matches!(
                fan,
                BuiltGradient::AdaptiveSubdiv(AdaptivePlan::RepeatingConicSweepFan { sectors })
                    if sectors == expect_sectors
            ),
            "centered 4000x4000 {deg}deg repeating conic must route to RepeatingConicSweepFan(sectors={expect_sectors})"
        );
    }

    // 4. Wide off-center (u_max - u_min >= 0.05) and seam-crossing non-repeating conics route to NonRepeatingConic.
    let wide_nr = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(-500.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(1000.0)),
        },
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 134.98),
            deg_stop([0, 0, 255, 255], 135.02),
        ],
        KurboRect::new(0.0, 0.0, 2400.0, 2400.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("wide_nr");
    assert!(
        matches!(
            wide_nr,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::NonRepeatingConic)
        ),
        "wide off-center 134.98..135.02deg conic must route to NonRepeatingConic"
    );

    let seam_nr = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(50.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(100_000.0)),
        },
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 359.999),
            deg_stop([0, 0, 255, 255], 360.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("seam_nr");
    assert!(
        matches!(
            seam_nr,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::NonRepeatingConic)
        ),
        "seam-crossing 359.999..360deg conic must route to NonRepeatingConic"
    );

    // 5. Centered narrow non-repeating radial (50px..5000.0001% on circle 1px) builds Layered RadialCore (NOT Solid!).
    let narrow_rad = build_radial(
        false,
        RadialShape::Circle,
        RadialSize::CircleRadius(FixedPx::from_f64_px(1.0)),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 50.0),
            pct_stop([0, 0, 255, 255], 5000.0001),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("narrow_rad");
    assert!(
        matches!(
            narrow_rad,
            BuiltGradient::Layered {
                base_paint: OverlayPaint::Solid(outer),
                overlay,
                ..
            } if outer.components[2] > 0.99
                && matches!(
                    overlay.as_ref(),
                    LeadingOverlay::RadialCore {
                        r_split,
                        paint: OverlayPaint::Solid(inner),
                        ..
                    } if (*r_split - 50.0).abs() < 0.01 && inner.components[0] > 0.99
                )
        ),
        "centered narrow non-repeating radial must build Layered Solid/RadialCore instead of Solid"
    );

    // 6. Far-center elliptical repeating radial minor-axis Nyquist folds to Solid.
    let far_minor_nyq = build_radial(
        true,
        RadialShape::Ellipse,
        RadialSize::EllipseRadii(
            LengthPercentage::Px(FixedPx::from_f64_px(100.0)),
            LengthPercentage::Px(FixedPx::from_f64_px(0.1)),
        ),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(50.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(-30_000_000.0)),
        },
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 200.0),
        ],
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("far_minor_nyq");
    assert!(
        matches!(far_minor_nyq, BuiltGradient::Solid(_)),
        "far elliptical repeating radial with 0.2px minor-axis physical period must fold to Solid"
    );
}

#[test]
fn linear_lut_safety_chord_fan_centered_conic_and_elliptical_wings() {
    use super::super::gradient_bands::is_tile_repeat_lut_safe;
    use super::super::gradient_overlay::{fan_sector_count, sweep_poly_chord_scale};
    use vello_common::peniko::{ColorStop, ColorStops};

    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);
    let no_repeat = BackgroundRepeatLayer::both(BackgroundRepeatAxis::NoRepeat);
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

    // U1a. 2M px multi-tile linear gradient with 0..100px..100% routes to LinearBands.
    let huge_2m = build_linear(
        false,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 100.0),
            pct_stop([0, 0, 255, 255], 100.0),
        ],
        KurboRect::new(100.0, 0.0, 2_000_100.0, 100.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 800.0, 100.0)),
    )
    .expect("huge_2m");
    assert!(
        matches!(
            huge_2m,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::LinearBands {
                axis: Some(LinearAxis::Horizontal)
            })
        ),
        "2M px multi-tile linear gradient must route to LinearBands (Horizontal)"
    );

    // U1b. 256px tile with 0..0.25px ramp disables tile_repeat_gradient (no <= 256px bypass!),
    //      and 0..0.25px..256px routes to LinearBands.
    let sub256_clamped = build_linear(
        false,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 0.25),
        ],
        KurboRect::new(0.0, 0.0, 256.0, 40.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 600.0, 40.0)),
    )
    .expect("sub256_clamped");
    assert!(
        matches!(
            sub256_clamped,
            BuiltGradient::Gradient {
                linear_fast: Some(lf),
                ..
            } if lf.tile_repeat_gradient.is_none()
        ),
        "256px tile with 0.25px ramp must disable Extend::Repeat LUT fast path"
    );

    let sub256_full = build_linear(
        false,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 0.25),
            px_stop([0, 0, 255, 255], 256.0),
        ],
        KurboRect::new(0.0, 0.0, 256.0, 40.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 600.0, 40.0)),
    )
    .expect("sub256_full");
    assert!(
        matches!(
            sub256_full,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::LinearBands {
                axis: Some(LinearAxis::Horizontal)
            })
        ),
        "256px tile with 0..0.25px..256px must route to LinearBands"
    );

    // U1c & U1d: Single 8000px tile (0..1px..8000px) & repeating linear (0..1px..10000px) route to LinearBands.
    let single_8k = build_linear(
        false,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 1.0),
            px_stop([0, 0, 255, 255], 8000.0),
        ],
        KurboRect::new(0.0, 0.0, 8000.0, 100.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("single_8k");
    assert!(matches!(
        single_8k,
        BuiltGradient::AdaptiveSubdiv(AdaptivePlan::LinearBands {
            axis: Some(LinearAxis::Horizontal)
        })
    ));

    let rep_10k = build_linear(
        true,
        LinearGradientDirection::Angle(FixedDeg::from_f64_deg(90.0)),
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 1.0),
            px_stop([0, 255, 0, 255], 10_000.0),
        ],
        KurboRect::new(0.0, 0.0, 800.0, 100.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rep_10k");
    assert!(matches!(
        rep_10k,
        BuiltGradient::AdaptiveSubdiv(AdaptivePlan::LinearBands {
            axis: Some(LinearAxis::Horizontal)
        })
    ));

    // U1e: Direct is_tile_repeat_lut_safe rejects 256px tile with dx = 1/1024.
    let rep_stops = ColorStops::from(
        [
            ColorStop::from((0.0_f32, AlphaColor::<Srgb>::new([1.0, 0.0, 0.0, 1.0]))),
            ColorStop::from((
                1.0_f32 / 1024.0,
                AlphaColor::<Srgb>::new([0.0, 0.0, 1.0, 1.0]),
            )),
            ColorStop::from((1.0_f32, AlphaColor::<Srgb>::new([0.0, 0.0, 1.0, 1.0]))),
        ]
        .as_slice(),
    );
    assert!(
        !is_tile_repeat_lut_safe(
            &rep_stops,
            ColorSpaceTag::Srgb,
            0.0,
            1.0,
            0.0,
            1.0 / 1024.0,
            256.0
        ),
        "is_tile_repeat_lut_safe must reject dx=1/1024 on tile_phys=256.0"
    );

    // U3a: Exact f32 simulation of vello_gpu_shaders::xy_to_unit_angle with chord compensation across [7.59e-6, 1e-3].
    let xy_to_unit_angle_f32 = |x: f32, y: f32| -> f32 {
        let ax = x.abs();
        let ay = y.abs();
        let slope = ax.min(ay) / ax.max(ay);
        let s = slope * slope;
        let mut a =
            slope * (0.15912117 + s * (-5.185397e-2 + s * (2.476102e-2 + s * -7.054738e-3)));
        if ax < ay {
            a = 0.25 - a;
        }
        if x < 0.0 {
            a = 0.5 - a;
        }
        if y < 0.0 {
            a = 1.0 - a;
        }
        a
    };
    let two_pi_f32 = std::f32::consts::TAU;
    for span in [7.59e-6_f64, 1e-5, 2.778e-5, 1e-4, 2.778e-4, 1e-3] {
        let k = usize::from(fan_sector_count(span, span, 2828.0));
        let delta = PI / (k as f64);
        let span_eff = span * sweep_poly_chord_scale(delta);
        let mut max_err = 0.0_f64;
        let mut max_seam = 0.0_f64;
        for s_idx in 0..k.min(8) {
            let tau_m = (s_idx as f64 + 0.5) / (k as f64);
            let phase_m = (tau_m / span).rem_euclid(1.0);
            let t0 = (0.25 - phase_m * span_eff).rem_euclid(span_eff);
            let sa = (t0 * 2.0 * PI) as f32;
            let ea = ((t0 + span_eff) * 2.0 * PI) as f32;
            let inv_span = 1.0_f32 / (ea - sa);
            for step in 0..=40 {
                let th = -delta + (2.0 * delta) * (step as f64 / 40.0);
                // Local sector coords: +Y axis rotated to tau_m -> (x = -sin(th), y = cos(th)) maps to phi = 0.25 + P(tan th).
                let phi = xy_to_unit_angle_f32((-th.sin()) as f32, th.cos() as f32);
                let t_gpu = f64::from(((phi * two_pi_f32 - sa) * inv_span).rem_euclid(1.0));
                let tau_true = tau_m + th / (2.0 * PI);
                let t_true = (tau_true / span).rem_euclid(1.0);
                let mut diff = (t_gpu - t_true).abs();
                if diff > 0.5 {
                    diff = 1.0 - diff;
                }
                max_err = max_err.max(diff);
                if step == 0 || step == 40 {
                    max_seam = max_seam.max(diff);
                }
            }
        }
        assert!(
            max_err < 0.0085 && max_seam < 0.0075,
            "chord-compensated fan at span={span} (K={k}) exceeded error bound: max_err={max_err:.5} max_seam={max_seam:.5}"
        );
    }

    // U3b: Repeating conic with LUT-safe 5deg period & 0.1deg sub-period stop routes to RepeatingConicSweepFan,
    //      while LUT-unsafe 10deg period (texel_phys=0.966px, n_texels=5.1) unrolls via NonRepeatingConic.
    let rep_sub_safe = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([0, 0, 255, 255], 0.1),
            deg_stop([255, 0, 0, 255], 5.0),
        ],
        KurboRect::new(0.0, 0.0, 4000.0, 4000.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rep_sub_safe");
    assert!(
        matches!(
            rep_sub_safe,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::RepeatingConicSweepFan { .. })
        ),
        "5deg repeating conic with 0.1deg sub-period stop (texel_phys <= 0.5px) must route to RepeatingConicSweepFan"
    );

    let rep_sub_unsafe = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([0, 0, 255, 255], 0.1),
            deg_stop([255, 0, 0, 255], 10.0),
        ],
        KurboRect::new(0.0, 0.0, 4000.0, 4000.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rep_sub_unsafe");
    assert!(
        matches!(
            rep_sub_unsafe,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::NonRepeatingConic)
        ),
        "10deg repeating conic with 0.1deg stop at 4000x4000 (LUT-unsafe) must unroll via NonRepeatingConic"
    );

    // U3c: Centered 4000x4000 & multi-tile 20000x20000 non-repeating conic (134.98..135.02deg) route to NonRepeatingConic.
    let centered_nr = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 134.98),
            deg_stop([0, 0, 255, 255], 135.02),
        ],
        KurboRect::new(0.0, 0.0, 4000.0, 4000.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("centered_nr");
    assert!(matches!(
        centered_nr,
        BuiltGradient::AdaptiveSubdiv(AdaptivePlan::NonRepeatingConic)
    ));

    let multi_nr = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 134.98),
            deg_stop([0, 0, 255, 255], 135.02),
        ],
        KurboRect::new(-19_700.0, -19_700.0, 300.0, 300.0),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        Some(KurboRect::new(0.0, 0.0, 400.0, 400.0)),
    )
    .expect("multi_nr");
    assert!(matches!(
        multi_nr,
        BuiltGradient::AdaptiveSubdiv(AdaptivePlan::NonRepeatingConic)
    ));

    // U4: Far elliptical wings (rc/dr = 22,223 > 1e4, 0.45px at center, > 4px at top corners)
    //     must route to FarRadial, NOT fold to Solid!
    let far_wings = build_radial(
        true,
        RadialShape::Ellipse,
        RadialSize::EllipseRadii(
            LengthPercentage::Px(FixedPx::from_f64_px(3.0)),
            LengthPercentage::Px(FixedPx::from_f64_px(0.225)),
        ),
        ObjectPositionVal {
            x: LengthPercentage::Px(FixedPx::from_f64_px(200.0)),
            y: LengthPercentage::Px(FixedPx::from_f64_px(-0.5)),
        },
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 6.0),
        ],
        KurboRect::new(0.0, 0.0, 400.0, 20_000.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("far_wings");
    assert!(
        matches!(
            far_wings,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::FarRadial)
        ),
        "far elliptical repeating radial with 0.45px center but > 4px corners must route to FarRadial, NOT Solid"
    );
}

#[test]
fn lut_safety_domain_clamping_radial_rings_and_conic_unrolling() {
    use super::super::gradient_bands::find_lut_split_offset;
    use super::super::gradient_overlay::OverlayPaint;
    use super::super::gradient_radial::{collect_far_radial_leaves, collect_radial_ring_leaves};
    use super::super::gradient_subdiv::LeafPaint;

    let repeat_both = BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);
    let no_repeat = BackgroundRepeatLayer::both(BackgroundRepeatAxis::NoRepeat);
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
    let cstop = |u: f32, r: f32, g: f32, b: f32| {
        ColorStop::from((u, AlphaColor::<Srgb>::new([r, g, b, 1.0])))
    };

    // 1. `find_lut_split_offset`: wide 200k ramp (`red 0px, blue 100px, blue 200000px`), `0.1px` near-hard stop,
    //    `20px` flat edge band (`20px / 200000px`), normal 2/3/4/10-stop sRGB/Oklch, and `span_phys <= 0 / NaN`.
    let ramp_200k = ColorStops::from(
        [
            cstop(0.0, 1.0, 0.0, 0.0),
            cstop(5e-4, 0.0, 0.0, 1.0),
            cstop(1.0, 0.0, 0.0, 1.0),
        ]
        .as_slice(),
    );
    let split_200k = find_lut_split_offset(&ramp_200k, ColorSpaceTag::Srgb, 200_000.0)
        .expect("200kpx ramp with dx=5e-4 (n_texels=2.05) must split");
    assert!((split_200k.0 - 5e-4).abs() < 1e-6);

    let near_hard = ColorStops::from(
        [
            cstop(0.0, 1.0, 0.0, 0.0),
            cstop(0.5, 1.0, 0.0, 0.0),
            cstop(0.5 + 5e-7, 0.0, 0.0, 1.0),
            cstop(1.0, 0.0, 0.0, 1.0),
        ]
        .as_slice(),
    );
    assert!(
        find_lut_split_offset(&near_hard, ColorSpaceTag::Srgb, 200_000.0).is_some(),
        "0.1px near-hard stop on 200kpx tile must split"
    );

    let flat_edge_20 = ColorStops::from(
        [
            cstop(0.0, 1.0, 0.0, 0.0),
            cstop(1e-4, 1.0, 0.0, 0.0),
            cstop(1e-3, 0.0, 0.0, 1.0),
            cstop(1.0, 0.0, 0.0, 1.0),
        ]
        .as_slice(),
    );
    assert!(
        find_lut_split_offset(&flat_edge_20, ColorSpaceTag::Srgb, 200_000.0).is_some(),
        "20px flat edge band on 200kpx tile (n_texels=0.41) must split"
    );

    for n in [2usize, 3, 4, 10] {
        let std_stops: Vec<ColorStop> = (0..n)
            .map(|i| {
                let u = i as f32 / (n - 1) as f32;
                cstop(u, 1.0 - u, 0.2, u)
            })
            .collect();
        let cs_stops = ColorStops::from(std_stops.as_slice());
        assert!(
            find_lut_split_offset(&cs_stops, ColorSpaceTag::Srgb, 2000.0).is_none(),
            "standard {n}-stop full-span sRGB gradient must not split"
        );
        assert!(
            find_lut_split_offset(&cs_stops, ColorSpaceTag::Oklch, 2000.0).is_none(),
            "standard {n}-stop full-span Oklch gradient must not split"
        );
    }
    assert!(find_lut_split_offset(&ramp_200k, ColorSpaceTag::Srgb, 0.0).is_none());
    assert!(find_lut_split_offset(&ramp_200k, ColorSpaceTag::Srgb, -5.0).is_none());
    assert!(find_lut_split_offset(&ramp_200k, ColorSpaceTag::Srgb, f64::NAN).is_none());

    // 2. `project_diagonal_linear` (repeating & non-repeating) routes LUT-unsafe 200k tile to `ProjectedLinear1D`.
    for rep in [false, true] {
        let diag = build_linear(
            rep,
            LinearGradientDirection::Angle(FixedDeg::from_f64_deg(45.0)),
            GradientColorInterpolation::default(),
            &[
                px_stop([255, 0, 0, 255], 0.0),
                px_stop([0, 0, 255, 255], 100.0),
                px_stop([0, 0, 255, 255], 200_000.0),
            ],
            KurboRect::new(0.0, 0.0, 200_000.0, 0.2),
            repeat_both,
            1.0,
            PaintScale::IDENTITY,
            None,
        )
        .expect("diag 200k");
        assert!(
            matches!(
                diag,
                BuiltGradient::AdaptiveSubdiv(AdaptivePlan::ProjectedLinear1D {
                    axis: LinearAxis::Horizontal
                }) | BuiltGradient::Bands1D { .. }
            ),
            "LUT-unsafe 200k diagonal linear (repeating={rep}) must route to ProjectedLinear1D/Bands1D"
        );
    }

    // 3. `build_collinear_conic_1d` on `200_000 x 0.2` tile clamps `Extend::Pad` span_phys <= 2.0px & passes LUT safety.
    let coll_200k = build_conic(
        false,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([0, 0, 255, 255], 360.0),
        ],
        KurboRect::new(0.0, 0.0, 200_000.0, 0.2),
        repeat_both,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("coll_200k");
    let BuiltGradient::Gradient {
        gradient: g_coll,
        paint_transform: xf_coll,
        ..
    } = coll_200k
    else {
        panic!("200k collinear conic must emit clamped LUT-safe Gradient");
    };
    let GradientKind::Linear(cpos) = g_coll.kind else {
        panic!("expected linear collinear conic");
    };
    let span_px = ((xf_coll * cpos.end) - (xf_coll * cpos.start)).hypot();
    assert!(
        span_px <= 2.01 && is_linear_grad_lut_safe(&g_coll, xf_coll, PaintScale::IDENTITY),
        "200k collinear conic must clamp span_px <= 2.0px & pass LUT safety, got {span_px}"
    );

    // 4. Repeating radial `0..100px..2_000_000px` on `400x400` clamps to single-period `Extend::Pad` LUT-safe draw.
    let rep_rad_2m = build_radial(
        true,
        RadialShape::Circle,
        RadialSize::Extent(RadialExtent::FarthestCorner),
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 100.0),
            px_stop([0, 0, 255, 255], 2_000_000.0),
        ],
        KurboRect::new(0.0, 0.0, 400.0, 400.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rep_rad_2m");
    let BuiltGradient::Gradient {
        gradient: rr_grad, ..
    } = rep_rad_2m
    else {
        panic!(
            "single-period 2M repeating radial on 400x400 must clamp to single Extend::Pad Radial"
        );
    };
    assert_eq!(rr_grad.extend, Extend::Pad);
    let GradientKind::Radial(rr_pos) = rr_grad.kind else {
        panic!("expected Radial");
    };
    assert!(
        f64::from(rr_pos.end_radius) <= 283.5
            && is_linear_stops_lut_safe(
                &rr_grad.stops,
                rr_grad.interpolation_cs,
                f64::from(rr_pos.end_radius - rr_pos.start_radius)
            ),
        "single-period clamped radial must clamp 2M period to dom_hi (<= 283.5px) and be LUT-safe, got {}",
        rr_pos.end_radius
    );

    // 5. Centered large radial hard stop (`circle 20000px`, hard stop `18000px`) & interior narrow ramp (`18000..18050px`)
    //    route to `AdaptivePlan::RadialRings` and emit <= 4 LUT-safe rings.
    for stops in [
        vec![
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 255, 0, 255], 18_000.0),
            px_stop([0, 0, 255, 255], 18_000.0),
            px_stop([0, 0, 255, 255], 20_000.0),
        ],
        vec![
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([255, 0, 0, 255], 18_000.0),
            px_stop([0, 0, 255, 255], 18_050.0),
            px_stop([0, 0, 255, 255], 20_000.0),
        ],
    ] {
        let built = build_radial(
            false,
            RadialShape::Circle,
            RadialSize::CircleRadius(FixedPx::from_f64_px(20_000.0)),
            ObjectPositionVal::CENTER,
            GradientColorInterpolation::default(),
            &stops,
            KurboRect::new(0.0, 0.0, 40_000.0, 40_000.0),
            no_repeat,
            1.0,
            PaintScale::IDENTITY,
            None,
        )
        .expect("large radial rings");
        assert!(
            matches!(
                built,
                BuiltGradient::AdaptiveSubdiv(AdaptivePlan::RadialRings)
            ),
            "centered 20000px radial with 18000px feature must route to RadialRings"
        );
        let entries = resolve_author_entries(&stops, 20_000.0, false, 1.0).expect("entries");
        let rings = collect_radial_ring_leaves(
            KurboRect::new(0.0, 0.0, 40_000.0, 40_000.0),
            false,
            20_000.0,
            20_000.0,
            20_000.0,
            20_000.0,
            &entries,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
            PaintScale::IDENTITY,
            16,
        );
        assert!(
            (2..=4).contains(&rings.len()),
            "expected 2..=4 rings, got {}",
            rings.len()
        );
        for ring in &rings {
            if let OverlayPaint::Gradient(g, _) = &ring.paint {
                assert!(
                    is_linear_stops_lut_safe(
                        &g.stops,
                        g.interpolation_cs,
                        (ring.r_hi - ring.r_lo) * 20_000.0
                    ),
                    "every emitted RadialRingLeaf must be LUT-safe"
                );
            }
        }
    }

    // 6. `repeating-conic-gradient(red 0deg, blue 90deg, blue 100000deg)` unrolls to single LUT-safe `Extend::Pad` Sweep,
    //    while `red 0deg, blue 10deg, blue 100000deg` (14 texels on 360deg -> banding) further upgrades to `NonRepeatingConic`.
    let rep_conic_100k_wide = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([0, 0, 255, 255], 90.0),
            deg_stop([0, 0, 255, 255], 100_000.0),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rep_conic_100k_wide");
    let BuiltGradient::Gradient {
        gradient: rc_grad, ..
    } = rep_conic_100k_wide
    else {
        panic!("0..90..100000deg repeating conic must unroll to non-repeating LUT-safe Sweep");
    };
    assert_eq!(rc_grad.extend, Extend::Pad);
    let GradientKind::Sweep(rc_pos) = rc_grad.kind else {
        panic!("expected Sweep");
    };
    let rc_span_phys =
        100.0 * std::f64::consts::SQRT_2 * f64::from(rc_pos.end_angle - rc_pos.start_angle);
    assert!(
        is_linear_stops_lut_safe(&rc_grad.stops, rc_grad.interpolation_cs, rc_span_phys),
        "unrolled 100000deg repeating conic must be LUT-safe"
    );

    let rep_conic_100k_narrow = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            deg_stop([255, 0, 0, 255], 0.0),
            deg_stop([0, 0, 255, 255], 10.0),
            deg_stop([0, 0, 255, 255], 100_000.0),
        ],
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        no_repeat,
        1.0,
        PaintScale::IDENTITY,
        None,
    )
    .expect("rep_conic_100k_narrow");
    assert!(
        matches!(
            rep_conic_100k_narrow,
            BuiltGradient::AdaptiveSubdiv(AdaptivePlan::NonRepeatingConic)
        ),
        "0..10..100000deg repeating conic must unroll AND promote past 14-texel LUT banding to NonRepeatingConic"
    );

    // 7. Non-repeating conic hard stops (`30.0585deg` on `800x800`, `90%` centered on `2000x2000`,
    //    and `0..134.8..135.2..360deg` on `200x200` used by GPU G4a) all route to `NonRepeatingConic`.
    for (size, stops, label) in [
        (
            800.0,
            vec![
                deg_stop([255, 0, 0, 255], 0.0),
                deg_stop([255, 0, 0, 255], 30.0585),
                deg_stop([0, 0, 255, 255], 30.0585),
                deg_stop([0, 0, 255, 255], 360.0),
            ],
            "800x800 30.0585deg hard stop",
        ),
        (
            2000.0,
            vec![
                pct_stop([255, 0, 0, 255], 0.0),
                pct_stop([0, 255, 0, 255], 90.0),
                pct_stop([0, 0, 255, 255], 90.0),
            ],
            "2000x2000 90% hard stop",
        ),
        (
            200.0,
            vec![
                deg_stop([255, 0, 0, 255], 0.0),
                deg_stop([255, 0, 0, 255], 134.8),
                deg_stop([0, 0, 255, 255], 135.2),
                deg_stop([0, 0, 255, 255], 360.0),
            ],
            "200x200 134.8..135.2deg centered wedge",
        ),
    ] {
        let built = build_conic(
            false,
            FixedDeg::ZERO,
            ObjectPositionVal::CENTER,
            GradientColorInterpolation::default(),
            &stops,
            KurboRect::new(0.0, 0.0, size, size),
            no_repeat,
            1.0,
            PaintScale::IDENTITY,
            None,
        )
        .expect(label);
        assert!(
            matches!(
                built,
                BuiltGradient::AdaptiveSubdiv(AdaptivePlan::NonRepeatingConic)
            ),
            "{label} must route to AdaptivePlan::NonRepeatingConic"
        );
    }

    // 8. Far repeating radial with `2_000_000px` period clamps single-period leaves so every leaf is LUT-safe.
    let far_stops = [
        px_stop([255, 0, 0, 255], 0.0),
        px_stop([0, 0, 255, 255], 100.0),
        px_stop([0, 0, 255, 255], 2_000_000.0),
    ];
    let far_entries = resolve_author_entries(&far_stops, 100.0, false, 1.0).expect("far_entries");
    let far_leaves = collect_far_radial_leaves(
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        true,
        -500.0,
        100.0,
        100.0,
        100.0,
        &far_entries,
        None,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        64,
    );
    assert!(!far_leaves.is_empty() && far_leaves.len() <= 64);
    for leaf in &far_leaves {
        if let LeafPaint::Gradient(g, xf) = &leaf.paint {
            assert!(
                is_linear_grad_lut_safe(g, *xf, PaintScale::IDENTITY),
                "every far-radial leaf must pass is_linear_grad_lut_safe"
            );
        }
    }
}

#[test]
fn balanced_lut_split_narrow_slice_precision_and_anisotropic_ring_cap() {
    use super::super::gradient_bands::{
        collect_linear_band_leaves, collect_stops_1d_leaves, find_lut_split_offset,
        is_linear_grad_lut_safe, is_linear_stops_lut_safe, slice_color_stops,
    };
    use super::super::gradient_overlay::OverlayPaint;
    use super::super::gradient_radial::collect_radial_ring_leaves;
    use super::super::gradient_stops::resolve_author_entries;
    use super::super::gradient_subdiv::LeafPaint;

    let px_stop = |rgba: [u8; 4], px: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(px),
        ))),
    };
    let make_cs = |u: f32, rgba: [f32; 4]| ColorStop {
        offset: u,
        color: DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new(rgba)),
    };
    let red = [1.0, 0.0, 0.0, 1.0];
    let blue = [0.0, 0.0, 1.0, 1.0];

    // 1. 20 narrow alternating bands clustered in `0..0.2%` + flat tail `[0.2%, 100%]`:
    //    `find_lut_split_offset` isolates the entire cluster in 1 cut (`0.002`), and all 3 band engines
    //    emit 100% LUT-safe leaves with zero depth-16 fallback!
    let mut cluster_raw = Vec::new();
    let mut cluster_cs = Vec::new();
    for i in 0..20 {
        let a = i as f64;
        let b = (i + 1) as f64;
        let rgba_u8 = if i % 2 == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        let rgba_f = if i % 2 == 0 { red } else { blue };
        cluster_raw.push(px_stop(rgba_u8, a));
        cluster_raw.push(px_stop(rgba_u8, b));
        cluster_cs.push(make_cs((a / 10_000.0) as f32, rgba_f));
        cluster_cs.push(make_cs((b / 10_000.0) as f32, rgba_f));
    }
    cluster_raw.push(px_stop([0, 0, 255, 255], 10_000.0));
    cluster_cs.push(make_cs(1.0, blue));
    let cluster_stops = ColorStops::from(cluster_cs.as_slice());
    let (u_cluster, _) = find_lut_split_offset(&cluster_stops, ColorSpaceTag::Srgb, 10_000.0)
        .expect("clustered 20 bands must trigger LUT split");
    assert!(
        (u_cluster - 0.002).abs() < 1e-4,
        "find_lut_split_offset must isolate clustered 0..0.2% bands at u=0.002 in 1 cut, got {u_cluster}"
    );

    let cluster_entries =
        resolve_author_entries(&cluster_raw, 10_000.0, false, 1.0).expect("cluster_entries");
    let lin_leaves = collect_linear_band_leaves(
        KurboRect::new(0.0, 0.0, 10_000.0, 40.0),
        KurboRect::new(0.0, 0.0, 10_000.0, 40.0),
        false,
        1.0,
        0.0,
        10_000.0,
        &cluster_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        64,
    );
    assert!(
        lin_leaves.len() <= 8,
        "expected <= 8 linear leaves, got {}",
        lin_leaves.len()
    );
    for leaf in &lin_leaves {
        if let LeafPaint::Gradient(g, xf) = &leaf.paint {
            assert!(
                is_linear_grad_lut_safe(g, *xf, PaintScale::IDENTITY),
                "linear cluster leaf must be LUT-safe"
            );
        }
    }

    let rad_leaves = collect_radial_ring_leaves(
        KurboRect::new(0.0, 0.0, 20_000.0, 20_000.0),
        false,
        10_000.0,
        10_000.0,
        10_000.0,
        10_000.0,
        &cluster_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        64,
    );
    assert!(
        rad_leaves.len() <= 8,
        "expected <= 8 radial leaves, got {}",
        rad_leaves.len()
    );
    for leaf in &rad_leaves {
        if let OverlayPaint::Gradient(g, _) = &leaf.paint
            && let GradientKind::Radial(rp) = g.kind
        {
            let span_phys = f64::from((rp.end_radius - rp.start_radius).abs());
            assert!(
                is_linear_stops_lut_safe(&g.stops, g.interpolation_cs, span_phys),
                "radial cluster leaf must be LUT-safe (span_phys={span_phys})"
            );
        }
    }

    let stops1d_leaves = collect_stops_1d_leaves(
        KurboRect::new(0.0, 0.0, 10_000.0, 40.0),
        KurboRect::new(0.0, 0.0, 10_000.0, 40.0),
        KurboRect::new(0.0, 0.0, 10_000.0, 40.0),
        LinearAxis::Horizontal,
        KurboPoint::new(0.0, 0.0),
        KurboPoint::new(10_000.0, 0.0),
        Extend::Pad,
        &cluster_stops,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        64,
    );
    assert!(
        stops1d_leaves.len() <= 8,
        "expected <= 8 Bands1D cluster leaves, got {}",
        stops1d_leaves.len()
    );
    for leaf in &stops1d_leaves {
        if let LeafPaint::Gradient(g, xf) = &leaf.paint {
            assert!(
                is_linear_grad_lut_safe(g, *xf, PaintScale::IDENTITY),
                "Bands1D cluster leaf must be LUT-safe"
            );
        }
    }

    // 2. 40 evenly spaced hard stops on `200_000px` must converge via balanced median cuts in O(log K) depth
    //    with 100% LUT-safe leaves (previously linear depth-16 starvation!).
    let mut dense40 = Vec::new();
    for i in 0..40 {
        let x0 = (i as f64) * 5_000.0;
        let x1 = ((i + 1) as f64) * 5_000.0;
        let rgba = if i % 2 == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        dense40.push(px_stop(rgba, x0));
        dense40.push(px_stop(rgba, x1));
    }
    let dense40_entries =
        resolve_author_entries(&dense40, 200_000.0, false, 1.0).expect("dense40_entries");
    let dense40_leaves = collect_linear_band_leaves(
        KurboRect::new(0.0, 0.0, 200_000.0, 40.0),
        KurboRect::new(0.0, 0.0, 200_000.0, 40.0),
        false,
        1.0,
        0.0,
        200_000.0,
        &dense40_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        64,
    );
    assert!(
        dense40_leaves.len() <= 64 && !dense40_leaves.is_empty(),
        "40 hard stops must fit cleanly within 64 leaves, got {}",
        dense40_leaves.len()
    );
    for leaf in &dense40_leaves {
        if let LeafPaint::Gradient(g, xf) = &leaf.paint {
            assert!(
                is_linear_grad_lut_safe(g, *xf, PaintScale::IDENTITY),
                "every leaf of 40 evenly spaced hard stops must be LUT-safe (no depth-16 starvation)"
            );
        }
    }

    // 3. Sub-`1e-6` segment `[0, 1e-7]` on `10_000_000px` must return `Some(1e-7)` (not `None`).
    let tiny_seg =
        ColorStops::from([make_cs(0.0, red), make_cs(1e-7, blue), make_cs(1.0, blue)].as_slice());
    let (u_tiny, _) = find_lut_split_offset(&tiny_seg, ColorSpaceTag::Srgb, 10_000_000.0)
        .expect("1e-7 segment on 10M px must trigger LUT split");
    assert!(
        (u_tiny - 1e-7).abs() < 1e-8,
        "expected split at 1e-7, got {u_tiny}"
    );

    // 4. NB4a: `slice_color_stops` on a `5e-8`-wide red->blue ramp preserves red->blue orientation (never inverted!).
    let narrow_ramp =
        ColorStops::from([make_cs(0.0, red), make_cs(5e-8, blue), make_cs(1.0, blue)].as_slice());
    let sliced = slice_color_stops(
        &narrow_ramp,
        0.0,
        5e-8,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    )
    .expect("narrow ramp slice must stay a gradient");
    let c_start = sliced[0].color.to_alpha_color::<Srgb>().components;
    let c_end = sliced[sliced.len() - 1]
        .color
        .to_alpha_color::<Srgb>()
        .components;
    assert!(
        c_start[0] > 0.99 && c_start[2] < 0.01 && c_end[2] > 0.99 && c_end[0] < 0.01,
        "5e-8 ramp slice must preserve red->blue orientation, got start={c_start:?} end={c_end:?}"
    );

    // 5. NB4c: Extreme anisotropic ellipse (`rx=100_000, ry=0.5`, 200 alternating stops) caps ring leaves <= 64.
    let mut aniso_stops = Vec::new();
    for i in 0..200 {
        let r0 = (i as f64) * 500.0;
        let r1 = ((i + 1) as f64) * 500.0;
        let rgba = if i % 2 == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        aniso_stops.push(px_stop(rgba, r0));
        aniso_stops.push(px_stop(rgba, r1));
    }
    let aniso_entries =
        resolve_author_entries(&aniso_stops, 100_000.0, false, 1.0).expect("aniso_entries");
    let aniso_rings = collect_radial_ring_leaves(
        KurboRect::new(0.0, 0.0, 200_000.0, 1.0),
        false,
        100_000.0,
        0.5,
        100_000.0,
        0.5,
        &aniso_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        256,
    );
    assert!(
        !aniso_rings.is_empty() && aniso_rings.len() <= 64,
        "extreme anisotropic ellipse (minor span < 4px) must cap ring leaves <= 64, got {}",
        aniso_rings.len()
    );
}

#[test]
fn subpixel_anisotropic_radial_ring_collapse_and_conic_seam_sliver() {
    use super::super::gradient_avg::average_radial_tile_2d;
    use super::super::gradient_bands::is_linear_grad_lut_safe;
    use super::super::gradient_overlay::OverlayPaint;
    use super::super::gradient_radial::collect_radial_ring_leaves;
    use super::super::gradient_stops::{materialize_stops_for_range, resolve_author_entries};
    use super::super::gradient_subdiv::{LeafPaint, collect_repeating_conic_leaves};

    let px_stop = |rgba: [u8; 4], px: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(px),
        ))),
    };

    // 1. Flat-ellipse subpixel repeating radial (`ellipse 200000px 1px`, `k_count = 67` and `k_count = 40`):
    //    both must fold directly to 1 `OverlayPaint::Solid` matching `average_radial_tile_2d` (no LUT-unsafe `Extend::Repeat`).
    let vis = KurboRect::new(0.0, 0.0, 200.0, 2.0);
    for (period_px, label) in [(3000.0, "k_count=67"), (5000.0, "k_count=40")] {
        let stops = [
            px_stop([255, 0, 0, 255], 0.0),
            px_stop([0, 0, 255, 255], 0.016_666_7),
            px_stop([0, 0, 255, 255], period_px),
        ];
        let entries = resolve_author_entries(&stops, 200_000.0, false, 1.0).expect(label);
        let rings = collect_radial_ring_leaves(
            vis,
            true,
            100.0,
            1.0,
            200_000.0,
            1.0,
            &entries,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
            PaintScale::IDENTITY,
            256,
        );
        assert_eq!(
            rings.len(),
            1,
            "{label} subpixel flat ellipse must fold to 1 solid leaf, got {}",
            rings.len()
        );
        let expected = average_radial_tile_2d(
            &entries,
            true,
            vis,
            100.0,
            1.0,
            200_000.0,
            1.0,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
        );
        let OverlayPaint::Solid(actual) = rings[0].paint else {
            panic!("{label} must emit OverlayPaint::Solid, never LUT-unsafe Extend::Repeat");
        };
        for ch in 0..4 {
            assert!(
                (actual.components[ch] - expected.components[ch]).abs() <= 1e-4,
                "{label} solid average mismatch: actual={actual:?} expected={expected:?}"
            );
        }
    }

    // 2. Conic seam sliver crossing `from_deg` near `0+` or `1-` emits only LUT-safe or `Solid` leaves.
    let conic_stops = [
        angle_stop([255, 0, 0, 255], 0.0),
        angle_stop([0, 0, 255, 255], 0.01),
        angle_stop([0, 0, 255, 255], 100.0),
    ];
    let conic_entries = resolve_author_entries(&conic_stops, 360.0, true, 1.0).expect("conic");
    let (norm, g_cs, g_hue) = materialize_stops_for_range(
        &conic_entries,
        0.0,
        100.0 / 360.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        false,
        false,
    );
    let leaves = collect_repeating_conic_leaves(
        KurboRect::new(0.0, 0.0, 100.0, 100.0),
        -100_000.0,
        100_000.001,
        45.0,
        &conic_entries,
        0.0,
        100.0 / 360.0,
        true,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        &norm,
        g_cs,
        g_hue,
        PaintScale::IDENTITY,
        64,
    );
    assert!(!leaves.is_empty());
    for leaf in &leaves {
        if let LeafPaint::Gradient(g, xf) = &leaf.paint {
            assert!(
                is_linear_grad_lut_safe(g, *xf, PaintScale::IDENTITY),
                "oblique seam sliver leaf must stay LUT-safe"
            );
        }
    }
}

#[test]
fn flat_ellipse_batch_cap_conic_seam_half_bounds_and_color_space_avg() {
    use super::super::gradient_avg::average_radial_tile_2d;
    use super::super::gradient_bands::average_color_stops;
    use super::super::gradient_overlay::OverlayPaint;
    use super::super::gradient_radial::{
        MAX_RADIAL_RING_BATCHES, RadialRingLeaf, cap_radial_ring_batches,
        collect_radial_ring_leaves,
    };
    use super::super::gradient_stops::resolve_author_entries;
    use super::super::gradient_subdiv::conic_seam_half_bounds;
    use vello_common::color::DynamicColor;
    use vello_common::peniko::{ColorStop, ColorStops};

    let px_stop = |rgba: [u8; 4], px: f64| GradientStopItem::ColorStop {
        color: GradientStopColor::srgb(ColorRgba(rgba)),
        position: Some(GradientStopPos::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(px),
        ))),
    };

    // 1. 扁平椭圆重复径向（200x10px, ellipse 200000px 0.5px, span=0.05 -> k_count=201 <= 256,
    //    minor_span=5.0 >= 4.0）：必须直接折叠为 1 个 `Solid` 环带，避免 114 层串行 `Compose::Plus`。
    let flat_vis = KurboRect::new(0.0, 0.0, 200.0, 10.0);
    let flat_stops = [
        px_stop([255, 0, 0, 255], 0.0),
        px_stop([255, 0, 0, 255], 5000.0),
        px_stop([0, 0, 255, 255], 5000.0),
        px_stop([0, 0, 255, 255], 10_000.0),
    ];
    let flat_entries = resolve_author_entries(&flat_stops, 200_000.0, false, 1.0).expect("flat");
    let flat_rings = collect_radial_ring_leaves(
        flat_vis,
        true,
        100.0,
        5.0,
        200_000.0,
        0.5,
        &flat_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        256,
    );
    assert_eq!(
        flat_rings.len(),
        1,
        "subpixel flat-ellipse repeating radial must collapse to 1 solid leaf"
    );
    let expected_avg = average_radial_tile_2d(
        &flat_entries,
        true,
        flat_vis,
        100.0,
        5.0,
        200_000.0,
        0.5,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    match &flat_rings[0].paint {
        OverlayPaint::Solid(c) => {
            for ch in 0..4 {
                assert!(
                    (c.components[ch] - expected_avg.components[ch]).abs() <= 1e-4,
                    "flat ellipse solid average mismatch at channel {ch}"
                );
            }
        }
        _ => panic!("expected Solid collapse for subpixel flat ellipse"),
    }

    // 2. 可分辨短轴条纹（ellipse 200000px 5px, span=0.2 -> 短轴单周期 1.0px >= 0.5px）不得误折叠为纯色。
    let vis_stops = [
        px_stop([255, 0, 0, 255], 0.0),
        px_stop([255, 0, 0, 255], 20_000.0),
        px_stop([0, 0, 255, 255], 20_000.0),
        px_stop([0, 0, 255, 255], 40_000.0),
    ];
    let vis_entries = resolve_author_entries(&vis_stops, 200_000.0, false, 1.0).expect("vis");
    let vis_rings = collect_radial_ring_leaves(
        flat_vis,
        true,
        100.0,
        5.0,
        200_000.0,
        5.0,
        &vis_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        256,
    );
    assert!(
        vis_rings.len() > 1,
        "resolvable 1px minor-axis stripes must not collapse to a single solid leaf"
    );

    // 3. 通用 `cap_radial_ring_batches` 预算不变量：80 个密集微环（非重复）合并后批次数 <= MAX_RADIAL_RING_BATCHES，
    //    同时外侧宏观环带保持原样不被吞并。
    let mut dense_rings: Vec<RadialRingLeaf> = (0..80)
        .map(|i| RadialRingLeaf {
            r_lo: (i as f64) * 0.005,
            r_hi: ((i + 1) as f64) * 0.005,
            paint: OverlayPaint::Solid(AlphaColor::<Srgb>::new([1.0, 0.0, 0.0, 1.0])),
        })
        .collect();
    dense_rings.push(RadialRingLeaf {
        r_lo: 0.4,
        r_hi: 1.0,
        paint: OverlayPaint::Solid(AlphaColor::<Srgb>::new([0.0, 0.0, 1.0, 1.0])),
    });
    let capped = cap_radial_ring_batches(
        dense_rings,
        0.5,
        100.0,
        PaintScale::IDENTITY,
        &flat_entries,
        false,
        KurboRect::new(0.0, 0.0, 200.0, 200.0),
        100.0,
        100.0,
        100.0,
        100.0,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        capped.len() <= MAX_RADIAL_RING_BATCHES,
        "radial ring batches must stay <= {MAX_RADIAL_RING_BATCHES}, got {}",
        capped.len()
    );
    assert!(
        capped
            .iter()
            .flatten()
            .any(|r| (r.r_lo - 0.4).abs() < 1e-9 && (r.r_hi - 1.0).abs() < 1e-9),
        "macroscopic outer ring [0.4, 1.0] must survive dense inner coalescing"
    );

    // 4. `conic_seam_half_bounds` 在擦过接缝且 `0 <= u_min < u_max <= 1` 时按 `tau_center` 精确区分半侧。
    assert_eq!(conic_seam_half_bounds(0.01, 0.0, 0.02), (0.02, 1.0));
    assert_eq!(conic_seam_half_bounds(0.99, 0.98, 1.0), (0.0, 0.98));
    let (hi_neg, lo_neg) = conic_seam_half_bounds(0.01, -0.05, 0.07);
    assert!(
        (hi_neg - 0.07).abs() < 1e-12 && (lo_neg - 0.95).abs() < 1e-12,
        "expected ~(0.07, 0.95), got ({hi_neg}, {lo_neg})"
    );
    let (hi_pos, lo_pos) = conic_seam_half_bounds(0.99, 0.92, 1.04);
    assert!(
        (hi_pos - 0.04).abs() < 1e-12 && (lo_pos - 0.92).abs() < 1e-12,
        "expected ~(0.04, 0.92), got ({hi_pos}, {lo_pos})"
    );

    // 5. `average_color_stops` 遵循 `(cs, hue)`：`oklch longer hue` 同红端点必须输出彩虹均值而非纯红。
    let red = DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new([1.0, 0.0, 0.0, 1.0]));
    let stops = ColorStops::from(
        [
            ColorStop {
                offset: 0.0,
                color: red,
            },
            ColorStop {
                offset: 1.0,
                color: red,
            },
        ]
        .as_slice(),
    );
    let rainbow_avg = average_color_stops(&stops, ColorSpaceTag::Oklch, HueDirection::Longer);
    assert!(
        rainbow_avg.components[1] > 0.15 && rainbow_avg.components[2] > 0.15,
        "oklch longer hue same-endpoint average must integrate full hue wheel, got {rainbow_avg:?}"
    );
}

#[test]
fn radial_ring_batch_cap_preserves_macroscopic_circle_and_elongated_ellipse_bands() {
    use super::super::gradient_bands::is_linear_stops_lut_safe;
    use super::super::gradient_radial::{
        MAX_RADIAL_RING_BATCHES, RadialRingLeaf, cap_radial_ring_batches,
        collect_radial_ring_leaves,
    };

    // 构造 40 条红蓝交替硬边环带（分布在 0..1 之间，每条宽度 0.025）。
    let mut stops = Vec::with_capacity(80);
    for i in 0..40 {
        let c = if i % 2 == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        let p0 = (i as f64) * 2.5;
        let p1 = ((i + 1) as f64) * 2.5;
        stops.push(solid_stop(c, p0));
        stops.push(solid_stop(c, p1));
    }
    let entries = resolve_author_entries(&stops, 1000.0, false, 1.0).expect("40 band entries");

    // 1. 2000×2000 圆形上 40 条宏观宽环带（每条 25px，远超 dr_sep）：合并后严格 <= 2 批且零实色坍缩。
    let circle_tile = KurboRect::new(0.0, 0.0, 2000.0, 2000.0);
    let circle_rings = collect_radial_ring_leaves(
        circle_tile,
        false,
        1000.0,
        1000.0,
        1000.0,
        1000.0,
        &entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        256,
    );
    let circle_batches = cap_radial_ring_batches(
        circle_rings,
        1000.0,
        1000.0,
        PaintScale::IDENTITY,
        &entries,
        false,
        circle_tile,
        1000.0,
        1000.0,
        1000.0,
        1000.0,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        circle_batches.len() <= 2 && circle_batches.len() <= MAX_RADIAL_RING_BATCHES,
        "40 macroscopic 25px circle bands should pack into <= 2 batches, got {}",
        circle_batches.len()
    );
    assert!(
        circle_batches
            .iter()
            .flatten()
            .all(|r| !matches!(r.paint, OverlayPaint::Solid(_))),
        "macroscopic circle bands must not collapse into solid averages"
    );

    // 2. 狭长椭圆（2000×2px，rx=1000, ry=1）上 40 条径向环带：
    //    批次数严格 <= MAX_RADIAL_RING_BATCHES，且长轴宏观合并区间（宽 > 1.5px）
    //    保留为 `OverlayPaint::Gradient`（局部重标定径向渐变）而非整轴坍缩成单色均色块。
    let ellipse_tile = KurboRect::new(0.0, 0.0, 2000.0, 2.0);
    let ellipse_rings: Vec<RadialRingLeaf> = (0..40)
        .map(|i| {
            let r_lo = (i as f64) * 0.025;
            let r_hi = ((i + 1) as f64) * 0.025;
            let c = if i % 2 == 0 {
                [1.0, 0.0, 0.0, 1.0]
            } else {
                [0.0, 0.0, 1.0, 1.0]
            };
            RadialRingLeaf {
                r_lo,
                r_hi,
                paint: OverlayPaint::Solid(AlphaColor::<Srgb>::new(c)),
            }
        })
        .collect();
    let ellipse_batches = cap_radial_ring_batches(
        ellipse_rings,
        1.0,
        1000.0,
        PaintScale::IDENTITY,
        &entries,
        false,
        ellipse_tile,
        1000.0,
        1.0,
        1000.0,
        1.0,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        ellipse_batches.len() <= MAX_RADIAL_RING_BATCHES,
        "elongated ellipse batches must stay <= {MAX_RADIAL_RING_BATCHES}, got {}",
        ellipse_batches.len()
    );
    let macro_grad_count = ellipse_batches
        .iter()
        .flatten()
        .filter(|r| {
            (r.r_hi - r.r_lo) * 1000.0 > 1.5 && matches!(r.paint, OverlayPaint::Gradient { .. })
        })
        .count();
    assert!(
        macro_grad_count > 0,
        "elongated ellipse macroscopic merged intervals must preserve OverlayPaint::Gradient rather than collapsing to a single solid blob"
    );
    for ring in ellipse_batches.iter().flatten() {
        if let OverlayPaint::Gradient(ref g, _) = ring.paint {
            assert!(
                is_linear_stops_lut_safe(
                    &g.stops,
                    g.interpolation_cs,
                    (ring.r_hi - ring.r_lo) * 1000.0,
                ),
                "every emitted elongated-ellipse gradient ring must satisfy LUT safety"
            );
        }
    }

    // 3. 超宽扁长椭圆（33_554_432×2px，rx=16_777_216, ry=1）上 40 条硬边径向环带：
    //    合并后单环跨度超 1_258_291px（texel_phys >> 0.5px，LUT 不安全），必须回落为精确 1D 均色
    //    且绝不发射违反 LUT 安全不变量的 `OverlayPaint::Gradient`。
    let huge_rx = 16_777_216.0;
    let huge_tile = KurboRect::new(0.0, 0.0, huge_rx * 2.0, 2.0);
    let huge_rings: Vec<RadialRingLeaf> = (0..40)
        .map(|i| RadialRingLeaf {
            r_lo: (i as f64) * 0.025,
            r_hi: ((i + 1) as f64) * 0.025,
            paint: OverlayPaint::Solid(AlphaColor::<Srgb>::new(if i % 2 == 0 {
                [1.0, 0.0, 0.0, 1.0]
            } else {
                [0.0, 0.0, 1.0, 1.0]
            })),
        })
        .collect();
    let huge_batches = cap_radial_ring_batches(
        huge_rings,
        1.5,
        huge_rx,
        PaintScale::IDENTITY,
        &entries,
        false,
        huge_tile,
        huge_rx,
        1.0,
        huge_rx,
        1.0,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        huge_batches.len() <= MAX_RADIAL_RING_BATCHES,
        "huge flat-ellipse batches must stay <= {MAX_RADIAL_RING_BATCHES}, got {}",
        huge_batches.len()
    );
    for ring in huge_batches.iter().flatten() {
        if let OverlayPaint::Gradient(ref g, _) = ring.paint {
            assert!(
                is_linear_stops_lut_safe(
                    &g.stops,
                    g.interpolation_cs,
                    (ring.r_hi - ring.r_lo) * huge_rx,
                ),
                "huge flat-ellipse coalescing must never emit a LUT-unsafe gradient"
            );
        }
    }
    assert!(
        huge_batches
            .iter()
            .flatten()
            .all(|r| matches!(r.paint, OverlayPaint::Solid(_))),
        "huge >1.25M px merged hard-stop bands must fall back to Solid rather than LUT-unsafe Gradient"
    );

    // 4. 重复径向在非亚像素短轴（ry=100, span=0.1 -> min_r_phys*span=10 >= 0.5，跳过 minor_subpixel）
    //    且周期数超出 ring_cap 时，LUT 不安全长轴（16_777_216px）必须回落为 Solid，
    //    而同短轴的 LUT 安全对照组（rx=200px，period_phys=20px）保留 Extend::Repeat 渐变。
    let rep_entries = resolve_author_entries(
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([255, 0, 0, 255], 5.0),
            solid_stop([0, 0, 255, 255], 5.0),
            solid_stop([0, 0, 255, 255], 10.0),
        ],
        huge_rx,
        false,
        1.0,
    )
    .expect("repeating hard-stop entries");
    let non_sub_huge_tile = KurboRect::new(0.0, 0.0, huge_rx * 2.0, 200.0);
    let rep_leaves = collect_radial_ring_leaves(
        non_sub_huge_tile,
        true,
        huge_rx,
        100.0,
        huge_rx,
        100.0,
        &rep_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        4,
    );
    assert_eq!(rep_leaves.len(), 1);
    assert!(
        matches!(rep_leaves[0].paint, OverlayPaint::Solid(_)),
        "non-subpixel repeating radial exceeding ring_cap with LUT-unsafe period must fall back to Solid"
    );
    let safe_rep_tile = KurboRect::new(0.0, 0.0, 400.0, 200.0);
    let safe_rep_leaves = collect_radial_ring_leaves(
        safe_rep_tile,
        true,
        200.0,
        100.0,
        200.0,
        100.0,
        &rep_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        4,
    );
    assert_eq!(safe_rep_leaves.len(), 1);
    assert!(
        matches!(
            safe_rep_leaves[0].paint,
            OverlayPaint::Gradient(ref g, _) if g.extend == Extend::Repeat
        ),
        "LUT-safe repeating radial exceeding ring_cap must preserve Extend::Repeat gradient"
    );

    // 5. 双轴均亚像素的密集微环（20×2px 上 80 条位于 [0, 0.05] 的微环，单环长轴仅 0.00625px）：
    //    批次数仍 <= MAX_RADIAL_RING_BATCHES，且双轴亚像素簇正常坍缩为 `OverlayPaint::Solid`。
    let tiny_tile = KurboRect::new(0.0, 0.0, 20.0, 2.0);
    let micro_rings: Vec<RadialRingLeaf> = (0..80)
        .map(|i| RadialRingLeaf {
            r_lo: (i as f64) * 0.000625,
            r_hi: ((i + 1) as f64) * 0.000625,
            paint: OverlayPaint::Solid(AlphaColor::<Srgb>::new([1.0, 0.0, 0.0, 1.0])),
        })
        .collect();
    let micro_batches = cap_radial_ring_batches(
        micro_rings,
        1.0,
        10.0,
        PaintScale::IDENTITY,
        &entries,
        false,
        tiny_tile,
        10.0,
        1.0,
        10.0,
        1.0,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert!(
        micro_batches.len() <= MAX_RADIAL_RING_BATCHES,
        "subpixel micro-ring batches must stay <= {MAX_RADIAL_RING_BATCHES}, got {}",
        micro_batches.len()
    );
    assert!(
        micro_batches
            .iter()
            .flatten()
            .all(|r| matches!(r.paint, OverlayPaint::Solid(_))),
        "genuinely subpixel clusters on both axes must collapse to OverlayPaint::Solid"
    );
}

#[test]
fn lut_safety_exhaustion_across_radial_linear_and_conic_paths() {
    use super::super::gradient_bands::{
        collect_linear_band_leaves, collect_stops_1d_leaves, is_linear_grad_lut_safe,
        is_linear_stops_lut_safe,
    };
    use super::super::gradient_build::{AdaptivePlan, BuiltGradient, LinearAxis};
    use super::super::gradient_overlay::{
        collect_centered_non_repeating_conic_wedges, make_rescaled_radial,
    };
    use super::super::gradient_radial::{
        RadialRingLeaf, cap_radial_ring_batches, collect_far_radial_leaves,
        collect_radial_ring_leaves, is_radial_grad_lut_safe,
    };
    use super::super::gradient_stops::materialize_stops_for_range;
    use super::super::gradient_subdiv::{
        LeafPaint, collect_non_repeating_conic_leaves, collect_repeating_conic_leaves,
    };
    use vello_common::kurbo::Point as KurboPoint;

    let hard_stops = [
        solid_stop([255, 0, 0, 255], 0.0),
        solid_stop([255, 0, 0, 255], 50.0),
        solid_stop([0, 0, 255, 255], 50.0),
        solid_stop([0, 0, 255, 255], 100.0),
    ];
    let huge_rx = 16_777_216.0;
    let hard_entries = resolve_author_entries(&hard_stops, huge_rx, false, 1.0).expect("hard");

    // 1. 非重复径向在预算耗尽（tile_cap == 1）与极端深度簇（> 16 层）下绝不发射 LUT 不安全渐变。
    let tiny_box = KurboRect::new(0.0, 0.0, 2.0, 2.0);
    let capped_rings = collect_radial_ring_leaves(
        tiny_box,
        false,
        1.0,
        1.0,
        huge_rx,
        1.0,
        &hard_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        1,
    );
    assert_eq!(capped_rings.len(), 1);
    assert!(
        matches!(capped_rings[0].paint, OverlayPaint::Solid(_)),
        "radial ring with tile_cap == 1 and LUT-unsafe hard stop must degrade to Solid"
    );

    let deep_entries = resolve_author_entries(
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([0, 255, 0, 255], 0.00001),
            solid_stop([0, 0, 255, 255], 0.00001),
            solid_stop([255, 255, 0, 255], 100.0),
        ],
        huge_rx,
        false,
        1.0,
    )
    .expect("deep");
    let deep_rings = collect_radial_ring_leaves(
        KurboRect::new(0.0, 0.0, huge_rx * 2.0, 200.0),
        false,
        huge_rx,
        100.0,
        huge_rx,
        100.0,
        &deep_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        64,
    );
    assert!(
        !deep_rings.is_empty(),
        "deep_rings must emit at least one ring"
    );
    assert!(deep_rings.iter().all(|r| match &r.paint {
        OverlayPaint::Solid(_) => true,
        OverlayPaint::Gradient(g, xf) => is_radial_grad_lut_safe(g, *xf, PaintScale::IDENTITY),
    }));

    // 2. `cap_radial_ring_batches` 单元素防御：即使直接传入 LUT 不安全单例环带也必须清洗为 Solid。
    let (unsafe_stops, u_cs, u_hue) = materialize_stops_for_range(
        &hard_entries,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        false,
        false,
    );
    let (unsafe_g, unsafe_xf) = make_rescaled_radial(
        1.0,
        1.0,
        huge_rx,
        1.0,
        0.0,
        1.0,
        unsafe_stops.clone(),
        Extend::Pad,
        u_cs,
        u_hue,
    )
    .expect("unsafe radial");
    assert!(!is_radial_grad_lut_safe(
        &unsafe_g,
        unsafe_xf,
        PaintScale::IDENTITY
    ));
    let sanitized = cap_radial_ring_batches(
        vec![RadialRingLeaf {
            r_lo: 0.0,
            r_hi: 1.0,
            paint: OverlayPaint::Gradient(Box::new(unsafe_g), unsafe_xf),
        }],
        1.5,
        huge_rx,
        PaintScale::IDENTITY,
        &hard_entries,
        false,
        tiny_box,
        1.0,
        1.0,
        huge_rx,
        1.0,
        0.0,
        1.0,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
    );
    assert_eq!(sanitized.len(), 1);
    assert!(matches!(sanitized[0][0].paint, OverlayPaint::Solid(_)));

    // 3. 线性子带（`collect_linear_band_leaves` & `collect_stops_1d_leaves`）在重复超预算与 `tile_cap == 1` 下均零泄漏。
    let lin_tile = KurboRect::new(0.0, 0.0, 100_000.0, 20.0);
    let lin_rep_entries = resolve_author_entries(
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([255, 0, 0, 255], 10.0),
            solid_stop([0, 0, 255, 255], 10.0),
            solid_stop([0, 0, 255, 255], 20.0),
        ],
        100_000.0,
        false,
        1.0,
    )
    .expect("lin rep");
    for repeating in [true, false] {
        let entries_use = if repeating {
            &lin_rep_entries
        } else {
            &hard_entries
        };
        let leaves = collect_linear_band_leaves(
            lin_tile,
            lin_tile,
            repeating,
            1.0,
            0.0,
            100_000.0,
            entries_use,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
            PaintScale::IDENTITY,
            1,
        );
        assert_eq!(leaves.len(), 1);
        assert!(matches!(leaves[0].paint, LeafPaint::Solid(_)));
    }
    for extend in [Extend::Repeat, Extend::Pad] {
        let leaves = collect_stops_1d_leaves(
            lin_tile,
            lin_tile,
            lin_tile,
            LinearAxis::Horizontal,
            KurboPoint::new(0.0, 0.0),
            KurboPoint::new(20_000.0, 0.0),
            extend,
            &unsafe_stops,
            u_cs,
            u_hue,
            PaintScale::IDENTITY,
            1,
        );
        assert_eq!(leaves.len(), 1);
        assert!(matches!(leaves[0].paint, LeafPaint::Solid(_)));
    }

    // 4. 远心径向与圆锥（非重复、重复与居中 6 扇区预算）在预算耗尽下均严守 LUT 安全不变量。
    let far_tile = KurboRect::new(50_000.0, 0.0, 150_000.0, 40.0);
    let far_leaves = collect_far_radial_leaves(
        far_tile,
        false,
        0.0,
        20.0,
        100_000.0,
        100_000.0,
        &hard_entries,
        None,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        1,
    );
    assert!(
        !far_leaves.is_empty(),
        "far_leaves must emit at least one leaf"
    );
    assert!(far_leaves.iter().all(|l| match &l.paint {
        LeafPaint::Solid(_) => true,
        LeafPaint::Gradient(g, xf) => is_linear_grad_lut_safe(g, *xf, PaintScale::IDENTITY),
    }));

    let conic_tile = KurboRect::new(0.0, 0.0, 20_000.0, 20_000.0);
    let conic_entries = resolve_author_entries(&hard_stops, 1.0, true, 1.0).expect("conic");
    let wedge_leaves = collect_centered_non_repeating_conic_wedges(
        conic_tile,
        conic_tile,
        10_000.0,
        10_000.0,
        0.0,
        &conic_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        6,
    );
    assert!(
        !wedge_leaves.is_empty(),
        "wedge_leaves must emit at least one wedge"
    );
    assert!(wedge_leaves.iter().all(|l| match &l.paint {
        LeafPaint::Solid(_) => true,
        LeafPaint::Gradient(g, xf) => match g.kind {
            vello_common::peniko::GradientKind::Linear(_) => {
                is_linear_grad_lut_safe(g, *xf, PaintScale::IDENTITY)
            }
            vello_common::peniko::GradientKind::Sweep(s) => {
                let b = l.bbox;
                let max_r = [
                    (b.x0 - 10_000.0).hypot(b.y0 - 10_000.0),
                    (b.x1 - 10_000.0).hypot(b.y0 - 10_000.0),
                    (b.x0 - 10_000.0).hypot(b.y1 - 10_000.0),
                    (b.x1 - 10_000.0).hypot(b.y1 - 10_000.0),
                ]
                .into_iter()
                .fold(0.0_f64, f64::max);
                let arc_phys = max_r * f64::from((s.end_angle - s.start_angle).abs());
                is_linear_stops_lut_safe(&g.stops, g.interpolation_cs, arc_phys)
            }
            vello_common::peniko::GradientKind::Radial(_) => {
                is_radial_grad_lut_safe(g, *xf, PaintScale::IDENTITY)
            }
        },
    }));

    let off_conic = KurboRect::new(10_000.0, 0.0, 20_000.0, 2_000.0);
    let non_rep_conic = collect_non_repeating_conic_leaves(
        off_conic,
        off_conic,
        0.0,
        0.0,
        0.0,
        &conic_entries,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        PaintScale::IDENTITY,
        1,
    );
    assert!(
        !non_rep_conic.is_empty(),
        "non_rep_conic must emit at least one leaf"
    );
    assert!(non_rep_conic.iter().all(|l| match &l.paint {
        LeafPaint::Solid(_) => true,
        LeafPaint::Gradient(g, xf) => is_linear_grad_lut_safe(g, *xf, PaintScale::IDENTITY),
    }));

    let rep_conic_entries = resolve_author_entries(
        &[
            solid_stop([255, 0, 0, 255], 0.0),
            solid_stop([255, 0, 0, 255], 0.5),
            solid_stop([0, 0, 255, 255], 0.5),
            solid_stop([0, 0, 255, 255], 1.0),
        ],
        1.0,
        true,
        1.0,
    )
    .expect("rep conic");
    let (rc_stops, rc_cs, rc_hue) = materialize_stops_for_range(
        &rep_conic_entries,
        0.0,
        0.01,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        false,
        false,
    );
    let rep_conic_leaves = collect_repeating_conic_leaves(
        KurboRect::new(1_000_000.0, 0.0, 1_000_000.0 + 40_000.0, 2_000.0),
        0.0,
        0.0,
        0.0,
        &rep_conic_entries,
        0.0,
        0.01,
        false,
        ColorSpaceTag::Srgb,
        HueDirection::Shorter,
        &rc_stops,
        rc_cs,
        rc_hue,
        PaintScale::IDENTITY,
        1,
    );
    assert!(
        !rep_conic_leaves.is_empty(),
        "rep_conic_leaves must emit at least one leaf"
    );
    assert!(rep_conic_leaves.iter().all(|l| match &l.paint {
        LeafPaint::Solid(_) => true,
        LeafPaint::Gradient(g, xf) => is_linear_grad_lut_safe(g, *xf, PaintScale::IDENTITY),
    }));

    // 5. 单瓦片多叶渐变计划在帧预算耗尽（`tile_budget == 0` -> `limit == 1`）时必须触发均色回退，
    //    不允许 `cost_per_tile > 1` 绕过剩余预算，同时保留单叶计划（`cost_per_tile == 1`）的最低 1 瓦片配额。
    let mut target_scene = crate::paint::sink::RecordingPaintSink::new(128, 128);
    let one_tile = KurboRect::new(0.0, 0.0, 100.0, 100.0);
    let no_rep = BackgroundRepeatLayer::both(BackgroundRepeatAxis::NoRepeat);
    let solid_avg =
        vello_common::color::AlphaColor::<vello_common::color::Srgb>::new([0.5, 0.0, 0.5, 1.0]);
    let mut budget_zero = 0_usize;
    assert!(
        super::super::gradient::prepare_2d_tiles(
            &mut target_scene,
            || solid_avg,
            one_tile,
            one_tile,
            no_rep,
            one_tile,
            100.0,
            100.0,
            false,
            false,
            PaintScale::IDENTITY,
            Affine::IDENTITY,
            17,
            &mut budget_zero,
        )
        .is_none(),
        "single-tile 17-leaf fan must fall back to solid average when tile_budget == 0"
    );
    let mut budget_zero_layered = 0_usize;
    assert!(
        super::super::gradient::prepare_2d_tiles(
            &mut target_scene,
            || solid_avg,
            one_tile,
            one_tile,
            no_rep,
            one_tile,
            100.0,
            100.0,
            false,
            false,
            PaintScale::IDENTITY,
            Affine::IDENTITY,
            2,
            &mut budget_zero_layered,
        )
        .is_none(),
        "single-tile 2-leaf layered overlay must fall back to solid average when tile_budget == 0"
    );
    let mut budget_zero_unit = 0_usize;
    assert!(
        super::super::gradient::prepare_2d_tiles(
            &mut target_scene,
            || solid_avg,
            one_tile,
            one_tile,
            no_rep,
            one_tile,
            100.0,
            100.0,
            false,
            false,
            PaintScale::IDENTITY,
            Affine::IDENTITY,
            1,
            &mut budget_zero_unit,
        )
        .is_some(),
        "single-tile cost-1 plan must still keep 1-tile floor when tile_budget == 0"
    );
    let mut budget_ample = 64_usize;
    assert!(
        super::super::gradient::prepare_2d_tiles(
            &mut target_scene,
            || solid_avg,
            one_tile,
            one_tile,
            no_rep,
            one_tile,
            100.0,
            100.0,
            false,
            false,
            PaintScale::IDENTITY,
            Affine::IDENTITY,
            17,
            &mut budget_ample,
        )
        .is_some(),
        "single-tile 17-leaf fan must be admitted when remaining tile_budget >= 17"
    );

    // 6. 居中重复圆锥 >64 周期（100 周期，单周期 3.6°）且单周期 LUT 不安全时必须路由到
    //    `AdaptivePlan::RepeatingConic`，绝不进入 `RepeatingConicSweepFan`。
    let huge_conic_tile = KurboRect::new(0.0, 0.0, 2_000_000.0, 2_000_000.0);
    let built = build_conic(
        true,
        FixedDeg::ZERO,
        ObjectPositionVal::CENTER,
        GradientColorInterpolation::default(),
        &[
            angle_stop([255, 0, 0, 255], 0.0),
            angle_stop([255, 0, 0, 255], 1.8),
            angle_stop([0, 0, 255, 255], 1.8),
            angle_stop([0, 0, 255, 255], 3.6),
        ],
        huge_conic_tile,
        zenui_style::cascade::BackgroundRepeatLayer::default(),
        1.0,
        PaintScale::IDENTITY,
        None,
    );
    assert!(
        matches!(
            built,
            Some(BuiltGradient::AdaptiveSubdiv(AdaptivePlan::RepeatingConic))
        ),
        ">64-period LUT-unsafe centered repeating conic must route to AdaptivePlan::RepeatingConic, not SweepFan"
    );
}
