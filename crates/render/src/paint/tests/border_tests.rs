use super::*;
use vello_common::kurbo::{PathEl, Shape};

#[test]
fn side_miter_sector_handles_thick_single_asymmetric_and_css_triangle_borders() {
    let outer = KurboRect::new(0.0, 0.0, 100.0, 40.0);

    // Single thick top border (30px in 40px box): must cover full box, never clipped at y=20.
    let top_single = side_miter_sector(outer, [30.0, 0.0, 0.0, 0.0], 0).bounding_box();
    assert!((top_single.y0 - 0.0).abs() < 1e-6);
    assert!((top_single.y1 - 40.0).abs() < 1e-6);

    // Asymmetric opposing borders (30px top, 10px bottom): exact split at y=30.
    let top_asym = side_miter_sector(outer, [30.0, 0.0, 10.0, 0.0], 0).bounding_box();
    let bot_asym = side_miter_sector(outer, [30.0, 0.0, 10.0, 0.0], 2).bounding_box();
    assert!((top_asym.y1 - 30.0).abs() < 1e-6);
    assert!((bot_asym.y0 - 30.0).abs() < 1e-6);
    assert!((bot_asym.y1 - 40.0).abs() < 1e-6);

    // Overlapping borders (60px top, 20px bottom in 40px box): proportional 3:1 split at y=30.
    let top_ov = side_miter_sector(outer, [60.0, 0.0, 20.0, 0.0], 0).bounding_box();
    assert!((top_ov.y1 - 30.0).abs() < 1e-6);

    // CSS triangle (40x40, bottom=40, left=20, right=20): bottom sector reaches apex (20, 0).
    let tri_box = KurboRect::new(0.0, 0.0, 40.0, 40.0);
    let tri_bot = side_miter_sector(tri_box, [0.0, 20.0, 40.0, 20.0], 2).bounding_box();
    assert!((tri_bot.y0 - 0.0).abs() < 1e-6);
    assert!((tri_bot.y1 - 40.0).abs() < 1e-6);

    // Single-side top dashed border centerline must only span the top edge (no bottom/side bleed).
    let thin_box = KurboRect::new(0.0, 0.0, 100.0, 24.0);
    let widths_top = [20.0, 0.0, 0.0, 0.0];
    let inner_thin = inset_rect(thin_box, 20.0, 0.0, 0.0, 0.0);
    let top_pieces = build_side_centerline_pieces(
        thin_box,
        CornerRadii::ZERO,
        inner_thin,
        CornerRadii::ZERO,
        widths_top,
        0,
    );
    let bb = pieces_to_path(&top_pieces, false).bounding_box();
    assert!((bb.x0 - 0.0).abs() < 1e-6 && (bb.x1 - 100.0).abs() < 1e-6);
    assert!((bb.y0 - 10.0).abs() < 1e-6 && (bb.y1 - 10.0).abs() < 1e-6);

    // Thick rounded border (`w/2 < r <= w`): inner corner is sharp, so centerline stays straight [0, 100] at y=15.
    let sq_box = KurboRect::new(0.0, 0.0, 100.0, 100.0);
    let outer_c = CornerRadii::uniform(20.0, 20.0);
    let inner_sq = inset_rect(sq_box, 30.0, 0.0, 0.0, 0.0);
    let inner_c = outer_c
        .inset(30.0, 0.0, 0.0, 0.0)
        .clamp_overlap(inner_sq.width(), inner_sq.height());
    let thick_pieces =
        build_side_centerline_pieces(sq_box, outer_c, inner_sq, inner_c, [30.0, 0.0, 0.0, 0.0], 0);
    assert_eq!(thick_pieces.len(), 1);
    let thick_bb = pieces_to_path(&thick_pieces, false).bounding_box();
    assert!((thick_bb.x0 - 0.0).abs() < 1e-6 && (thick_bb.x1 - 100.0).abs() < 1e-6);
    assert!((thick_bb.y0 - 15.0).abs() < 1e-6 && (thick_bb.y1 - 15.0).abs() < 1e-6);
    assert_eq!(
        compute_side_dash_stroke_width(
            sq_box,
            outer_c,
            inner_sq,
            inner_c,
            [30.0, 0.0, 0.0, 0.0],
            0
        ),
        30.0
    );

    // Collapsed uniform outline (`100x4` with `4px` dashed outline) yields a surviving horizontal centerline.
    let flat_box = KurboRect::new(0.0, 0.0, 100.0, 4.0);
    let flat_pieces = build_uniform_centerline_pieces(
        flat_box,
        inset_rect(flat_box, 2.0, 2.0, 2.0, 2.0),
        CornerRadii::ZERO,
    );
    assert_eq!(flat_pieces.len(), 1);
    let flat_bb = pieces_to_path(&flat_pieces, false).bounding_box();
    assert!((flat_bb.x0 - 0.0).abs() < 1e-6 && (flat_bb.x1 - 100.0).abs() < 1e-6);
    assert!((flat_bb.y0 - 2.0).abs() < 1e-6 && (flat_bb.y1 - 2.0).abs() < 1e-6);
}

#[test]
fn asymmetric_rounded_dashed_corner_uses_true_midline_and_full_radial_stroke_width() {
    // Repro 1: 100x100, border-top: 2px dashed, border-left: 20px dashed, border-radius: 50px.
    let outer1 = KurboRect::new(0.0, 0.0, 100.0, 100.0);
    let widths1 = [2.0_f32, 0.0, 0.0, 20.0];
    let oc1 = CornerRadii::uniform(50.0, 50.0).clamp_overlap(100.0, 100.0);
    let inner1 = inset_rect(outer1, 2.0, 0.0, 0.0, 20.0);
    let ic1 = oc1
        .inset(2.0, 0.0, 0.0, 20.0)
        .clamp_overlap(inner1.width(), inner1.height());
    let sw1 = compute_side_dash_stroke_width(outer1, oc1, inner1, ic1, widths1, 0);
    assert!(
        (6.5..12.0).contains(&sw1),
        "expected widened radial stroke width >= 6.5px for 2px/20px R=50 corner, got {sw1}"
    );
    // Side 0 and Side 3 must share the exact same TL midpoint cubic.
    let top_p = build_side_centerline_pieces(outer1, oc1, inner1, ic1, widths1, 0);
    let left_p = build_side_centerline_pieces(outer1, oc1, inner1, ic1, widths1, 3);
    let (
        CenterPiece::Arc {
            p0: t0,
            c1: t1,
            c2: t2,
            p1: t3,
        },
        CenterPiece::Arc {
            p0: l0,
            c1: l1,
            c2: l2,
            p1: l3,
        },
    ) = (top_p[0], *left_p.last().expect("left TL arc"))
    else {
        panic!("expected TL midpoint arc on both top and left sides");
    };
    assert_eq!((t0, t1, t2, t3), (l0, l1, l2, l3));

    // Repro 2: 900x900, border-top: 50px dashed, border-left: 250px solid, border-radius: 400px.
    let outer2 = KurboRect::new(0.0, 0.0, 900.0, 900.0);
    let widths2 = [50.0_f32, 0.0, 0.0, 250.0];
    let oc2 = CornerRadii::uniform(400.0, 400.0).clamp_overlap(900.0, 900.0);
    let inner2 = inset_rect(outer2, 50.0, 0.0, 0.0, 250.0);
    let ic2 = oc2
        .inset(50.0, 0.0, 0.0, 250.0)
        .clamp_overlap(inner2.width(), inner2.height());
    let sw2 = compute_side_dash_stroke_width(outer2, oc2, inner2, ic2, widths2, 0);
    let o_tl = super::super::superellipse::corner_shape_cubics(outer2, oc2, 0)
        .into_iter()
        .next()
        .expect("outer TL");
    let i_tl = super::super::superellipse::corner_shape_cubics(inner2, ic2, 0)
        .into_iter()
        .next()
        .expect("inner TL");
    let m_tl = midpoint_cubic(o_tl, i_tl);
    // Every point on outer_tl and inner_tl inside the top miter sector (y <= 0.2 * x) must lie within sw2 / 2 of mid_arc.
    for step in 0..=64 {
        let t = (step as f64) / 64.0;
        for pt in [o_tl.eval(t), i_tl.eval(t)] {
            if pt.y <= 0.2 * pt.x + 1e-6 {
                let mut min_dist = f64::INFINITY;
                for ms in 0..=128 {
                    let mt = (ms as f64) / 128.0;
                    min_dist = min_dist.min(pt.distance(m_tl.eval(mt)));
                }
                assert!(
                    min_dist <= sw2 * 0.5 + 1e-3,
                    "point {pt:?} in top miter sector left uncovered (dist={min_dist}, half_stroke={})",
                    sw2 * 0.5
                );
            }
        }
    }
}

