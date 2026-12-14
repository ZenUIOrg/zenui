//! `\<newline>` 记号边界保真、CSS Color 4 `hwb()`/`NaN` 归一、Multicol 2 `columns` 斜杠简写与 HTML `:lang()` 回归测试。

use std::sync::Arc;

use super::{
    CapabilityMatrix, CompiledSheet, ElementTree, Environment, Facts, Inherited, NodeFacts,
    Resolve, StyleLayers, ThemeVars, ZIndexVal,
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

#[test]
fn backslash_newline_boundary_preserved_across_supports_theme_custom_props_and_style_queries() {
    // 1. `@supports` 在 `CURRENT` 与 `FULL_CASCADE` 下均拒绝 `\<newline>` 畸形声明与选择器。
    for query in [
        "(animation-name: foo\\\n)",
        "(animation-name: foo\\\r)",
        "(animation-name: foo\\\x0C)",
        "(animation-name: foo\\\r\n)",
        "(animation-name: foo\\\n/*c*/)",
        "(animation-name: foo\\\n !important)",
        "(container-name: foo\\\n)",
        "(font-family: foo\\\n)",
        "selector(.foo\\\n)",
        "selector(.foo\\\r)",
        "selector(.foo\\\x0C)",
        "selector(.foo\\\n/*c*/)",
        "selector(#foo\\\n)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(query),
            Ok(false),
            "FULL_CASCADE `{query:?}`"
        );
        assert_eq!(
            CapabilityMatrix::CURRENT.evaluate_supports_css(query),
            Ok(false),
            "CURRENT `{query:?}`"
        );
    }
    for ok_custom in [
        "(--a: foo\\\n)",
        "(--a: foo\\\n !important)",
        "(--a: foo\\\n/*c*/ !important)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(ok_custom),
            Ok(true),
            "custom `{ok_custom:?}`"
        );
    }

    // 2. `ThemeVars::insert("foo\\\n/* unclosed")` 保留 `"foo\\\n"`，不误转为 `Ident("foo\u{FFFD}")`。
    let mut theme = ThemeVars::new();
    theme.insert("--a", "foo\\\n/* unclosed").unwrap();
    let theme_env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let mut root_tree = ElementTree::new();
    let root_id = root_tree.add_node(None, NodeFacts::new("html")).unwrap();
    let root_arc = Arc::new(root_tree);
    let raw_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers::EMPTY,
        &Facts::in_tree(Arc::clone(&root_arc), root_id),
        &Inherited::root(&theme_env),
        None,
        &theme_env,
    )
    .unwrap();
    assert_eq!(raw_tr.computed_value("--a"), "foo\\\n");

    let typed_sheet = CompiledSheet::parse_css(
        r#"
        @property --a { syntax: "<custom-ident>"; inherits: true; initial-value: none; }
        :root { font-family: var(--a), serif; }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let typed_layers = StyleLayers {
        utilities: &[&typed_sheet],
        ..StyleLayers::EMPTY
    };
    let typed_tr = Resolve::resolve_layers_with_trace(
        &typed_layers,
        &Facts::in_tree(Arc::clone(&root_arc), root_id),
        &Inherited::root(&theme_env),
        None,
        &theme_env,
    )
    .unwrap();
    assert_eq!(typed_tr.computed_value("--a"), "none");
    assert_eq!(typed_tr.computed_value("font-family"), "none, serif");

    let untyped_font = CompiledSheet::parse_css(
        ":root { font-family: var(--a), serif; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let untyped_layers = StyleLayers {
        utilities: &[&untyped_font],
        ..StyleLayers::EMPTY
    };
    let untyped_tr = Resolve::resolve_layers_with_trace(
        &untyped_layers,
        &Facts::in_tree(root_arc, root_id),
        &Inherited::root(&theme_env),
        None,
        &theme_env,
    )
    .unwrap();
    assert_eq!(untyped_tr.computed_value("--a"), "foo\\\n");
    assert_ne!(
        untyped_tr.computed_value("font-family"),
        "foo\u{FFFD}, serif"
    );

    // 3. 样式表声明、`@property initial-value`、`var()`/`attr()` 回退均保留 `foo\\\n`。
    let env = Environment::full_cascade();
    for css in [
        "@property --a { syntax: \"<custom-ident>\"; inherits: true; initial-value: none; }\n#e { --a: foo\\\n/*c*/; }",
        "@property --a { syntax: \"<custom-ident>\"; inherits: true; initial-value: none; }\n#e { --a: foo\\\n/* unclosed",
        "@property --a { syntax: \"<custom-ident>\"; inherits: true; initial-value: none; }\n#e { --a: foo\\\n !important; }",
        "@property --a { syntax: \"<custom-ident>\"; inherits: true; initial-value: none; }\n#e { --a: var(--m, foo\\\n/*c*/ ); }",
    ] {
        let tr = resolve_full_standalone(css, NodeFacts::new("div").with_id("e"), &env);
        assert_eq!(tr.computed_value("--a"), "none", "case `{css:?}`");
    }

    for init_css in [
        "@property --a { syntax: \"<custom-ident>\"; inherits: true; initial-value: foo\\\n/*c*/; }\n#e { --x: var(--a, fb); }",
        "@property --a { syntax: \"<custom-ident>\"; inherits: true; initial-value: foo\\\n/* unclosed",
    ] {
        let s1 = CompiledSheet::parse_css(init_css, CapabilityMatrix::FULL_CASCADE).unwrap();
        let s2 =
            CompiledSheet::parse_css("#e { --x: var(--a, fb); }", CapabilityMatrix::FULL_CASCADE)
                .unwrap();
        let layers = StyleLayers {
            utilities: &[&s1, &s2],
            ..StyleLayers::EMPTY
        };
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_id("e")),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(tr.computed_value("--x"), "fb", "init `{init_css:?}`");
    }

    let fb_tr = resolve_full_standalone(
        "#e { --a: foo\\\n/*c*/; --v: var(--m, foo\\\n/*c*/ ); --at: attr(data-m type(*), foo\\\n/*c*/ ); font-family: var(--a), serif; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(fb_tr.computed_value("--a"), "foo\\\n");
    assert_eq!(fb_tr.computed_value("--v"), "foo\\\n");
    assert_eq!(fb_tr.computed_value("--at"), "foo\\\n");
    assert_ne!(fb_tr.computed_value("font-family"), "foo\u{FFFD}, serif");

    // 4. `@container style(--a: foo\\\n)` 精确自匹配且绝不误匹配 `foo\u{FFFD}`。
    let cq_sheet = CompiledSheet::parse_css(
        "#p1 { --a: foo\\\n; }\n\
         #p2 { --a: foo\\\n/*c*/; }\n\
         #p3 { --a: foo\u{FFFD}; }\n\
         @container style(--a: foo\\\n) { .c { order: 7; } }\n\
         @container style(--a: foo\\\n/*c*/) { .c { min-width: 11px; } }\n\
         @container style(--a: foo\\\n !important) { .c { min-height: 12px; } }\n\
         @container style(--a: foo\u{FFFD}) { .c { z-index: 8; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let cq_layers = StyleLayers {
        utilities: &[&cq_sheet],
        ..StyleLayers::EMPTY
    };
    for (pid, want_order, want_mw, want_mh, want_z) in [
        ("p1", 7, "11px", "12px", ZIndexVal::Auto),
        ("p2", 7, "11px", "12px", ZIndexVal::Auto),
        ("p3", 0, "auto", "auto", ZIndexVal::Integer(8)),
    ] {
        let mut tree = ElementTree::new();
        let p = tree
            .add_node(None, NodeFacts::new("div").with_id(pid))
            .unwrap();
        let c = tree
            .add_node(Some(p), NodeFacts::new("div").with_class("c"))
            .unwrap();
        let tree_arc = Arc::new(tree);
        let p_tr = Resolve::resolve_layers_with_trace(
            &cq_layers,
            &Facts::in_tree(Arc::clone(&tree_arc), p),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        let c_tr = Resolve::resolve_layers_with_trace(
            &cq_layers,
            &Facts::in_tree(tree_arc, c),
            &Inherited::from_parent(&p_tr.style),
            Some(&p_tr.style),
            &env,
        )
        .unwrap();
        assert_eq!(c_tr.style.layout.order, want_order, "{pid}");
        assert_eq!(c_tr.computed_value("min-width"), want_mw, "{pid}");
        assert_eq!(c_tr.computed_value("min-height"), want_mh, "{pid}");
        assert_eq!(c_tr.style.layout.z_index, want_z, "{pid}");
    }
}

#[test]
fn hwb_proportional_normalization_infinity_and_color_nan_match_chrome_158() {
    let env = Environment::full_cascade();
    for (expr, want) in [
        ("hwb(0 150% 50%)", "rgb(191, 191, 191)"),
        ("hwb(0 50% 150%)", "rgb(64, 64, 64)"),
        ("hwb(0 -50% 50%)", "rgb(128, 0, 0)"),
        ("hwb(0 150% -50%)", "rgb(255, 255, 255)"),
        ("hwb(0 -50% -50%)", "rgb(255, 0, 0)"),
        ("hwb(none 150% 50%)", "hwb(none 150% 50%)"),
        ("hwb(none -50% 50%)", "hwb(none 0% 50%)"),
        ("hwb(0 none 150%)", "hwb(0 none 150%)"),
        ("hwb(0 150% none)", "hwb(0 150% none)"),
        (
            "hwb(none calc(infinity * 1%) 50%)",
            "hwb(none calc(infinity * 1%) 50%)",
        ),
        (
            "color-mix(in srgb, hwb(0 150% 50%), white)",
            "color(srgb 0.875 0.875 0.875)",
        ),
        (
            "color-mix(in hwb, hwb(0 150% 50%), hwb(0 50% 50%))",
            "color(srgb 0.666667 0.666667 0.666667)",
        ),
        ("hwb(from red h calc(infinity) 50%)", "color(srgb 1 1 1)"),
        ("hwb(from red h 50% calc(infinity))", "color(srgb 0 0 0)"),
        (
            "hwb(from red h calc(infinity) calc(infinity))",
            "color(srgb 0.5 0.5 0.5)",
        ),
        (
            "hwb(from red h calc(infinity) calc(-50))",
            "color(srgb 1 1 1)",
        ),
        ("hwb(from red h calc(nan) 50%)", "color(srgb 0.5 0 0)"),
        ("hwb(from red h 50% calc(nan))", "color(srgb 1 0.5 0.5)"),
        (
            "hwb(from red h calc(150) calc(-50))",
            "color(srgb 1.5 1.5 1.5)",
        ),
        (
            "hwb(from red none calc(infinity) 50)",
            "hwb(none calc(infinity * 1%) 50%)",
        ),
        (
            "hwb(from red h 50% calc(-infinity))",
            "color(srgb calc(infinity) 0.5 0.5)",
        ),
        ("hsl(from red h calc(nan) l)", "color(srgb 0.5 0.5 0.5)"),
        (
            "color-mix(in srgb, color(srgb calc(nan) 0 0), red)",
            "color(srgb 0.5 0 0)",
        ),
    ] {
        let css = format!(".c {{ color: {expr}; }}");
        let tr = resolve_full_standalone(&css, NodeFacts::new("div").with_class("c"), &env);
        assert_eq!(tr.computed_value("color"), want, "color `{expr}`");
    }
}

#[test]
fn columns_slash_syntax_matches_chrome_158_and_resets_column_wrap() {
    let env = Environment::full_cascade();

    for (decl, want_w, want_c, want_h) in [
        ("2 / 100px", "auto", "2", "100px"),
        ("2/100px", "auto", "2", "100px"),
        ("100px / 200px", "100px", "auto", "200px"),
        ("100px 2 / 200px", "100px", "2", "200px"),
        ("2 100px / 200px", "100px", "2", "200px"),
        ("auto / 100px", "auto", "auto", "100px"),
        ("auto auto / 100px", "auto", "auto", "100px"),
        ("2 / auto", "auto", "2", "auto"),
        ("auto / auto", "auto", "auto", "auto"),
        ("2 / 0", "auto", "2", "0px"),
        ("2 / 0.0", "auto", "2", "0px"),
        ("0 / 0", "0px", "auto", "0px"),
        ("0 / 100px", "0px", "auto", "100px"),
        ("2 / -0px", "auto", "2", "0px"),
        ("2 / calc(-10px)", "auto", "2", "0px"),
        ("2 / calc(10px + 20px)", "auto", "2", "30px"),
        ("2 / 10em", "auto", "2", "160px"),
        ("calc(0) / 100px", "auto", "1", "100px"),
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(&format!("(columns: {decl})")),
            Ok(true),
            "supports valid `{decl}`"
        );
        let css = format!(
            ".x {{ font-size: 16px; column-width: 55px; column-count: 9; column-height: 77px; column-wrap: wrap; columns: {decl}; }}"
        );
        let tr = resolve_full_standalone(&css, NodeFacts::new("div").with_class("x"), &env);
        assert_eq!(tr.computed_value("column-width"), want_w, "width `{decl}`");
        assert_eq!(tr.computed_value("column-count"), want_c, "count `{decl}`");
        assert_eq!(
            tr.computed_value("column-height"),
            want_h,
            "height `{decl}`"
        );
        assert_eq!(tr.computed_value("column-wrap"), "auto", "wrap `{decl}`");
    }

    // `var()` 展开后同样支持斜杠语法。
    let var_tr = resolve_full_standalone(
        ".x { --c: 2 / 100px; column-wrap: wrap; columns: var(--c); }",
        NodeFacts::new("div").with_class("x"),
        &env,
    );
    assert_eq!(var_tr.computed_value("column-count"), "2");
    assert_eq!(var_tr.computed_value("column-height"), "100px");
    assert_eq!(var_tr.computed_value("column-wrap"), "auto");

    // 非法斜杠形式被 `@supports` 拒绝，且不覆盖先前声明。
    for bad in [
        "2 / -10px",
        "2 / 50%",
        "2 / calc(10px + 50%)",
        "2 / 1",
        "2.0 / 100px",
        "2 / 100px 200px",
        "2 / 100px / 200px",
        "/ 100px",
        "2 /",
        "100px 200px / 50px",
        "2 3 / 50px",
        "auto auto auto / 100px",
        "2 / 100px wrap",
        "2 wrap / 100px",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(&format!("(columns: {bad})")),
            Ok(false),
            "supports invalid `{bad}`"
        );
        let css = format!(
            ".x {{ column-width: 55px; column-count: 9; column-height: 77px; column-wrap: wrap; columns: {bad}; }}"
        );
        let tr = resolve_full_standalone(&css, NodeFacts::new("div").with_class("x"), &env);
        assert_eq!(tr.computed_value("column-width"), "55px", "bad `{bad}`");
        assert_eq!(tr.computed_value("column-count"), "9", "bad `{bad}`");
        assert_eq!(tr.computed_value("column-height"), "77px", "bad `{bad}`");
        assert_eq!(tr.computed_value("column-wrap"), "wrap", "bad `{bad}`");
    }

    // `CapabilityMatrix::CURRENT` 保持对 `columns` 简写的拒绝。
    assert!(
        CompiledSheet::parse_css(".x { columns: 2 / 100px; }", CapabilityMatrix::CURRENT).is_err()
    );
}

