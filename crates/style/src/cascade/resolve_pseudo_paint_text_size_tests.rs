//! 遗留单冒号伪元素、SVG `<paint>` 回退、OpenType/标志位规范序、`animation-range` `scroll`、
//! `text-overflow: <string>`、`text-indent` 修饰关键字与 `stretch` 盒尺寸 Chrome 158 核对回归测试。

use std::sync::Arc;

use super::{
    CapabilityError, CapabilityMatrix, CapabilityStatus, CascadePseudoElement, CompiledSheet,
    ElementTree, Environment, Facts, Inherited, NodeFacts, Resolve, SizeValue, StyleLayers,
};

fn resolve_full_standalone(css: &str, node: NodeFacts, env: &Environment) -> super::ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(node),
        &Inherited::root(env),
        None,
        env,
    )
    .unwrap()
}

fn resolve_parent_child(
    css: &str,
    parent_node: NodeFacts,
    child_node: NodeFacts,
    env: &Environment,
) -> (super::ResolveTrace, super::ResolveTrace) {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let p_id = tree.add_node(None, parent_node).unwrap();
    let c_id = tree.add_node(Some(p_id), child_node).unwrap();
    let tree = Arc::new(tree);

    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), p_id),
        &Inherited::root(env),
        None,
        env,
    )
    .unwrap();
    let c_inherited = Inherited::from_parent(&p_tr.style);
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, c_id),
        &c_inherited,
        Some(&p_tr.style),
        env,
    )
    .unwrap();
    (p_tr, c_tr)
}

#[test]
fn legacy_single_colon_pseudo_elements_match_specificity_nesting_and_supports() {
    let env = Environment::full_cascade();

    for q in [
        "selector(:before)",
        "selector(:after)",
        "selector(:first-line)",
        "selector(:first-letter)",
        "selector(:BEFORE)",
        "selector(:hover:before)",
        "selector(:before::marker)",
        "selector(::part(x):before)",
        "selector(::part(x):hover:before)",
        "selector(::slotted(div):before)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(q),
            Ok(true),
            "@supports `{q}`"
        );
    }
    for rejected in [
        "selector(:is(:before))",
        "selector(:where(:before))",
        "selector(:not(:before))",
        "selector(:has(:before))",
        "selector(:before:hover)",
        "selector(:placeholder)",
        "selector(:selection)",
        "selector(:marker)",
        "selector(:before())",
        "selector(::slotted(div):first-line)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(rejected),
            Ok(false),
            "@supports rejected `{rejected}`"
        );
    }

    // 精确特异性 `[0, 0, 1]`、顺序平手覆盖与 CSS Nesting `&:before` / `:before`。
    let css = ".spec::before { color: rgb(255, 0, 0); }\n\
               div:before { color: rgb(0, 0, 255); }\n\
               .tie::before { background-color: rgb(255, 0, 0); }\n\
               .tie:before { background-color: rgb(0, 128, 0); }\n\
               .nest { &:before { border-top-color: rgb(11, 22, 33); } }\n\
               .nest-desc { :after { color: rgb(44, 55, 66); } }\n\
               @supports selector(:before) { .ok { opacity: 0.5; } }";
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(None, NodeFacts::new("div").with_class("nest-desc"))
        .unwrap();
    let target = tree
        .add_node(
            Some(parent),
            NodeFacts::new("div")
                .with_class("spec")
                .with_class("tie")
                .with_class("nest")
                .with_class("ok"),
        )
        .unwrap();
    let tree = Arc::new(tree);

    let before_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), target)
            .with_pseudo_element(Some(CascadePseudoElement::Before)),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    // `.spec::before` (0,1,1) beats later `div:before` (0,0,2).
    assert_eq!(before_tr.computed_value("color"), "rgb(255, 0, 0)");
    // `.tie:before` ties `.tie::before` at (0,1,1) and wins by source order.
    assert_eq!(
        before_tr.computed_value("background-color"),
        "rgb(0, 128, 0)"
    );
    assert_eq!(
        before_tr.computed_value("border-top-color"),
        "rgb(11, 22, 33)"
    );

    let after_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), target)
            .with_pseudo_element(Some(CascadePseudoElement::After)),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(after_tr.computed_value("color"), "rgb(44, 55, 66)");

    let elem_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, target),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(elem_tr.computed_value("opacity"), "0.5");
}

