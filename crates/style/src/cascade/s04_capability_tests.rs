//! S04 能力门禁（`isolation`、`clip-path`、`pointer-events`、`user-select`）与类型化 [`ClipPathVal`] 回归测试。

use super::{
    CapabilityMatrix, CapabilityStatus, ClipBasicShape, ClipCoord, ClipFillRule, ClipGeometryBox,
    ClipPathSegment, ClipPathVal, ClipShapeRadius, CompiledSheet, Decl, Environment, Facts,
    FixedPercent, FixedPx, Inherited, InlineDecl, IsolationVal, LengthPercentage,
    LengthPercentageOrAuto, NodeFacts, PointerEventsVal, Resolve, StyleLayers, UserSelectVal,
};

fn resolve_cur(css: &str) -> super::ComputedStyle {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT)
        .unwrap_or_else(|e| panic!("expected CURRENT to accept `{css}`, got {e}"));
    let env = Environment::new();
    let tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("x")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve under CURRENT");
    tr.style
}

#[test]
fn s04_fail_closed_rejects_svg_and_unsupported_values_across_all_entrypoints() {
    let rejected = [
        "pointer-events: visiblePainted",
        "pointer-events: visibleFill",
        "pointer-events: visibleStroke",
        "pointer-events: visible",
        "pointer-events: painted",
        "pointer-events: fill",
        "pointer-events: stroke",
        "pointer-events: all",
        "pointer-events: bounding-box",
        "pointer-events: bogus",
        "user-select: contain",
        "-webkit-user-select: contain",
        "isolation: bogus",
        "clip-path: url(#myClip)",
        "clip-path: url(\"#myClip\")",
        "clip-path: shape(from 0 0, line to 10px 10px)",
        "clip-path: fill-box",
        "clip-path: stroke-box",
        "clip-path: view-box",
        "clip-path: inset(10px) fill-box",
        "clip-path: circle(50%) view-box",
        "clip-path: border-box padding-box",
        "clip-path: circle() inset(0)",
        "clip-path: none border-box",
        "clip-path: circle(-10px)",
        "clip-path: ellipse(10px)",
        "clip-path: xywh(0 0 -10px 20px)",
        "clip-path: circle(50% at left 10px top)",
        "clip-path: circle(at)",
        "clip-path: polygon()",
        "clip-path: polygon(evenodd)",
        "clip-path: path(\"\")",
        "clip-path: path(\"L 10 10\")",
        "clip-path: path(\"M 0 0,\")",
        "clip-path: path(\"M 0 0, L 10 10\")",
        "clip-path: path(\"M 0 0 A 5 5 0 2 0 10 10\")",
    ];

    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("view").with_class("x"));

    for decl_css in rejected {
        let sheet_css = format!(".x {{ {decl_css}; }}");

        // 1. check_stylesheet_css & CompiledSheet::parse_css
        assert!(
            CapabilityMatrix::CURRENT
                .check_stylesheet_css(&sheet_css)
                .is_err(),
            "check_stylesheet_css must reject `{decl_css}` under CURRENT"
        );
        assert!(
            CompiledSheet::parse_css(&sheet_css, CapabilityMatrix::CURRENT).is_err(),
            "CompiledSheet::parse_css must reject `{decl_css}` under CURRENT"
        );

        // 2. check_inline_style_css & InlineDecl::parse_css
        assert!(
            CapabilityMatrix::CURRENT
                .check_inline_style_css(decl_css)
                .is_err(),
            "check_inline_style_css must reject `{decl_css}` under CURRENT"
        );
        assert!(
            InlineDecl::parse_css(decl_css, CapabilityMatrix::CURRENT).is_err(),
            "InlineDecl::parse_css must reject `{decl_css}` under CURRENT"
        );

        // 3. @supports under CURRENT must evaluate false
        assert!(
            !CapabilityMatrix::CURRENT
                .evaluate_supports_css(&format!("({decl_css})"))
                .unwrap(),
            "@supports ({decl_css}) must evaluate false under CURRENT"
        );

        // 4. Resolve-time parity: if FULL_CASCADE accepts the sheet/inline, CURRENT resolve MUST fail.
        if let Ok(full_sheet) = CompiledSheet::parse_css(&sheet_css, CapabilityMatrix::FULL_CASCADE)
            && !full_sheet.data.rules.is_empty()
        {
            let err = Resolve::resolve_layers_with_trace(
                &StyleLayers {
                    utilities: &[&full_sheet],
                    ..StyleLayers::EMPTY
                },
                &facts,
                &Inherited::root(&env),
                None,
                &env,
            )
            .expect_err(&format!(
                "resolve-time CURRENT must reject FULL_CASCADE sheet `{decl_css}`"
            ));
            assert!(
                matches!(
                    err,
                    super::ResolveError::Capability(super::CapabilityError {
                        status: CapabilityStatus::Unsupported { .. },
                        ..
                    })
                ),
                "expected Unsupported for `{decl_css}`, got {err:?}"
            );
        }
        if let Ok(decls) = Decl::parse_inline(decl_css) {
            let inline: Vec<InlineDecl> = decls.into_iter().map(InlineDecl::from_decl).collect();
            if !inline.is_empty() {
                assert!(
                    Resolve::resolve_layers_with_trace(
                        &StyleLayers {
                            inline: &inline,
                            ..StyleLayers::EMPTY
                        },
                        &facts,
                        &Inherited::root(&env),
                        None,
                        &env,
                    )
                    .is_err(),
                    "resolve-time CURRENT must reject unchecked inline `{decl_css}`"
                );
            }
        }
    }
}

