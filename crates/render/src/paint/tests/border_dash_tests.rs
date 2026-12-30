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
    // 确认超大圆角视口内确实在环带实墨处落墨且在远离曲线的孔内深处严格为 0。
    let huge_circ_has_ink = (0..40).any(|i| {
        let x = 2_669_020.0 + (i as f64) * 18.0;
        let y = 2_669_580.0 - (i as f64) * 14.0;
        p_huge_circ.winding((x, y).into()) == 1
    });
    assert!(
        huge_circ_has_ink,
        "huge circular squircle viewport must contain active winding==1 ink"
    );
    assert_eq!(
        p_huge_circ.winding((2_669_750.0, 2_669_550.0).into()),
        0,
        "deep interior hole in huge circular squircle viewport must stay 0"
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
    let huge_ellip_has_ink = (0..40).any(|i| {
        let x = 100_010.0 + (i as f64) * 18.0;
        p_huge_ellip.winding((x, 290.0).into()) == 1
    });
    assert!(
        huge_ellip_has_ink,
        "huge elliptical squircle bottom border in viewport must contain active winding==1 ink"
    );
    assert_eq!(
        p_huge_ellip.winding((100_400.0, 200.0).into()),
        0,
        "inner hole of huge elliptical squircle viewport must stay 0"
    );
}