#[test]
fn svg_fill_and_stroke_url_fallback_supports_current_color_inheritance_and_tainting() {
    let env = Environment::full_cascade();

    for ok in [
        "(fill: url(#g) red)",
        "(stroke: url(#g) none)",
        "(fill: url(#g) currentcolor)",
        "(fill: url() red)",
        "(stroke: url(\"\") currentcolor)",
        "(fill: URL(#g) NONE)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(ok),
            Ok(true),
            "@supports `{ok}`"
        );
    }
    for bad in [
        "(fill: url(#g) context-fill)",
        "(stroke: url(#g) context-stroke)",
        "(fill: url(#a) url(#b))",
        "(fill: url(#g) red blue)",
        "(fill: red url(#g))",
        "(fill: none url(#g))",
        "(fill: url(\"#g\" extra) red)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "@supports rejected `{bad}`"
        );
    }

    // 1. 常规 `<url> <color>`、`<url> none`、空 `url()`、`var()` 与 `attr()` URL 污染。
    let tr = resolve_full_standalone(
        "#e {\n\
           --c: rgb(1, 2, 3);\n\
           --bad: 123px;\n\
           fill: url(#g) var(--c);\n\
           stroke: URL(#s) NONE;\n\
         }",
        NodeFacts::new("svg").with_id("e"),
        &env,
    );
    assert_eq!(tr.computed_value("fill"), "url(\"#g\") rgb(1, 2, 3)");
    assert_eq!(tr.computed_value("stroke"), "url(\"#s\") none");

    let iacvt_tr = resolve_full_standalone(
        "#e {\n\
           --bad: 123px;\n\
           fill: url(#g) red;\n\
           fill: url(#g) var(--bad);\n\
           stroke: attr(data-u url) red;\n\
         }",
        NodeFacts::new("svg").with_id("e").with_attr("data-u", "#x"),
        &env,
    );
    assert_eq!(iacvt_tr.computed_value("fill"), "rgb(0, 0, 0)");
    assert_eq!(iacvt_tr.computed_value("stroke"), "none");

    let attr_color_tr = resolve_full_standalone(
        "#e { fill: url(#g) attr(data-c type(<color>), red); }",
        NodeFacts::new("svg")
            .with_id("e")
            .with_attr("data-c", "green"),
        &env,
    );
    assert_eq!(
        attr_color_tr.computed_value("fill"),
        "url(\"#g\") rgb(0, 128, 0)"
    );

    // 2. 动态 `currentcolor` / `color-mix()` / `light-dark()` 跨父子继承。
    let (p_cc, c_cc) = resolve_parent_child(
        ".p { color: rgb(10, 20, 30); fill: url(#g) currentcolor; stroke: url(#s) color-mix(in srgb, currentcolor 50%, blue); }\n\
         .c { color: rgb(40, 50, 60); }",
        NodeFacts::new("g").with_class("p"),
        NodeFacts::new("path").with_class("c"),
        &env,
    );
    assert_eq!(p_cc.computed_value("fill"), "url(\"#g\") rgb(10, 20, 30)");
    assert_eq!(c_cc.computed_value("fill"), "url(\"#g\") rgb(40, 50, 60)");
    assert_eq!(
        p_cc.computed_value("stroke"),
        "url(\"#s\") color(srgb 0.0196078 0.0392157 0.558824)"
    );
    assert_eq!(
        c_cc.computed_value("stroke"),
        "url(\"#s\") color(srgb 0.0784314 0.0980392 0.617647)"
    );

    // `light-dark()` 在声明元素锁定方案分支，但选中的 `currentcolor` 仍在后代动态求值。
    let (p_ld, c_ld) = resolve_parent_child(
        ".p { color-scheme: light; color: rgb(10, 20, 30); fill: url(#g) light-dark(currentcolor, red); stroke: url(#s) light-dark(rgb(1, 2, 3), rgb(4, 5, 6)); }\n\
         .c { color-scheme: dark; color: rgb(50, 60, 70); }",
        NodeFacts::new("g").with_class("p"),
        NodeFacts::new("path").with_class("c"),
        &env,
    );
    assert_eq!(p_ld.computed_value("fill"), "url(\"#g\") rgb(10, 20, 30)");
    assert_eq!(c_ld.computed_value("fill"), "url(\"#g\") rgb(50, 60, 70)");
    assert_eq!(p_ld.computed_value("stroke"), "url(\"#s\") rgb(1, 2, 3)");
    assert_eq!(c_ld.computed_value("stroke"), "url(\"#s\") rgb(1, 2, 3)");

    // 显式 `inherit` 与 `initial` 复位。
    let (_, c_reset) = resolve_parent_child(
        ".p { fill: url(#g) red; stroke: url(#s) none; }\n\
         .c { fill: initial; stroke: inherit; }",
        NodeFacts::new("g").with_class("p"),
        NodeFacts::new("path").with_class("c"),
        &env,
    );
    assert_eq!(c_reset.computed_value("fill"), "rgb(0, 0, 0)");
    assert_eq!(c_reset.computed_value("stroke"), "url(\"#s\") none");
}

