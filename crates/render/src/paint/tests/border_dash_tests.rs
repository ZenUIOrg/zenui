use super::super::*;
use vello_common::kurbo::Shape;

#[test]
fn uniform_dashed_superellipse_single_nonzero_fill_winding_and_all_edge_cases() {
    use super::super::super::sink::RecordingPaintSink;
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
    assert_eq!(p_adj_notch_opp.winding((275.8, 342.6).into()), 0);
    // Strictly inside BR's outer ring and `+2.04 px` beyond Part A (`dist_mid = 58.04 > half = 56.0`):
    assert!(p_adj_notch_opp.winding((365.0, 432.0).into()) >= 1);
    let p_adj_notch_opp_2x = build_unified(
        800.0,
        912.0,
        224.0,
        [(0.0, 0.0), (520.0, 830.0), (520.0, 340.0), (0.0, 0.0)],
        tr_notch_br_sq,
        None,
    );
    assert_eq!(p_adj_notch_opp_2x.winding((560.0, 685.0).into()), 0);
    assert!(p_adj_notch_opp_2x.winding((730.0, 864.0).into()) >= 1);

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

    // Tall scrolled huge box (`mid_r = (170, 16_777_186)`, `half = 30.0`): verify bounded element
    // count plus active and gap phase alignment inside the scrolled viewport.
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

    // Wide scrolled huge box (exact transpose of `p_huge_tall_mid`): verify both active and gap
    // phases plus non-negative winding across the scrolled viewport.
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

    //    - Convex cutting-plane Voronoi cell \ E_Q regressions:
    //      * Adjacent concave reversal on `BR`: `500x400 w=100` & `7040x3648 w=896` must retain full
    //        active inner supplement beyond Part A (`da > half`) with zero negative winding;
    let tr_neg4_br_se3 = CornerShapes {
        top_left: CornerShapeVal::ROUND,
        top_right: CornerShapeVal::from_f64(-4.0),
        bottom_right: CornerShapeVal::from_f64(3.0),
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_cell_500 = build_unified(
        500.0,
        400.0,
        100.0,
        [(0.0, 0.0), (29.5, 240.0), (325.0, 140.0), (0.0, 0.0)],
        tr_neg4_br_se3,
        None,
    );
    for &(px, py) in &[(392.5, 294.0), (390.0, 295.0), (385.0, 296.5)] {
        assert!(p_cell_500.winding((px, py).into()) >= 1);
    }
    for x in (170..=405).step_by(5) {
        for y in (255..=305).step_by(5) {
            assert!(p_cell_500.winding((x as f64 + 0.25, y as f64 + 0.25).into()) >= 0);
        }
    }
    let tr_neg3_br_se3 = CornerShapes {
        top_left: CornerShapeVal::ROUND,
        top_right: CornerShapeVal::from_f64(-3.0),
        bottom_right: CornerShapeVal::from_f64(3.0),
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_cell_7040 = build_unified(
        7040.0,
        3648.0,
        896.0,
        [(0.0, 0.0), (320.0, 2800.0), (3600.0, 1360.0), (0.0, 0.0)],
        tr_neg3_br_se3,
        None,
    );
    for &(px, py) in &[(5842.5, 2742.1), (5917.9, 2732.2), (5917.9, 2742.1)] {
        assert!(p_cell_7040.winding((px, py).into()) >= 1);
    }
    //      * Exact `E_Q` subtraction prevents curved-ridge chord bleed (`443x500`, `pad=0`) and
    //        `-1` CCW bowtie lobes (`360x300`);
    let tr_sq_br_neg5_bl_notch = CornerShapes {
        top_left: CornerShapeVal::ROUND,
        top_right: CornerShapeVal::SQUIRCLE,
        bottom_right: CornerShapeVal::from_f64(-5.0),
        bottom_left: CornerShapeVal::NOTCH,
    };
    let p_cell_443 = build_unified(
        443.0,
        500.0,
        124.0,
        [(0.0, 0.0), (276.0, 200.0), (100.0, 467.0), (341.0, 508.0)],
        tr_sq_br_neg5_bl_notch,
        None,
    );
    assert_eq!(p_cell_443.winding((292.0, 125.3).into()), 0);
    assert!(p_cell_443.winding((413.0, 32.0).into()) >= 1);
    assert!(p_cell_443.winding((350.0, 75.0).into()) >= 1);
    for x in (270..=390).step_by(6) {
        for y in (120..=150).step_by(5) {
            assert!(p_cell_443.winding((x as f64 + 0.25, y as f64 + 0.25).into()) >= 0);
        }
    }
    let tl_se4_tr_neg2 = CornerShapes {
        top_left: CornerShapeVal::from_f64(4.0),
        top_right: CornerShapeVal::from_f64(-2.0),
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_cell_360 = build_unified(
        360.0,
        300.0,
        88.0,
        [(114.0, 159.0), (244.0, 80.0), (275.0, 142.0), (0.0, 0.0)],
        tl_se4_tr_neg2,
        None,
    );
    assert!(p_cell_360.winding((89.755, 99.807).into()) >= 0);
    assert!(p_cell_360.winding((88.4, 89.2).into()) >= 1);
    for x in (86..=108).step_by(2) {
        for y in (86..=112).step_by(2) {
            assert!(p_cell_360.winding((x as f64 + 0.25, y as f64 + 0.25).into()) >= 0);
        }
    }
    //      * Viewport-clipped wall-grazing `Q` subtraction (`vis_q` slicing `q_cubics` mid-curve)
    //        & `K=12` `p <= 1024` opposite-corner clearance parity:
    let tl_se4 = CornerShapes {
        top_left: CornerShapeVal::from_f64(4.0),
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::ROUND,
    };
    let p_vis_clipped = build_unified(
        2510.5,
        1200.0,
        160.0,
        [(1600.0, 600.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        tl_se4,
        Some(KurboRect::new(0.0, 0.0, 260.0, 260.0)),
    );
    assert!(!p_vis_clipped.elements().is_empty() && p_vis_clipped.elements().len() < 4_000);
    assert_eq!(p_vis_clipped.winding((183.5, 196.5).into()), 1);
    assert_eq!(p_vis_clipped.winding((183.5, 197.5).into()), 1);
    assert_eq!(p_vis_clipped.winding((184.5, 197.5).into()), 1);
    assert_eq!(p_vis_clipped.winding((192.66, 193.66).into()), 0);
    // Clipped-wall probes directly beside `vis_q.x1 = 901.5` (`da = 80.75 > half = 80.0`):
    // disabling either the 9-region `contains_hole_interior` guard or `intersect_segment_q_cubics`
    // endpoint wall-grazing tolerance flips `(900.0, 160.75)` / `(895.0, 161.0)` from `1` to `0`.
    assert_eq!(p_vis_clipped.winding((900.0, 160.75).into()), 1);
    assert_eq!(p_vis_clipped.winding((895.0, 161.0).into()), 1);
    assert_eq!(p_vis_clipped.winding((900.0, 163.0).into()), 0);
    for x in (165..=210).step_by(5) {
        for y in (165..=210).step_by(5) {
            assert!(p_vis_clipped.winding((x as f64 + 0.5, y as f64 + 0.5).into()) >= 0);
        }
    }
    let tl_se12_br_notch = CornerShapes {
        top_left: CornerShapeVal::from_f64(12.0),
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::NOTCH,
        bottom_left: CornerShapeVal::ROUND,
    };
    // `4055x4055 w=20`: `TL_in` diagonal (`p=1024`) is `22.703`, `BR_in` notch vertex is `23.5`,
    // `TL_pad` (`p=1024`) reaches `24.202 > 23.5` (disables `pad`), whereas an unclamped `p=4096`
    // clearance check would mismatch `corner_shape_cubics` (`p=1024`), underestimate `22.176 < 23.5`,
    // leave `pad` enabled, and bleed into `BR`'s gap at `(23.8, 23.8)`.
    let p_se12_kiss = build_unified(
        4055.0,
        4055.0,
        20.0,
        [(4015.0, 4015.0), (0.0, 0.0), (4011.5, 4011.5), (0.0, 0.0)],
        tl_se12_br_notch,
        None,
    );
    assert!(!p_se12_kiss.elements().is_empty());
    assert_eq!(p_se12_kiss.winding((22.0, 22.0).into()), 1);
    assert_eq!(p_se12_kiss.winding((23.8, 23.8).into()), 0);

    // 10. Disjoint Voronoi partition & starvation-free / corner-wedge seed discovery invariants:
    //     a) Beyond Part A (`dist > w/2`), active inner-corner pixels carry exact unit winding `== 1`
    //        (zero multi-layer overlap saturating analytic area anti-aliasing on dash cuts);
    let p_180_aa = build_unified(
        180.0,
        180.0,
        20.0,
        [(60.0, 60.0); 4],
        CornerShapes::all(CornerShapeVal::from_f64(3.0)),
        None,
    );
    assert_eq!(p_180_aa.winding((157.05, 22.05).into()), 0);
    assert_eq!(p_180_aa.winding((157.5, 22.5).into()), 1);
    assert_eq!(p_180_aa.winding((157.95, 22.95).into()), 1);

    //     b) Parallel adjacent-notch gap must not starve wide active dashes or corner-knee pixels
    //        via flat-arm `pad`-overhang scallops or oversized Pass-2a step collapse:
    let tl_notch_bl_se4 = CornerShapes {
        top_left: CornerShapeVal::NOTCH,
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::from_f64(4.0),
    };
    let p_notch_par_1x = build_unified(
        3240.0,
        498.0,
        80.0,
        [(2592.0, 340.0), (0.0, 0.0), (0.0, 0.0), (600.0, 124.0)],
        tl_notch_bl_se4,
        None,
    );
    for &px in &[94.5_f64, 95.5, 96.5] {
        assert_eq!(p_notch_par_1x.winding((px, 416.5).into()), 1);
    }
    let tl_notch_bl_se6 = CornerShapes {
        top_left: CornerShapeVal::NOTCH,
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::from_f64(6.0),
    };
    let p_notch_par_large = build_unified(
        6480.0,
        980.0,
        160.0,
        [(5184.0, 680.0), (0.0, 0.0), (0.0, 0.0), (5832.0, 248.0)],
        tl_notch_bl_se6,
        None,
    );
    for &px in &[160.5_f64, 177.5, 180.5, 184.5] {
        assert_eq!(p_notch_par_large.winding((px, 818.5).into()), 1);
    }
    // `6880x980`: at `(160.5, 818.0)` `BL`'s own active vertical arm (`x = 80`, `d = 80.50`) beats
    // `BL`'s bottom gap (`d = 80.615`), so it must be `1` (starved without Tier-3 priority); at
    // `x >= 161.5` `BL`'s bottom gap (`d = 80.615..80.791`) beats `BL`'s vertical arm (`d >= 81.5`),
    // while active `TL NOTCH` sits across a `70 px` empty inner hole and must not bleed (`== 0`).
    let p_notch_par_6880 = build_unified(
        6880.0,
        980.0,
        160.0,
        [(5584.0, 680.0), (0.0, 0.0), (0.0, 0.0), (6232.0, 248.0)],
        tl_notch_bl_se6,
        None,
    );
    assert_eq!(p_notch_par_6880.winding((160.5, 818.0).into()), 1);
    for &(px, py) in &[
        (161.5_f64, 818.0_f64),
        (162.5, 818.0),
        (162.261, 818.035),
        (175.171, 818.085),
    ] {
        assert_eq!(p_notch_par_6880.winding((px, py).into()), 0);
    }
    let p_notch_par_half = build_unified_scaled(
        6480.0,
        996.0,
        160.0,
        [(5184.0, 680.0), (0.0, 0.0), (0.0, 0.0), (1200.0, 248.0)],
        tl_notch_bl_se4,
        PaintScale::uniform(0.5),
        None,
    );
    assert_eq!(p_notch_par_half.winding((184.5, 832.5).into()), 1);
    let p_notch_ultra_wide = build_unified(
        360_220.0,
        800.0,
        160.0,
        [
            (352_000.0, 320.0),
            (0.0, 0.0),
            (0.0, 0.0),
            (352_000.0, 320.0),
        ],
        tl_notch_bl_se6,
        None,
    );
    assert_eq!(p_notch_ultra_wide.winding((161.871, 622.548).into()), 1);
    assert_eq!(p_notch_ultra_wide.winding((163.35, 621.39).into()), 1);
    let p_notch_wide_40 = build_unified(
        90_055.0,
        200.0,
        40.0,
        [(88_000.0, 80.0), (0.0, 0.0), (0.0, 0.0), (88_000.0, 80.0)],
        tl_notch_bl_se6,
        None,
    );
    assert_eq!(p_notch_wide_40.winding((40.468, 155.637).into()), 1);
    assert_eq!(p_notch_wide_40.winding((40.838, 155.348).into()), 1);

    //     c) Surviving adjacent concave `NOTCH` active midline must never bleed across an empty
    //        inner hole into an adjacent `K > 1` corner's blank dash gap (`1x` & `2x`):
    let tl_notch_bl_sq = CornerShapes {
        top_left: CornerShapeVal::NOTCH,
        top_right: CornerShapeVal::ROUND,
        bottom_right: CornerShapeVal::ROUND,
        bottom_left: CornerShapeVal::SQUIRCLE,
    };
    let p_notch_cross_hole_1x = build_unified(
        1092.0,
        542.0,
        80.0,
        [(600.0, 400.0), (0.0, 0.0), (0.0, 0.0), (140.0, 140.0)],
        tl_notch_bl_sq,
        None,
    );
    assert_eq!(p_notch_cross_hole_1x.winding((85.5, 452.5).into()), 0);
    assert_eq!(p_notch_cross_hole_1x.winding((86.5, 453.5).into()), 0);
    let p_notch_cross_hole_2x = build_unified(
        2184.0,
        1084.0,
        160.0,
        [(1200.0, 800.0), (0.0, 0.0), (0.0, 0.0), (280.0, 280.0)],
        tl_notch_bl_sq,
        None,
    );
    assert_eq!(p_notch_cross_hole_2x.winding((171.5, 905.5).into()), 0);
    assert_eq!(p_notch_cross_hole_2x.winding((173.5, 907.5).into()), 0);

    //     d) Corner-knee active wedges meeting `Q` strictly beyond Part A (`2510.5x1200` & `1255.3x600`):
    let p_knee_160 = build_unified(
        2510.5,
        1200.0,
        160.0,
        [(1600.0, 600.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        tl_se4,
        None,
    );
    assert_eq!(p_knee_160.winding((183.5, 196.5).into()), 1);
    assert_eq!(p_knee_160.winding((183.5, 197.5).into()), 1);
    assert_eq!(p_knee_160.winding((184.5, 197.5).into()), 1);
    assert_eq!(p_knee_160.winding((192.66, 193.66).into()), 0);
    let p_knee_80 = build_unified(
        1255.3,
        600.0,
        80.0,
        [(800.0, 300.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        tl_se4,
        None,
    );
    assert_eq!(p_knee_80.winding((91.95, 99.0).into()), 1);
    assert_eq!(p_knee_80.winding((96.33, 96.83).into()), 0);
}