#[test]
fn oversized_arc_and_sharp_uniform_clipping_preserve_phase_miter_and_bounds() {
    // 1. Huge 33,554,432px dashed top edge clipped to 800px viewport keeps exact phase.
    let huge_pieces = [CenterPiece::HLine {
        y: 0.5,
        x0: 0.0,
        x1: 33_554_432.0,
    }];
    let clipped = clip_center_pieces_with_phase(
        &huge_pieces,
        Some(KurboRect::new(1000.0, -2.0, 1800.0, 600.0)),
        3.0,
        5.0,
        false,
    );
    assert_eq!(clipped.len(), 1);
    assert!((clipped[0].1.unwrap() - 0.0).abs() < 1e-9);
    assert!((clipped[0].2 - 800.0).abs() < 1e-6);
    let clipped_offset = clip_center_pieces_with_phase(
        &huge_pieces,
        Some(KurboRect::new(1002.0, -2.0, 1800.0, 600.0)),
        3.0,
        5.0,
        false,
    );
    assert!((clipped_offset[0].1.unwrap() - 2.0).abs() < 1e-9);

    // 2. Huge elliptical TL arc (rx = 16,777,216px, ry = 100px) clipped to [0, 800] x [0, 600]:
    //    must clip to a small visible sub-curve (< 1000px) instead of charging 16.7M px!
    let huge_rect = KurboRect::new(1.0, 1.0, 33_554_431.0, 33_554_431.0);
    let huge_elliptical = CornerRadii {
        tl: (16_777_215.0, 99.0),
        tr: (0.0, 0.0),
        br: (0.0, 0.0),
        bl: (0.0, 0.0),
        shapes: zenui_style::cascade::CornerShapes::ROUND,
    };
    let tl_cb = super::super::superellipse::corner_shape_cubics(huge_rect, huge_elliptical, 0)
        .into_iter()
        .next()
        .expect("tl cubic");
    let arc_clipped = clip_center_pieces_with_phase(
        &[CenterPiece::from_cubic(tl_cb)],
        Some(KurboRect::new(-4.0, -4.0, 804.0, 604.0)),
        0.01,
        4.01,
        false,
    );
    assert_eq!(arc_clipped.len(), 1);
    assert!(
        arc_clipped[0].2 > 50.0 && arc_clipped[0].2 < 1000.0,
        "clipped visible elliptical arc must be bounded (< 1000px), got {}",
        arc_clipped[0].2
    );

    // 3. Huge circular TL arc (r = 16,777,215px) misses empty corner [0, 800] x [0, 600] completely -> 0 runs!
    let huge_circle = CornerRadii {
        tl: (16_777_215.0, 16_777_215.0),
        tr: (0.0, 0.0),
        br: (0.0, 0.0),
        bl: (0.0, 0.0),
        shapes: zenui_style::cascade::CornerShapes::ROUND,
    };
    let circ_cb = super::super::superellipse::corner_shape_cubics(huge_rect, huge_circle, 0)
        .into_iter()
        .next()
        .expect("circle cubic");
    let miss = clip_center_pieces_with_phase(
        &[CenterPiece::from_cubic(circ_cb)],
        Some(KurboRect::new(0.0, 0.0, 800.0, 600.0)),
        0.01,
        4.01,
        false,
    );
    assert!(
        miss.is_empty(),
        "circle arc outside [0, 800]x[0, 600] corner must emit 0 runs, got {}",
        miss.len()
    );

    // 4. Scrolled tangent window on the elliptical arc preserves exact arclength phase!
    let win = KurboRect::new(16_776_800.0, -4.0, 16_777_600.0, 604.0);
    let scrolled = clip_center_pieces_with_phase(
        &[CenterPiece::from_cubic(tl_cb)],
        Some(win),
        0.01,
        4.01,
        false,
    );
    assert_eq!(scrolled.len(), 1);
    assert!(scrolled[0].2 > 100.0 && scrolled[0].2 < 1000.0);
    let (tx0, _) = monotonic_cubic_interval_1d(
        tl_cb.p0.x, tl_cb.p1.x, tl_cb.p2.x, tl_cb.p3.x, win.x0, win.x1,
    )
    .expect("x range");
    let expected_phase = tl_cb.subsegment(0.0..tx0).arclen(0.05).rem_euclid(4.01);
    assert!(
        (scrolled[0].1.unwrap() - expected_phase).abs() < 1e-4,
        "scrolled arc phase mismatch: got {} vs expected {expected_phase}",
        scrolled[0].1.unwrap()
    );

    // 5. Uniform sharp 33,554,432 x 40 box (P = 67,108,928; P mod 20 = 8 < dash_on = 12):
    //    must emit 3 disjoint runs: dashed last_body, solid mitered corner_dash (len = 8 + 12 = 20),
    //    and Top first_body starting at x = 22 with exact phase = 0.0 (zero 8px Top-edge shift!).
    let wide_outer = KurboRect::new(0.0, 0.0, 33_554_432.0, 40.0);
    let wide_mid = inset_rect(wide_outer, 2.0, 2.0, 2.0, 2.0);
    let wide_pieces = build_uniform_centerline_pieces(wide_outer, wide_mid, CornerRadii::ZERO);
    let split_active = clip_center_pieces_with_phase(
        &wide_pieces,
        Some(KurboRect::new(-8.0, -8.0, 808.0, 608.0)),
        12.0,
        20.0,
        true,
    );
    assert_eq!(
        split_active.len(),
        3,
        "P mod 20 == 8 < dash_on(12) must emit 3 runs (last_body, solid corner_dash, first_body), got {}",
        split_active.len()
    );
    assert!(split_active[0].1.is_some(), "last_body must be dashed");
    assert!(
        split_active[1].1.is_none(),
        "corner_dash across TL must be solid un-dashed for Join::Miter"
    );
    assert!(
        (split_active[1].2 - 20.0).abs() < 1e-6,
        "corner_dash length must be phi_end(8) + dash_on(12) = 20, got {}",
        split_active[1].2
    );
    let corner_line_tos = split_active[1]
        .0
        .elements()
        .iter()
        .filter(|el| matches!(el, PathEl::LineTo(_)))
        .count();
    assert_eq!(
        corner_line_tos, 2,
        "corner_dash must connect Left tail + Top head with 2 LineTo segments"
    );
    assert_eq!(
        split_active[2].1,
        Some(0.0),
        "Top first_body after first period gap must resume at exact phase 0.0"
    );
    assert_eq!(
        split_active[2].0.elements()[0],
        PathEl::MoveTo(KurboPoint::new(22.0, 2.0)),
        "Top first_body must begin at x = 2 + dash_period(20) = 22.0"
    );

    // 5b. When P mod 20 >= dash_on (height = 44 -> P = 67,108,936, P mod 20 = 16 >= 12):
    //     Left ends in a gap -> must keep Top and Bottom+Left as 2 separate runs with Top phase = 0.0!
    let gap_outer = KurboRect::new(0.0, 0.0, 33_554_432.0, 44.0);
    let gap_mid = inset_rect(gap_outer, 2.0, 2.0, 2.0, 2.0);
    let gap_pieces = build_uniform_centerline_pieces(gap_outer, gap_mid, CornerRadii::ZERO);
    let gap_runs = clip_center_pieces_with_phase(
        &gap_pieces,
        Some(KurboRect::new(-8.0, -8.0, 808.0, 608.0)),
        12.0,
        20.0,
        true,
    );
    assert_eq!(
        gap_runs.len(),
        2,
        "P mod 20 == 16 >= dash_on(12) must stay 2 separate runs, got {}",
        gap_runs.len()
    );
    assert_eq!(
        gap_runs[0].1,
        Some(0.0),
        "Top run must preserve exact phase 0.0"
    );

    // 5c. Scroll continuity across TL corner leaving vis (vis.x0 = 13.0):
    //     Top starts at x = 13.0 (distance 11.0 from x = 2.0) with phase = 11.0, matching unclipped phase 0.0 at x = 2.0!
    let scrolled_top = clip_center_pieces_with_phase(
        &wide_pieces,
        Some(KurboRect::new(13.0, -8.0, 813.0, 608.0)),
        12.0,
        20.0,
        true,
    );
    assert_eq!(scrolled_top.len(), 2);
    assert!(
        (scrolled_top[0].1.unwrap() - 11.0).abs() < 1e-6,
        "scrolled Top run at x=13 must have phase 11.0 (zero jump from unclipped Top), got {:?}",
        scrolled_top[0].1
    );

    // 6. Production `dotted_stroke_params` helper gives accurate round-dot duty at tiny and medium widths.
    let (_, p_tiny, d_tiny) = dotted_stroke_params(0.05);
    assert!((p_tiny - 2.01).abs() < 1e-9);
    assert!((d_tiny - 0.0245).abs() < 0.002);
    let (_, p_med, d_med) = dotted_stroke_params(2.0);
    assert!((p_med - 4.01).abs() < 1e-9);
    assert!((d_med - 0.394).abs() < 0.005);

    // 7. Non-finite coordinates return infinite vis_len instead of panicking.
    let nan_clip = clip_center_pieces_with_phase(
        &[CenterPiece::HLine {
            y: 0.0,
            x0: 0.0,
            x1: f64::NAN,
        }],
        Some(KurboRect::new(0.0, 0.0, 100.0, 100.0)),
        3.0,
        5.0,
        false,
    );
    let nan_len: f64 = nan_clip.iter().map(|(_, _, l)| *l).sum();
    assert!(!nan_len.is_finite());
}

