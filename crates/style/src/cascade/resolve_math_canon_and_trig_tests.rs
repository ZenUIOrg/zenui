use super::{
    CapabilityMatrix, ColorRgba, CompiledSheet, Environment, Facts, Inherited, NodeFacts, Resolve,
    ResolveTrace, StyleLayers,
};

fn resolve_full(css: &str) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect("parse css");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let env = Environment::full_cascade();
    Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div")),
        &Inherited::default(),
        None,
        &env,
    )
    .expect("resolve")
}

#[test]
fn calc_size_and_deferred_math_canonical_reduction_and_serialization() {
    let cases = [
        (
            "width: calc-size(auto, (100% / 10px + 1) * size);",
            "calc-size(auto, ((100% / 10px) + 1) * size)",
        ),
        (
            "width: calc-size(auto, size - (min(10%, 20px) + 5px));",
            "calc-size(auto, -5px + size - min(10%, 20px))",
        ),
        (
            "width: calc-size(auto, (min(10%, 20px) + 5px) * (size / 10px));",
            "calc-size(auto, (5px + min(10%, 20px)) * (size / 10px))",
        ),
        (
            "width: calc-size(auto, min(10px, 20%) * 2);",
            "calc-size(auto, 2 * min(10px, 20%))",
        ),
        (
            "width: calc-size(auto, min(10px, 20%) / 2);",
            "calc-size(auto, 0.5 * min(10px, 20%))",
        ),
        (
            "width: calc-size(auto, -1 * min(10px, 20%));",
            "calc-size(auto, -1 * min(10px, 20%))",
        ),
        (
            "width: calc-size(auto, min(10px, 20%) * 2 + 25%);",
            "calc-size(auto, 25% + (2 * min(10px, 20%)))",
        ),
        (
            "width: calc-size(auto, size + (min(10px, 20%) / 2));",
            "calc-size(auto, size + (0.5 * min(10px, 20%)))",
        ),
        (
            "width: calc-size(auto, min(10px, 20%) + 25%);",
            "calc-size(auto, 25% + min(10px, 20%))",
        ),
        (
            "width: calc-size(auto, 25% + min(10px, 20%));",
            "calc-size(auto, 25% + min(10px, 20%))",
        ),
        (
            "width: calc(min(10px, 20%) * 2);",
            "calc(2 * min(10px, 20%))",
        ),
        (
            "width: calc(min(10px, 20%) / 4);",
            "calc(0.25 * min(10px, 20%))",
        ),
        ("width: calc(min(10px, 20%) * 1);", "min(10px, 20%)"),
        (
            "width: calc(min(10px, 20%) * 0);",
            "calc(0 * min(10px, 20%))",
        ),
        (
            "width: calc(min(10px, 20%) * 2 + 25%);",
            "calc(25% + (2 * min(10px, 20%)))",
        ),
        (
            "width: calc(min(10px, 20%) + 25%);",
            "calc(25% + min(10px, 20%))",
        ),
        (
            "width: calc(25% + min(10px, 20%));",
            "calc(25% + min(10px, 20%))",
        ),
        (
            "width: calc(10px - clamp(10px, 5%, 100px));",
            "calc(10px - clamp(10px, 5%, 100px))",
        ),
    ];

    for (decl, expected) in cases {
        let trace = resolve_full(&format!("div {{ {decl} }}"));
        assert_eq!(
            trace.computed_value("width"),
            expected,
            "mismatch for `{decl}`"
        );
    }

    // Equivalent canonical forms must intern to the same `MathLengthId` so `ComputedStyle::Eq` holds.
    let eq_pairs = [
        (
            "width: calc(min(10px, 20%) + 25%);",
            "width: calc(25% + min(10px, 20%));",
        ),
        ("width: calc(min(10px, 20%) * 1);", "width: min(10px, 20%);"),
        (
            "width: calc(min(10px, 20%) / 4);",
            "width: calc(0.25 * min(10px, 20%));",
        ),
    ];
    for (lhs, rhs) in eq_pairs {
        let a = resolve_full(&format!("div {{ {lhs} }}"));
        let b = resolve_full(&format!("div {{ {rhs} }}"));
        assert_eq!(
            a.style, b.style,
            "`ComputedStyle` must be equal for `{lhs}` vs `{rhs}`"
        );
    }
}