#[test]
fn s04_var_substitution_iacvt_enforces_current_boundaries() {
    // `pointer-events: var(--pe)` expanding to SVG keyword becomes IACVT (falls back to inherited/initial `auto`).
    let s = resolve_cur(
        ".x { --pe: visiblePainted; pointer-events: none; pointer-events: var(--pe); }",
    );
    assert_eq!(s.props.pointer_events, PointerEventsVal::Auto);

    // `clip-path: var(--cp)` expanding to `url(#foo)` or `fill-box` becomes IACVT (resets to `none`).
    let s_url =
        resolve_cur(".x { --cp: url(#foo); clip-path: inset(10px); clip-path: var(--cp); }");
    assert!(
        s_url
            .effects
            .as_ref()
            .and_then(|e| e.clip_path_val.as_ref())
            .is_none()
    );

    let s_box = resolve_cur(".x { --cp: fill-box; clip-path: inset(10px); clip-path: var(--cp); }");
    assert!(
        s_box
            .effects
            .as_ref()
            .and_then(|e| e.clip_path_val.as_ref())
            .is_none()
    );

    // Valid `var()` substitution inside `<basic-shape>` resolves into typed `ClipPathVal`.
    let s_ok = resolve_cur(
        ".x { --pad: 12px; --r: 6px; clip-path: inset(var(--pad) round var(--r)) padding-box; }",
    );
    let cp = s_ok
        .effects
        .as_ref()
        .and_then(|e| e.clip_path_val.as_deref())
        .expect("typed clip_path_val");
    assert_eq!(cp.reference_box, ClipGeometryBox::PaddingBox);
    assert!(matches!(
        cp.shape,
        Some(ClipBasicShape::Inset {
            top,
            round: Some(_),
            ..
        }) if top == LengthPercentage::Px(FixedPx::from_px_i32(12))
    ));
}