#[test]
fn tier1a_diagonal_leaf_micro_corner_rotation_and_seam_fusion_regressions() {
    let r = CornerShapeVal::ROUND;
    let bv = CornerShapeVal::BEVEL;
    let sq = CornerShapeVal::SQUIRCLE;

    // 1. 对角叶形重叠角框（`TL = BR = (80, 80)`，`round` 与 `bevel`）：BR 不得被 TL 劫持删除。
    let p_leaf_round = build_dashed_path(
        100.0,
        100.0,
        10.0,
        [(80.0, 80.0), (0.0, 0.0), (80.0, 80.0), (0.0, 0.0)],
        CornerShapes::all(r),
        None,
    );
    assert_winding_and_containment(
        "diag_leaf_round",
        100.0,
        100.0,
        10.0,
        [(80.0, 80.0), (0.0, 0.0), (80.0, 80.0), (0.0, 0.0)],
        CornerShapes::all(r),
        &p_leaf_round,
        24,
    );

    let p_leaf_bevel = build_dashed_path(
        100.0,
        100.0,
        10.0,
        [(80.0, 80.0), (0.0, 0.0), (80.0, 80.0), (0.0, 0.0)],
        CornerShapes::all(bv),
        None,
    );
    assert_eq!(
        p_leaf_bevel.winding((56.5, 56.5).into()),
        1,
        "diagonal-leaf bevel BR midpoint must stay ON (must not be hijacked by TL)"
    );
    assert_winding_and_containment(
        "diag_leaf_bevel_100",
        100.0,
        100.0,
        10.0,
        [(80.0, 80.0), (0.0, 0.0), (80.0, 80.0), (0.0, 0.0)],
        CornerShapes::all(bv),
        &p_leaf_bevel,
        24,
    );

    let p_leaf_bevel_gap = build_dashed_path(
        130.0,
        130.0,
        10.0,
        [(100.0, 100.0), (0.0, 0.0), (100.0, 100.0), (0.0, 0.0)],
        CornerShapes::all(bv),
        None,
    );
    assert_eq!(
        p_leaf_bevel_gap.winding((86.5, 65.5).into()),
        0,
        "diagonal-leaf bevel BR OFF gap must stay 0 (no gap fusion from dropped middle arc)"
    );
    assert_winding_and_containment(
        "diag_leaf_bevel_130_gap",
        130.0,
        130.0,
        10.0,
        [(100.0, 100.0), (0.0, 0.0), (100.0, 100.0), (0.0, 0.0)],
        CornerShapes::all(bv),
        &p_leaf_bevel_gap,
        24,
    );

    // 2. 椭圆 TL 微角越过 `in_x1 - irx[1]` 进入 `LoopCorner(1)` / `HSegPart(1)`：
    //    环首旋回 `s = 0` 后严禁内孔反向 `-1` 填满或左侧活跃边框缺口。
    let p_tl_cross_loop = build_dashed_path(
        100.0,
        120.0,
        20.0,
        [(85.0, 10.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes::all(r),
        None,
    );
    assert_eq!(
        p_tl_cross_loop.winding((50.0, 60.0).into()),
        0,
        "elliptical TL extending into TR must not invert inner hole winding to -1"
    );
    assert_winding_and_containment(
        "tl_cross_loop_100x120",
        100.0,
        120.0,
        20.0,
        [(85.0, 10.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes::all(r),
        &p_tl_cross_loop,
        24,
    );

    let p_tl_cross_sq = build_dashed_path(
        100.0,
        100.0,
        20.0,
        [(60.0, 10.0), (40.0, 40.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes {
            top_left: sq,
            top_right: bv,
            bottom_right: r,
            bottom_left: r,
        },
        None,
    );
    assert_eq!(
        p_tl_cross_sq.winding((15.0, 50.0).into()),
        1,
        "active left border must not be chopped when TL extends past TR bevel anchor"
    );
    assert_eq!(p_tl_cross_sq.winding((50.0, 50.0).into()), 0);

    let p_tl_cross_hseg = build_dashed_path(
        120.0,
        40.0,
        20.0,
        [(110.0, 10.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes::all(r),
        None,
    );
    // 正确旋回 `s = 0`（顶边 `x = 20`）后：顶边 `[0, 80]`、右扇 `[80, 111.42]`、底边 `[111.42, 191.42]`、
    // 左扇 `[191.42, 222.83]`。实线 `k=1` `[100, 160]` 覆盖底边 `(60, 25)`，`(28, 25)` 落于间隙 `[160, 200]`。
    assert_eq!(
        p_tl_cross_hseg.winding((50.0, 10.0).into()),
        1,
        "HSeg elliptical TL extending past x_max must keep top dash k=0 active"
    );
    assert_eq!(
        p_tl_cross_hseg.winding((60.0, 25.0).into()),
        1,
        "HSeg elliptical TL extending past x_max must preserve active bottom border dash k=1"
    );
    assert_eq!(
        p_tl_cross_hseg.winding((28.0, 25.0).into()),
        0,
        "HSeg bottom border gap [160, 200] must remain 0 after zero-phase rotation"
    );
    assert_winding_and_containment(
        "tl_cross_hseg_120x40",
        120.0,
        40.0,
        20.0,
        [(110.0, 10.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes::all(r),
        &p_tl_cross_hseg,
        20,
    );

    // 3. `total_len` 紧贴 `dash_on` 上界（`last_k == 0`）：归入整圈实心环，`winding` 恒为 1（杜绝双描边 `winding == 2`）。
    let p_tiny_seam = build_dashed_path(
        30.000_000_1,
        40.0,
        20.0,
        [(0.0, 0.0); 4],
        CornerShapes::all(r),
        None,
    );
    assert_winding_and_containment(
        "tiny_seam_last_k_zero",
        30.000_000_1,
        40.0,
        20.0,
        [(0.0, 0.0); 4],
        CornerShapes::all(r),
        &p_tiny_seam,
        16,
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
    let mixed_33m_has_ink = (0..40).any(|i| {
        let x = 2_669_010.0 + (i as f64) * 18.0;
        p_33m_mixed.winding((x, 270.0).into()) == 1
    });
    assert!(
        mixed_33m_has_ink,
        "scrolled 33.5M mixed ring bottom border in viewport must contain active winding==1 ink"
    );
    assert_eq!(
        p_33m_mixed.winding((2_669_400.0, 150.0).into()),
        0,
        "scrolled 33.5M mixed ring inner hole must stay 0"
    );
}

#[test]
fn tier1b_bsw_zero_slits_chord_lune_and_budget_regressions() {
    let r = CornerShapeVal::ROUND;
    let nt = CornerShapeVal::NOTCH;
    let sc = CornerShapeVal::SCOOP;
    let bv = CornerShapeVal::BEVEL;

    // 统计路径各闭合子轮廓的面积（用于校验 1-不规则 BSW 闭环零退化内部细缝）。
    let subpath_areas = |path: &BezPath| -> Vec<f64> {
        let mut areas = Vec::new();
        let mut cur: Vec<KurboPoint> = Vec::new();
        let flush = |pts: &mut Vec<KurboPoint>, dst: &mut Vec<f64>| {
            if pts.len() >= 3 {
                let mut a2 = 0.0_f64;
                for i in 0..pts.len() {
                    let p = pts[i];
                    let q = pts[(i + 1) % pts.len()];
                    a2 += p.x * q.y - q.x * p.y;
                }
                dst.push(0.5 * a2.abs());
            }
            pts.clear();
        };
        for el in path.elements() {
            match *el {
                PathEl::MoveTo(p) => {
                    flush(&mut cur, &mut areas);
                    cur.push(p);
                }
                PathEl::LineTo(p) => cur.push(p),
                PathEl::ClosePath => flush(&mut cur, &mut areas),
                _ => {}
            }
        }
        flush(&mut cur, &mut areas);
        areas
    };

    // 1. 1-不规则 BSW 父边祖先闭包：`180×220 w=40 TL=(160,160) bevel` 严禁产出退化内部细缝轮廓（须恰好 3 个简洁轮廓）。
    let p_bsw_bevel = build_dashed_path(
        180.0,
        220.0,
        40.0,
        [(160.0, 160.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes {
            top_left: bv,
            top_right: r,
            bottom_right: r,
            bottom_left: r,
        },
        None,
    );
    let areas_bevel = subpath_areas(&p_bsw_bevel);
    assert_eq!(
        areas_bevel.len(),
        3,
        "1-irregular BSW closure on 180x220 pierced bevel must produce 3 clean dash contours without T-junction slits, got {areas_bevel:?}"
    );
    assert!(
        areas_bevel.iter().all(|&a| a > 100.0),
        "no degenerate slit loops allowed in pierced bevel contours: {areas_bevel:?}"
    );

    // 2. 四角对称 scoop：`200×200 w=30 r=80 scoop` 全部子轮廓均须无退化零面积细缝。
    let p_bsw_scoop = build_dashed_path(
        200.0,
        200.0,
        30.0,
        [(80.0, 80.0); 4],
        CornerShapes::all(sc),
        None,
    );
    let areas_scoop = subpath_areas(&p_bsw_scoop);
    assert!(!areas_scoop.is_empty());
    assert!(
        areas_scoop.iter().all(|&a| a > 10.0),
        "200x200 scoop must have zero degenerate T-junction slit loops, got {areas_scoop:?}"
    );

    // 3. 大盒离视口圆弧弦弓形绕行：`10_000×10_000 w=20 TL=(8040,8040) round + BR=(6000,6000) notch`
    //    视口 `[3600..4400]²` 落于 TL 圆弧直弦 `x + y = 8040` 内侧：BR notch 拐角 `(3990, 3990)`（`s = 11_930`,
    //    `mod 100 = 30 ∈ [0, 60]`）须完整保留且内孔旧弦带 `(3700, 4350)` / `(4350, 3700)` 严格为 0。
    let p_lune_1 = build_dashed_path(
        10_000.0,
        10_000.0,
        20.0,
        [
            (8_040.0, 8_040.0),
            (0.0, 0.0),
            (6_000.0, 6_000.0),
            (0.0, 0.0),
        ],
        CornerShapes {
            top_left: r,
            top_right: r,
            bottom_right: nt,
            bottom_left: r,
        },
        Some(KurboRect::new(3_600.0, 3_600.0, 4_400.0, 4_400.0)),
    );
    assert_eq!(
        p_lune_1.winding((3_990.0, 3_990.0).into()),
        1,
        "BR notch elbow inside chord-lune viewport must keep active winding==1"
    );
    assert_eq!(
        p_lune_1.winding((3_700.0, 4_350.0).into()),
        0,
        "inner hole must not receive phantom TL chord stripe"
    );
    assert_eq!(
        p_lune_1.winding((4_350.0, 3_700.0).into()),
        0,
        "inner hole opposite side must not receive phantom TL chord stripe"
    );

    // 4. `5000×1000 w=20 TL=(100,100) notch + BR=(4800,950) round` 视口 `[2000..2800, 0..600]`：
    //    BR 外圆弧弦穿过视口但曲线本身在 `y > 838`，内孔 `(2400, 558)` 须严格为 0。
    let p_lune_2 = build_dashed_path(
        5_000.0,
        1_000.0,
        20.0,
        [(100.0, 100.0), (0.0, 0.0), (4_800.0, 950.0), (0.0, 0.0)],
        CornerShapes {
            top_left: nt,
            top_right: r,
            bottom_right: r,
            bottom_left: r,
        },
        Some(KurboRect::new(2_000.0, 0.0, 2_800.0, 600.0)),
    );
    assert_eq!(
        p_lune_2.winding((2_400.0, 558.0).into()),
        0,
        "off-viewport BR arc chord must not create phantom stripe inside inner hole"
    );
    let lune_2_top_has_ink = (0..30).any(|i| {
        let x = 2_010.0 + (i as f64) * 25.0;
        p_lune_2.winding((x, 10.0).into()) == 1
    });
    assert!(
        lune_2_top_has_ink,
        "lune_2 top border inside viewport must contain active winding==1 ink"
    );

    // 5. Tier-1B `MAX_BORDER_DASHES` 预算与离屏早退：
    //    即使 `W = H = 4096 <= 4096` 且 `visible_local_clip = Some(...)`，全盒可见超预算时必须返回 `None` 退化占空比，
    //    落在真实顶边上的局部小视口受控有界且产出活跃实线+间隙，离屏直接返回空路径。
    let outer_4k = KurboRect::new(0.0, 0.0, 4096.0, 4096.0);
    let oc_4k = CornerRadii {
        tl: (100.0, 100.0),
        tr: (100.0, 100.0),
        br: (100.0, 100.0),
        bl: (100.0, 100.0),
        shapes: CornerShapes::all(nt),
    }
    .clamp_overlap(4096.0, 4096.0);
    let bw_tiny = 0.01_f64;
    let half_tiny = 0.5 * bw_tiny;
    let mid_4k = inset_rect(outer_4k, half_tiny, half_tiny, half_tiny, half_tiny);
    let mc_4k = oc_4k
        .inset(half_tiny, half_tiny, half_tiny, half_tiny)
        .clamp_overlap(mid_4k.width(), mid_4k.height());
    let inner_4k = inset_rect(outer_4k, bw_tiny, bw_tiny, bw_tiny, bw_tiny);
    let (ic_4k, _) = oc_4k.inset_clamped(
        bw_tiny,
        bw_tiny,
        bw_tiny,
        bw_tiny,
        inner_4k.width(),
        inner_4k.height(),
    );
    let full_vis_over_budget = border_dash_universal::build_universal_dashed_ring_path(
        outer_4k,
        oc_4k,
        mid_4k,
        mc_4k,
        inner_4k,
        ic_4k,
        bw_tiny,
        [3.0 * bw_tiny, 2.0 * bw_tiny],
        5.0 * bw_tiny,
        PaintScale::uniform(100.0),
        Some(outer_4k),
    );
    assert!(
        full_vis_over_budget.is_none(),
        "4096x4096 w=0.01 notch with full visible clip exceeds MAX_BORDER_DASHES and must return None"
    );

    let small_vis = border_dash_universal::build_universal_dashed_ring_path(
        outer_4k,
        oc_4k,
        mid_4k,
        mc_4k,
        inner_4k,
        ic_4k,
        bw_tiny,
        [3.0 * bw_tiny, 2.0 * bw_tiny],
        5.0 * bw_tiny,
        PaintScale::uniform(100.0),
        Some(KurboRect::new(500.0, 0.0, 500.3, 1.0)),
    )
    .expect("small local viewport over real top border must succeed");
    assert!(
        !small_vis.elements().is_empty() && small_vis.elements().len() < 4_000,
        "small local viewport on 4096x4096 w=0.01 notch top border must be non-empty and bounded, got {} elements",
        small_vis.elements().len()
    );
    let small_vis_has_on =
        (0..20).any(|i| small_vis.winding((500.01 + (i as f64) * 0.01, 0.005).into()) == 1);
    let small_vis_has_off =
        (0..20).any(|i| small_vis.winding((500.01 + (i as f64) * 0.01, 0.005).into()) == 0);
    assert!(
        small_vis_has_on && small_vis_has_off,
        "small local viewport on real top border must contain both ON dashes and OFF gaps"
    );
    assert_eq!(
        small_vis.winding((500.15, 0.5).into()),
        0,
        "inner hole below tiny top border must stay 0"
    );

    let offscreen = border_dash_universal::build_universal_dashed_ring_path(
        outer_4k,
        oc_4k,
        mid_4k,
        mc_4k,
        inner_4k,
        ic_4k,
        bw_tiny,
        [3.0 * bw_tiny, 2.0 * bw_tiny],
        5.0 * bw_tiny,
        PaintScale::uniform(100.0),
        Some(KurboRect::new(5000.0, 5000.0, 5200.0, 5200.0)),
    )
    .expect("offscreen clip returns empty path");
    assert!(
        offscreen.elements().is_empty(),
        "offscreen Tier-1B ring must early-return an empty path"
    );

    // 6. Tier-1B `use_vis` 路径在 `s = 0` 接缝处保留全部 OFF 间隙（杜绝 `is_closed = true` 裁去间隙导致实填）：
    //    覆盖 `phi_end ∈ (0, 3w]`（`5000×5010` / `5000×5000`）与 `phi_end == 0`（`5020×5020`）。
    let p_seam_vis_1 = build_dashed_path(
        5_000.0,
        5_010.0,
        20.0,
        [(100.0, 100.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes {
            top_left: nt,
            top_right: r,
            bottom_right: r,
            bottom_left: r,
        },
        Some(KurboRect::new(0.0, 0.0, 800.0, 600.0)),
    );
    assert_eq!(p_seam_vis_1.winding((140.0, 10.0).into()), 1);
    assert_eq!(p_seam_vis_1.winding((190.0, 10.0).into()), 0);
    assert_eq!(p_seam_vis_1.winding((110.0, 55.0).into()), 0);

    let p_seam_vis_2 = build_dashed_path(
        5_000.0,
        5_000.0,
        20.0,
        [(100.0, 100.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes {
            top_left: nt,
            top_right: r,
            bottom_right: r,
            bottom_left: r,
        },
        Some(KurboRect::new(0.0, 0.0, 400.0, 400.0)),
    );
    assert_eq!(p_seam_vis_2.winding((140.0, 10.0).into()), 1);
    assert_eq!(p_seam_vis_2.winding((190.0, 10.0).into()), 0);
    assert_eq!(p_seam_vis_2.winding((110.0, 35.0).into()), 0);

    let p_seam_vis_3 = build_dashed_path(
        5_020.0,
        5_020.0,
        20.0,
        [(100.0, 100.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        CornerShapes {
            top_left: nt,
            top_right: r,
            bottom_right: r,
            bottom_left: r,
        },
        Some(KurboRect::new(0.0, 0.0, 400.0, 400.0)),
    );
    assert_eq!(p_seam_vis_3.winding((140.0, 10.0).into()), 1);
    assert_eq!(p_seam_vis_3.winding((110.0, 15.0).into()), 0);

    // 7. 视口严格落于 `> 4096 px` Tier-1B 盒内孔中时返回空路径而非超预算兜底，严守 `max_clip_depth == 0`。
    let mut hole_sink = RecordingPaintSink::new(800, 600);
    let hole_outer = KurboRect::new(0.0, 0.0, 5_000.0, 5_000.0);
    let hole_oc = CornerRadii {
        tl: (4_980.0, 4_980.0),
        tr: (0.0, 0.0),
        br: (0.0, 0.0),
        bl: (0.0, 0.0),
        shapes: CornerShapes {
            top_left: bv,
            top_right: r,
            bottom_right: r,
            bottom_left: r,
        },
    }
    .clamp_overlap(5_000.0, 5_000.0);
    paint_styled_ring(
        &mut hole_sink,
        hole_outer,
        [20.0; 4],
        20.0,
        hole_oc,
        BorderStyleVal::Dashed,
        [0, 0, 0, 255],
        None,
        Some(KurboRect::new(3_000.0, 3_000.0, 3_800.0, 3_600.0)),
        PaintScale::IDENTITY,
        Affine::IDENTITY,
    );
    assert_eq!(
        hole_sink.max_clip_depth, 0,
        "viewport strictly inside Tier-1B inner hole must preserve zero clip depth"
    );
    assert_eq!(
        hole_sink.fill_paths, 0,
        "viewport strictly inside Tier-1B inner hole must emit zero fill paths"
    );

    let check_ring = |tag: &str,
                      w0: f64,
                      h0: f64,
                      bw: f64,
                      rads: [(f64, f64); 4],
                      sh: CornerShapes,
                      n: usize| {
        let p = build_dashed_path(w0, h0, bw, rads, sh, None);
        assert_winding_and_containment(tag, w0, h0, bw, rads, sh, &p, n);
        p
    };
    let z = (0.0, 0.0);

    // 8. Tier-1A 尖角 TL 在 `3w < end_phase < 3.5w`（`last_k > 0` 与 `last_k == 0`）无 `winding == 2` 重叠与 8 字自交。
    let p_tl_overlap_multi = check_ring(
        "tl_sharp_overlap_112",
        112.0,
        112.0,
        20.0,
        [z; 4],
        CornerShapes::all(r),
        24,
    );
    assert_eq!(p_tl_overlap_multi.winding((15.0, 19.0).into()), 1);
    assert_eq!(p_tl_overlap_multi.winding((5.0, 5.0).into()), 0);
    assert_eq!(p_tl_overlap_multi.winding((5.0, 17.5).into()), 0);

    let p_tl_overlap_single = check_ring(
        "tl_sharp_overlap_single_40_01",
        40.01,
        40.01,
        20.0,
        [z, (20.0, 20.0), (20.0, 20.0), (20.0, 20.0)],
        CornerShapes::all(r),
        24,
    );
    assert_eq!(p_tl_overlap_single.winding((15.0, 18.5).into()), 1);
    assert_eq!(p_tl_overlap_single.winding((5.0, 5.0).into()), 0);

    // 9. `HSeg`/`VSeg` 捏点单侧切线极限角：非空相位点探针（验证 `BL`/`TL` 水平镜像与 `VSeg` 垂直镜像）。
    let p_pinch_bl = check_ring(
        "hseg_pinch_bl",
        200.0,
        40.0,
        20.0,
        [z, z, z, (180.0, 40.0)],
        CornerShapes::all(r),
        20,
    );
    let p_pinch_tl = check_ring(
        "hseg_pinch_tl",
        200.0,
        40.0,
        20.0,
        [(180.0, 40.0), z, z, z],
        CornerShapes::all(r),
        20,
    );
    assert_eq!(p_pinch_bl.winding((12.0, 5.0).into()), 1);
    assert_eq!(p_pinch_bl.winding((8.0, 10.0).into()), 1);
    assert_eq!(p_pinch_tl.winding((12.0, 35.0).into()), 1);
    assert_eq!(p_pinch_tl.winding((8.0, 30.0).into()), 1);
    let p_vpinch_tl = check_ring(
        "vseg_pinch_tl",
        40.0,
        200.0,
        20.0,
        [(40.0, 180.0), z, z, z],
        CornerShapes::all(r),
        20,
    );
    let p_vpinch_tr = check_ring(
        "vseg_pinch_tr",
        40.0,
        200.0,
        20.0,
        [z, (40.0, 180.0), z, z],
        CornerShapes::all(r),
        20,
    );
    assert_eq!(p_vpinch_tl.winding((35.0, 12.0).into()), 1);
    assert_eq!(p_vpinch_tr.winding((5.0, 12.0).into()), 1);

    // 10. `corner-shape: square` 携带非零 `border-radius` 时内缩归零，不压迫相邻圆角。
    let (sq_in_radii, sq_was_clamped) = CornerRadii {
        tl: (80.0, 80.0),
        tr: (40.0, 40.0),
        br: z,
        bl: z,
        shapes: CornerShapes {
            top_left: CornerShapeVal::SQUARE,
            ..CornerShapes::all(r)
        },
    }
    .inset_clamped(20.0, 20.0, 20.0, 20.0, 60.0, 60.0);
    assert!(!sq_was_clamped && sq_in_radii.tr == (20.0, 20.0));
    let p_square_r = build_dashed_path(
        100.0,
        100.0,
        20.0,
        [(80.0, 80.0), z, z, z],
        CornerShapes::all(CornerShapeVal::SQUARE),
        None,
    );
    assert_eq!(p_square_r.winding((40.0, 10.0).into()), 1);
    assert_eq!(p_square_r.winding((80.0, 10.0).into()), 0);

    // 11. `HSeg`/`VSeg`/`Point` 捏点径向斜角桥接与单侧极限方向（不丢失有效边框三角形）。
    let bvl = CornerShapes::all(CornerShapeVal::BEVEL);
    for (tag, w0, h0, bw, rads, probe) in [
        (
            "hseg_tr_bevel",
            120.0,
            40.0,
            20.0,
            [z, (100.0, 40.0), z, z],
            (90.0, 35.0),
        ),
        (
            "hseg_bl_bevel",
            200.0,
            40.0,
            20.0,
            [z, z, z, (180.0, 40.0)],
            (45.0, 5.0),
        ),
        (
            "vseg_br_bevel",
            40.0,
            100.0,
            20.0,
            [z, z, (40.0, 80.0), z],
            (5.0, 82.0),
        ),
        (
            "point_br_bevel_40",
            40.0,
            40.0,
            20.0,
            [z, z, (40.0, 40.0), z],
            (18.0, 5.0),
        ),
        (
            "point_br_bevel_100",
            100.0,
            100.0,
            50.0,
            [z, z, (100.0, 100.0), z],
            (45.0, 12.0),
        ),
    ] {
        let p = check_ring(tag, w0, h0, bw, rads, bvl, 20);
        assert_eq!(p.winding(probe.into()), 1, "{tag} active probe {probe:?}");
    }
    let mix_sh = CornerShapes {
        bottom_left: CornerShapeVal::BEVEL,
        ..CornerShapes::all(r)
    };
    let _ = check_ring(
        "hseg_round_plus_bevel",
        200.0,
        40.0,
        20.0,
        [(50.0, 10.0), z, z, (180.0, 30.0)],
        mix_sh,
        20,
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
