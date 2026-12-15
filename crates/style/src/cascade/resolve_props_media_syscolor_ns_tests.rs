use zenui_css::selector::{SelectorProfile, parse_selector_list};

use super::{
    CapabilityMatrix, CapabilityStatus, CascadeMediaType, ColorRgba, CompiledSheet, Environment,
    Facts, ForcedColorsPref, Inherited, NodeFacts, Resolve, ResolveTrace, StyleLayers,
    SystemColorPalette,
};

fn resolve_full_with_env(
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
fn forced_colors_non_background_uses_opaque_current_color() {
    let mut env = Environment::full_cascade();
    env.forced_colors = ForcedColorsPref::Active;
    let pal = SystemColorPalette::light();

    let trace = resolve_full_with_env(
        r#"
            div {
                color: LinkText;
                background-color: rgba(10, 20, 30, 0.5);
                border-top-color: transparent;
                border-right-color: rgba(255, 0, 0, 0.5);
                border-bottom-color: oklch(0.6 0.2 120 / 0);
                border-left-color: red;
                outline-color: rgba(0, 255, 0, 0.25);
                caret-color: transparent;
                text-decoration-color: rgba(0, 0, 255, 0.4);
                fill: oklch(0.7 0.2 200 / 0);
                stroke: rgba(100, 100, 100, 0.5);
                accent-color: rgb(200, 10, 10);
            }
            .keep-outline {
                outline-color: Highlight;
            }
        "#,
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );

    let link_css = "rgb(0, 102, 204)";
    assert_eq!(trace.style.text.color, pal.link_text);
    assert_eq!(trace.computed_value("color"), link_css);
    assert_eq!(
        trace.computed_value("background-color"),
        "rgba(255, 255, 255, 0.5)"
    );
    for prop in [
        "border-top-color",
        "border-right-color",
        "border-bottom-color",
        "border-left-color",
        "outline-color",
        "caret-color",
        "text-decoration-color",
        "fill",
        "stroke",
    ] {
        assert_eq!(
            trace.computed_value(prop),
            link_css,
            "forced-colors `{prop}` must follow opaque currentColor (`LinkText`)"
        );
    }
    assert_eq!(trace.computed_value("accent-color"), "auto");

    let keep_trace = resolve_full_with_env(
        "div { color: LinkText; outline-color: Highlight; background-color: currentColor; accent-color: currentColor; }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(
        keep_trace.computed_value("outline-color"),
        "rgb(0, 120, 212)"
    );
    assert_eq!(
        keep_trace.computed_value("background-color"),
        "rgb(255, 255, 255)"
    );
    assert_eq!(keep_trace.computed_value("accent-color"), "auto");
}

#[test]
fn media_display_mode_tabbed_print_overflow_inline_scan_and_device_posture() {
    let css = r#"
        @media (display-mode: tabbed) { div { z-index: 10; } }
        @media not (display-mode: tabbed) { div { order: 1; } }
        @media (overflow-inline) { div { flex-grow: 2; } }
        @media not (overflow-inline) { div { flex-shrink: 3; } }
        @media (scan) { div { grid-column-start: 4; } }
        @media not (scan) { div { grid-column-end: 5; } }
        @media not (scan: progressive) { div { grid-row-start: 6; } }
        @media not (scan: interlace) { div { grid-row-end: 7; } }
        @media (device-posture) { div { column-count: 2; } }
        @media (device-posture: continuous) { div { tab-size: 4; } }
        @media (device-posture: folded) { div { opacity: 0.25; } }
        @media not (device-posture: folded) { div { line-height: 24px; } }
    "#;

    let screen_env = Environment::full_cascade();
    let screen = resolve_full_with_env(
        css,
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &screen_env,
    );
    assert_eq!(screen.computed_value("z-index"), "auto");
    assert_eq!(screen.computed_value("order"), "1");
    assert_eq!(screen.computed_value("flex-grow"), "2");
    assert_eq!(screen.computed_value("flex-shrink"), "1");
    assert_eq!(screen.computed_value("grid-column-start"), "auto");
    assert_eq!(screen.computed_value("grid-column-end"), "5");
    assert_eq!(screen.computed_value("grid-row-start"), "6");
    assert_eq!(screen.computed_value("grid-row-end"), "7");
    assert_eq!(screen.computed_value("column-count"), "2");
    assert_eq!(screen.computed_value("tab-size"), "4");
    assert_eq!(screen.computed_value("opacity"), "1");
    assert_eq!(screen.computed_value("line-height"), "24px");

    let mut print_env = Environment::full_cascade();
    print_env.media_type = CascadeMediaType::Print;
    let print = resolve_full_with_env(
        css,
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &print_env,
    );
    assert_eq!(print.computed_value("flex-grow"), "0");
    assert_eq!(print.computed_value("flex-shrink"), "3");
    assert_eq!(print.computed_value("grid-column-end"), "5");
    assert_eq!(print.computed_value("tab-size"), "4");
}

#[test]
fn transform_3d_properties_and_webkit_box_decoration_break() {
    let env = Environment::full_cascade();

    // Initial values on unstyled element.
    let initial =
        resolve_full_with_env("", NodeFacts::new("div"), &Inherited::default(), None, &env);
    assert_eq!(initial.computed_value("perspective"), "none");
    assert_eq!(initial.computed_value("perspective-origin"), "50% 50%");
    assert_eq!(initial.computed_value("transform-style"), "flat");
    assert_eq!(initial.computed_value("transform-box"), "view-box");
    assert_eq!(initial.computed_value("backface-visibility"), "visible");
    assert_eq!(initial.computed_value("box-decoration-break"), "slice");
    assert_eq!(
        initial.computed_value("-webkit-box-decoration-break"),
        "slice"
    );

    // Validation, evaluation, non-inheritance, and `-webkit-box-decoration-break` aliasing.
    let parent_trace = resolve_full_with_env(
        r#"
            @supports (perspective: 500px) and (perspective: none) and (not (perspective: -10px))
                  and (perspective: calc(-10px)) and (not (perspective: 50%))
                  and (perspective-origin: left 20px top 10px) and (not (perspective-origin: 10px 20px 30px))
                  and (transform-style: preserve-3d)
                  and (transform-box: border-box)
                  and (backface-visibility: hidden)
                  and (-webkit-box-decoration-break: clone) {
                div {
                    perspective: calc(-10px);
                    perspective-origin: top left;
                    transform-style: preserve-3d;
                    transform-box: border-box;
                    backface-visibility: hidden;
                    -webkit-box-decoration-break: clone;
                }
            }
        "#,
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(parent_trace.computed_value("perspective"), "0px");
    assert_eq!(parent_trace.computed_value("perspective-origin"), "0% 0%");
    assert_eq!(
        parent_trace.computed_value("transform-style"),
        "preserve-3d"
    );
    assert_eq!(parent_trace.computed_value("transform-box"), "border-box");
    assert_eq!(parent_trace.computed_value("backface-visibility"), "hidden");
    assert_eq!(parent_trace.computed_value("box-decoration-break"), "clone");
    assert_eq!(
        parent_trace.computed_value("-webkit-box-decoration-break"),
        "clone"
    );

    // None of these 6 properties inherit by default; explicit `inherit` copies from parent.
    let child_inherited = Inherited::from_parent(&parent_trace.style);
    let child_default = resolve_full_with_env(
        "",
        NodeFacts::new("div"),
        &child_inherited,
        Some(&parent_trace.style),
        &env,
    );
    assert_eq!(child_default.computed_value("perspective"), "none");
    assert_eq!(child_default.computed_value("transform-style"), "flat");
    assert_eq!(
        child_default.computed_value("backface-visibility"),
        "visible"
    );
    assert_eq!(
        child_default.computed_value("box-decoration-break"),
        "slice"
    );

    let child_inherit = resolve_full_with_env(
        "div { perspective: inherit; perspective-origin: inherit; transform-style: inherit; transform-box: inherit; backface-visibility: inherit; -webkit-box-decoration-break: inherit; }",
        NodeFacts::new("div"),
        &child_inherited,
        Some(&parent_trace.style),
        &env,
    );
    assert_eq!(child_inherit.computed_value("perspective"), "0px");
    assert_eq!(child_inherit.computed_value("perspective-origin"), "0% 0%");
    assert_eq!(
        child_inherit.computed_value("transform-style"),
        "preserve-3d"
    );
    assert_eq!(child_inherit.computed_value("transform-box"), "border-box");
    assert_eq!(
        child_inherit.computed_value("backface-visibility"),
        "hidden"
    );
    assert_eq!(
        child_inherit.computed_value("box-decoration-break"),
        "clone"
    );

    // Per ADR-0086, 3D transform properties are permanently Unsupported in CURRENT while 2D `transform-box` is Deferred(S03).
    for (prop, val) in [
        ("perspective", "500px"),
        ("perspective-origin", "top"),
        ("transform-style", "preserve-3d"),
        ("backface-visibility", "hidden"),
    ] {
        let err = CapabilityMatrix::CURRENT
            .check_declaration_css(prop, val)
            .expect_err("3D property should be unsupported in CURRENT");
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{prop}: {val}` should be Unsupported in CURRENT, got {:?}",
            err.status
        );
    }
    let box_err = CapabilityMatrix::CURRENT
        .check_declaration_css("transform-box", "border-box")
        .expect_err("transform-box should be deferred to S03");
    assert!(matches!(
        box_err.status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    let vendor_err = CapabilityMatrix::CURRENT
        .check_declaration_css("-webkit-box-decoration-break", "clone")
        .expect_err("vendor box-decoration-break should be unsupported in S01");
    assert!(matches!(
        vendor_err.status,
        CapabilityStatus::Unsupported { .. }
    ));
}

#[test]
fn deprecated_system_colors_and_webkit_link_colors_across_schemes_and_forced_colors() {
    let light_pal = SystemColorPalette::light();
    let dark_pal = SystemColorPalette::dark();
    let deprecated_cases = [
        ("ActiveBorder", light_pal.canvas_text, dark_pal.canvas_text),
        ("ActiveCaption", light_pal.canvas, dark_pal.canvas),
        ("AppWorkspace", light_pal.canvas, dark_pal.canvas),
        ("Background", light_pal.canvas, dark_pal.canvas),
        (
            "ButtonHighlight",
            light_pal.button_face,
            dark_pal.button_face,
        ),
        ("ButtonShadow", light_pal.button_face, dark_pal.button_face),
        ("CaptionText", light_pal.canvas_text, dark_pal.canvas_text),
        (
            "InactiveBorder",
            light_pal.canvas_text,
            dark_pal.canvas_text,
        ),
        ("InactiveCaption", light_pal.canvas, dark_pal.canvas),
        (
            "InactiveCaptionText",
            light_pal.gray_text,
            dark_pal.gray_text,
        ),
        ("InfoBackground", light_pal.canvas, dark_pal.canvas),
        ("InfoText", light_pal.canvas_text, dark_pal.canvas_text),
        ("Menu", light_pal.canvas, dark_pal.canvas),
        ("MenuText", light_pal.canvas_text, dark_pal.canvas_text),
        ("Scrollbar", light_pal.canvas, dark_pal.canvas),
        (
            "ThreeDDarkShadow",
            light_pal.canvas_text,
            dark_pal.canvas_text,
        ),
        ("ThreeDFace", light_pal.button_face, dark_pal.button_face),
        (
            "ThreeDHighlight",
            light_pal.canvas_text,
            dark_pal.canvas_text,
        ),
        (
            "ThreeDLightShadow",
            light_pal.canvas_text,
            dark_pal.canvas_text,
        ),
        ("ThreeDShadow", light_pal.canvas_text, dark_pal.canvas_text),
        ("Window", light_pal.canvas, dark_pal.canvas),
        ("WindowFrame", light_pal.canvas_text, dark_pal.canvas_text),
        ("WindowText", light_pal.canvas_text, dark_pal.canvas_text),
    ];

    let env = Environment::full_cascade();
    let mut forced_env = Environment::full_cascade();
    forced_env.forced_colors = ForcedColorsPref::Active;

    for (kw, expected_light, expected_dark) in deprecated_cases {
        let light = resolve_full_with_env(
            &format!("div {{ color: {kw}; }}"),
            NodeFacts::new("div"),
            &Inherited::default(),
            None,
            &env,
        );
        assert_eq!(light.style.text.color, expected_light, "light `{kw}`");
        let dark = resolve_full_with_env(
            &format!("div {{ color-scheme: dark; color: {kw}; }}"),
            NodeFacts::new("div"),
            &Inherited::default(),
            None,
            &env,
        );
        assert_eq!(dark.style.text.color, expected_dark, "dark `{kw}`");
        let forced = resolve_full_with_env(
            &format!("div {{ color: {kw}; }}"),
            NodeFacts::new("div"),
            &Inherited::default(),
            None,
            &forced_env,
        );
        assert_eq!(
            forced.style.text.color, expected_light,
            "forced-colors must preserve deprecated system color `{kw}`"
        );
    }

    // `-webkit-link` & `-webkit-activelink`: scheme-sensitive, NOT preserved under forced-colors, rejected in CURRENT.
    let link_light = resolve_full_with_env(
        "div { color: -webkit-link; border-top-color: -webkit-activelink; }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(link_light.style.text.color, ColorRgba::new(0, 0, 238, 255));
    assert_eq!(
        link_light.computed_value("border-top-color"),
        "rgb(255, 0, 0)"
    );

    let link_dark = resolve_full_with_env(
        "div { color-scheme: dark; color: -webkit-link; border-top-color: -webkit-activelink; }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(
        link_dark.style.text.color,
        ColorRgba::new(158, 158, 255, 255)
    );
    assert_eq!(
        link_dark.computed_value("border-top-color"),
        "rgb(255, 158, 158)"
    );

    let link_forced = resolve_full_with_env(
        "div { color: -webkit-link; }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &forced_env,
    );
    assert_eq!(link_forced.style.text.color, light_pal.canvas_text);

    // Registered `@property <color>` using `-webkit-link` / `-webkit-activelink` must defer to element `color-scheme` and match `@container style(...)`.
    let sheet_prop_link = CompiledSheet::parse_css(
        r#"
            @property --c1 { syntax: "<color>"; inherits: false; initial-value: black; }
            @property --c2 { syntax: "<color>"; inherits: false; initial-value: black; }
            #p {
                container-type: inline-size;
                color-scheme: dark;
                --c1: -webkit-link;
                --c2: -webkit-activelink;
                color: var(--c1);
            }
            @container style(--c1: -webkit-link) {
                #ch { z-index: 5; }
            }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse registered webkit-link css");
    let mut link_tree = super::ElementTree::new();
    let p_id = link_tree
        .add_node(None, NodeFacts::new("div").with_id("p"))
        .expect("add p");
    let ch_id = link_tree
        .add_node(Some(p_id), NodeFacts::new("div").with_id("ch"))
        .expect("add ch");
    let link_tree = std::sync::Arc::new(link_tree);
    let link_layers = StyleLayers {
        utilities: &[&sheet_prop_link],
        ..StyleLayers::EMPTY
    };
    let p_trace = Resolve::resolve_layers_with_trace(
        &link_layers,
        &Facts::in_tree(std::sync::Arc::clone(&link_tree), p_id),
        &Inherited::default(),
        None,
        &env,
    )
    .expect("resolve p");
    assert_eq!(p_trace.computed_value("--c1"), "rgb(158, 158, 255)");
    assert_eq!(p_trace.computed_value("--c2"), "rgb(255, 158, 158)");
    assert_eq!(p_trace.computed_value("color"), "rgb(158, 158, 255)");
    let ch_inherited = Inherited::from_parent(&p_trace.style);
    let ch_trace = Resolve::resolve_layers_with_trace(
        &link_layers,
        &Facts::in_tree(link_tree, ch_id),
        &ch_inherited,
        Some(&p_trace.style),
        &env,
    )
    .expect("resolve ch");
    assert_eq!(ch_trace.computed_value("z-index"), "5");

    for webkit_kw in ["-webkit-link", "-webkit-activelink"] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css("color", webkit_kw)
                .is_err(),
            "`{webkit_kw}` must be rejected under CapabilityMatrix::CURRENT"
        );
    }
    // Unsupported legacy webkit color keywords remain unsupported even in FULL_CASCADE.
    let unsupported_probe = resolve_full_with_env(
        r#"
            @supports (color: -webkit-focus-ring-color) { div { z-index: 1; } }
            @supports (color: -webkit-text) { div { order: 1; } }
            @supports (color: -webkit-link) and (color: -webkit-activelink) { div { flex-grow: 5; } }
        "#,
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(unsupported_probe.computed_value("z-index"), "auto");
    assert_eq!(unsupported_probe.computed_value("order"), "0");
    assert_eq!(unsupported_probe.computed_value("flex-grow"), "5");

    // Ensure `font: menu` system-font shorthand still works alongside `Menu` system color.
    let font_menu = resolve_full_with_env(
        "div { font: menu; color: Menu; }",
        NodeFacts::new("div"),
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(font_menu.computed_value("font-size"), "12px");
    assert_eq!(font_menu.style.text.color, light_pal.canvas);
}

#[test]
fn namespace_selectors_element_and_attribute_matching_and_specificity() {
    // Specificity checks.
    assert_eq!(
        parse_selector_list("*|div", SelectorProfile::FullCascade)
            .unwrap()
            .max_specificity()
            .as_array(),
        [0, 0, 1]
    );
    assert_eq!(
        parse_selector_list("*|*", SelectorProfile::FullCascade)
            .unwrap()
            .max_specificity()
            .as_array(),
        [0, 0, 0]
    );
    assert_eq!(
        parse_selector_list("|div", SelectorProfile::FullCascade)
            .unwrap()
            .max_specificity()
            .as_array(),
        [0, 0, 1]
    );
    assert_eq!(
        parse_selector_list("|*", SelectorProfile::FullCascade)
            .unwrap()
            .max_specificity()
            .as_array(),
        [0, 0, 0]
    );
    assert!(parse_selector_list("* |div", SelectorProfile::FullCascade).is_ok());

    // Malformed / undeclared namespace selectors must fail to parse.
    for bad in [
        "foo|div",
        "foo|*",
        "div|span",
        "[foo|data-x]",
        "*|#id",
        "*| div",
        "| *",
        "[*| data-x]",
        "[| data-x]",
        "[*|*]",
    ] {
        assert!(
            parse_selector_list(bad, SelectorProfile::FullCascade).is_err(),
            "`{bad}` must fail parsing"
        );
    }

    // Restricted profile rejects all namespace prefixes and FullCascade-only selectors even with `allow_nesting_selector: true`,
    // while still routing deferred S03 pseudo-elements like `&::before` to `Deferred(S03)`.
    for restricted_bad in [
        "*|view",
        "*|*",
        "|view",
        "|*",
        "[*|data-x]",
        "[|data-x]",
        "[lang|=en]",
        ":lang(en)",
        ":popover-open",
        ":defined",
        "::marker",
    ] {
        assert!(
            parse_selector_list(restricted_bad, SelectorProfile::Restricted).is_err(),
            "`{restricted_bad}` must be rejected in Restricted"
        );
        assert!(
            CapabilityMatrix::CURRENT
                .check_selector_css(&format!("&{restricted_bad}"), true)
                .is_err()
                && CapabilityMatrix::CURRENT
                    .check_selector_css(&format!("&:is({restricted_bad})"), true)
                    .is_err(),
            "`{restricted_bad}` must be rejected by CURRENT even with nesting allowed"
        );
    }
    let before_err = CapabilityMatrix::CURRENT
        .check_selector_css("&::before", true)
        .expect_err("&::before should defer to S03");
    assert!(matches!(
        before_err.status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));

    // End-to-end matching + `@supports selector(...)` + `[lang|=en]` non-regression.
    let env = Environment::full_cascade();
    let node = NodeFacts::new("div")
        .with_attr("data-x", "Alpha")
        .with_attr("lang", "en-US");
    let trace = resolve_full_with_env(
        r#"
            *|div { z-index: 1; }
            *|* { order: 2; }
            |div { z-index: 99; }
            |* { order: 99; }
            [*|data-x] { flex-grow: 3; }
            [|data-x="alpha" i] { flex-shrink: 4; }
            [lang|=en] { column-count: 5; }
            @supports selector(*|div) and selector(*|*) and selector(|div) and selector([*|data-x])
                  and selector([|data-x]) and (not selector(foo|div)) and (not selector(*|#id)) {
                div { tab-size: 6; }
            }
        "#,
        node,
        &Inherited::default(),
        None,
        &env,
    );
    assert_eq!(trace.computed_value("z-index"), "1");
    assert_eq!(trace.computed_value("order"), "2");
    assert_eq!(trace.computed_value("flex-grow"), "3");
    assert_eq!(trace.computed_value("flex-shrink"), "4");
    assert_eq!(trace.computed_value("column-count"), "5");
    assert_eq!(trace.computed_value("tab-size"), "6");
}

#[test]
fn current_rejects_deprecated_system_colors_tier_c_items_print_media_and_runtime_typed_bypasses() {
    use zenui_css::at_rule::{MediaQuery, MediaQueryList, MediaType, SupportsCondition};
    use zenui_css::parser::RuleCondition;

    const DEPRECATED_SYSTEM_COLORS: [&str; 23] = [
        "ActiveBorder",
        "ActiveCaption",
        "AppWorkspace",
        "Background",
        "ButtonHighlight",
        "ButtonShadow",
        "CaptionText",
        "InactiveBorder",
        "InactiveCaption",
        "InactiveCaptionText",
        "InfoBackground",
        "InfoText",
        "Menu",
        "MenuText",
        "Scrollbar",
        "ThreeDDarkShadow",
        "ThreeDFace",
        "ThreeDHighlight",
        "ThreeDLightShadow",
        "ThreeDShadow",
        "Window",
        "WindowFrame",
        "WindowText",
    ];
    for kw in DEPRECATED_SYSTEM_COLORS {
        let err = CapabilityMatrix::CURRENT
            .check_declaration_css("color", kw)
            .expect_err("deprecated Appendix A system color must fail CURRENT");
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{kw}` should be Unsupported in CURRENT, got {err:?}"
        );
        // Round-trip via `Decl::parse_inline` + `Value::to_css_value` must preserve deprecated spelling.
        let parsed_decls = super::Decl::parse_inline(&format!("color: {kw}")).expect("parse decl");
        let css_val = parsed_decls[0].value.to_css_value();
        assert!(
            CapabilityMatrix::CURRENT
                .check_substituted_property_value(super::StandardProperty::Color, &css_val, kw)
                .is_err(),
            "compacted Decl for `{kw}` must still fail CURRENT"
        );
        assert!(
            !CapabilityMatrix::CURRENT
                .evaluate_supports_css(&format!("(color: {kw})"))
                .expect("supports eval"),
            "`@supports (color: {kw})` must evaluate false in CURRENT"
        );
        assert!(
            CompiledSheet::parse_css(
                &format!("view {{ color: {kw}; }}"),
                CapabilityMatrix::CURRENT
            )
            .is_err(),
            "stylesheet with `{kw}` must fail CURRENT"
        );
        assert!(
            CompiledSheet::parse_css(
                &format!(
                    "@property --c {{ syntax: \"<color>\"; inherits: false; initial-value: {kw}; }}"
                ),
                CapabilityMatrix::CURRENT,
            )
            .is_err(),
            "`@property` initial-value `{kw}` must fail CURRENT"
        );
        for nested in [
            format!("color-mix(in oklab, {kw} 50%, red)"),
            format!("light-dark({kw}, red)"),
            format!("rgb(from {kw} r g b)"),
        ] {
            assert!(
                CapabilityMatrix::CURRENT
                    .check_declaration_css("color", &nested)
                    .is_err(),
                "nested `{nested}` must fail CURRENT"
            );
        }
    }

    // Modern CSS Color 4 system colors (including mixed ASCII case) remain accepted in CURRENT.
    for modern in [
        "Canvas",
        "CanvasText",
        "LinkText",
        "VisitedText",
        "ActiveText",
        "ButtonFace",
        "ButtonText",
        "ButtonBorder",
        "Field",
        "FieldText",
        "Highlight",
        "HighlightText",
        "SelectedItem",
        "SelectedItemText",
        "Mark",
        "MarkText",
        "GrayText",
        "AccentColor",
        "AccentColorText",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css("color", modern)
                .is_ok(),
            "modern system color `{modern}` must pass CURRENT"
        );
        let parsed_decls =
            super::Decl::parse_inline(&format!("color: {modern}")).expect("parse modern decl");
        let css_val = parsed_decls[0].value.to_css_value();
        assert!(
            CapabilityMatrix::CURRENT
                .check_substituted_property_value(super::StandardProperty::Color, &css_val, modern)
                .is_ok(),
            "compacted Decl for modern `{modern}` must pass CURRENT"
        );
    }

    // Runtime `@property` & `attr(... type(<color>))` validation respects `env.capability`:
    // under `CURRENT`, deprecated Appendix A colors and `-webkit-link` fail syntax validation
    // and fall back instead of bypassing `CURRENT` through eager `rgb(...)` formatting.
    let current_env = Environment::new();
    let runtime_sheet = CompiledSheet::parse_css(
        r#"
            @property --c1 { syntax: "<color>"; inherits: false; initial-value: rgb(1, 2, 3); }
            @property --c2 { syntax: "<color>"; inherits: false; initial-value: rgb(4, 5, 6); }
            view {
                --c1: ActiveBorder;
                --c2: -webkit-link;
                --c3: attr(data-c type(<color>), rgb(7, 8, 9));
                color: var(--c1);
                background-color: var(--c2);
                border-color: var(--c3);
            }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .expect("CURRENT sheet with var()/attr() parses");
    let current_layers = StyleLayers {
        utilities: &[&runtime_sheet],
        ..StyleLayers::EMPTY
    };
    let current_trace = Resolve::resolve_layers_with_trace(
        &current_layers,
        &Facts::standalone(NodeFacts::new("view").with_attr("data-c", "ActiveBorder")),
        &Inherited::root(&current_env),
        None,
        &current_env,
    )
    .expect("resolve under CURRENT");
    assert_eq!(current_trace.style.text.color, ColorRgba::new(1, 2, 3, 255));
    assert_eq!(
        current_trace.style.paint.background_color,
        ColorRgba::new(4, 5, 6, 255)
    );
    assert_eq!(
        current_trace.style.paint.border_color.top,
        ColorRgba::new(7, 8, 9, 255)
    );
    // Contrast with FULL_CASCADE: the exact same sheet resolves `ActiveBorder` and `-webkit-link`.
    let full_env = Environment::full_cascade();
    let full_trace = Resolve::resolve_layers_with_trace(
        &current_layers,
        &Facts::standalone(NodeFacts::new("view").with_attr("data-c", "ActiveBorder")),
        &Inherited::root(&full_env),
        None,
        &full_env,
    )
    .expect("resolve under FULL_CASCADE");
    assert_eq!(
        full_trace.style.text.color,
        SystemColorPalette::light().canvas_text
    );
    assert_eq!(
        full_trace.style.paint.background_color,
        ColorRgba::new(0, 0, 238, 255)
    );
    assert_eq!(
        full_trace.style.paint.border_color.top,
        SystemColorPalette::light().canvas_text
    );

    // Permanent non-goal properties and `calc-size()` classify as `Unsupported` (not `Deferred`).
    for prop in [
        "animation-timeline",
        "animation-range",
        "animation-range-start",
        "animation-range-end",
        "interpolate-size",
    ] {
        assert!(
            matches!(
                CapabilityMatrix::CURRENT.property_name_status(prop),
                CapabilityStatus::Unsupported { .. }
            ),
            "`{prop}` must be Unsupported in CURRENT"
        );
    }
    for size_prop in ["width", "height", "min-width", "max-width"] {
        let err = CapabilityMatrix::CURRENT
            .check_declaration_css(size_prop, "calc-size(auto, size + 10px)")
            .expect_err("calc-size must fail CURRENT");
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{size_prop}: calc-size(...)` must be Unsupported in CURRENT, got {err:?}"
        );
    }

    // Print and non-desktop `@media` types and AST-level FullCascade `@supports` nodes fail CURRENT.
    for print_mq in ["print", "not print", "print and (width >= 40rem)"] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_media_query_css(print_mq)
                .is_err(),
            "`@media {print_mq}` must fail CURRENT"
        );
        assert!(
            CompiledSheet::parse_css(
                &format!("@media {print_mq} {{ view {{ display: flex; }} }}"),
                CapabilityMatrix::CURRENT,
            )
            .is_err(),
            "stylesheet with `@media {print_mq}` must fail CURRENT"
        );
    }
    for media_type in [MediaType::Print, MediaType::Other] {
        let ast_media = RuleCondition::Media(MediaQueryList {
            queries: vec![MediaQuery {
                negated: false,
                media_type: Some(media_type),
                features: Vec::new(),
                condition: None,
            }],
        });
        assert!(
            CapabilityMatrix::CURRENT
                .check_rule_condition(&ast_media)
                .is_err(),
            "AST MediaType::{media_type:?} must fail CURRENT"
        );
    }
    for bad_supports in [
        SupportsCondition::FontTech("color-colrv1".to_owned()),
        SupportsCondition::FontFormat("woff2".to_owned()),
        SupportsCondition::GeneralEnclosed,
        SupportsCondition::Not(Box::new(SupportsCondition::FontTech(
            "variations".to_owned(),
        ))),
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_rule_condition(&RuleCondition::Supports(bad_supports))
                .is_err(),
            "AST FullCascade-only SupportsCondition must fail CURRENT"
        );
    }

    // Hardened `check_lowered_selector_css`: rejects FullCascade-only AST nodes while permitting
    // Tailwind structural `:is()`/`:where()` wrappers over valid ZenUI primitives.
    for bad_sel in [
        "*|view",
        "|view",
        "div",
        "[*|data-x]",
        "[|data-x]",
        ":dir(up)",
        ":nth-child(2n of .a)",
        ".open\\:flex:is([open], :popover-open, :open)",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_lowered_selector_css(bad_sel)
                .is_err(),
            "lowered selector `{bad_sel}` must fail CURRENT"
        );
    }
    for ok_sel in [
        ":is(.a > *)",
        ":is(:where(.group):hover .a)",
        ".a:where(:dir(ltr), [dir=\"ltr\"], [dir=\"ltr\"] *)",
        ".a:is([inert], [inert] *)",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_lowered_selector_css(ok_sel)
                .is_ok(),
            "valid lowered selector `{ok_sel}` must pass CURRENT"
        );
    }
}

#[test]
fn class_token_sheet_saturation_surfaces_explicit_compose_capacity_error() {
    let mut pool = std::collections::HashMap::new();
    let s1 = super::Sheet::interned_class_tokens_in_for_test(&mut pool, &["flex"], 2);
    let s2 = super::Sheet::interned_class_tokens_in_for_test(&mut pool, &["p-4"], 2);
    let s1_dup = super::Sheet::interned_class_tokens_in_for_test(&mut pool, &["flex"], 2);
    assert!(std::ptr::eq(s1, s1_dup));
    assert!(!s1.is_capacity_exceeded());
    assert!(!s2.is_capacity_exceeded());

    // Beyond the cap, saturation produces the dedicated overflow sentinel (never `&Sheet::EMPTY`),
    // and `Compose::run` / `StyleSet::try_intern` explicitly report `ClassSheetCapacity`.
    let overflow = super::Sheet::interned_class_tokens_in_for_test(&mut pool, &["gap-2"], 2);
    assert!(overflow.is_capacity_exceeded());
    assert!(!std::ptr::eq(overflow, &super::Sheet::EMPTY));
    assert!(overflow.tokens().is_none());
    assert!(!overflow.is_scope());

    let compose_err = super::Compose::run(super::ComposeInput::new().with_caller(overflow))
        .expect_err("Compose::run must reject overflow class token sheet rather than drop classes");
    assert_eq!(
        compose_err,
        super::StyleSetInternError::ClassSheetCapacity {
            limit: super::MAX_INTERNED_CLASS_SHEETS,
        }
    );
}

#[test]
fn current_blocks_full_cascade_length_units_in_runtime_property_and_attr_syntax() {
    let css = r#"
        @property --l { syntax: "<length>"; inherits: false; initial-value: 2px; }
        @property --lp { syntax: "<length-percentage>"; inherits: false; initial-value: 3px; }
        @property --ok { syntax: "<length>"; inherits: false; initial-value: 1px; }
        @property --list { syntax: "<length>+"; inherits: false; initial-value: 4px; }
        view {
            --l: 10ch;
            --lp: 5cqw;
            --ok: 2rem;
            --list: 10px 2ch;
            --a: attr(data-w type(<length>), 7px);
            width: var(--l);
            height: var(--lp);
            min-width: var(--ok);
            max-width: var(--a);
            padding-left: var(--list);
        }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT)
        .expect("CURRENT sheet with var()/attr() parses");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let facts = Facts::standalone(NodeFacts::new("view").with_attr("data-w", "10lh"));

    let cur_env = Environment::new();
    let cur_trace = Resolve::resolve_layers_with_trace(
        &layers,
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect("resolve CURRENT");
    assert_eq!(cur_trace.computed_value("width"), "2px");
    assert_eq!(cur_trace.computed_value("height"), "3px");
    assert_eq!(cur_trace.computed_value("min-width"), "32px");
    assert_eq!(cur_trace.computed_value("max-width"), "7px");
    assert_eq!(cur_trace.computed_value("padding-left"), "4px");

    // Same sheet under FULL_CASCADE accepts `ch`, `cqw`, `lh`, and `<length>+`.
    let full_env = Environment::full_cascade();
    let full_trace = Resolve::resolve_layers_with_trace(
        &layers,
        &facts,
        &Inherited::root(&full_env),
        None,
        &full_env,
    )
    .expect("resolve FULL_CASCADE");
    assert_eq!(full_trace.computed_value("width"), "80px");
    assert_eq!(full_trace.computed_value("height"), "51.2px");
    assert_eq!(full_trace.computed_value("min-width"), "32px");
    assert_eq!(full_trace.computed_value("max-width"), "192px");
}

#[test]
fn current_blocks_css_wide_keywords_resetting_to_unsupported_or_deferred_initials() {
    for kw in ["initial", "unset", "revert", "revert-layer"] {
        let disp_err = CapabilityMatrix::CURRENT
            .check_declaration_css("display", kw)
            .expect_err("display wide reset must fail CURRENT");
        assert!(
            matches!(disp_err.status, CapabilityStatus::Unsupported { .. }),
            "`display: {kw}` expected Unsupported, got {disp_err:?}"
        );
        assert!(
            !CapabilityMatrix::CURRENT
                .evaluate_supports_css(&format!("(display: {kw})"))
                .expect("supports")
        );

        for prop in ["container-type", "container", "flex"] {
            let err = CapabilityMatrix::CURRENT
                .check_declaration_css(prop, kw)
                .expect_err("S02-initial wide reset must fail CURRENT");
            assert!(
                matches!(err.status, CapabilityStatus::Deferred { step: "S02", .. }),
                "`{prop}: {kw}` expected Deferred(S02), got {err:?}"
            );
        }

        for prop in ["transition-property", "transition"] {
            let err = CapabilityMatrix::CURRENT
                .check_declaration_css(prop, kw)
                .expect_err("S06-initial wide reset must fail CURRENT");
            assert!(
                matches!(err.status, CapabilityStatus::Deferred { step: "S06", .. }),
                "`{prop}: {kw}` expected Deferred(S06), got {err:?}"
            );
        }

        // FULL_CASCADE continues to accept all CSS-wide keywords.
        for prop in [
            "display",
            "container-type",
            "container",
            "flex",
            "transition-property",
            "transition",
        ] {
            assert!(
                CapabilityMatrix::FULL_CASCADE
                    .check_declaration_css(prop, kw)
                    .is_ok(),
                "`{prop}: {kw}` must remain valid in FULL_CASCADE"
            );
        }
    }

    // `inherit` remains valid on all 7 properties; for inherited `cursor`, only `initial` is blocked.
    for prop in [
        "display",
        "container-type",
        "container",
        "flex",
        "cursor",
        "transition-property",
        "transition",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css(prop, "inherit")
                .is_ok(),
            "`{prop}: inherit` must pass CURRENT"
        );
    }
    assert!(matches!(
        CapabilityMatrix::CURRENT
            .check_declaration_css("cursor", "initial")
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    for ok_cursor in ["unset", "revert", "revert-layer"] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css("cursor", ok_cursor)
                .is_ok(),
            "inherited `cursor: {ok_cursor}` must pass CURRENT"
        );
    }

    // Post-`var()` substitution under CURRENT triggers IACVT instead of resetting to blocked initial values.
    let env = Environment::new();
    let var_sheet = CompiledSheet::parse_css(
        r#"
            view {
                --d: revert;
                --ct: initial;
                --f: revert;
                --cur: initial;
                --tp: unset;
                display: flex;
                display: var(--d);
                container-type: inline-size;
                container-type: var(--ct);
                flex: 1;
                flex: var(--f);
                cursor: pointer;
                cursor: var(--cur);
                transition-property: none;
                transition-property: var(--tp);
            }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .expect("var() sheet parses under CURRENT");
    let layers = StyleLayers {
        utilities: &[&var_sheet],
        ..StyleLayers::EMPTY
    };
    let trace = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("view")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve var() under CURRENT");
    for prop in [
        "display",
        "container-type",
        "flex-grow",
        "cursor",
        "transition-property",
    ] {
        assert!(
            trace
                .properties
                .get(prop)
                .is_some_and(|t| t.invalid_at_computed_value_time),
            "`{prop}` should be marked IACVT when substituted with blocked CSS-wide keyword"
        );
    }
}

#[test]
fn current_resolve_rejects_unchecked_direct_decls_from_decl_parse_inline_and_full_sheets() {
    let base_sheet = CompiledSheet::parse_css(
        "view { color: rgb(0, 128, 0); display: flex; container-type: inline-size; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("base sheet");
    let unchecked_full_sheet = CompiledSheet::parse_css(
        "view { color: ActiveBorder; margin-top: 10px; display: inline; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("full sheet");
    let unchecked_inline: Vec<super::InlineDecl> = super::Decl::parse_inline(
        "color: ActiveBorder; display: inline; display: revert; margin-top: 10px; width: 10cqw; container-type: initial; flex: initial; direction: rtl;",
    )
    .expect("parse unchecked inline decls")
    .into_iter()
    .map(super::InlineDecl::from_decl)
    .collect();

    let layers = StyleLayers {
        base: &[&base_sheet],
        utilities: &[&unchecked_full_sheet],
        inline: &unchecked_inline,
        ..StyleLayers::EMPTY
    };
    let facts = Facts::standalone(NodeFacts::new("view"));

    let cur_env = Environment::new();
    let cur_trace = Resolve::resolve_layers_with_trace(
        &layers,
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect("resolve under CURRENT");
    assert_eq!(cur_trace.style.text.color, ColorRgba::new(0, 128, 0, 255));
    assert_eq!(cur_trace.computed_value("display"), "flex");
    assert_eq!(cur_trace.computed_value("container-type"), "inline-size");
    assert_eq!(cur_trace.computed_value("margin-top"), "0px");
    assert_eq!(cur_trace.computed_value("width"), "auto");
    assert_eq!(cur_trace.computed_value("direction"), "ltr");

    // Same layers under FULL_CASCADE apply the unchecked declarations.
    let full_env = Environment::full_cascade();
    let full_trace = Resolve::resolve_layers_with_trace(
        &layers,
        &facts,
        &Inherited::root(&full_env),
        None,
        &full_env,
    )
    .expect("resolve under FULL_CASCADE");
    assert_eq!(
        full_trace.style.text.color,
        SystemColorPalette::light().canvas_text
    );
    assert_eq!(full_trace.computed_value("margin-top"), "10px");
    assert_eq!(full_trace.computed_value("width"), "102.4px");
    assert_eq!(full_trace.computed_value("container-type"), "normal");
    assert_eq!(full_trace.computed_value("direction"), "rtl");
}