#[test]
fn font_settings_dedup_sort_and_canonical_flag_ordering_match_chrome_158() {
    let env = Environment::full_cascade();

    let (p_tr, c_tr) = resolve_parent_child(
        ".p {\n\
           font-feature-settings: \"smcp\" 1, \"kern\" 0, \"liga\" 1, \"kern\" on, \"aalt\" 1, \"AALT\" 2, \"dlig\" calc(1 + 1);\n\
           font-variation-settings: \"wght\" 400, \"slnt\" -10, \"wght\" calc(400 + 300), \"aalt\" 1, \"AALT\" 2, \"opsz\" 12;\n\
           font-variant-numeric: slashed-zero ordinal stacked-fractions tabular-nums oldstyle-nums;\n\
           text-decoration-line: blink line-through overline underline;\n\
           touch-action: pinch-zoom pan-y pan-x;\n\
         }\n\
         .c { touch-action: pan-down pan-right pinch-zoom; }",
        NodeFacts::new("div").with_class("p"),
        NodeFacts::new("span").with_class("c"),
        &env,
    );
    assert_eq!(
        p_tr.computed_value("font-feature-settings"),
        "\"AALT\" 2, \"aalt\", \"dlig\" 2, \"kern\", \"liga\", \"smcp\""
    );
    assert_eq!(
        c_tr.computed_value("font-feature-settings"),
        "\"AALT\" 2, \"aalt\", \"dlig\" 2, \"kern\", \"liga\", \"smcp\""
    );
    assert_eq!(
        p_tr.computed_value("font-variation-settings"),
        "\"AALT\" 2, \"aalt\" 1, \"opsz\" 12, \"slnt\" -10, \"wght\" 700"
    );
    assert_eq!(
        c_tr.computed_value("font-variation-settings"),
        "\"AALT\" 2, \"aalt\" 1, \"opsz\" 12, \"slnt\" -10, \"wght\" 700"
    );
    assert_eq!(
        p_tr.computed_value("font-variant-numeric"),
        "oldstyle-nums tabular-nums stacked-fractions ordinal slashed-zero"
    );
    assert_eq!(
        c_tr.computed_value("font-variant-numeric"),
        "oldstyle-nums tabular-nums stacked-fractions ordinal slashed-zero"
    );
    assert_eq!(
        p_tr.computed_value("text-decoration-line"),
        "underline overline line-through blink"
    );
    assert_eq!(p_tr.computed_value("touch-action"), "manipulation");
    assert_eq!(
        c_tr.computed_value("touch-action"),
        "pan-right pan-down pinch-zoom"
    );
}