#[test]
fn s04_typed_clip_path_ir_covers_all_desktop_shapes_and_svg_path_expansion() {
    // 1. `none` leaves `effects` clean.
    let s_none = resolve_cur(".x { clip-path: none; }");
    assert!(s_none.effects.is_none());

    // 2. Geometry-box only.
    let s_box = resolve_cur(".x { clip-path: content-box; }");
    assert_eq!(
        s_box
            .effects
            .as_deref()
            .and_then(|e| e.clip_path_val.as_deref()),
        Some(&ClipPathVal {
            reference_box: ClipGeometryBox::ContentBox,
            shape: None,
        })
    );

    // 3. `xywh()` preserves dynamic calc width/height with non-negative clamping at evaluation time.
    let s_xywh = resolve_cur(
        ".x { clip-path: xywh(10px 20px calc(50% - 10px) 40px round 8px) margin-box; }",
    );
    let cp_xywh = s_xywh
        .effects
        .as_deref()
        .and_then(|e| e.clip_path_val.as_deref())
        .expect("xywh clip_path_val");
    assert_eq!(cp_xywh.reference_box, ClipGeometryBox::MarginBox);
    let Some(ClipBasicShape::Xywh {
        x,
        y,
        width,
        height,
        round: Some(_),
    }) = &cp_xywh.shape
    else {
        panic!("expected Xywh variant, got {:?}", cp_xywh.shape);
    };
    assert_eq!(*x, LengthPercentage::Px(FixedPx::from_px_i32(10)));
    assert_eq!(*y, LengthPercentage::Px(FixedPx::from_px_i32(20)));
    assert_eq!(*height, LengthPercentage::Px(FixedPx::from_px_i32(40)));
    assert_eq!(width.resolve_px(10.0), 0.0);
    assert_eq!(width.resolve_px(100.0), 40.0);

    // 4. `rect()` preserves `auto` edges.
    let s_rect = resolve_cur(".x { clip-path: rect(auto 80% 90% 10px); }");
    let cp_rect = s_rect
        .effects
        .as_deref()
        .and_then(|e| e.clip_path_val.as_deref())
        .expect("rect clip_path_val");
    assert!(matches!(
        &cp_rect.shape,
        Some(ClipBasicShape::Rect {
            top: LengthPercentageOrAuto::Auto,
            right: LengthPercentageOrAuto::Value(_),
            bottom: LengthPercentageOrAuto::Value(_),
            left: LengthPercentageOrAuto::Value(_),
            round: None,
        })
    ));

    // 5. `circle()` with 4-value edge offset position.
    let s_circ = resolve_cur(".x { clip-path: circle(farthest-side at right 10px bottom 20px); }");
    let cp_circ = s_circ
        .effects
        .as_deref()
        .and_then(|e| e.clip_path_val.as_deref())
        .expect("circle clip_path_val");
    assert!(matches!(
        &cp_circ.shape,
        Some(ClipBasicShape::Circle {
            radius: ClipShapeRadius::FarthestSide,
            center,
        }) if center.x == LengthPercentage::Calc {
            percent: FixedPercent::HUNDRED,
            px: FixedPx::from_px_i32(-10),
        } && center.y == LengthPercentage::Calc {
            percent: FixedPercent::HUNDRED,
            px: FixedPx::from_px_i32(-20),
        }
    ));

    // 6. `ellipse()` default closest-side + center.
    let s_ell = resolve_cur(".x { clip-path: ellipse(); }");
    assert!(matches!(
        s_ell
            .effects
            .as_deref()
            .and_then(|e| e.clip_path_val.as_deref()),
        Some(ClipPathVal {
            reference_box: ClipGeometryBox::BorderBox,
            shape: Some(ClipBasicShape::Ellipse {
                rx: ClipShapeRadius::ClosestSide,
                ry: ClipShapeRadius::ClosestSide,
                ..
            }),
        })
    ));

    // 7. `polygon(evenodd, ...)`
    let s_poly = resolve_cur(".x { clip-path: polygon(evenodd, 0 0, 100% 0, 50% 100%); }");
    assert!(matches!(
        s_poly.effects.as_deref().and_then(|e| e.clip_path_val.as_deref()),
        Some(ClipPathVal {
            shape: Some(ClipBasicShape::Polygon {
                fill_rule: ClipFillRule::EvenOdd,
                points,
            }),
            ..
        }) if points.len() == 3
    ));

    // 8. `path()` expands relative commands, implicit lineto after M, smooth S/T reflection, compact arc flags, and Z.
    let s_path = resolve_cur(
        ".x { clip-path: path(evenodd, \"M 2 3 12 3 h 8 v 10 c 2 0 4 2 4 4 s 2 4 4 4 q 1 2 3 2 t 3 2 a 5 5 0 1010 10 z\") padding-box; }",
    );
    let cp_path = s_path
        .effects
        .as_deref()
        .and_then(|e| e.clip_path_val.as_deref())
        .expect("path clip_path_val");
    assert_eq!(cp_path.reference_box, ClipGeometryBox::PaddingBox);
    let Some(ClipBasicShape::Path {
        fill_rule,
        segments,
    }) = &cp_path.shape
    else {
        panic!("expected Path variant");
    };
    assert_eq!(*fill_rule, ClipFillRule::EvenOdd);
    assert_eq!(
        segments.as_ref(),
        &[
            ClipPathSegment::MoveTo {
                x: ClipCoord::from_f64(2.0).unwrap(),
                y: ClipCoord::from_f64(3.0).unwrap(),
            },
            ClipPathSegment::LineTo {
                x: ClipCoord::from_f64(12.0).unwrap(),
                y: ClipCoord::from_f64(3.0).unwrap(),
            },
            ClipPathSegment::LineTo {
                x: ClipCoord::from_f64(20.0).unwrap(),
                y: ClipCoord::from_f64(3.0).unwrap(),
            },
            ClipPathSegment::LineTo {
                x: ClipCoord::from_f64(20.0).unwrap(),
                y: ClipCoord::from_f64(13.0).unwrap(),
            },
            ClipPathSegment::CubicTo {
                c1x: ClipCoord::from_f64(22.0).unwrap(),
                c1y: ClipCoord::from_f64(13.0).unwrap(),
                c2x: ClipCoord::from_f64(24.0).unwrap(),
                c2y: ClipCoord::from_f64(15.0).unwrap(),
                x: ClipCoord::from_f64(24.0).unwrap(),
                y: ClipCoord::from_f64(17.0).unwrap(),
            },
            // Smooth `s 2 4 4 4`: reflected c1 = (2*24 - 24, 2*17 - 15) = (24, 19)
            ClipPathSegment::CubicTo {
                c1x: ClipCoord::from_f64(24.0).unwrap(),
                c1y: ClipCoord::from_f64(19.0).unwrap(),
                c2x: ClipCoord::from_f64(26.0).unwrap(),
                c2y: ClipCoord::from_f64(21.0).unwrap(),
                x: ClipCoord::from_f64(28.0).unwrap(),
                y: ClipCoord::from_f64(21.0).unwrap(),
            },
            // `q 1 2 3 2`: ctrl=(29,23), end=(31,23)
            ClipPathSegment::QuadTo {
                cx: ClipCoord::from_f64(29.0).unwrap(),
                cy: ClipCoord::from_f64(23.0).unwrap(),
                x: ClipCoord::from_f64(31.0).unwrap(),
                y: ClipCoord::from_f64(23.0).unwrap(),
            },
            // Smooth `t 3 2`: reflected ctrl=(2*31-29, 2*23-23)=(33,23), end=(34,25)
            ClipPathSegment::QuadTo {
                cx: ClipCoord::from_f64(33.0).unwrap(),
                cy: ClipCoord::from_f64(23.0).unwrap(),
                x: ClipCoord::from_f64(34.0).unwrap(),
                y: ClipCoord::from_f64(25.0).unwrap(),
            },
            // `a 5 5 0 1010 10`: large_arc=true, sweep=false, end=(44, 35)
            ClipPathSegment::ArcTo {
                rx: ClipCoord::from_f64(5.0).unwrap(),
                ry: ClipCoord::from_f64(5.0).unwrap(),
                x_axis_rotation_deg: ClipCoord::from_f64(0.0).unwrap(),
                large_arc: true,
                sweep: false,
                x: ClipCoord::from_f64(44.0).unwrap(),
                y: ClipCoord::from_f64(35.0).unwrap(),
            },
            ClipPathSegment::Close,
        ]
    );
}