#[test]
fn html_xml_lang_does_not_override_lang_inheritance_in_lang_pseudo_class() {
    let env = Environment::full_cascade();
    let sheet = CompiledSheet::parse_css(
        r#"
        :lang(en) { width: 1px; }
        :lang(de) { width: 2px; }
        :lang("*") { order: 3; }
        [xml\:lang="de"] { z-index: 4; }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    // 1. `<div lang="en"><span xml:lang="de">`：继承 `lang="en"`，忽略无命名空间 HTML `xml:lang`，
    // 同时 `[xml\:lang="de"]` 属性选择器仍正常匹配。
    let mut t1 = ElementTree::new();
    let r1 = t1
        .add_node(None, NodeFacts::new("div").with_attr("lang", "en"))
        .unwrap();
    let c1 = t1
        .add_node(Some(r1), NodeFacts::new("span").with_attr("xml:lang", "de"))
        .unwrap();
    let tr1 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::new(t1), c1),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr1.computed_value("width"), "1px");
    assert_eq!(tr1.style.layout.order, 3);
    assert_eq!(tr1.style.layout.z_index, ZIndexVal::Integer(4));

    // 2. `<span xml:lang="de">` 无 `lang` 祖先：不匹配 `:lang(de)` 与 `:lang("*")`；属性选择器仍匹配。
    let mut t2 = ElementTree::new();
    let n2 = t2
        .add_node(None, NodeFacts::new("span").with_attr("xml:lang", "de"))
        .unwrap();
    let tr2 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::new(t2), n2),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr2.computed_value("width"), "auto");
    assert_eq!(tr2.style.layout.order, 0);
    assert_eq!(tr2.style.layout.z_index, ZIndexVal::Integer(4));

    // 3. `<div lang="en"><span lang="" xml:lang="de">`：显式空 `lang=""` 重置继承，`:lang(en)`/`:lang(de)` 均不匹配。
    let mut t3 = ElementTree::new();
    let r3 = t3
        .add_node(None, NodeFacts::new("div").with_attr("lang", "en"))
        .unwrap();
    let c3 = t3
        .add_node(
            Some(r3),
            NodeFacts::new("span")
                .with_attr("lang", "")
                .with_attr("xml:lang", "de"),
        )
        .unwrap();
    let tr3 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::new(t3), c3),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr3.computed_value("width"), "auto");
    assert_eq!(tr3.style.layout.order, 0);

    // 4. `<div xml:lang="en"><span>` 不向后代传播 `xml:lang`。
    let mut t4 = ElementTree::new();
    let r4 = t4
        .add_node(None, NodeFacts::new("div").with_attr("xml:lang", "en"))
        .unwrap();
    let c4 = t4.add_node(Some(r4), NodeFacts::new("span")).unwrap();
    let tr4 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::new(t4), c4),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr4.computed_value("width"), "auto");
    assert_eq!(tr4.style.layout.order, 0);

    // 5. 独立节点路径（`Facts::standalone`）同样忽略 HTML `xml:lang`。
    let tr5 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("span").with_attr("xml:lang", "de")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr5.computed_value("width"), "auto");
    assert_eq!(tr5.style.layout.order, 0);
    assert_eq!(tr5.style.layout.z_index, ZIndexVal::Integer(4));
}