#[test]
fn animation_range_scroll_text_overflow_string_text_indent_flags_and_stretch_match_chrome_158() {
    let env = Environment::full_cascade();

    // 1. `animation-range` / `animation-range-start` / `animation-range-end` 的 `scroll` 范围名。
    for ok in [
        "(animation-range-start: scroll)",
        "(animation-range-end: scroll 90%)",
        "(animation-range: scroll 10% exit 90%)",
        "(animation-range: scroll)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(ok),
            Ok(true),
            "@supports `{ok}`"
        );
    }
    for bad in [
        "(animation-range-start: view)",
        "(animation-range-start: 10% scroll)",
        "(animation-range: scroll 10% scroll 90% 50%)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "@supports rejected `{bad}`"
        );
    }
    for (val, want_start, want_end) in [
        ("scroll", "scroll", "scroll"),
        ("scroll 0%", "scroll", "scroll"),
        ("scroll 10%", "scroll 10%", "scroll"),
        ("scroll 10% 90%", "scroll 10%", "90%"),
        ("scroll 10% exit 90%", "scroll 10%", "exit 90%"),
        ("scroll normal", "scroll", "normal"),
        ("normal scroll 90%", "normal", "scroll 90%"),
        ("scroll 10% scroll 90%", "scroll 10%", "scroll 90%"),
        (
            "scroll calc(10% + 5px) 90%",
            "scroll calc(10% + 5px)",
            "90%",
        ),
        (
            "scroll, entry 20% exit 80%",
            "scroll, entry 20%",
            "scroll, exit 80%",
        ),
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ animation-range: {val}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(
            tr.computed_value("animation-range-start"),
            want_start,
            "`{val}`"
        );
        assert_eq!(
            tr.computed_value("animation-range-end"),
            want_end,
            "`{val}`"
        );
    }

    // 2. `text-overflow: <string>`（严格 1 值；拒绝 2 值与 `fade()`；`CURRENT` 归类 S03）。
    for ok in [
        "(text-overflow: \"...\")",
        "(text-overflow: \"\")",
        "(text-overflow: 'single')",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(ok),
            Ok(true),
            "@supports `{ok}`"
        );
    }
    for bad in [
        "(text-overflow: clip ellipsis)",
        "(text-overflow: \"...\" \"...\")",
        "(text-overflow: fade)",
        "(text-overflow: fade(10px))",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "@supports rejected `{bad}`"
        );
    }
    assert!(matches!(
        CapabilityMatrix::CURRENT.check_inline_style_css("text-overflow: \"...\""),
        Err(CapabilityError {
            status: CapabilityStatus::Deferred { step: "S08", .. },
            ..
        })
    ));
    assert!(matches!(
        CapabilityMatrix::CURRENT.check_inline_style_css("text-overflow: clip ellipsis"),
        Err(CapabilityError {
            status: CapabilityStatus::Unsupported { .. },
            ..
        })
    ));

    let (p_to, c_to) = resolve_parent_child(
        ".p { text-overflow: \"a\\\"b\\\\c\"; }\n.c { text-overflow: inherit; }",
        NodeFacts::new("div").with_class("p"),
        NodeFacts::new("div").with_class("c"),
        &env,
    );
    assert_eq!(p_to.computed_value("text-overflow"), "\"a\\\"b\\\\c\"");
    assert_eq!(c_to.computed_value("text-overflow"), "\"a\\\"b\\\\c\"");

    let attr_to = resolve_full_standalone(
        "#e { text-overflow: attr(data-s); }",
        NodeFacts::new("div")
            .with_id("e")
            .with_attr("data-s", "..."),
        &env,
    );
    assert_eq!(attr_to.computed_value("text-overflow"), "\"...\"");

    // 3. `text-indent` `hanging` / `each-line` 全排列、规范序与继承。
    for bad in [
        "(text-indent: hanging)",
        "(text-indent: each-line)",
        "(text-indent: hanging each-line)",
        "(text-indent: 10px hanging hanging)",
        "(text-indent: 10px each-line each-line)",
        "(text-indent: 10px hanging 20px)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "@supports rejected `{bad}`"
        );
    }
    for perm in [
        "10px hanging each-line",
        "10px each-line hanging",
        "hanging 10px each-line",
        "each-line 10px hanging",
        "hanging each-line 10px",
        "each-line hanging 10px",
        "10px HANGING EACH-LINE",
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ text-indent: {perm}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(
            tr.computed_value("text-indent"),
            "10px hanging each-line",
            "`{perm}`"
        );
    }
    let ti_zero = resolve_full_standalone(
        "#e { text-indent: 0 hanging; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(ti_zero.computed_value("text-indent"), "0px hanging");

    let (p_ti, c_ti) = resolve_parent_child(
        ".p { font-size: 20px; text-indent: 2em hanging each-line; }\n.c { font-size: 10px; }",
        NodeFacts::new("div").with_class("p"),
        NodeFacts::new("div").with_class("c"),
        &env,
    );
    assert_eq!(p_ti.computed_value("text-indent"), "40px hanging each-line");
    assert_eq!(c_ti.computed_value("text-indent"), "40px hanging each-line");

    let (_, c_ti_override) = resolve_parent_child(
        ".p { text-indent: 12px hanging each-line; }\n.c { text-indent: 15px; }",
        NodeFacts::new("div").with_class("p"),
        NodeFacts::new("div").with_class("c"),
        &env,
    );
    assert_eq!(c_ti_override.computed_value("text-indent"), "15px");

    // 4. `stretch`（12 盒尺寸属性 + `flex-basis` + `flex` 简写）与 `-webkit-fill-available`。
    for ok in [
        "(width: stretch)",
        "(height: stretch)",
        "(min-width: stretch)",
        "(max-width: stretch)",
        "(min-height: stretch)",
        "(max-height: stretch)",
        "(inline-size: stretch)",
        "(block-size: stretch)",
        "(min-inline-size: stretch)",
        "(max-inline-size: stretch)",
        "(min-block-size: stretch)",
        "(max-block-size: stretch)",
        "(flex-basis: stretch)",
        "(flex: 1 1 stretch)",
        "(flex: stretch)",
        "(flex: stretch 1 0)",
        "(width: -webkit-fill-available)",
        "(max-height: -webkit-fill-available)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(ok),
            Ok(true),
            "@supports `{ok}`"
        );
    }
    for bad in [
        "(flex-basis: -webkit-fill-available)",
        "(flex: 1 1 -webkit-fill-available)",
        "(column-width: stretch)",
        "(grid-template-columns: stretch)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "@supports rejected `{bad}`"
        );
    }

    let sz_tr = resolve_full_standalone(
        "#e {\n\
           width: stretch;\n\
           height: -webkit-fill-available;\n\
           min-width: stretch;\n\
           max-width: stretch;\n\
           min-height: -webkit-fill-available;\n\
           max-height: stretch;\n\
           flex: stretch 1 0;\n\
         }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(sz_tr.style.layout.width, SizeValue::Stretch);
    assert_eq!(sz_tr.style.layout.height, SizeValue::Stretch);
    assert_eq!(sz_tr.style.layout.min_width, SizeValue::Stretch);
    assert_eq!(sz_tr.style.layout.max_width, SizeValue::Stretch);
    assert_eq!(sz_tr.style.layout.min_height, SizeValue::Stretch);
    assert_eq!(sz_tr.style.layout.max_height, SizeValue::Stretch);
    assert_eq!(sz_tr.style.layout.flex_basis, SizeValue::Stretch);
    assert_eq!(sz_tr.computed_value("width"), "stretch");
    assert_eq!(sz_tr.computed_value("height"), "stretch");
    assert_eq!(sz_tr.computed_value("min-width"), "stretch");
    assert_eq!(sz_tr.computed_value("max-width"), "stretch");
    assert_eq!(sz_tr.computed_value("flex-grow"), "1");
    assert_eq!(sz_tr.computed_value("flex-shrink"), "0");
    assert_eq!(sz_tr.computed_value("flex-basis"), "stretch");

    // S02 在 `width`/`height`/`flex-basis` 上解锁 `stretch`；`min-*`/`max-*` 受 Taffy 0.15 `LengthPercentageAuto` 限制显式拒绝。
    for cur_ok in ["width: stretch", "flex: 1 1 stretch"] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_inline_style_css(cur_ok)
                .is_ok(),
            "CURRENT must allow `{cur_ok}` in S02"
        );
    }
    assert!(matches!(
        CapabilityMatrix::CURRENT.check_inline_style_css("max-width: stretch"),
        Err(CapabilityError {
            status: CapabilityStatus::Unsupported { .. },
            ..
        })
    ));
}

