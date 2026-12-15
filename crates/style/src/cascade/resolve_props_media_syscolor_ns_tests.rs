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