#[test]
fn closed_dotted_seam_phase_empty_tail_moveto_and_scale_relative_cutoffs() {
    // 1. Wide 33,554,432 x 107 1px dotted border (`dash_on=0.01, dash_period=2.01`),
    //    P = 67,109,074 -> phi_end ~ 0.010000007 == dash_on + ULP -> must merge into 3 runs with valid MoveTo!
    let dot_outer = KurboRect::new(0.0, 0.0, 33_554_432.0, 107.0);
    let dot_mid = inset_rect(dot_outer, 0.5, 0.5, 0.5, 0.5);
    let dot_pieces = build_uniform_centerline_pieces(dot_outer, dot_mid, CornerRadii::ZERO);
    let (dot_pat, dot_period, _) = dotted_stroke_params(1.0);
    let dot_runs = clip_center_pieces_with_phase(
        &dot_pieces,
        Some(KurboRect::new(-2.0, -2.0, 802.0, 602.0)),
        dot_pat[0],
        dot_period,
        true,
    );
    assert_eq!(
        dot_runs.len(),
        3,
        "exact phi_end == dash_on dotted ring must merge into 3 zero-overdraw runs, got {}",
        dot_runs.len()
    );
    let corner = &dot_runs[1];
    assert!(
        corner.1.is_none(),
        "middle run must be solid merged corner_dash"
    );
    match corner.0.elements().first().copied() {
        Some(PathEl::MoveTo(pt)) => {
            assert!(
                (pt.x - 0.5).abs() < 1e-4 && (pt.y - 0.51).abs() < 1e-3,
                "corner_dash must start with MoveTo near (0.5, 0.51), got {pt:?}"
            );
        }
        other => panic!("corner_dash must start with MoveTo, got {other:?}"),
    }

    // 2. `append_run_tail` on empty dst preserves MoveTo,
    //    and tiny phi_end ~ 1e-8 ULP sliver trims Left back into gap without malformed paths.
    let mut dst = BezPath::new();
    let mut src = BezPath::new();
    src.move_to((201.0, 201.0));
    src.line_to((207.0, 201.0));
    append_run_tail(&mut dst, &src);
    assert_eq!(
        dst.elements().first().copied(),
        Some(PathEl::MoveTo(KurboPoint::new(201.0, 201.0)))
    );

    let sliver_outer = KurboRect::new(10_000.0, 10_000.0, 33_564_432.0, 118_061.0);
    let w_f = f64::from(6849.0_f32 / 60.0_f32);
    let sliver_mid = inset_rect(sliver_outer, w_f * 0.5, w_f * 0.5, w_f * 0.5, w_f * 0.5);
    let sliver_pieces =
        build_uniform_centerline_pieces(sliver_outer, sliver_mid, CornerRadii::ZERO);
    let sliver_runs = clip_center_pieces_with_phase(
        &sliver_pieces,
        Some(KurboRect::new(-228.3, -228.3, 80_228.3, 60_228.3)),
        w_f * 3.0,
        w_f * 5.0,
        true,
    );
    assert!(!sliver_runs.is_empty());
    for (p, _, _) in &sliver_runs {
        match p.elements().first().copied() {
            Some(PathEl::MoveTo(pt)) => {
                assert!(
                    pt.x > 1000.0 && pt.y > 1000.0,
                    "no run may start from origin (0,0), got {pt:?}"
                );
            }
            other => panic!("every emitted run must start with MoveTo, got {other:?}"),
        }
    }

    // 3. Tiny 3e-10 x 3e-10 ring survives scale-relative cutoffs.
    let tiny_outer = KurboRect::new(0.0, 0.0, 3e-10, 3e-10);
    let tiny_mid = inset_rect(tiny_outer, 0.5e-10, 0.5e-10, 0.5e-10, 0.5e-10);
    let tiny_pieces = build_uniform_centerline_pieces(tiny_outer, tiny_mid, CornerRadii::ZERO);
    let tiny_path = pieces_to_path(&tiny_pieces, true);
    assert!(
        !tiny_path.elements().is_empty(),
        "3e-10 ring must survive pieces_to_path"
    );
    let tiny_clipped = clip_center_pieces_with_phase(
        &tiny_pieces,
        Some(KurboRect::new(-1e-9, -1e-9, 1e-9, 1e-9)),
        3e-10,
        5e-10,
        true,
    );
    assert!(
        !tiny_clipped.is_empty(),
        "3e-10 ring must survive clip_center_pieces_with_phase"
    );
}

#[test]
fn border_cubic_arc_acc_and_symmetric_period_trim() {
    // 1. cubic_arc_acc clamps to kurbo::DASH_ACCURACY = 1e-6 on large curves (R=500px).
    let cb = CubicBez::new((0.0, 0.0), (0.0, 276.0), (224.0, 500.0), (500.0, 500.0));
    assert!(
        (cubic_arc_acc(cb) - 1e-6).abs() < 1e-12,
        "large cubic_arc_acc must clamp to 1e-6, got {}",
        cubic_arc_acc(cb)
    );

    // 2. Closed ring with exact phi_end == 0.0 AND phi_end == dash_period - 1e-7 trims last run into gap midpoint.
    for delta in [0.0_f64, -1e-7] {
        // 2x2 runs on a closed rectangle whose perimeter is 200 + delta (period=20, dash_on=10, dash_off=10).
        // Clip out the right side so runs.len() == 2 (first = top, last = left ending at (0,0)).
        let side = 50.0 + 0.25 * delta;
        let outer = KurboRect::new(0.0, 0.0, side, side);
        let pieces = build_uniform_centerline_pieces(outer, outer, CornerRadii::ZERO);
        let runs = clip_center_pieces_with_phase(
            &pieces,
            Some(KurboRect::new(-1.0, -1.0, 30.0, 30.0)),
            10.0,
            20.0,
            true,
        );
        assert_eq!(runs.len(), 2, "expected 2 clipped runs (top + left)");
        let last_len = runs[1].2;
        // Visible tail of left side originally has length 30.0; trimming into gap midpoint removes ~0.5 * dash_off = 5.0.
        assert!(
            (last_len - 25.0).abs() < 0.01,
            "phi_end near 0/period (delta={delta}) must trim last run to ~25.0 (mid-gap), got {last_len}"
        );
    }
}