#[test]
fn content_normalizes_per_element_and_pseudo_element_target_and_preserves_eq() {
    use super::CascadePseudoElement;

    let env = Environment::full_cascade();
    let resolve_target = |css: &str, node: NodeFacts, pseudo: Option<CascadePseudoElement>| {
        let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
        let layers = StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        };
        Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(node).with_pseudo_element(pseudo),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap()
    };

    // 1. 普通元素：`undeclared` / `normal` / `none` / `initial` / `unset` / `revert-layer` / IACVT
    //    一律规范为 `"normal"`（`props.content == None`）且满足 `ComputedStyle::Eq`。
    let base_el = resolve_target("", NodeFacts::new("div").with_id("e"), None);
    assert_eq!(base_el.computed_value("content"), "normal");
    assert_eq!(base_el.style.props.content, None);
    for decl in [
        "content: normal;",
        "content: none;",
        "content: initial;",
        "content: unset;",
        "content: revert-layer;",
        "content: var(--missing);",
    ] {
        let tr = resolve_target(
            &format!("#e {{ {decl} }}"),
            NodeFacts::new("div").with_id("e"),
            None,
        );
        assert_eq!(tr.computed_value("content"), "normal", "element `{decl}`");
        assert_eq!(tr.style.props.content, None, "element props `{decl}`");
        assert_eq!(tr.style, base_el.style, "element Eq `{decl}`");
    }
    assert_eq!(
        resolve_target(
            r#"#e { content: ""; }"#,
            NodeFacts::new("div").with_id("e"),
            None
        )
        .computed_value("content"),
        "\"\""
    );
    assert_eq!(
        resolve_target(
            r#"#e { content: "hi"; }"#,
            NodeFacts::new("div").with_id("e"),
            None
        )
        .computed_value("content"),
        "\"hi\""
    );

    // 2. `::before` 与 `::after`：`undeclared` / `normal` / `none` / `initial` / `unset` / 空 `revert-layer` / IACVT
    //    一律规范为 `"none"`（`props.content == Some("none")`）且满足 `ComputedStyle::Eq`。
    for (pseudo, suffix) in [
        (CascadePseudoElement::Before, "::before"),
        (CascadePseudoElement::After, "::after"),
    ] {
        let base_pe = resolve_target("", NodeFacts::new("div").with_id("e"), Some(pseudo));
        assert_eq!(base_pe.computed_value("content"), "none");
        assert_eq!(base_pe.style.props.content.as_deref(), Some("none"));
        for decl in [
            "content: normal;",
            "content: none;",
            "content: initial;",
            "content: unset;",
            "content: revert-layer;",
            "content: var(--missing);",
        ] {
            let tr = resolve_target(
                &format!("#e{suffix} {{ {decl} }}"),
                NodeFacts::new("div").with_id("e"),
                Some(pseudo),
            );
            assert_eq!(tr.computed_value("content"), "none", "{suffix} `{decl}`");
            assert_eq!(
                tr.style.props.content.as_deref(),
                Some("none"),
                "{suffix} props `{decl}`"
            );
            assert_eq!(tr.style, base_pe.style, "{suffix} Eq `{decl}`");
        }
        let tr_rl = resolve_target(
            &format!(
                "@layer lo {{ #e{suffix} {{ content: \"lo\"; }} }} \
                 @layer hi {{ #e{suffix} {{ content: revert-layer; }} }}"
            ),
            NodeFacts::new("div").with_id("e"),
            Some(pseudo),
        );
        assert_eq!(tr_rl.computed_value("content"), "\"lo\"");
        let tr_empty = resolve_target(
            &format!("#e{suffix} {{ content: \"\"; }}"),
            NodeFacts::new("div").with_id("e"),
            Some(pseudo),
        );
        assert_eq!(tr_empty.computed_value("content"), "\"\"");
    }

    // 3. `::placeholder` 与 `::selection` 与普通元素一致：`undeclared` / `normal` / `none` 均规范为 `"normal"`。
    for (pseudo, suffix) in [
        (CascadePseudoElement::Placeholder, "::placeholder"),
        (CascadePseudoElement::Selection, "::selection"),
    ] {
        for css in [
            String::new(),
            format!("#e{suffix} {{ content: normal; }}"),
            format!("#e{suffix} {{ content: none; }}"),
        ] {
            let tr = resolve_target(&css, NodeFacts::new("input").with_id("e"), Some(pseudo));
            assert_eq!(tr.computed_value("content"), "normal", "{suffix} `{css}`");
        }
    }

    // 4. `content: inherit` 从普通元素（未声明/`normal`/`none`）继承至子元素保持 `"normal"`，
    //    继承至 `::before`/`::after` 按目标伪元素规范为 `"none"`。
    let inherit_css = r#"
        #p { content: none; }
        #c { content: inherit; }
        #p::before { content: inherit; }
        #p::after { content: inherit; }
    "#;
    let sheet = CompiledSheet::parse_css(inherit_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_id("p")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(p_tr.computed_value("content"), "normal");
    let p_inherited = Inherited::from_parent(&p_tr.style);
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("span").with_id("c")),
        &p_inherited,
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_tr.computed_value("content"), "normal");

    for pseudo in [CascadePseudoElement::Before, CascadePseudoElement::After] {
        let pe_tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_id("p"))
                .with_pseudo_element(Some(pseudo)),
            &p_inherited,
            Some(&p_tr.style),
            &env,
        )
        .unwrap();
        assert_eq!(pe_tr.computed_value("content"), "none");
    }
}