#[test]
fn s04_inherit_and_reset_keep_clip_path_val_and_props_in_sync() {
    let sheet = CompiledSheet::parse_css(
        ".parent { isolation: isolate; pointer-events: none; user-select: none; clip-path: inset(10px); } \
         .child-inherited { clip-path: inherit; isolation: inherit; } \
         .child-reset { clip-path: initial; pointer-events: auto; -webkit-user-select: all; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse S04 inherit/reset sheet");
    let env = Environment::new();
    let p_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("parent")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve parent");
    assert_eq!(p_tr.style.layout.isolation, IsolationVal::Isolate);
    assert_eq!(p_tr.style.props.pointer_events, PointerEventsVal::None);
    assert_eq!(p_tr.style.props.user_select, UserSelectVal::None);
    assert!(
        p_tr.style
            .effects
            .as_deref()
            .and_then(|e| e.clip_path_val.as_ref())
            .is_some()
    );

    let inherited = Inherited::from_parent(&p_tr.style);
    let c_inherited = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("child-inherited")),
        &inherited,
        Some(&p_tr.style),
        &env,
    )
    .expect("resolve child-inherited");
    assert_eq!(c_inherited.style.layout.isolation, IsolationVal::Isolate);
    assert_eq!(
        c_inherited.style.props.pointer_events,
        PointerEventsVal::None
    );
    assert_eq!(c_inherited.style.props.user_select, UserSelectVal::None);
    assert_eq!(
        c_inherited
            .style
            .effects
            .as_deref()
            .and_then(|e| e.clip_path_val.as_ref()),
        p_tr.style
            .effects
            .as_deref()
            .and_then(|e| e.clip_path_val.as_ref())
    );

    let c_reset = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("child-reset")),
        &inherited,
        Some(&p_tr.style),
        &env,
    )
    .expect("resolve child-reset");
    assert_eq!(c_reset.style.layout.isolation, IsolationVal::Auto);
    assert_eq!(c_reset.style.props.pointer_events, PointerEventsVal::Auto);
    assert_eq!(c_reset.style.props.user_select, UserSelectVal::All);
    assert!(
        c_reset
            .style
            .effects
            .as_deref()
            .and_then(|e| e.clip_path_val.as_ref())
            .is_none()
    );
}