#[test]
fn uniform_dashed_superellipse_single_nonzero_fill_winding_and_all_edge_cases() {
    use super::super::sink::RecordingPaintSink;
    use zenui_style::cascade::{CornerShapeVal, CornerShapes};

    let squircle_all = CornerShapes::all(CornerShapeVal::SQUIRCLE);
    let build_unified_scaled = |w_box: f64,
                                h_box: f64,
                                w: f32,
                                radii: [(f64, f64); 4],
                                shapes: CornerShapes,
                                scale: PaintScale,
                                vis: Option<KurboRect>|
     -> BezPath {
        let outer = KurboRect::new(0.0, 0.0, w_box, h_box);
        let corners = CornerRadii {
            tl: radii[0],
            tr: radii[1],
            br: radii[2],
            bl: radii[3],
            shapes,
        }
        .clamp_overlap(w_box, h_box);
        let half = f64::from(w) * 0.5;
        let wf = f64::from(w);
        let mid = inset_rect(outer, half, half, half, half);
        let mid_corners = corners
            .inset(half, half, half, half)
            .clamp_overlap(mid.width(), mid.height());
        let inner = inset_rect(outer, wf, wf, wf, wf);
        let (inner_corners, _) = if inner.width() > 0.0 && inner.height() > 0.0 {
            corners.inset_clamped(wf, wf, wf, wf, inner.width(), inner.height())
        } else {
            (CornerRadii::ZERO, false)
        };
        let needs = [0, 1, 2, 3]
            .map(|k| border_dash::corner_needs_superellipse_supplement(corners, mid_corners, k));
        assert!(needs.iter().any(|&v| v));
        let (pieces, ranges) =
            build_uniform_centerline_pieces_with_corners(outer, mid, mid_corners);
        border_dash::build_uniform_dashed_superellipse_path(
            outer,
            corners,
            mid,
            mid_corners,
            inner_corners,
            &pieces,
            &ranges,
            &needs,
            wf,
            [wf * 3.0, wf * 2.0],
            wf * 5.0,
            Cap::Butt,
            Join::Miter,
            scale,
            vis,
        )
        .expect("unified superellipse dashed path")
    };
    let build_unified = |w_box: f64,
                         h_box: f64,
                         w: f32,
                         radii: [(f64, f64); 4],
                         shapes: CornerShapes,
                         vis: Option<KurboRect>|
     -> BezPath {
        build_unified_scaled(w_box, h_box, w, radii, shapes, PaintScale::IDENTITY, vis)
    };

    // 1. RecordingPaintSink invariants: single `fill_path`, zero `stroke_path`, zero offscreen layers.
    let mut rec = RecordingPaintSink::default();
    let outer_rec = KurboRect::new(0.0, 0.0, 140.0, 140.0);
    let corners_rec = CornerRadii {
        tl: (15.0, 15.0),
        tr: (15.0, 15.0),
        br: (15.0, 15.0),
        bl: (15.0, 15.0),
        shapes: squircle_all,
    };
    paint_styled_ring(
        &mut rec,
        outer_rec,
        [20.0; 4],
        20.0,
        corners_rec,
        BorderStyleVal::Dashed,
        [0, 0, 0, 128],
        None,
        None,
        PaintScale::IDENTITY,
        Affine::IDENTITY,
    );
    assert_eq!(
        rec.fill_paths, 1,
        "must emit exactly one Fill::NonZero draw"
    );
    assert_eq!(
        rec.stroke_paths, 0,
        "must not split into separate stroke_path draws"
    );
    assert_eq!(
        rec.max_layer_depth, 0,
        "must not allocate offscreen opacity layer"
    );
    assert!(rec.max_clip_depth <= 2);

    // 2. Winding verification across adversarial geometries (`kurbo::Shape::winding` is positive CW in y-down):
    //    - `180x41 r=20`: TL diagonal (3.5, 3.5) >= 1, bottom dash gap (150.5, 21.5) == 0.
    let p_narrow = build_unified(180.0, 41.0, 20.0, [(20.0, 20.0); 4], squircle_all, None);
    assert!(p_narrow.winding((3.5, 3.5).into()) >= 1);
    assert_eq!(p_narrow.winding((150.5, 21.5).into()), 0);

    //    - `210x40 TL=30` (`H = 2w`, `inner.h == 0`): zero bleed into bottom dash gap `[20..30, 20..40]`;
    //      TL arc starts at `s = 380` (OFF on `[380, 400]`, ON on `[400, 415.09]` near `(25, 5)`).
    let p_zero_h = build_unified(
        210.0,
        40.0,
        20.0,
        [(30.0, 30.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        squircle_all,
        None,
    );
    assert_eq!(p_zero_h.winding((5.5, 5.5).into()), 0);
    assert!(p_zero_h.winding((25.5, 5.5).into()) >= 1);
    for &(px, py) in &[(22.5, 21.5), (25.5, 21.5), (28.5, 21.5), (29.5, 21.5)] {
        assert_eq!(
            p_zero_h.winding((px, py).into()),
            0,
            "210x40 zero-height hole leaked into bottom dash gap at ({px}, {py})"
        );
    }

    //    - `200x200 40/12` elliptical: transition strip `(25.5, 15.5)` and `(30.5, 16.5)` covered.
    let p_ellip = build_unified(
        200.0,
        200.0,
        20.0,
        [(40.0, 12.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        squircle_all,
        None,
    );
    assert!(p_ellip.winding((25.5, 15.5).into()) >= 1);
    assert!(p_ellip.winding((30.5, 16.5).into()) >= 1);

    //    - `140x140 r=15` (`w/2 < r < w`): inner corner overlap `(122.5, 17.5)` & TR outer diagonal `(137.5, 2.5)`
    //      (TR spans `s ∈ [110, 118.77]` dash-ON; TL spans `[466.3, 475.1]` dash-OFF).
    let p_r15 = build_unified(140.0, 140.0, 20.0, [(15.0, 15.0); 4], squircle_all, None);
    assert!(p_r15.winding((122.5, 17.5).into()) >= 1);
    assert!(p_r15.winding((137.5, 2.5).into()) >= 1);
    assert_eq!(p_r15.winding((2.5, 2.5).into()), 0);

    //    - `100x100 TL=100/50` (clamped `mid_corners`): TR miter `[90..100, 0..10]` covered.
    let p_clamped = build_unified(
        100.0,
        100.0,
        20.0,
        [(100.0, 50.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        squircle_all,
        None,
    );
    assert!(p_clamped.winding((95.0, 5.0).into()) >= 1);
    assert!(p_clamped.winding((85.0, 15.0).into()) >= 1);

    //    - `96x96 TL=86` (zero-length top/left edges): BL miter `(5.0, 91.0)` covered.
    let p_zero_side = build_unified(
        96.0,
        96.0,
        20.0,
        [(86.0, 86.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        squircle_all,
        None,
    );
    assert!(p_zero_side.winding((5.0, 91.0).into()) >= 1);

    //    - `100x190 BR=90` (zero-length bottom edge): BL miter `(5.0, 185.0)` covered.
    let p_br90 = build_unified(
        100.0,
        190.0,
        20.0,
        [(0.0, 0.0), (0.0, 0.0), (90.0, 90.0), (0.0, 0.0)],
        squircle_all,
        None,
    );
    assert!(p_br90.winding((5.0, 185.0).into()) >= 1);

    //    - `1_000_020 x 100 TR=20` (huge box): TL sharp miter `(5.0, 5.0)` wrapped & covered cleanly.
    let p_huge = build_unified(
        1_000_020.0,
        100.0,
        20.0,
        [(0.0, 0.0), (20.0, 20.0), (0.0, 0.0), (0.0, 0.0)],
        squircle_all,
        Some(KurboRect::new(0.0, 0.0, 200.0, 140.0)),
    );
    assert!(p_huge.winding((5.0, 5.0).into()) >= 1);

    //    - `superellipse(10)` (`p = 1024`, `r = 200`): BOTH outer diagonal `(2.5, 2.5)` and inner
    //      diagonal `(18.5, 18.5)` (both > 10 px from centerline) strictly positive CW.
    let se10 = CornerShapes::all(CornerShapeVal::from_f64(10.0));
    let p_se10 = build_unified(400.0, 400.0, 20.0, [(200.0, 200.0); 4], se10, None);
    assert!(p_se10.winding((2.5, 2.5).into()) >= 1);
    assert!(p_se10.winding((10.0, 10.0).into()) >= 1);
    assert!(p_se10.winding((18.5, 18.5).into()) >= 1);

    //    - Thin/medium widths & high-`K` / elliptical inner-ribbon normal-cut coverage (no distance-cap drop):
    //      * `160x160 w=8 r=40 squircle`: TL `(12.5, 13.5)` & BR `(147.5, 146.5)` strictly covered;
    let p_w8 = build_unified(160.0, 160.0, 8.0, [(40.0, 40.0); 4], squircle_all, None);
    assert!(p_w8.winding((12.5, 13.5).into()) >= 1);
    assert!(p_w8.winding((13.5, 12.5).into()) >= 1);
    assert!(p_w8.winding((147.5, 146.5).into()) >= 1);
    assert!(p_w8.winding((146.5, 147.5).into()) >= 1);

    //      * `180x180 w=20 r=60 superellipse(3)`: TR inner diagonal `(157.5, 22.5)` & `(158.5, 21.5)`;
    let se3 = CornerShapes::all(CornerShapeVal::from_f64(3.0));
    let p_se3_180 = build_unified(180.0, 180.0, 20.0, [(60.0, 60.0); 4], se3, None);
    assert!(p_se3_180.winding((157.5, 22.5).into()) >= 1);
    assert!(p_se3_180.winding((158.5, 21.5).into()) >= 1);

    //      * `200x200 w=16 r=60 superellipse(3)`: BL inner diagonal `(18.5, 181.5)`;
    let p_se3_200 = build_unified(200.0, 200.0, 16.0, [(60.0, 60.0); 4], se3, None);
    assert!(p_se3_200.winding((18.5, 181.5).into()) >= 1);

    //      * `300x214 w=16 r=90 superellipse(3)`: TL inner diagonal `(21.5, 21.5)`;
    let p_se3_300 = build_unified(300.0, 214.0, 16.0, [(90.0, 90.0); 4], se3, None);
    assert!(p_se3_300.winding((21.5, 21.5).into()) >= 1);

    //      * `200x200 w=6 r=30 squircle` (`half + pad == 0.75 * w`): TR inner diagonal `(190.5, 9.5)`;
    let p_w6 = build_unified(200.0, 200.0, 6.0, [(30.0, 30.0); 4], squircle_all, None);
    assert!(p_w6.winding((190.5, 9.5).into()) >= 1);

    //    - Zero cross-arm dash-gap bleed on high-`K` and elliptical corners (negative assertions):
    //      * `433x400 w=20 r=200 superellipse(10)`: TL vertical-arm gap `(18.5, 125.5)` stays `== 0`;
    let p_se10_433 = build_unified(433.0, 400.0, 20.0, [(200.0, 200.0); 4], se10, None);
    assert_eq!(p_se10_433.winding((18.5, 125.5).into()), 0);

    //      * `405x405 w=20 r=200 superellipse(10)`: TR top-arm gaps `(280.5, 17.5)` & `(370.5, 17.5)` stay `== 0`;
    let p_se10_405 = build_unified(405.0, 405.0, 20.0, [(200.0, 200.0); 4], se10, None);
    assert_eq!(p_se10_405.winding((280.5, 17.5).into()), 0);
    assert_eq!(p_se10_405.winding((370.5, 17.5).into()), 0);

    //      * `317x200 w=20 TL=200/15 superellipse(3)`: active dash `(60.5, 10.5) >= 1` while top-arm gaps stay `== 0`;
    let p_ellip_se3 = build_unified(
        317.0,
        200.0,
        20.0,
        [(200.0, 15.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        se3,
        None,
    );
    assert!(p_ellip_se3.winding((60.5, 10.5).into()) >= 1);
    assert_eq!(p_ellip_se3.winding((30.5, 14.5).into()), 0);
    assert_eq!(p_ellip_se3.winding((125.5, 14.5).into()), 0);

    //    - Inward-normal ray corridor expansion (1x & 2x HiDPI): no inner-corner knee truncation:
    //      * `156x156 w=20 r=62 superellipse(3)` at 1x & 2x HiDPI: TL `(22.5, 24.5) >= 1`;
    let scale_2x = PaintScale::from_affine(Affine::scale(2.0));
    let p_156_1x = build_unified(156.0, 156.0, 20.0, [(62.0, 62.0); 4], se3, None);
    let p_156_2x = build_unified_scaled(156.0, 156.0, 20.0, [(62.0, 62.0); 4], se3, scale_2x, None);
    assert!(p_156_1x.winding((22.5, 24.5).into()) >= 1);
    assert!(p_156_2x.winding((22.5, 24.5).into()) >= 1);

    //      * `260x260 w=40 r=100 superellipse(3)` TR knee active top-arm Voronoi cell
    //        `(214.5, 43.5)` & `(213.5, 42.5)` (both strictly inside `ring_clip` and beyond Part A) `>= 1`
    //        while inactive right-arm gap `(216.5, 45.5) == 0`;
    let p_260 = build_unified(260.0, 260.0, 40.0, [(100.0, 100.0); 4], se3, None);
    assert!(p_260.winding((214.5, 43.5).into()) >= 1);
    assert!(p_260.winding((213.5, 42.5).into()) >= 1);
    assert_eq!(p_260.winding((216.5, 45.5).into()), 0);

    //      * `310x310 w=40 r=100 superellipse(3)` TR right-arm knee `(266.5, 44.5) >= 1`;
    let p_310 = build_unified(310.0, 310.0, 40.0, [(100.0, 100.0); 4], se3, None);
    assert!(p_310.winding((266.5, 44.5).into()) >= 1);

    //      * `280x280 w=20 r=100 superellipse(4)` at 2x HiDPI: `(256.5, 22.5) >= 1`;
    let se4 = CornerShapes::all(CornerShapeVal::from_f64(4.0));
    let p_280_2x =
        build_unified_scaled(280.0, 280.0, 20.0, [(100.0, 100.0); 4], se4, scale_2x, None);
    assert!(p_280_2x.winding((256.5, 22.5).into()) >= 1);

    //    - Opposite concave `notch` inner_corners clamp, exact zero-sagitta & exact Holder clearance:
    //      * `200x200 w=20 TL=180 squircle + BR=140 notch`: BR notch ring `(46.5, 46.5)` and sub-pixel
    //        zero-sagitta probe `(44.6175, 44.6175)` (just past exact tangency) stay `== 0`,
    //        while TL active Part A `(35.5, 35.5)` stays `>= 1`;
    let sq_notch = CornerShapes {
        top_left: CornerShapeVal::SQUIRCLE,
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::NOTCH,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_sq_notch = build_unified(
        200.0,
        200.0,
        20.0,
        [(180.0, 180.0), (0.0, 0.0), (140.0, 140.0), (0.0, 0.0)],
        sq_notch,
        None,
    );
    assert_eq!(p_sq_notch.winding((46.5, 46.5).into()), 0);
    assert_eq!(p_sq_notch.winding((44.6175, 44.6175).into()), 0);
    assert!(p_sq_notch.winding((35.5, 35.5).into()) >= 1);

    //      * Near-tangent opposite notches & high-order concave `se(-10)` that alias between coarse samples:
    let p_notch_400a = build_unified(
        400.0,
        400.0,
        20.0,
        [(344.0, 344.0), (0.0, 0.0), (331.0, 278.0), (0.0, 0.0)],
        sq_notch,
        None,
    );
    assert_eq!(p_notch_400a.winding((49.05, 102.05).into()), 0);
    assert_eq!(p_notch_400a.winding((49.5, 102.5).into()), 0);
    assert!(p_notch_400a.winding((48.5, 101.5).into()) >= 1);

    let p_notch_400b = build_unified(
        400.0,
        400.0,
        20.0,
        [(380.0, 380.0), (0.0, 0.0), (288.0, 315.0), (0.0, 0.0)],
        sq_notch,
        None,
    );
    assert_eq!(p_notch_400b.winding((92.5, 65.5).into()), 0);
    assert!(p_notch_400b.winding((91.5, 64.5).into()) >= 1);

    let sq_se_neg10 = CornerShapes {
        top_left: CornerShapeVal::SQUIRCLE,
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::from_f64(-10.0),
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_se_neg10_400 = build_unified(
        400.0,
        400.0,
        20.0,
        [(344.0, 344.0), (0.0, 0.0), (336.8618, 283.8618), (0.0, 0.0)],
        sq_se_neg10,
        None,
    );
    assert_eq!(p_se_neg10_400.winding((49.5, 102.5).into()), 0);
    assert!(p_se_neg10_400.winding((48.5, 101.5).into()) >= 1);

    //      * `200x200 w=20 TL=180 superellipse(10) + BR=160 notch`: BR notch gap `(20.5, 110.5)` stays `== 0`.
    let se10_notch = CornerShapes {
        top_left: CornerShapeVal::from_f64(10.0),
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::NOTCH,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_se10_notch = build_unified(
        200.0,
        200.0,
        20.0,
        [(180.0, 180.0), (0.0, 0.0), (160.0, 160.0), (0.0, 0.0)],
        se10_notch,
        None,
    );
    assert_eq!(p_se10_notch.winding((20.5, 110.5).into()), 0);
    assert!(p_se10_notch.winding((10.5, 110.5).into()) >= 1);

    //    - Opposite non-concave `bevel`:
    //      * `220x220 w=20 TL=200 squircle + BR=200 bevel`: `inner_corners` clamping separates TL
    //        (`y_lim = 192.08 < 199.5`) from BR bevel; BR bevel gap `(21.0, 199.5)` stays `== 0`.
    let sq_bevel = CornerShapes {
        top_left: CornerShapeVal::SQUIRCLE,
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::BEVEL,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_sq_bevel = build_unified(
        220.0,
        220.0,
        20.0,
        [(200.0, 200.0), (0.0, 0.0), (200.0, 200.0), (0.0, 0.0)],
        sq_bevel,
        None,
    );
    assert_eq!(p_sq_bevel.winding((21.0, 199.5).into()), 0);
    assert!(p_sq_bevel.winding((15.5, 199.5).into()) >= 1);

    //      * Touching convex opposite corners (`200x200 w=20 TL=180 squircle + BR=180 round`, both
    //        inner curves meet at `(20, 180)` & `(180, 20)`): exact convex 3-endpoint guard disables
    //        `pad` so TL does not leak into BR's dash gap near `(179.5, 20.8)` while active TL stays `>= 1`.
    let sq_round = CornerShapes {
        top_left: CornerShapeVal::SQUIRCLE,
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_touch_convex = build_unified(
        200.0,
        200.0,
        20.0,
        [(180.0, 180.0), (0.0, 0.0), (180.0, 180.0), (0.0, 0.0)],
        sq_round,
        None,
    );
    assert_eq!(p_touch_convex.winding((179.5, 20.8).into()), 0);
    assert!(p_touch_convex.winding((179.5, 15.0).into()) >= 1);

    //    - Distant opposite convex corners (`200x200 w=20 TL=120 BR=120 squircle`):
    //      bounding boxes overlap (`100 + 100 > 160`) but inner curves are ~128px apart, so `pad`
    //      remains enabled (covering `0.5px` past BR's inner diagonal at `(163.5, 163.5)` to avoid
    //      double-AA fading).
    let sq = CornerShapes::all(CornerShapeVal::SQUIRCLE);
    let p_opp_convex = build_unified(
        200.0,
        200.0,
        20.0,
        [(120.0, 120.0), (0.0, 0.0), (120.0, 120.0), (0.0, 0.0)],
        sq,
        None,
    );
    assert!(p_opp_convex.winding((163.5, 163.5).into()) >= 1);

    //    - `mid_corners` clamped tighter than `inner_corners` (`i_rx > x_tan - w` and `x_tan <= w && i_rx > 0`):
    //      * `300x260 w=60 TL=(200,200) BR=(300,50) squircle`: `f_mid = 8/9`, `i_rx = 140 > x_tan - w = 121.11`;
    //        active TL inner diagonal pixels `(81.5, 81.5)`, `(80.5, 81.5)`, `(81.5, 80.5)` stay `>= 1` at 1x & 2x;
    let p_mid_clamp1_1x = build_unified(
        300.0,
        260.0,
        60.0,
        [(200.0, 200.0), (0.0, 0.0), (300.0, 50.0), (0.0, 0.0)],
        sq,
        None,
    );
    let p_mid_clamp1_2x = build_unified_scaled(
        300.0,
        260.0,
        60.0,
        [(200.0, 200.0), (0.0, 0.0), (300.0, 50.0), (0.0, 0.0)],
        sq,
        scale_2x,
        None,
    );
    for &(px, py) in &[(81.5, 81.5), (80.5, 81.5), (81.5, 80.5)] {
        assert!(p_mid_clamp1_1x.winding((px, py).into()) >= 1);
        assert!(p_mid_clamp1_2x.winding((px, py).into()) >= 1);
    }

    //      * `240x240 w=100 TR=(112,112) BL=(240,80) squircle`: `x_tan = 95.68 < w = 100` while `i_rx = 12 > 0`;
    //        active TR inner diagonal pixels `(139.5, 100.5)` & `(138.5, 101.5)` stay `>= 1`;
    let p_mid_clamp2 = build_unified(
        240.0,
        240.0,
        100.0,
        [(0.0, 0.0), (112.0, 112.0), (0.0, 0.0), (240.0, 80.0)],
        sq,
        None,
    );
    assert!(p_mid_clamp2.winding((139.5, 100.5).into()) >= 1);
    assert!(p_mid_clamp2.winding((138.5, 101.5).into()) >= 1);

    //    - Straight-edge overhang (`f_mid < f_in`) with extended `M_ext` + `k == 0` TL wrap-around:
    //      * `953x260 w=100 TR=(500,160) se(1.1) BL=(99,260) se(1.1)`: top overhang gap stays `== 0`
    //        while active overhang stays `>= 1`;
    let se11 = CornerShapes::all(CornerShapeVal::from_f64(1.1));
    let p_overhang_tr = build_unified(
        953.0,
        260.0,
        100.0,
        [(0.0, 0.0), (500.0, 160.0), (0.0, 0.0), (99.0, 260.0)],
        se11,
        None,
    );
    for &(px, py) in &[(530.5, 100.5), (500.5, 100.5), (549.5, 100.5)] {
        assert_eq!(
            p_overhang_tr.winding((px, py).into()),
            0,
            "953x260 TR top overhang leaked into gap at ({px}, {py})"
        );
    }
    for &(px, py) in &[(555.0, 101.0), (560.0, 101.5)] {
        assert!(
            p_overhang_tr.winding((px, py).into()) >= 1,
            "953x260 TR active top overhang missed at ({px}, {py})"
        );
    }

    //      * Mirrored `k == 0` TL wrap-around (`953x260` & `1100x260`, testing both gap-end and active-end phase reset):
    for &box_w in &[953.0_f64, 1100.0_f64] {
        let p_tl_wrap = build_unified(
            box_w,
            260.0,
            100.0,
            [(500.0, 160.0), (0.0, 0.0), (99.0, 260.0), (0.0, 0.0)],
            se11,
            None,
        );
        // Post-extension starts at `x_tan = 392.857` (`f_mid = 160/210 = 0.7619`), Top `HLine` resets
        // phase to `0.0` (ON `[0, 300]`), so `x ∈ [393..500]` lies inside the first Top dash (`d ∈ [0, 107.14]`):
        assert!(
            p_tl_wrap.winding((420.0, 100.5).into()) >= 1,
            "TL wrap {box_w}x260 missed active top overhang"
        );
        for x in (40..500).step_by(10) {
            for y in (40..160).step_by(10) {
                assert!(
                    p_tl_wrap.winding((x as f64 + 0.5, y as f64 + 0.5).into()) >= 0,
                    "TL wrap {box_w}x260 negative winding at ({x}, {y})"
                );
            }
        }
    }

    //    - Concave opposite-corner branch-and-bound clearance (no single-bracket boundary trap):
    //      * `7010x110 w=20 TL=(4681.0, 81.3) se(1.1) + BR=(4980.39, 74.52) se(-3.0)`:
    //        true minimum clearance is `-1.35 px` at `θ = π/2 - 4.76e-3`; branch-and-bound disables
    //        `pad` so BR's dash gap at `(2850.0, 25.0)` stays `== 0` while active TL stays `>= 1`.
    let se11_neg3 = CornerShapes {
        top_left: CornerShapeVal::from_f64(1.1),
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::from_f64(-3.0),
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_bnb_opp = build_unified(
        7010.0,
        110.0,
        20.0,
        [(4681.0, 81.3), (0.0, 0.0), (4980.39, 74.52), (0.0, 0.0)],
        se11_neg3,
        None,
    );
    assert_eq!(p_bnb_opp.winding((2850.0, 25.0).into()), 0);
    assert!(p_bnb_opp.winding((2850.0, 10.0).into()) >= 1);

    //      * `SCOOP` 1-segment `KAPPA` cubic radial overshoot (`+2.73e-4 * r`) must disable `pad` before
    //        cross-hole bleed into BR's scoop dash gap (`8140x8040 w=20 TL=(8120,8020) se(1.0001) + BR scoop`):
    let se10001_scoop = CornerShapes {
        top_left: CornerShapeVal::from_f64(1.0001),
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::SCOOP,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_scoop_kappa = build_unified(
        8140.0,
        8040.0,
        20.0,
        [
            (8120.0, 8020.0),
            (0.0, 0.0),
            (8105.784271, 8005.784271),
            (0.0, 0.0),
        ],
        se10001_scoop,
        None,
    );
    assert_eq!(p_scoop_kappa.winding((5424.93, 476.72).into()), 0);
    assert!(p_scoop_kappa.winding((5424.93, 468.0).into()) >= 1);

    //    - Adjacent corner surviving `mid` and collapsing on `inner` (extending `M_ext` onto adjacent corner
    //      and keeping `x_dom = x_lim` / `y_dom = y_lim`, including `k == 1` TR wrap onto TL):
    let se105_tr_scoop = CornerShapes {
        top_left: CornerShapeVal::from_f64(1.05),
        top_right: CornerShapeVal::SCOOP,
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_adj_collapse_1 = build_unified(
        300.0,
        500.0,
        100.0,
        [(200.0, 300.0), (100.0, 21.0), (0.0, 0.0), (0.0, 0.0)],
        se105_tr_scoop,
        None,
    );
    assert!(p_adj_collapse_1.winding((181.8, 102.0).into()) >= 1);

    let sq_tr_scoop = CornerShapes {
        top_left: CornerShapeVal::SQUIRCLE,
        top_right: CornerShapeVal::SCOOP,
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_adj_collapse_2 = build_unified(
        240.0,
        300.0,
        100.0,
        [(110.0, 200.0), (130.0, 40.0), (0.0, 0.0), (0.0, 0.0)],
        sq_tr_scoop,
        None,
    );
    // Probes strictly inside TL's ring_clip and strictly beyond BOTH TL & TR Part A (`d_mid > 50.0`):
    assert!(p_adj_collapse_2.winding((101.5, 115.0).into()) >= 1);
    assert!(p_adj_collapse_2.winding((100.2, 140.0).into()) >= 1);

    //      * Adjacent concave `NOTCH` entering `ext_cubics` opposite to `Q` (`400x456 w=112 TR NOTCH + BR sq`
    //        and scaled `800x912`): must not emit a bogus cross-gap wedge into TR's dash gap;
    let tr_notch_br_sq = CornerShapes {
        top_left: CornerShapeVal::ROUND,
        top_right: CornerShapeVal::NOTCH,
        bottom_right: CornerShapeVal::SQUIRCLE,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_adj_notch_opp = build_unified(
        400.0,
        456.0,
        112.0,
        [(0.0, 0.0), (260.0, 415.0), (260.0, 170.0), (0.0, 0.0)],
        tr_notch_br_sq,
        None,
    );
    assert_eq!(p_adj_notch_opp.winding((285.0, 342.0).into()), 0);
    assert_eq!(p_adj_notch_opp.winding((282.0, 342.0).into()), 0);
    let p_adj_notch_opp_2x = build_unified(
        800.0,
        912.0,
        224.0,
        [(0.0, 0.0), (520.0, 830.0), (520.0, 340.0), (0.0, 0.0)],
        tr_notch_br_sq,
        None,
    );
    assert_eq!(p_adj_notch_opp_2x.winding((560.0, 685.0).into()), 0);

    //      * `mono_g == false` on adjacent-corner extension must still use exact `SmoothQ` (zero `-1` slivers):
    //        `322x439 w=45 TR=(266,179) se(1.2) + BR=(15,260) se(-2.0)` & `190.4x456.3 w=56.1`;
    let tr_se12_br_neg2 = CornerShapes {
        top_left: CornerShapeVal::ROUND,
        top_right: CornerShapeVal::from_f64(1.2),
        bottom_right: CornerShapeVal::from_f64(-2.0),
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_mono_g_false = build_unified(
        322.0,
        439.0,
        45.0,
        [(0.0, 0.0), (266.0, 179.0), (15.0, 260.0), (0.0, 0.0)],
        tr_se12_br_neg2,
        None,
    );
    assert!(p_mono_g_false.winding((275.1368, 167.6740).into()) >= 0);
    for x in (270..=285).step_by(2) {
        for y in (160..=180).step_by(2) {
            assert!(
                p_mono_g_false.winding((x as f64 + 0.25, y as f64 + 0.25).into()) >= 0,
                "322x439 mono_g_false negative winding at ({x}, {y})"
            );
        }
    }
    let multi_concave_adj = CornerShapes {
        top_left: CornerShapeVal::SQUIRCLE,
        top_right: CornerShapeVal::from_f64(-2.0),
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::from_f64(5.0),
    };
    let p_multi_adj = build_unified(
        190.4,
        456.3,
        56.1,
        [(80.5, 197.6), (158.7, 74.3), (0.0, 0.0), (131.5, 135.7)],
        multi_concave_adj,
        None,
    );
    assert!(p_multi_adj.winding((57.85, 78.39).into()) >= 0);

    let sq_tr_bevel = CornerShapes {
        top_left: CornerShapeVal::SQUIRCLE,
        top_right: CornerShapeVal::BEVEL,
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_adj_collapse_3 = build_unified(
        500.0,
        500.0,
        160.0,
        [(172.0, 320.0), (328.0, 90.0), (0.0, 0.0), (0.0, 0.0)],
        sq_tr_bevel,
        None,
    );
    assert!(p_adj_collapse_3.winding((165.5, 163.5).into()) >= 1);

    //      * Mirrored `k == 1` TR pre-extension wrapping across `s = -start_s` onto `TL`:
    let scoop_tr_se105 = CornerShapes {
        top_left: CornerShapeVal::SCOOP,
        top_right: CornerShapeVal::from_f64(1.05),
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_tr_adj_wrap = build_unified(
        300.0,
        500.0,
        100.0,
        [(100.0, 21.0), (200.0, 300.0), (0.0, 0.0), (0.0, 0.0)],
        scoop_tr_se105,
        None,
    );
    assert!(p_tr_adj_wrap.winding((118.2, 102.0).into()) >= 1);

    //    - Upper-wall `[w, x_dom] x [w, y_dom]` clipping & `medial_corner_pt` domain cap:
    //      * `192x450 w=62 BR=(72,222) se(1.5) + BL=(120,252) notch`: `cb` must not overshoot `x_dom`
    //        into BL's dash gap at `(120.5, 381.5)`;
    let br_se15_bl_notch = CornerShapes {
        top_left: CornerShapeVal::ROUND,
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::from_f64(1.5),
        bottom_left: CornerShapeVal::NOTCH,
    };
    let p_dom_cap_1 = build_unified(
        192.0,
        450.0,
        62.0,
        [(0.0, 0.0), (0.0, 0.0), (72.0, 222.0), (120.0, 252.0)],
        br_se15_bl_notch,
        None,
    );
    assert_eq!(p_dom_cap_1.winding((120.5, 381.5).into()), 0);
    assert!(p_dom_cap_1.winding((160.0, 300.0).into()) >= 1);

    //      * `235x420 w=60 BR=(85,320) se(1.1) + BL=(150,320) notch`: `x_dom = x_lim = 76.43 < x_tan = 76.95`,
    //        BL notch is in a dash gap on `y ∈ [337.8, 360.0]`; zero bleed past `x_lim` at `(157.5, 355.0)`;
    let br_se11_bl_notch = CornerShapes {
        top_left: CornerShapeVal::ROUND,
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::from_f64(1.1),
        bottom_left: CornerShapeVal::NOTCH,
    };
    let p_dom_cap_2 = build_unified(
        235.0,
        420.0,
        60.0,
        [(0.0, 0.0), (0.0, 0.0), (85.0, 320.0), (150.0, 320.0)],
        br_se11_bl_notch,
        None,
    );
    assert_eq!(p_dom_cap_2.winding((157.5, 355.0).into()), 0);
    assert!(p_dom_cap_2.winding((205.0, 260.0).into()) >= 1);

    //      * Unified smooth `SmoothQ` normal cut (`297x157 w=56.9 TL=(137,69) se(1.2) + BL=(141,65) notch`):
    //        zero CCW negative-winding slivers along the inner boundary;
    let se12_bl_notch = CornerShapes {
        top_left: CornerShapeVal::from_f64(1.2),
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::NOTCH,
    };
    let p_smooth_q = build_unified(
        297.0,
        157.0,
        56.9,
        [(137.0, 69.0), (0.0, 0.0), (0.0, 0.0), (141.0, 65.0)],
        se12_bl_notch,
        None,
    );
    assert!(p_smooth_q.winding((160.0, 28.0).into()) >= 1);
    for x in (56..=140).step_by(2) {
        for y in (56..=72).step_by(2) {
            assert!(
                p_smooth_q.winding((x as f64 + 0.25, y as f64 + 0.25).into()) >= 0,
                "297x157 smooth_q negative winding at ({x}, {y})"
            );
        }
    }

    //    - Huge-box viewport-clipped `build_bounded_inner_domain` stays O(viewport) with decoupled `q_cubics`
    //      (non-vacuous active + gap winding strictly beyond Part A across circular, tall, and wide huge boxes):
    let p_huge_circ = build_unified(
        33_554_432.0,
        33_554_432.0,
        20.0,
        [(16_777_216.0, 16_777_216.0); 4],
        sq,
        Some(KurboRect::new(
            2_669_000.0,
            2_669_000.0,
            2_669_800.0,
            2_669_600.0,
        )),
    );
    assert!(!p_huge_circ.elements().is_empty());
    assert!(p_huge_circ.elements().len() < 4_000);
    assert!(p_huge_circ.winding((2_669_211.1, 2_669_451.1).into()) >= 1);
    assert_eq!(p_huge_circ.winding((2_669_241.1, 2_669_421.1).into()), 0);

    let p_huge_ellip = build_unified(
        33_554_432.0,
        33_554_432.0,
        20.0,
        [(16_777_216.0, 100.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        sq,
        Some(KurboRect::new(0.0, 0.0, 800.0, 600.0)),
    );
    assert!(!p_huge_ellip.elements().is_empty());
    assert!(p_huge_ellip.elements().len() < 4_000);

    let p_huge_tall_top = build_unified(
        300.0,
        33_554_432.0,
        60.0,
        [(200.0, 16_777_216.0), (0.0, 0.0), (300.0, 50.0), (0.0, 0.0)],
        sq,
        Some(KurboRect::new(0.0, 0.0, 300.0, 600.0)),
    );
    assert!(!p_huge_tall_top.elements().is_empty());
    assert!(p_huge_tall_top.elements().len() < 4_000);

    // Tall scrolled huge box (`f_mid = 8/9`, `xm = 51.24`, `xq = 82.28`, `half = 30.0`):
    // `(81.8, 2_669_050.0)` sits `0.56 px` strictly beyond Part A (`xm + 30 = 81.24`).
    let p_huge_tall_mid = build_unified(
        300.0,
        33_554_432.0,
        60.0,
        [(200.0, 16_777_216.0), (0.0, 0.0), (300.0, 50.0), (0.0, 0.0)],
        sq,
        Some(KurboRect::new(0.0, 2_669_000.0, 300.0, 2_669_600.0)),
    );
    assert!(!p_huge_tall_mid.elements().is_empty());
    assert!(p_huge_tall_mid.elements().len() < 4_000);
    assert!(p_huge_tall_mid.winding((81.8, 2_669_050.0).into()) >= 1);
    assert_eq!(p_huge_tall_mid.winding((81.8, 2_669_100.0).into()), 0);

    // Wide scrolled huge box (exact transpose of `p_huge_tall_mid`: `f_mid = 8/9`, `ym = 51.24`,
    // `yq = 82.28`, `half = 30.0`): `y = 81.8` sits `0.56 px` strictly beyond Part A (`ym + 30 = 81.24`);
    // verify both active and gap phases across the scrolled viewport.
    let p_huge_wide_mid = build_unified(
        33_554_432.0,
        300.0,
        60.0,
        [(16_777_216.0, 200.0), (0.0, 0.0), (50.0, 300.0), (0.0, 0.0)],
        sq,
        Some(KurboRect::new(2_669_000.0, 0.0, 2_669_600.0, 300.0)),
    );
    assert!(!p_huge_wide_mid.elements().is_empty());
    assert!(p_huge_wide_mid.elements().len() < 4_000);
    let mut wide_active = 0usize;
    let mut wide_gap = 0usize;
    for dx in (20..580).step_by(20) {
        let w_val = p_huge_wide_mid.winding((2_669_000.0 + dx as f64, 81.8).into());
        assert!(w_val >= 0);
        if w_val >= 1 {
            wide_active += 1;
        } else {
            wide_gap += 1;
        }
    }
    assert!(wide_active > 0 && wide_gap > 0);

    for &(bw, bh, r, vis) in &[
        (
            100.0,
            7_000_000.0,
            [(60.0, 3_500_000.0), (0.0, 0.0), (100.0, 15.0), (0.0, 0.0)],
            KurboRect::new(0.0, 500_000.0, 100.0, 500_600.0),
        ),
        (
            4_000_000.0,
            60.0,
            [(2_000_000.0, 30.0), (0.0, 0.0), (15.0, 60.0), (0.0, 0.0)],
            KurboRect::new(400_000.0, 0.0, 400_600.0, 60.0),
        ),
    ] {
        let p_h = build_unified(bw, bh, 20.0, r, sq, Some(vis));
        assert!(!p_h.elements().is_empty(), "huge {bw}x{bh} emitted empty");
        assert!(
            p_h.elements().len() < 4_000,
            "huge {bw}x{bh} exceeded element budget: {}",
            p_h.elements().len()
        );
    }

    //    - Sibling edge cases:
    //      * `Q` genuinely crossing to outer side of `M_ext` (`f_in << f_mid` via adjacent `notch`):
    //        `1000x50 w=20 TL=(1000,35) se(1.05) + BL=(1000,15) notch` must produce zero negative winding
    //        while still covering active ring pixels;
    let se105_bl_notch = CornerShapes {
        top_left: CornerShapeVal::from_f64(1.05),
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::NOTCH,
    };
    let p_q_cross_m = build_unified(
        1000.0,
        50.0,
        20.0,
        [(1000.0, 35.0), (0.0, 0.0), (0.0, 0.0), (1000.0, 15.0)],
        se105_bl_notch,
        None,
    );
    assert!(p_q_cross_m.winding((770.0, 10.0).into()) >= 1);
    for x in (20..=160).step_by(4) {
        for y in 20..=30 {
            assert!(
                p_q_cross_m.winding((x as f64 + 0.5, y as f64 + 0.5).into()) >= 0,
                "1000x50 q_cross_m produced negative winding at ({x}, {y})"
            );
        }
    }

    //      * Tiny `0 < i_x0 < pad` must not collapse `i_x` to zero:
    //        `400x400 w=40 TL=(45, 45) se(3)` at `0.25x` scale (raw `pad = 6.0 > i_x0 = 5.0`, clamped to
    //        `0.9 * i_x0 = 4.5`): probes clear Part A by `0.225 px`; TL has a gap on `[0, 10)` (left arm,
    //        `y > x`) and is active on `[10, 46.74]` (top arm, `x > y`), so `(40.684, 40.225)` stays `>= 1`
    //        while gap `(40.225, 40.684)` stays `== 0`.
    let scale_quarter = PaintScale::from_affine(Affine::scale(0.25));
    let p_tiny_ix_scaled = build_unified_scaled(
        400.0,
        400.0,
        40.0,
        [(45.0, 45.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        se3,
        scale_quarter,
        None,
    );
    assert!(p_tiny_ix_scaled.winding((40.684, 40.225).into()) >= 1);
    assert_eq!(p_tiny_ix_scaled.winding((40.225, 40.684).into()), 0);

    //    - Elliptical `K=3` knee-start partition (`460x400 w=40 TL=(160,50) superellipse(3)`):
    //      mid perimeter before TL = `280 + 360 + 420 + 330 = 1390` (`1390 mod 200 = 190`), so TL
    //      has a gap on `[0, 10)` and an active dash starting on `[10, 130]` right at `y ≈ 39.5`
    //      on the left arm before rounding onto the top arm. Top-arm inner sliver `(53.5, 40.5)`
    //      must stay covered (`>= 1`) while left-arm gap `(20.5, 48.5)` stays `== 0`.
    let p_ellip_knee = build_unified(
        460.0,
        400.0,
        40.0,
        [(160.0, 50.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        se3,
        None,
    );
    assert!(p_ellip_knee.winding((53.5, 40.5).into()) >= 1);
    assert_eq!(p_ellip_knee.winding((20.5, 48.5).into()), 0);
}