#[test]
fn resolve_current_gates_content_targets_and_pseudo_inline_layers() {
    use super::{Decl, InlineDecl, Parse, ParseInput, ResolveError};

    let env_current = Environment::new();
    let env_full = Environment::full_cascade();
    let view_facts = Facts::standalone(NodeFacts::new("view").with_class("box"));
    let root_cur = Inherited::root(&env_current);
    let root_full = Inherited::root(&env_full);

    // 1. `FULL_CASCADE` 编译的样式表在 `Environment::new()` (`CURRENT`) 下求值时，
    //    非纯 `::before`/`::after` 规则上的 `content` 一律返回 `CapabilityError`。
    for css in [
        r#".box { content: "x"; }"#,
        ".box { content: none; }",
        ".box { content: var(--c); }",
        r#".box::placeholder { content: "x"; }"#,
        r#".box::selection { content: "x"; }"#,
        r#".box::before, .other { content: "x"; }"#,
        ".box { content: inherit; }",
    ] {
        let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
        let layers = StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        };
        let err = Resolve::resolve_layers(&layers, &view_facts, &root_cur, None, &env_current)
            .expect_err(&format!("CURRENT resolve must reject `{css}`"));
        assert!(
            matches!(err, ResolveError::Capability(_)),
            "expected Capability error for `{css}`, got {err:?}"
        );
    }

    // 2. 纯 `::before`/`::after` 规则（含 `var()` 与 `@supports` 守卫）在 `CURRENT` 下正常通过并解析。
    let allowed_sheet = CompiledSheet::parse_css(
        r#"
            .box { --c: "ok"; }
            .box::before { content: "pre"; }
            .box::after { content: var(--c); }
            @supports (display: grid) {
                .box::before, .box::after { color: rgb(1, 2, 3); }
            }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let allowed_layers = StyleLayers {
        utilities: &[&allowed_sheet],
        ..StyleLayers::EMPTY
    };
    let host_style =
        Resolve::resolve_layers(&allowed_layers, &view_facts, &root_cur, None, &env_current)
            .expect("host resolves cleanly under CURRENT");
    let host_inherited = Inherited::from_parent(&host_style);
    let before_tr = Resolve::resolve_layers_with_trace(
        &allowed_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("box"))
            .with_pseudo_element(Some(CascadePseudoElement::Before)),
        &host_inherited,
        Some(&host_style),
        &env_current,
    )
    .expect("::before content resolves under CURRENT");
    assert_eq!(before_tr.computed_value("content"), "\"pre\"");
    let after_tr = Resolve::resolve_layers_with_trace(
        &allowed_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("box"))
            .with_pseudo_element(Some(CascadePseudoElement::After)),
        &host_inherited,
        Some(&host_style),
        &env_current,
    )
    .expect("::after var() content resolves under CURRENT");
    assert_eq!(after_tr.computed_value("content"), "\"ok\"");

    // 3. `ParseInput::StyleText` 经 `FULL_CASCADE` 编译后在 `CURRENT` 下求值同样拒绝 `content`。
    for style_text in [r#"content: "x""#, "content: none !important"] {
        let sheet = Parse::run(
            ParseInput::StyleText(style_text),
            CapabilityMatrix::FULL_CASCADE,
        )
        .unwrap();
        let layers = StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        };
        let err = Resolve::resolve_layers(&layers, &view_facts, &root_cur, None, &env_current)
            .expect_err(&format!(
                "CURRENT resolve must reject StyleText `{style_text}`"
            ));
        assert!(
            matches!(err, ResolveError::Capability(_)),
            "expected Capability error for StyleText `{style_text}`, got {err:?}"
        );
    }

    // 4. `layers.inline`（无论来自 `Decl::parse_inline` 还是 `InlineDecl::parse_css(..., FULL_CASCADE)`）
    //    在普通元素与伪元素两条路径下均受 `CURRENT` 严格拦截。
    let raw_decl = Decl::parse_inline(r#"content: "x""#).unwrap().remove(0);
    let inline_from_decl = [InlineDecl::from_decl(raw_decl)];
    let inline_full =
        InlineDecl::parse_css(r#"content: "x""#, CapabilityMatrix::FULL_CASCADE).unwrap();
    let inline_backdrop =
        InlineDecl::parse_css("backdrop-filter: blur(4px)", CapabilityMatrix::FULL_CASCADE)
            .unwrap();
    for inline_slice in [
        &inline_from_decl[..],
        &inline_full[..],
        &inline_backdrop[..],
    ] {
        let layers = StyleLayers {
            inline: inline_slice,
            ..StyleLayers::EMPTY
        };
        assert!(matches!(
            Resolve::resolve_layers(&layers, &view_facts, &root_cur, None, &env_current),
            Err(ResolveError::Capability(_))
        ));
        let before_facts = Facts::standalone(NodeFacts::new("view").with_class("box"))
            .with_pseudo_element(Some(CascadePseudoElement::Before));
        assert!(matches!(
            Resolve::resolve_layers(&layers, &before_facts, &root_cur, None, &env_current),
            Err(ResolveError::Capability(_))
        ));
    }

    // 5. 对照组：`FULL_CASCADE` 环境下普通元素 `content`、`StyleText` 与内联声明仍正常允许。
    let plain_sheet =
        CompiledSheet::parse_css(r#".box { content: "x"; }"#, CapabilityMatrix::FULL_CASCADE)
            .unwrap();
    assert!(
        Resolve::resolve_layers(
            &StyleLayers {
                utilities: &[&plain_sheet],
                ..StyleLayers::EMPTY
            },
            &view_facts,
            &root_full,
            None,
            &env_full,
        )
        .is_ok()
    );
    let style_text_sheet = Parse::run(
        ParseInput::StyleText(r#"content: "x""#),
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    assert!(
        Resolve::resolve_layers(
            &StyleLayers {
                utilities: &[&style_text_sheet],
                ..StyleLayers::EMPTY
            },
            &view_facts,
            &root_full,
            None,
            &env_full,
        )
        .is_ok()
    );
    assert!(
        Resolve::resolve_layers(
            &StyleLayers {
                inline: &inline_full,
                ..StyleLayers::EMPTY
            },
            &view_facts,
            &root_full,
            None,
            &env_full,
        )
        .is_ok()
    );
}