#[test]
fn s04_svg_path_accepts_whitespace_after_close_and_multi_subpaths() {
    for css in [
        r#".x { clip-path: path("M 0 0 L 10 0 L 10 10 Z "); }"#,
        ".x { clip-path: path(\"M 0 0 L 10 0 L 10 10 Z\\A\"); }",
        r#".x { clip-path: path("M 0 0 L 10 0 L 10 10 Z M 20 0 L 30 0 L 30 10 Z"); }"#,
        r#".x { clip-path: path("M 0 0 L 10 0 L 10 10 Z L 0 100 L 100 100"); }"#,
    ] {
        assert!(
            CapabilityMatrix::CURRENT.check_stylesheet_css(css).is_ok(),
            "valid SVG path data must pass CURRENT gate: {css}"
        );
        let style = resolve_cur(css);
        assert!(
            matches!(
                style
                    .effects
                    .as_deref()
                    .and_then(|e| e.clip_path_val.as_deref())
                    .and_then(|cp| cp.shape.as_ref()),
                Some(ClipBasicShape::Path { segments, .. }) if !segments.is_empty()
            ),
            "valid SVG path must materialize typed ClipBasicShape::Path: {css}"
        );
    }
    assert!(
        CapabilityMatrix::CURRENT
            .check_stylesheet_css(r#".x { clip-path: path("M 0 0 Z, M 20 0 L 30 0 Z"); }"#)
            .is_err(),
        "stray comma immediately after Z must still be rejected"
    );
}
