use super::*;
use crate::paint::shape::build_rounded_rect_path;
use crate::paint::sink::RecordingPaintSink;
use vello_common::kurbo::{Affine, Shape};
use zenui_style::cascade::{CornerShapeVal, CornerShapes};

/// 通过与 `paint_styled_ring` 完全同源的分发逻辑构造闭合均匀虚线环路径。
fn build_dashed_path(
    w_box: f64,
    h_box: f64,
    bw: f64,
    radii: [(f64, f64); 4],
    shapes: CornerShapes,
    vis: Option<KurboRect>,
) -> BezPath {
    let outer = KurboRect::new(0.0, 0.0, w_box, h_box);
    let oc = CornerRadii {
        tl: radii[0],
        tr: radii[1],
        br: radii[2],
        bl: radii[3],
        shapes,
    }
    .clamp_overlap(w_box, h_box);
    let inner = inset_rect(outer, bw, bw, bw, bw);
    let (ic, inner_clamped) = if inner.width() > 0.0 && inner.height() > 0.0 {
        oc.inset_clamped(bw, bw, bw, bw, inner.width(), inner.height())
    } else {
        (CornerRadii::ZERO, false)
    };
    let needs_outer_clip = inner_clamped && !oc.is_zero();
    let dash_pat = [bw * 3.0, bw * 2.0];
    let dash_period = bw * 5.0;
    if oc.shapes.has_concave() || needs_outer_clip {
        let half = 0.5 * bw;
        let mid = inset_rect(outer, half, half, half, half);
        let mc = oc
            .inset(half, half, half, half)
            .clamp_overlap(mid.width(), mid.height());
        border_dash_universal::build_universal_dashed_ring_path(
            outer,
            oc,
            mid,
            mc,
            inner,
            ic,
            bw,
            dash_pat,
            dash_period,
            PaintScale::IDENTITY,
            vis,
        )
        .expect("universal dashed path within budget")
    } else {
        border_dash_convex::build_convex_dashed_ring_path(
            outer,
            oc,
            inner,
            ic,
            bw,
            dash_pat,
            dash_period,
            vis,
        )
        .expect("convex dashed path within budget")
    }
}

/// 在给定盒上以 `grid × grid` 网格检验：零负绕数、零重叠绕数（`winding ∈ {0, 1}`）、
/// 零越出外盒、零渗入内孔（严格满足 `in_ring` 包容不变量）。
#[allow(clippy::too_many_arguments)]
fn assert_winding_and_containment(
    label: &str,
    w_box: f64,
    h_box: f64,
    bw: f64,
    radii: [(f64, f64); 4],
    shapes: CornerShapes,
    path: &BezPath,
    grid: usize,
) {
    let outer = KurboRect::new(0.0, 0.0, w_box, h_box);
    let oc = CornerRadii {
        tl: radii[0],
        tr: radii[1],
        br: radii[2],
        bl: radii[3],
        shapes,
    }
    .clamp_overlap(w_box, h_box);
    let inner = inset_rect(outer, bw, bw, bw, bw);
    let ic = if inner.width() > 0.0 && inner.height() > 0.0 {
        oc.inset_clamped(bw, bw, bw, bw, inner.width(), inner.height())
            .0
    } else {
        CornerRadii::ZERO
    };
    let outer_path = build_rounded_rect_path(outer, oc);
    let inner_path =
        (inner.width() > 0.0 && inner.height() > 0.0).then(|| build_rounded_rect_path(inner, ic));

    let mut ink_hits = 0usize;
    for gy in 0..grid {
        let y = (gy as f64 + 0.5) * h_box / (grid as f64);
        for gx in 0..grid {
            let x = (gx as f64 + 0.5) * w_box / (grid as f64);
            let pt = KurboPoint::new(x, y);
            let wn = path.winding(pt);
            assert!(
                wn == 0 || wn == 1,
                "{label}: invalid winding {wn} at ({x:.2}, {y:.2}) (must be 0 or 1)"
            );
            if wn == 1 {
                ink_hits += 1;
                // 留出 0.5px 扁平化弦高边界带，严格杜绝多像素外溢与跨孔渗色。
                let in_out = [
                    KurboPoint::new(x, y),
                    KurboPoint::new(x - 0.5, y),
                    KurboPoint::new(x + 0.5, y),
                    KurboPoint::new(x, y - 0.5),
                    KurboPoint::new(x, y + 0.5),
                ]
                .into_iter()
                .any(|q| outer_path.winding(q) != 0);
                assert!(
                    in_out,
                    "{label}: painted ink outside outer boundary at ({x:.2}, {y:.2})"
                );
                if let Some(ip) = &inner_path {
                    // 仅对深入内孔 > 0.6px 的点断言严禁落墨。
                    let deep_in_hole = [
                        KurboPoint::new(x, y),
                        KurboPoint::new(x - 0.6, y),
                        KurboPoint::new(x + 0.6, y),
                        KurboPoint::new(x, y - 0.6),
                        KurboPoint::new(x, y + 0.6),
                    ]
                    .into_iter()
                    .all(|q| ip.winding(q) != 0);
                    assert!(
                        !deep_in_hole,
                        "{label}: painted ink strictly inside inner hole at ({x:.2}, {y:.2})"
                    );
                }
            }
        }
    }
    assert!(
        ink_hits > 0,
        "{label}: expected non-empty dash ink inside border ring"
    );
}