#[test]
fn calc_size_round_nearest_unitless_step_elision_and_non_finite_sums() {
    let cases = [
        (
            "width: calc-size(auto, round(nearest, size, 10px));",
            "calc-size(auto, round(size, 10px))",
        ),
        (
            "width: calc-size(auto, round(nearest, sign(size)) * 10px);",
            "calc-size(auto, 10px * round(sign(size)))",
        ),
        (
            "width: calc-size(auto, round(nearest, sign(size), 1) * 10px);",
            "calc-size(auto, 10px * round(sign(size)))",
        ),
        (
            "width: calc-size(auto, round(up, sign(size), 1) * 10px);",
            "calc-size(auto, 10px * round(up, sign(size)))",
        ),
        (
            "width: calc-size(auto, round(down, sign(size), 2) * 10px);",
            "calc-size(auto, 10px * round(down, sign(size), 2))",
        ),
        (
            "width: calc-size(auto, size + infinity * 1px);",
            "calc-size(auto, infinity * 1px + size)",
        ),
        (
            "width: calc-size(auto, size - infinity * 1px);",
            "calc-size(auto, -infinity * 1px + size)",
        ),
        (
            "width: calc-size(auto, size + nan * 1px);",
            "calc-size(auto, NaN * 1px + size)",
        ),
        (
            "width: calc-size(auto, size + (0px / 0));",
            "calc-size(auto, NaN * 1px + size)",
        ),
        (
            "width: calc-size(auto, 50% - infinity * 1px);",
            "calc-size(auto, 50% - infinity * 1px)",
        ),
        (
            "width: calc-size(auto, size + (1px / 0));",
            "calc-size(auto, infinity * 1px + size)",
        ),
        (
            "width: calc(min(10px, 20%) + infinity * 1px);",
            "calc(infinity * 1px + min(10px, 20%))",
        ),
        (
            "width: calc(min(10px, 20%) - infinity * 1px);",
            "calc(-infinity * 1px + min(10px, 20%))",
        ),
        (
            "width: calc(min(10px, 20%) + nan * 1px);",
            "calc(NaN * 1px + min(10px, 20%))",
        ),
    ];
    for (decl, expected) in cases {
        let trace = resolve_full(&format!("div {{ {decl} }}"));
        assert_eq!(
            trace.computed_value("width"),
            expected,
            "mismatch for `{decl}`"
        );
    }

    // Flat 63-op chain (total 64 ops including `calc-size()`) must reduce cleanly within the 128-level budget.
    let mut chain = String::from("size");
    for _ in 0..63 {
        chain.push_str(" + 1px");
    }
    let trace = resolve_full(&format!("div {{ width: calc-size(auto, {chain}); }}"));
    assert_eq!(
        trace.computed_value("width"),
        "calc-size(auto, 63px + size)"
    );
}

