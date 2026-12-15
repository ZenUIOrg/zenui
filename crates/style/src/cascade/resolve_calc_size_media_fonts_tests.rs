use std::borrow::Cow;

use super::{
    CapabilityMatrix, CapabilityStatus, CascadeMediaType, ColorRgba, CompiledSheet, Environment,
    Facts, FixedFactor, ForcedColorsPref, Inherited, NodeFacts, Resolve, ResolveTrace, StyleLayers,
};

fn resolve_full(
    css: &str,
    node: NodeFacts,
    inherited: &Inherited,
    parent: Option<&super::ComputedStyle>,
    env: &Environment,
) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect("parse css");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(&layers, &Facts::standalone(node), inherited, parent, env)
        .expect("resolve")
}

#[test]
fn node_facts_attr_projects_classes_and_id_with_explicit_attrs_precedence() {
    let empty = NodeFacts::new("div");
    assert_eq!(empty.attr("class"), None);
    assert_eq!(empty.attr("CLASS"), None);
    assert_eq!(empty.attr("id"), None);

    let single = NodeFacts::new("div").with_class("card").with_id("hero");
    assert!(matches!(single.attr("class"), Some(Cow::Borrowed("card"))));
    assert!(matches!(single.attr("CLASS"), Some(Cow::Borrowed("card"))));
    assert!(matches!(single.attr("id"), Some(Cow::Borrowed("hero"))));
    assert!(matches!(single.attr("ID"), Some(Cow::Borrowed("hero"))));

    let mut multi = NodeFacts::new("div").with_classes(["a", "b", "c"]);
    assert_eq!(multi.attr("class").as_deref(), Some("a b c"));
    assert_eq!(multi.attr("CLASS").as_deref(), Some("a b c"));

    // Clone / Eq / Debug remain coherent after mutating `classes`.
    let snap = multi.clone();
    multi.classes.push("d".to_owned());
    assert_ne!(multi, snap);
    assert_eq!(snap.attr("class").as_deref(), Some("a b c"));
    assert_eq!(multi.attr("class").as_deref(), Some("a b c d"));
    assert!(!format!("{multi:?}").is_empty());

    // Explicit `attrs["class"]` shadows `classes` (including empty string `""`).
    let shadow_empty_class = NodeFacts::new("div")
        .with_classes(["a", "b"])
        .with_attr("class", "");
    assert_eq!(shadow_empty_class.attr("class").as_deref(), Some(""));
    let shadow_class = NodeFacts::new("div")
        .with_classes(["a", "b"])
        .with_attr("class", "x y");
    assert_eq!(shadow_class.attr("class").as_deref(), Some("x y"));

    // Explicit `attrs["id"] = ""` shadows `self.id`, matches `[id]`/`[id=""]`/`attr(id)` and not `#foo`.
    let shadow_id = NodeFacts::new("div").with_id("foo").with_attr("id", "");
    assert_eq!(shadow_id.attr("id").as_deref(), Some(""));
    let env = Environment::full_cascade();
    let trace = resolve_full(
        r#"
            [id] { z-index: 1; }
            [id=""] { order: 2; }
            #foo { z-index: 99; }
            div { content: attr(id); }
        "#,
        shadow_id,
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(trace.computed_value("z-index"), "1");
    assert_eq!(trace.computed_value("order"), "2");
    assert_eq!(trace.computed_value("content"), "\"\"");
}

#[test]
fn system_color_palettes_match_chrome_158_across_all_nineteen_keywords() {
    let env = Environment::full_cascade();
    let expected_light: [(&str, [u8; 4]); 19] = [
        ("Canvas", [255, 255, 255, 255]),
        ("CanvasText", [0, 0, 0, 255]),
        ("LinkText", [0, 102, 204, 255]),
        ("VisitedText", [0, 102, 204, 255]),
        ("ActiveText", [0, 102, 204, 255]),
        ("ButtonFace", [240, 240, 240, 255]),
        ("ButtonText", [0, 0, 0, 255]),
        ("ButtonBorder", [0, 0, 0, 255]),
        ("Field", [255, 255, 255, 255]),
        ("FieldText", [0, 0, 0, 255]),
        ("Highlight", [0, 120, 212, 255]),
        ("HighlightText", [255, 255, 255, 255]),
        ("SelectedItem", [25, 103, 210, 255]),
        ("SelectedItemText", [255, 255, 255, 255]),
        ("Mark", [255, 255, 0, 255]),
        ("MarkText", [0, 0, 0, 255]),
        ("GrayText", [109, 109, 109, 255]),
        ("AccentColor", [0, 117, 255, 255]),
        ("AccentColorText", [255, 255, 255, 255]),
    ];
    let expected_dark: [(&str, [u8; 4]); 19] = [
        ("Canvas", [18, 18, 18, 255]),
        ("CanvasText", [255, 255, 255, 255]),
        ("LinkText", [158, 158, 255, 255]),
        ("VisitedText", [208, 173, 240, 255]),
        ("ActiveText", [255, 0, 0, 255]),
        ("ButtonFace", [107, 107, 107, 255]),
        ("ButtonText", [255, 255, 255, 255]),
        ("ButtonBorder", [255, 255, 255, 255]),
        ("Field", [59, 59, 59, 255]),
        ("FieldText", [255, 255, 255, 255]),
        ("Highlight", [25, 103, 210, 255]),
        ("HighlightText", [255, 255, 255, 255]),
        ("SelectedItem", [153, 200, 255, 255]),
        ("SelectedItemText", [59, 59, 59, 255]),
        ("Mark", [255, 255, 0, 255]),
        ("MarkText", [0, 0, 0, 255]),
        ("GrayText", [128, 128, 128, 255]),
        ("AccentColor", [0, 117, 255, 255]),
        ("AccentColorText", [255, 255, 255, 255]),
    ];

    for (scheme, table) in [("light", expected_light), ("dark", expected_dark)] {
        for (kw, [r, g, b, a]) in table {
            let css = format!("div {{ color-scheme: {scheme}; color: {kw}; }}");
            let trace = resolve_full(
                &css,
                NodeFacts::new("div"),
                &Inherited::default(),
                None,
                &env,
            );
            assert_eq!(
                trace.style.text.color,
                ColorRgba::new(r, g, b, a),
                "scheme={scheme} keyword={kw}"
            );
            assert_eq!(
                trace.computed_value("color"),
                format!("rgb({r}, {g}, {b})"),
                "scheme={scheme} keyword={kw} text"
            );
        }
    }
}

#[test]
fn forced_colors_active_substitutes_rgb_on_zero_alpha_background_and_sibling_slots() {
    let mut env = Environment::full_cascade();
    env.forced_colors = ForcedColorsPref::Active;

    // Undeclared, transparent, rgba(..., 0), and wide-gamut zero-alpha oklch backgrounds
    // all substitute Canvas RGB while preserving alpha = 0 and matching trace text.
    for (label, css, expected_bg) in [
        ("undeclared", "div {}", "rgba(255, 255, 255, 0)"),
        (
            "transparent",
            "div { background-color: transparent; }",
            "rgba(255, 255, 255, 0)",
        ),
        (
            "rgba_zero",
            "div { background-color: rgba(10, 20, 30, 0); }",
            "rgba(255, 255, 255, 0)",
        ),
        (
            "oklch_zero",
            "div { background-color: oklch(0.6 0.2 120 / 0); }",
            "rgba(255, 255, 255, 0)",
        ),
        (
            "button_paired_zero",
            "div { color: ButtonText; background-color: rgba(10, 20, 30, 0); }",
            "rgba(240, 240, 240, 0)",
        ),
        (
            "explicit_system_preserved",
            "div { background-color: ButtonFace; }",
            "rgb(240, 240, 240)",
        ),
        (
            "adjust_none_preserves_author",
            "div { forced-color-adjust: none; background-color: rgba(10, 20, 30, 0); }",
            "rgba(10, 20, 30, 0)",
        ),
    ] {
        let trace = resolve_full(
            css,
            NodeFacts::new("div"),
            &Inherited::default(),
            None,
            &env,
        );
        assert_eq!(
            trace.computed_value("background-color"),
            expected_bg,
            "case={label}"
        );
    }

    // Semi-transparent author background replaces RGB with Canvas while preserving quantized alpha.
    let semi = resolve_full(
        "div { background-color: rgba(10, 20, 30, 0.5); }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(
        semi.style.paint.background_color,
        ColorRgba::new(255, 255, 255, 128)
    );

    // Sibling non-background color slots revert to opaque currentColor (CanvasText here, or
    // explicit system color such as LinkText when declared on `color`), never preserving author alpha.
    let siblings = resolve_full(
        r#"
            div {
                border-top: 2px solid oklch(0.6 0.2 120 / 0);
                outline: 2px solid rgba(10, 20, 30, 0);
                text-decoration-color: oklch(0.6 0.2 120 / 0);
                fill: oklch(0.6 0.2 120 / 0);
                stroke: rgba(10, 20, 30, 0.5);
                caret-color: oklch(0.6 0.2 120 / 0);
            }
        "#,
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    for prop in [
        "border-top-color",
        "outline-color",
        "text-decoration-color",
        "fill",
        "stroke",
        "caret-color",
    ] {
        assert_eq!(
            siblings.computed_value(prop),
            "rgb(0, 0, 0)",
            "sibling prop={prop}"
        );
    }

    // Explicit `color: LinkText` propagates opaque `LinkText` (`rgb(0, 102, 204)`) to forced sibling slots.
    let link_siblings = resolve_full(
        r#"
            div {
                color: LinkText;
                border-top: 2px solid transparent;
                outline: 2px solid rgba(255, 0, 0, 0.5);
                caret-color: blue;
            }
        "#,
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    for prop in ["border-top-color", "outline-color", "caret-color"] {
        assert_eq!(
            link_siblings.computed_value(prop),
            "rgb(0, 102, 204)",
            "link currentColor sibling prop={prop}"
        );
    }
}

#[test]
fn calc_size_supports_matrix_and_per_property_basis_rules_match_chrome_158() {
    let env = Environment::full_cascade();

    let accepted_supports = [
        "(width: calc-size(auto, size + 10px))",
        "(height: calc-size(auto, size * 2))",
        "(min-width: calc-size(auto, size))",
        "(min-height: calc-size(min-content, size))",
        "(max-width: calc-size(min-content, size))",
        "(max-height: calc-size(any, 10px))",
        "(inline-size: calc-size(-webkit-fill-available, size))",
        "(block-size: calc-size(stretch, size))",
        "(min-inline-size: calc-size(fit-content, size))",
        "(min-block-size: calc-size(max-content, size))",
        "(max-inline-size: calc-size(-webkit-fill-available, size))",
        "(max-block-size: calc-size(100px + 50%, size))",
        "(flex-basis: calc-size(content, size + 1rem))",
        "(flex-basis: calc-size(auto, size))",
        "(width: calc-size(calc-size(any, 100px), size))",
        "(width: calc-size(auto, min(size, 100px)))",
        "(width: calc-size(auto, clamp(10px, size, 100px)))",
        "(width: calc-size(auto, round(size, 10px)))",
        "(width: calc-size(auto, abs(size - 50px)))",
        "(width: calc-size(auto, sign(size) * 10px))",
        "(width: calc-size(auto, calc(size + 10px)))",
        "(interpolate-size: numeric-only)",
        "(interpolate-size: allow-keywords)",
    ];
    for cond in accepted_supports {
        let css = format!("@supports {cond} {{ div {{ z-index: 1; }} }}");
        let trace = resolve_full(
            &css,
            NodeFacts::new("div"),
            &Inherited::default(),
            None,
            &env,
        );
        assert_eq!(
            trace.computed_value("z-index"),
            "1",
            "expected `@supports {cond}` to be TRUE"
        );
    }

    let rejected_supports = [
        "(flex: 1 1 calc-size(auto, size))",
        "(padding-left: calc-size(auto, size))",
        "(margin-left: calc-size(any, 10px))",
        "(gap: calc-size(any, 10px))",
        "(font-size: calc-size(any, 16px))",
        "(border-top-width: calc-size(any, 2px))",
        "(width: calc(calc-size(auto, size) + 10px))",
        "(width: calc-size(auto, calc-size(auto, size)))",
        "(width: calc-size(auto))",
        "(width: calc-size(auto, size, 10px))",
        "(width: calc-size(content, size))",
        "(width: calc-size(none, size))",
        "(width: calc-size(contain, size))",
        "(width: calc-size(fit-content(100px), size))",
        "(width: calc-size(0, size))",
        "(width: calc-size(auto, 0))",
        "(width: calc-size(any, size))",
        "(width: calc-size(any, min(size, 10px)))",
        "(width: calc-size(auto, size * size))",
        "(width: calc-size(auto, size / size))",
        "(width: calc-size(auto, size / 2px))",
        "(width: calc-size(auto, 100px / size))",
        "(width: calc-size(auto, size + 10))",
        "(width: calc-size(auto, -size))",
        "(max-width: calc-size(auto, size))",
        "(max-width: calc-size(none, size))",
        "(flex-basis: calc-size(-webkit-fill-available, size))",
        "(flex-basis: calc-size(none, size))",
        "(interpolate-size: auto)",
    ];
    for cond in rejected_supports {
        let css = format!("@supports {cond} {{ div {{ z-index: 1; }} }}");
        let trace = resolve_full(
            &css,
            NodeFacts::new("div"),
            &Inherited::default(),
            None,
            &env,
        );
        assert_eq!(
            trace.computed_value("z-index"),
            "auto",
            "expected `@supports {cond}` to be FALSE"
        );
    }

    // `@property` `<length>` / `<length-percentage>` must reject `calc-size(...)`.
    let prop_trace = resolve_full(
        r#"
            @property --len { syntax: "<length>"; inherits: false; initial-value: 10px; }
            @property --lp { syntax: "<length-percentage>"; inherits: false; initial-value: 10px; }
            div {
                --len: calc-size(any, 20px);
                --lp: calc-size(any, 20px);
                margin-left: var(--len);
                margin-right: var(--lp);
            }
        "#,
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(prop_trace.computed_value("margin-left"), "10px");
    assert_eq!(prop_trace.computed_value("margin-right"), "10px");
}

#[test]
fn calc_size_computed_serialization_var_inherit_eq_and_interpolate_size() {
    let env = Environment::full_cascade();

    let cases = [
        ("width", "calc-size(any, 100px)", "calc-size(any, 100px)"),
        (
            "width",
            "calc-size(any, 50% + 2rem)",
            "calc-size(any, 50% + 32px)",
        ),
        (
            "width",
            "calc-size(any, 50% - 10px)",
            "calc-size(any, 50% - 10px)",
        ),
        ("width", "calc-size(any, -10px)", "calc-size(any, -10px)"),
        ("width", "calc-size(auto, 10px)", "calc-size(auto, 10px)"),
        (
            "width",
            "calc-size(auto, size + 2em)",
            "calc-size(auto, 32px + size)",
        ),
        (
            "width",
            "calc-size(auto, size * 2)",
            "calc-size(auto, 2 * size)",
        ),
        (
            "width",
            "calc-size(auto, size / 2)",
            "calc-size(auto, 0.5 * size)",
        ),
        (
            "width",
            "calc-size(auto, size - 10px)",
            "calc-size(auto, -10px + size)",
        ),
        (
            "width",
            "calc-size(auto, (size + 10px) * 2)",
            "calc-size(auto, 2 * (10px + size))",
        ),
        (
            "width",
            "calc-size(auto, 2 * size + 10px)",
            "calc-size(auto, 10px + (2 * size))",
        ),
        (
            "width",
            "calc-size(auto, 50% + 10px + size)",
            "calc-size(auto, 50% + 10px + size)",
        ),
        (
            "width",
            "calc-size(auto, size * 1)",
            "calc-size(auto, size)",
        ),
        (
            "width",
            "calc-size(auto, size * 0)",
            "calc-size(auto, 0 * size)",
        ),
        (
            "width",
            "calc-size(auto, size - size)",
            "calc-size(auto, size - size)",
        ),
        (
            "width",
            "calc-size(auto, min(10px, 20px))",
            "calc-size(auto, 10px)",
        ),
        (
            "width",
            "calc-size(auto, clamp(none, size, 10rem))",
            "calc-size(auto, min(size, 160px))",
        ),
        (
            "width",
            "calc-size(calc(50% + 2rem), size + 1rem)",
            "calc-size(50% + 32px, 16px + size)",
        ),
        (
            "width",
            "calc-size(calc-size(auto, size + 10px), size * 2)",
            "calc-size(calc-size(auto, 10px + size), 2 * size)",
        ),
        (
            "width",
            "calc-size(AUTO, SIZE + 10px)",
            "calc-size(auto, 10px + size)",
        ),
        (
            "width",
            "calc-size(-webkit-fill-available, size)",
            "calc-size(-webkit-fill-available, size)",
        ),
        (
            "width",
            "calc-size(auto, 10px - (size + 20px))",
            "calc-size(auto, -10px - size)",
        ),
        (
            "width",
            "calc-size(auto, 10px - (size - 20px))",
            "calc-size(auto, 30px - size)",
        ),
        (
            "width",
            "calc-size(auto, sign(size) * 2rem)",
            "calc-size(auto, 32px * sign(size))",
        ),
        (
            "width",
            "calc-size(auto, size / 0)",
            "calc-size(auto, infinity * size)",
        ),
        (
            "width",
            "calc-size(auto, 10px / 0)",
            "calc-size(auto, infinity * 1px)",
        ),
        (
            "flex-basis",
            "calc-size(content, size + 1rem)",
            "calc-size(content, 16px + size)",
        ),
        (
            "max-width",
            "calc-size(min-content, size + 1rem)",
            "calc-size(min-content, 16px + size)",
        ),
    ];
    for (prop_name, input, expected) in cases {
        let css = format!("div {{ font-size: 16px; {prop_name}: {input}; }}");
        let trace = resolve_full(
            &css,
            NodeFacts::new("div"),
            &Inherited::default(),
            None,
            &env,
        );
        assert_eq!(
            trace.computed_value(prop_name),
            expected,
            "{prop_name}: {input}"
        );
    }

    // `var()` substitution into `calc-size()`, explicit `width: inherit`, and `ComputedStyle::Eq`.
    let parent_trace = resolve_full(
        "div { --basis: auto; --pad: 2rem; width: calc-size(var(--basis), size + var(--pad)); interpolate-size: allow-keywords; }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(
        parent_trace.computed_value("width"),
        "calc-size(auto, 32px + size)"
    );
    assert_eq!(
        parent_trace.computed_value("interpolate-size"),
        "allow-keywords"
    );

    let eq_trace = resolve_full(
        "div { width: calc-size(auto, 32px + size); interpolate-size: allow-keywords; }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(
        parent_trace.computed_value("width"),
        eq_trace.computed_value("width")
    );
    assert_eq!(
        parent_trace.style.computed_text_overrides,
        eq_trace.style.computed_text_overrides
    );
    let auto_trace = resolve_full(
        "div { width: auto; }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_ne!(parent_trace.style, auto_trace.style);

    let child_inherited = Inherited::from_parent(&parent_trace.style);
    let child_trace = resolve_full(
        "div { width: inherit; }",
        NodeFacts::new("div"),
        &child_inherited,
        Some(&parent_trace.style),
        &env,
    );
    assert_eq!(
        child_trace.computed_value("width"),
        "calc-size(auto, 32px + size)"
    );
    assert_eq!(
        child_trace.computed_value("interpolate-size"),
        "allow-keywords"
    );

    let reset_trace = resolve_full(
        "div { all: initial; }",
        NodeFacts::new("div"),
        &child_inherited,
        Some(&parent_trace.style),
        &env,
    );
    assert_eq!(
        reset_trace.computed_value("interpolate-size"),
        "numeric-only"
    );

    // `CapabilityMatrix::CURRENT`: both `calc-size()` and `interpolate-size` return `Deferred`,
    // and `@supports` evaluates to false.
    assert!(matches!(
        CapabilityMatrix::CURRENT.property_name_status("interpolate-size"),
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    let calc_size_err = CapabilityMatrix::CURRENT
        .check_declaration_css("width", "calc-size(auto, size + 10px)")
        .expect_err("calc-size deferred in CURRENT");
    assert!(matches!(
        calc_size_err.status,
        CapabilityStatus::Deferred { step: "S02", .. }
    ));
    assert!(
        !CapabilityMatrix::CURRENT
            .evaluate_supports_css("(width: calc-size(auto, size))")
            .expect("supports eval")
    );
    assert!(
        !CapabilityMatrix::CURRENT
            .evaluate_supports_css("(interpolate-size: allow-keywords)")
            .expect("supports eval")
    );
}

#[test]
fn media_valued_and_range_features_match_chrome_158_and_kleene_unknown() {
    let env_1x = Environment::full_cascade();
    let mut env_2x = Environment::full_cascade();
    env_2x.device_pixel_ratio = FixedFactor::from_f64(2.0);
    let mut env_print = Environment::full_cascade();
    env_print.media_type = CascadeMediaType::Print;

    let true_queries_1x = [
        "(resolution: 1dppx)",
        "(resolution: 1x)",
        "(resolution: 96dpi)",
        "(resolution: 37.7952755906dpcm)",
        "(min-resolution: 96dpi)",
        "(max-resolution: 2dppx)",
        "(0dppx <= resolution <= 2dppx)",
        "(resolution: calc(1dppx * 1))",
        "(min-resolution: calc(-5dppx))",
        "(resolution < calc(1dppx / 0))",
        "(color)",
        "(color: 8)",
        "(min-color: 8)",
        "(max-color: 8)",
        "(color >= 8)",
        "(color: calc(7.5))",
        "(color: calc(8.4))",
        "(min-color: -1)",
        "not (color: -1)",
        "(color >= -1)",
        "(monochrome: 0)",
        "(monochrome >= -1)",
        "not (monochrome)",
        "(color-index: 0)",
        "not (color-index)",
        "(color-gamut)",
        "(color-gamut: srgb)",
        "not (color-gamut: p3)",
        "(dynamic-range)",
        "(dynamic-range: standard)",
        "not (dynamic-range: high)",
        "(update)",
        "(update: fast)",
        "not (update: slow)",
        "(scripting)",
        "(scripting: enabled)",
        "not (scripting: none)",
        "(overflow-block)",
        "(overflow-block: scroll)",
        "(overflow-inline)",
        "(overflow-inline: scroll)",
        "(grid: 0)",
        "not (grid)",
        "not (grid: 1)",
        "(prefers-reduced-transparency: no-preference)",
        "not (prefers-reduced-transparency)",
        "(display-mode)",
        "(display-mode: browser)",
        "(-webkit-device-pixel-ratio)",
        "(-webkit-device-pixel-ratio: 1)",
        "(-webkit-min-device-pixel-ratio: 1)",
        "(-webkit-max-device-pixel-ratio: 1)",
        "(-webkit-device-pixel-ratio >= 1)",
        "(-webkit-device-pixel-ratio >= -1)",
    ];
    for q in true_queries_1x {
        let css = format!("@media {q} {{ div {{ z-index: 1; }} }}");
        let trace = resolve_full(
            &css,
            NodeFacts::new("div"),
            &Inherited::default(),
            None,
            &env_1x,
        );
        assert_eq!(
            trace.computed_value("z-index"),
            "1",
            "expected `@media {q}` to be TRUE at 1x"
        );
    }

    // Kleene `Unknown`: BOTH `q` and `not q` must evaluate to false!
    let unknown_queries = [
        "(min-resolution: -1dppx)",
        "(resolution >= -1dppx)",
        "(min-resolution: 0)",
        "(resolution: infinite)",
        "(min-color: 1.5)",
        "(color: 8.0)",
        "(color-gamut: bogus)",
        "(dynamic-range: bogus)",
        "(grid: 2)",
        "(grid: -1)",
        "(grid = 0)",
        "(display-mode: bogus)",
    ];
    for q in unknown_queries {
        for form in [q.to_owned(), format!("not {q}")] {
            let css = format!("@media {form} {{ div {{ z-index: 1; }} }}");
            let trace = resolve_full(
                &css,
                NodeFacts::new("div"),
                &Inherited::default(),
                None,
                &env_1x,
            );
            assert_eq!(
                trace.computed_value("z-index"),
                "auto",
                "expected `@media {form}` to be FALSE (Kleene Unknown)"
            );
        }
    }

    // False (not Unknown): `(color: calc(8.5))` -> 9 != 8 -> false, so `not` is true.
    let round_false = resolve_full(
        "@media (color: calc(8.5)) { div { z-index: 1; } }\n@media not (color: calc(8.5)) { div { order: 2; } }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env_1x,
    );
    assert_eq!(round_false.computed_value("z-index"), "auto");
    assert_eq!(round_false.computed_value("order"), "2");

    // 2x DPR environment
    let hi_dpi = resolve_full(
        "@media (resolution: 2dppx) and (-webkit-device-pixel-ratio: 2) { div { z-index: 7; } }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env_2x,
    );
    assert_eq!(hi_dpi.computed_value("z-index"), "7");

    // Print media environment: `update: none`, `overflow-block: paged`, `overflow-inline: none`.
    let print_res = resolve_full(
        "@media (update: none) and (overflow-block: paged) and (overflow-inline: none) and (not (update)) { div { z-index: 9; } }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env_print,
    );
    assert_eq!(print_res.computed_value("z-index"), "9");

    // `CapabilityMatrix::CURRENT` rejects non-S01 media features.
    for rejected in [
        "@media (resolution: 1dppx) { .a { z-index: 1; } }",
        "@media (color: 8) { .a { z-index: 1; } }",
        "@media (monochrome: 0) { .a { z-index: 1; } }",
        "@media (color-index: 0) { .a { z-index: 1; } }",
        "@media (-webkit-device-pixel-ratio: 1) { .a { z-index: 1; } }",
    ] {
        assert!(
            CompiledSheet::parse_css(rejected, CapabilityMatrix::CURRENT).is_err(),
            "CURRENT must reject `{rejected}`"
        );
    }
}

#[test]
fn supports_font_tech_and_font_format_match_chrome_158_truth_tables() {
    let env = Environment::full_cascade();

    let true_conds = [
        "font-tech(features-opentype)",
        "font-tech(features-aat)",
        "font-tech(color-colrv0)",
        "FONT-TECH(color-COLRv1)",
        "font-tech(color-sbix)",
        "font-tech(color-cbdt)",
        "font-tech(variations)",
        "font-tech(palettes)",
        "font-format(woff)",
        "FONT-FORMAT(WOFF2)",
        "font-format(truetype)",
        "font-format(opentype)",
        "font-format(collection)",
        "(font-tech(variations))",
        "font-tech(variations) and font-format(woff2)",
        "font-tech(bogus) or font-format(woff2)",
        "not font-tech(features-graphite)",
        "not font-tech(color-svg)",
        "not font-tech(incremental)",
        "not font-tech(bogus)",
        "not font-format(embedded-opentype)",
        "not font-format(svg)",
        "not font-format(opentype-variations)",
        "not font-format(woff2-variations)",
        r#"not font-format("woff2")"#,
        r#"not font-tech("variations")"#,
        "not font-tech()",
        "not font-format(woff woff2)",
    ];
    for cond in true_conds {
        let css = format!("@supports {cond} {{ div {{ z-index: 1; }} }}");
        let trace = resolve_full(
            &css,
            NodeFacts::new("div"),
            &Inherited::default(),
            None,
            &env,
        );
        assert_eq!(
            trace.computed_value("z-index"),
            "1",
            "expected `@supports {cond}` to be TRUE"
        );
    }

    let false_conds = [
        "font-tech(features-graphite)",
        "font-tech(color-svg)",
        "font-tech(incremental)",
        "font-tech(bogus)",
        "font-format(embedded-opentype)",
        "font-format(svg)",
        "font-format(opentype-variations)",
        "font-format(woff2-variations)",
        r#"font-format("woff2")"#,
        r#"font-tech("variations")"#,
        "font-tech()",
        "font-format(woff woff2)",
    ];
    for cond in false_conds {
        let css = format!("@supports {cond} {{ div {{ z-index: 1; }} }}");
        let trace = resolve_full(
            &css,
            NodeFacts::new("div"),
            &Inherited::default(),
            None,
            &env,
        );
        assert_eq!(
            trace.computed_value("z-index"),
            "auto",
            "expected `@supports {cond}` to be FALSE"
        );
    }

    // `CapabilityMatrix::CURRENT` rejects `@supports font-tech(...)` / `font-format(...)` at parse time
    // under `SelectorProfile::Restricted`.
    assert!(
        CompiledSheet::parse_css(
            "@supports font-tech(variations) { .a { z-index: 1; } }",
            CapabilityMatrix::CURRENT
        )
        .is_err()
    );
    assert!(
        CompiledSheet::parse_css(
            "@supports font-format(woff2) { .a { z-index: 1; } }",
            CapabilityMatrix::CURRENT
        )
        .is_err()
    );
}