#[test]
fn tier1a_and_tier1b_emit_single_fill_with_zero_ring_clip() {
    type SinkCase = (&'static str, f64, f64, f32, [(f64, f64); 4], CornerShapes);
    let cases: [SinkCase; 8] = [
        (
            "t1a_squircle",
            200.0,
            200.0,
            20.0,
            [(60.0, 60.0); 4],
            CornerShapes::all(CornerShapeVal::SQUIRCLE),
        ),
        (
            "t1a_bevel_ellip",
            220.0,
            160.0,
            16.0,
            [(70.0, 40.0), (0.0, 0.0), (50.0, 30.0), (20.0, 20.0)],
            CornerShapes::all(CornerShapeVal::BEVEL),
        ),
        (
            "t1a_se10",
            405.0,
            405.0,
            20.0,
            [(200.0, 200.0); 4],
            CornerShapes::all(CornerShapeVal::from_f64(10.0)),
        ),
        (
            "t1a_regime2_hslit",
            210.0,
            40.0,
            20.0,
            [(30.0, 30.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
            CornerShapes::all(CornerShapeVal::SQUIRCLE),
        ),
        (
            "t1a_regime4_point",
            36.0,
            36.0,
            20.0,
            [(18.0, 18.0); 4],
            CornerShapes::all(CornerShapeVal::SQUIRCLE),
        ),
        (
            "t1b_notch_squircle",
            400.0,
            400.0,
            20.0,
            [(344.0, 344.0), (0.0, 0.0), (331.0, 278.0), (0.0, 0.0)],
            CornerShapes {
                top_left: CornerShapeVal::SQUIRCLE,
                top_right: CornerShapeVal::ROUND,
                bottom_right: CornerShapeVal::NOTCH,
                bottom_left: CornerShapeVal::ROUND,
            },
        ),
        (
            "t1b_pierced_bevel",
            220.0,
            220.0,
            40.0,
            [(160.0, 160.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
            CornerShapes::all(CornerShapeVal::BEVEL),
        ),
        (
            "t1b_split_two_islands",
            200.0,
            200.0,
            45.0,
            [(120.0, 120.0), (0.0, 0.0), (120.0, 120.0), (0.0, 0.0)],
            CornerShapes::all(CornerShapeVal::NOTCH),
        ),
    ];

    for (name, wb, hb, bw, radii, shapes) in cases {
        let mut sink = RecordingPaintSink::new(512, 512);
        let outer = KurboRect::new(0.0, 0.0, wb, hb);
        let oc = CornerRadii {
            tl: radii[0],
            tr: radii[1],
            br: radii[2],
            bl: radii[3],
            shapes,
        }
        .clamp_overlap(wb, hb);
        paint_styled_ring(
            &mut sink,
            outer,
            [bw; 4],
            bw,
            oc,
            BorderStyleVal::Dashed,
            [0, 0, 0, 128],
            None,
            None,
            PaintScale::IDENTITY,
            Affine::IDENTITY,
        );
        assert_eq!(
            sink.fill_paths, 1,
            "{name}: must emit exactly 1 Fill::NonZero draw call"
        );
        assert_eq!(sink.stroke_paths, 0, "{name}: must emit 0 stroke calls");
        assert_eq!(
            sink.max_clip_depth, 0,
            "{name}: must use ZERO ring_clip (eliminates double-AA and pad bleed)"
        );
        assert_eq!(
            sink.max_layer_depth, 0,
            "{name}: must use 0 offscreen isolation layers"
        );
    }
}

#[test]
fn tier1a_all_four_regimes_sharp_miter_and_huge_33m_boxes() {
    // 1. Sharp 104×104 w=4: exact Cap::Butt parity with Tier-0 (`sharp-dash`: (100.5, 2.5) IN, (100.5, 1.5) OUT).
    let p_sharp = build_dashed_path(
        104.0,
        104.0,
        4.0,
        [(0.0, 0.0); 4],
        CornerShapes::ROUND,
        None,
    );
    assert_eq!(p_sharp.winding((100.5, 2.5).into()), 1);
    assert_eq!(p_sharp.winding((100.5, 1.5).into()), 0);
    assert_winding_and_containment(
        "sharp_104",
        104.0,
        104.0,
        4.0,
        [(0.0, 0.0); 4],
        CornerShapes::ROUND,
        &p_sharp,
        28,
    );

    // 2. Miter-32 (32×32 w=2.9 sharp): outer miter (31.5, 0.5) IN, inner-adjacent gaps (29.5, 0.5) & (0.5, 2.5) OUT.
    let p_miter = build_dashed_path(32.0, 32.0, 2.9, [(0.0, 0.0); 4], CornerShapes::ROUND, None);
    assert_eq!(p_miter.winding((31.5, 0.5).into()), 1);
    assert_eq!(p_miter.winding((29.5, 0.5).into()), 0);
    assert_eq!(p_miter.winding((0.5, 2.5).into()), 0);

    // 3. Elliptical micro-corner R=(40, 12) w=20 squircle: full transition band coverage, zero gap.
    let p_micro = build_dashed_path(
        200.0,
        200.0,
        20.0,
        [(40.0, 12.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes::all(CornerShapeVal::SQUIRCLE),
        None,
    );
    assert_winding_and_containment(
        "micro_40_12",
        200.0,
        200.0,
        20.0,
        [(40.0, 12.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes::all(CornerShapeVal::SQUIRCLE),
        &p_micro,
        32,
    );

    // 4. Regime 2 (H=40 == 2w), Regime 3 (W=40 == 2w), Regime 4 (36×36 < 2w).
    for (name, wb, hb, radii) in [
        (
            "regime2_hslit",
            210.0,
            40.0,
            [(30.0, 30.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        ),
        (
            "regime3_vslit",
            40.0,
            210.0,
            [(30.0, 30.0), (0.0, 0.0), (20.0, 40.0), (0.0, 0.0)],
        ),
        ("regime4_point", 36.0, 36.0, [(18.0, 18.0); 4]),
    ] {
        let p = build_dashed_path(
            wb,
            hb,
            20.0,
            radii,
            CornerShapes::all(CornerShapeVal::SQUIRCLE),
            None,
        );
        assert_winding_and_containment(
            name,
            wb,
            hb,
            20.0,
            radii,
            CornerShapes::all(CornerShapeVal::SQUIRCLE),
            &p,
            24,
        );
    }

    // 5. High-K superellipse(10) 405×405 w=20 r=200: active ink solid, top-arm gaps pure 0 (zero cross-arm bleed).
    let p_se10 = build_dashed_path(
        405.0,
        405.0,
        20.0,
        [(200.0, 200.0); 4],
        CornerShapes::all(CornerShapeVal::from_f64(10.0)),
        None,
    );
    assert_eq!(p_se10.winding((230.5, 10.5).into()), 1);
    assert_eq!(p_se10.winding((280.5, 17.5).into()), 0);
    assert_eq!(p_se10.winding((370.5, 17.5).into()), 0);

    // 6. Huge 33,554,432 px circular & elliptical squircle corners clipped to 800×600 viewport:
    //    O(1) bounded path (< 4,000 elements) AND non-empty ink right inside the visible corner arc!
    let p_huge_circ = build_dashed_path(
        33_554_432.0,
        33_554_432.0,
        20.0,
        [
            (16_777_216.0, 16_777_216.0),
            (0.0, 0.0),
            (0.0, 0.0),
            (0.0, 0.0),
        ],
        CornerShapes::all(CornerShapeVal::SQUIRCLE),
        Some(KurboRect::new(
            2_669_000.0,
            2_669_000.0,
            2_669_800.0,
            2_669_600.0,
        )),
    );
    assert!(
        !p_huge_circ.elements().is_empty() && p_huge_circ.elements().len() < 4_000,
        "huge circular squircle must stay bounded and non-empty, got {} elements",
        p_huge_circ.elements().len()
    );

    let p_huge_ellip = build_dashed_path(
        33_554_432.0,
        300.0,
        20.0,
        [(16_777_216.0, 150.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes::all(CornerShapeVal::SQUIRCLE),
        Some(KurboRect::new(100_000.0, 0.0, 100_800.0, 300.0)),
    );
    assert!(
        !p_huge_ellip.elements().is_empty() && p_huge_ellip.elements().len() < 4_000,
        "huge elliptical squircle must stay bounded and non-empty, got {} elements",
        p_huge_ellip.elements().len()
    );
}

#[test]
fn tier1b_all_historical_killer_reproducers_zero_bleed_and_zero_holes() {
    let r = CornerShapeVal::ROUND;
    let sq = CornerShapeVal::SQUIRCLE;
    let nt = CornerShapeVal::NOTCH;
    let sc = CornerShapeVal::SCOOP;
    let bv = CornerShapeVal::BEVEL;
    let se = CornerShapeVal::from_f64;

    // 1. 10_notch400a: 400×400 w=20 TL=(344,344) squircle, BR=(331,278) notch (0.1 px inner hole!).
    //    (49.5, 102.5) lies in BR notch's OFF gap strictly inside ring_clip: geodesic Φ must keep winding == 0!
    let p_notch400 = build_dashed_path(
        400.0,
        400.0,
        20.0,
        [(344.0, 344.0), (0.0, 0.0), (331.0, 278.0), (0.0, 0.0)],
        CornerShapes {
            top_left: sq,
            top_right: r,
            bottom_right: nt,
            bottom_left: r,
        },
        None,
    );
    assert_eq!(
        p_notch400.winding((49.5, 102.5).into()),
        0,
        "notch400a BR gap (49.5, 102.5) must NOT bleed across 0.1px inner hole"
    );
    assert_winding_and_containment(
        "10_notch400a",
        400.0,
        400.0,
        20.0,
        [(344.0, 344.0), (0.0, 0.0), (331.0, 278.0), (0.0, 0.0)],
        CornerShapes {
            top_left: sq,
            top_right: r,
            bottom_right: nt,
            bottom_left: r,
        },
        &p_notch400,
        32,
    );

    // 2. All major mixed/concave/pierced historical killers.
    type KillerCase = (&'static str, f64, f64, f64, [(f64, f64); 4], CornerShapes);
    let killers: [KillerCase; 11] = [
        (
            "1_r13_neon_a",
            500.0,
            400.0,
            100.0,
            [(0.0, 0.0), (29.5, 240.0), (325.0, 140.0), (0.0, 0.0)],
            CornerShapes {
                top_left: r,
                top_right: se(-4.0),
                bottom_right: se(3.0),
                bottom_left: r,
            },
        ),
        (
            "2_r13_neon_b_1a_pierced",
            443.0,
            500.0,
            124.0,
            [(0.0, 0.0), (260.0, 240.0), (140.0, 220.0), (180.0, 220.0)],
            CornerShapes {
                top_left: r,
                top_right: sq,
                bottom_right: se(-5.0),
                bottom_left: nt,
            },
        ),
        (
            "3_r13_neon_b_1b",
            360.0,
            300.0,
            88.0,
            [(200.0, 180.0), (120.0, 140.0), (80.0, 80.0), (0.0, 0.0)],
            CornerShapes {
                top_left: se(4.0),
                top_right: se(-2.0),
                bottom_right: r,
                bottom_left: r,
            },
        ),
        (
            "4_r12_neon_b_mid_exits",
            400.0,
            456.0,
            112.0,
            [(0.0, 0.0), (240.0, 220.0), (240.0, 220.0), (0.0, 0.0)],
            CornerShapes {
                top_left: r,
                top_right: nt,
                bottom_right: sq,
                bottom_left: r,
            },
        ),
        (
            "5_r12_neon_a",
            322.0,
            439.0,
            45.0,
            [(0.0, 0.0), (266.0, 179.0), (15.0, 260.0), (0.0, 0.0)],
            CornerShapes {
                top_left: r,
                top_right: se(1.2),
                bottom_right: se(-2.0),
                bottom_left: r,
            },
        ),
        (
            "8_r11_neon_b",
            240.0,
            300.0,
            100.0,
            [(110.0, 200.0), (130.0, 40.0), (0.0, 0.0), (0.0, 0.0)],
            CornerShapes {
                top_left: sq,
                top_right: sc,
                bottom_right: r,
                bottom_left: r,
            },
        ),
        (
            "9c_split2_islands",
            200.0,
            200.0,
            45.0,
            [(120.0, 120.0), (0.0, 0.0), (120.0, 120.0), (0.0, 0.0)],
            CornerShapes::all(nt),
        ),
        (
            "9d_bevel_pierced",
            220.0,
            220.0,
            40.0,
            [(160.0, 160.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
            CornerShapes::all(bv),
        ),
        (
            "r15_notch_cross_hole_1x",
            1092.0,
            542.0,
            80.0,
            [(600.0, 400.0), (0.0, 0.0), (0.0, 0.0), (140.0, 140.0)],
            CornerShapes {
                top_left: nt,
                top_right: r,
                bottom_right: r,
                bottom_left: sq,
            },
        ),
        (
            "r16_notch_phase_shift_1192",
            1192.0,
            542.0,
            80.0,
            [(600.0, 400.0), (0.0, 0.0), (0.0, 0.0), (140.0, 140.0)],
            CornerShapes {
                top_left: nt,
                top_right: r,
                bottom_right: r,
                bottom_left: sq,
            },
        ),
        (
            "p_q_cross_m_pierced",
            1000.0,
            50.0,
            20.0,
            [(1000.0, 35.0), (0.0, 0.0), (0.0, 0.0), (1000.0, 15.0)],
            CornerShapes {
                top_left: se(1.05),
                top_right: r,
                bottom_right: r,
                bottom_left: nt,
            },
        ),
    ];

    for (name, wb, hb, bw, radii, shapes) in killers {
        let p = build_dashed_path(wb, hb, bw, radii, shapes, None);
        assert_winding_and_containment(name, wb, hb, bw, radii, shapes, &p, 28);
    }

    // 3. 2000:1 ultra-thin mixed ring (`4000×4000 w=2 r=100 TL sq BR notch`, Stage 2 straight-strip cutout!).
    let p_thin = build_dashed_path(
        4000.0,
        4000.0,
        2.0,
        [(100.0, 100.0), (0.0, 0.0), (100.0, 100.0), (0.0, 0.0)],
        CornerShapes {
            top_left: sq,
            top_right: r,
            bottom_right: nt,
            bottom_left: r,
        },
        None,
    );
    assert!(
        !p_thin.elements().is_empty(),
        "2000:1 ultra-thin mixed ring must produce exact fast-cutout + corner dashes"
    );
    // Top straight strip dash midpoint (e.g. x=2001..2006) AND right around the Stage-2 cutout wall
    // (x ∈ [100..120]): must preserve exact ON/OFF gaps with zero ON bleed into the cutout-wall OFF stub!
    let mut saw_one = false;
    let mut saw_zero = false;
    for dx in 0..20 {
        let wn = p_thin.winding((2000.5 + dx as f64, 1.0).into());
        assert!(wn == 0 || wn == 1);
        saw_one |= wn == 1;
        saw_zero |= wn == 0;
    }
    assert!(
        saw_one && saw_zero,
        "2000:1 thin ring straight edge must alternate ON/OFF"
    );
    // Top edge starts at x = 100 (`s = 0`, `period = 10`, `OFF` on `[6, 10] mod 10`), so `x = 107.5` (`s = 7.5`)
    // and `x = 117.5` (`s = 17.5`, straddling the Stage-2 cutout wall) MUST both remain OFF (`winding == 0`)!
    assert_eq!(
        p_thin.winding((107.5, 1.0).into()),
        0,
        "2000:1 thin ring top OFF gap near corner must stay 0"
    );
    assert_eq!(
        p_thin.winding((117.5, 1.0).into()),
        0,
        "2000:1 thin ring OFF stub right next to Stage-2 cutout wall must stay 0 (zero ON bleed)"
    );

    // 4. Scrolled 33,554,432×300 mixed scoop + squircle ring with local viewport clip.
    let p_33m_mixed = build_dashed_path(
        33_554_432.0,
        300.0,
        60.0,
        [
            (16_777_216.0, 200.0),
            (0.0, 0.0),
            (100.0, 100.0),
            (0.0, 0.0),
        ],
        CornerShapes {
            top_left: sc,
            top_right: r,
            bottom_right: sq,
            bottom_left: r,
        },
        Some(KurboRect::new(2_669_000.0, 0.0, 2_669_800.0, 300.0)),
    );
    assert!(
        !p_33m_mixed.elements().is_empty() && p_33m_mixed.elements().len() < 8_000,
        "scrolled 33.5M mixed ring must stay fast and bounded, got {} elements",
        p_33m_mixed.elements().len()
    );
}

#[test]
fn seeded_property_audit_convex_and_mixed_dashed_rings() {
    // 确定性 SplitMix64 伪随机发生器，覆盖 80 组全凸（Tier-1A）+ 40 组混合/凹角/越界（Tier-1B）。
    struct Rng(u64);
    impl Rng {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn next_f(&mut self, lo: f64, hi: f64) -> f64 {
            let u = ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
            lo + (hi - lo) * u
        }
    }
    let mut rng = Rng(0x2026_04A2_9310_u64);

    let convex_shapes = [
        CornerShapeVal::SQUARE,
        CornerShapeVal::BEVEL,
        CornerShapeVal::from_f64(0.5),
        CornerShapeVal::ROUND,
        CornerShapeVal::from_f64(1.3),
        CornerShapeVal::SQUIRCLE,
        CornerShapeVal::from_f64(3.0),
        CornerShapeVal::from_f64(6.0),
    ];
    let all_shapes = [
        CornerShapeVal::NOTCH,
        CornerShapeVal::from_f64(-4.0),
        CornerShapeVal::SCOOP,
        CornerShapeVal::BEVEL,
        CornerShapeVal::ROUND,
        CornerShapeVal::SQUIRCLE,
        CornerShapeVal::from_f64(3.0),
        CornerShapeVal::SQUARE,
    ];

    for seed in 0..80usize {
        let wb = rng.next_f(40.0, 320.0);
        let hb = rng.next_f(40.0, 320.0);
        let bw = rng.next_f(6.0, 0.45 * wb.min(hb));
        let radii = std::array::from_fn(|_| {
            if rng.next_u64().is_multiple_of(4) {
                (0.0, 0.0)
            } else {
                (rng.next_f(0.0, wb * 0.9), rng.next_f(0.0, hb * 0.9))
            }
        });
        let shapes = CornerShapes {
            top_left: convex_shapes[(rng.next_u64() as usize) % convex_shapes.len()],
            top_right: convex_shapes[(rng.next_u64() as usize) % convex_shapes.len()],
            bottom_right: convex_shapes[(rng.next_u64() as usize) % convex_shapes.len()],
            bottom_left: convex_shapes[(rng.next_u64() as usize) % convex_shapes.len()],
        };
        let p = build_dashed_path(wb, hb, bw, radii, shapes, None);
        assert_winding_and_containment(
            &format!("prop_convex_{seed}"),
            wb,
            hb,
            bw,
            radii,
            shapes,
            &p,
            16,
        );
    }

    for seed in 0..40usize {
        let wb = rng.next_f(80.0, 300.0);
        let hb = rng.next_f(80.0, 300.0);
        let bw = rng.next_f(12.0, 0.42 * wb.min(hb));
        let radii =
            std::array::from_fn(|_| (rng.next_f(10.0, wb * 0.85), rng.next_f(10.0, hb * 0.85)));
        let mut s = [
            all_shapes[(rng.next_u64() as usize) % all_shapes.len()],
            all_shapes[(rng.next_u64() as usize) % all_shapes.len()],
            all_shapes[(rng.next_u64() as usize) % all_shapes.len()],
            all_shapes[(rng.next_u64() as usize) % all_shapes.len()],
        ];
        // 确保每组至少含 1 个凹角进入 Tier-1B。
        s[seed % 4] = [
            CornerShapeVal::NOTCH,
            CornerShapeVal::SCOOP,
            CornerShapeVal::from_f64(-3.0),
        ][seed % 3];
        let shapes = CornerShapes {
            top_left: s[0],
            top_right: s[1],
            bottom_right: s[2],
            bottom_left: s[3],
        };
        let p = build_dashed_path(wb, hb, bw, radii, shapes, None);
        assert_winding_and_containment(
            &format!("prop_mixed_{seed}"),
            wb,
            hb,
            bw,
            radii,
            shapes,
            &p,
            16,
        );
    }
}