#[test]
fn trig_special_angles_octant_symmetry_z_index_and_round() {
    for expr in [
        "sin(30deg)",
        "sin(150deg)",
        "sin(390deg)",
        "cos(60deg)",
        "cos(-60deg)",
        "cos(300deg)",
    ] {
        let trace = resolve_full(&format!("div {{ z-index: {expr}; scale: {expr}; }}"));
        assert_eq!(trace.computed_value("z-index"), "1", "z-index for `{expr}`");
        assert_eq!(trace.computed_value("scale"), "0.5", "scale for `{expr}`");
    }

    for expr in [
        "sin(-30deg)",
        "sin(210deg)",
        "sin(330deg)",
        "sin(-390deg)",
        "cos(120deg)",
        "cos(240deg)",
    ] {
        let trace = resolve_full(&format!("div {{ z-index: {expr}; scale: {expr}; }}"));
        assert_eq!(trace.computed_value("z-index"), "0", "z-index for `{expr}`");
        assert_eq!(trace.computed_value("scale"), "-0.5", "scale for `{expr}`");
    }

    // Octant reduction yields `sin(30deg) = 0.5 - 2^-54`, matching Blink on `round(nearest, ..., 1)` and `sign`.
    let round_trace = resolve_full(
        "div { z-index: round(nearest, sin(30deg), 1); order: sign(sin(30deg) - 0.5); }",
    );
    assert_eq!(round_trace.computed_value("z-index"), "0");
    assert_eq!(round_trace.computed_value("order"), "-1");

    let tan_trace = resolve_full(
        "div { z-index: tan(45deg); order: tan(135deg); flex-grow: tan(225deg); scale: tan(315deg); rotate: atan(1); }",
    );
    assert_eq!(tan_trace.computed_value("z-index"), "1");
    assert_eq!(tan_trace.computed_value("order"), "-1");
    assert_eq!(tan_trace.computed_value("flex-grow"), "1");
    assert_eq!(tan_trace.computed_value("scale"), "-1");
    assert_eq!(tan_trace.computed_value("rotate"), "45deg");

    // Large finite angles must reduce modulo 360° before adding 90° so `cos()` never loses phase.
    let large_cos = resolve_full(
        r#"
            @property --c-max { syntax: "<number>"; inherits: false; initial-value: 0; }
            @property --c-big { syntax: "<number>"; inherits: false; initial-value: 0; }
            @property --c-e20 { syntax: "<number>"; inherits: false; initial-value: 0; }
            div {
                --c-max: cos(3.4028234663852886e38deg);
                --c-big: cos(1e40deg);
                --c-e20: cos(1e20deg);
                scale: cos(3.6e17deg);
                flex-grow: cos(1e18deg);
            }
        "#,
    );
    assert_eq!(large_cos.computed_value("--c-max"), "1");
    assert_eq!(large_cos.computed_value("--c-big"), "1");
    assert_eq!(large_cos.computed_value("--c-e20"), "0.173648");
    assert_eq!(large_cos.computed_value("scale"), "1");
    assert_eq!(large_cos.computed_value("flex-grow"), "0.173648");
}

#[test]
fn color_mix_srgb_midpoint_quantization_matches_exact_rational() {
    let trace = resolve_full("div { color: color-mix(in srgb, #123456 50%, #abcdef); }");
    assert_eq!(trace.style.text.color, ColorRgba::new(95, 129, 163, 255));
    assert_eq!(
        trace.computed_value("color"),
        "color(srgb 0.370588 0.503922 0.637255)"
    );

    // Exhaustively check all 255 odd adjacent byte pairs `(a, a + 1)` round `.5` half-up to `a + 1`.
    let mut css = String::new();
    for a in 0u8..255 {
        let b = a + 1;
        css.push_str(&format!(
            ".p{a} {{ color: color-mix(in srgb, rgb({a} {a} {a}) 50%, rgb({b} {b} {b})); }}\n"
        ));
    }
    let sheet = CompiledSheet::parse_css(&css, CapabilityMatrix::FULL_CASCADE).expect("parse");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let env = Environment::full_cascade();
    let base_inherited = Inherited::default();
    for a in 0u8..255 {
        let node = NodeFacts::new("div").with_class(format!("p{a}"));
        let style = Resolve::resolve_layers(
            &layers,
            &Facts::standalone(node),
            &base_inherited,
            None,
            &env,
        )
        .expect("resolve");
        let expected = a + 1;
        assert_eq!(
            style.text.color,
            ColorRgba::new(expected, expected, expected, 255),
            "50/50 midpoint for ({a}, {expected}) must quantize to {expected}"
        );
    }
}
