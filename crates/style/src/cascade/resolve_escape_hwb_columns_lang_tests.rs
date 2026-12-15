//! `\<newline>` 记号边界保真、CSS Color 4 `hwb()`/`NaN` 归一、Multicol 2 `columns` 斜杠简写与 HTML `:lang()` 回归测试。

use std::sync::Arc;

use super::resolve::MAX_VAR_EXPANDED_BYTES;
use super::{
    CapabilityMatrix, CompiledSheet, ElementTree, Environment, Facts, Inherited, NodeFacts,
    Resolve, ResolveError, StyleLayers, ThemeVars, ZIndexVal,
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
fn hwb_proportional_normalization_and_non_finite_color_invariants() {
    let env = Environment::full_cascade();
    // 有限与 `calc(nan)` 情形严格对齐 CSS Color 4 与 Chrome 158 `<style>` 计算值；
    // 非有限相对色（`hwb(from red h 50% calc(-infinity))`）保持 `f64` 精确 `calc(±infinity)`
    // 与无 `NaN` 符号一致，不复刻 Blink 内部 `f32` `±FLT_MAX` 溢出截断。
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
        // 非相对 `hwb()` 的 `+infinity` 采用一致极限灰度（匹配相对色与 `1e400%` 溢出），
        // 不复刻 Blink 产出非法 CSS `rgb(NaN, NaN, NaN)`（Chrome `CSS.supports` 为 `false`）的缺陷。
        ("hwb(120 calc(infinity * 1%) 0%)", "rgb(255, 255, 255)"),
        ("hwb(120 0% calc(infinity * 1%))", "rgb(0, 0, 0)"),
        (
            "hwb(120 calc(infinity * 1%) calc(infinity * 1%))",
            "rgb(128, 128, 128)",
        ),
        ("hwb(120 1e400% 0%)", "rgb(255, 255, 255)"),
        ("hwb(120 1e400% 1e400%)", "rgb(128, 128, 128)"),
        ("hwb(120 calc(-infinity * 1%) 0%)", "rgb(0, 255, 0)"),
        ("hwb(120 calc(NaN * 1%) 0%)", "rgb(0, 255, 0)"),
        ("hwb(120 200% 0%)", "rgb(255, 255, 255)"),
        ("hwb(120 200% 200%)", "rgb(128, 128, 128)"),
        ("hwb(120 300% 100%)", "rgb(191, 191, 191)"),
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

#[test]
fn modern_vs_legacy_hsl_clamping_and_non_finite_color_space_invariants() {
    let env = Environment::full_cascade();
    // 1. 现代空白 `hsl()`/`hsla()` 不上限钳制 S/L（仅下限 >= 0%），传统逗号语法钳制在 [0%, 100%]，
    //    对齐 W3C CSS Color 4 与 Chrome 158 `<style>` / HTML `style=""` 解析（不同于 Blink `el.style`/`canvas` 快速路径）。
    let modern_cases = [
        ("hsl(0 150% 75%)", "rgb(255, 96, 96)"),
        ("hsl(0 150 75)", "rgb(255, 96, 96)"),
        ("hsla(0 150% 75% / 0.5)", "rgba(255, 96, 96, 0.5)"),
        ("hsl(0 calc(150 * 1%) 75%)", "rgb(255, 96, 96)"),
        ("hsl(0 200% 120%)", "rgb(204, 255, 255)"),
        ("hsl(0 200 120)", "rgb(204, 255, 255)"),
        ("hsl(0 150% 25%)", "rgb(159, 0, 0)"),
        ("hsl(120 150% 75%)", "rgb(96, 255, 96)"),
        ("hsl(0 -50% 50%)", "rgb(128, 128, 128)"),
        ("hsl(0 50% -20%)", "rgb(0, 0, 0)"),
        ("hsl(none 150% 50%)", "hsl(none 150% 50%)"),
        ("hsl(none 50% 150%)", "hsl(none 50% 150%)"),
        ("hsl(none -20% 50%)", "hsl(none 0% 50%)"),
        ("hsl(none 50% -20%)", "hsl(none 50% 0%)"),
        (
            "hsl(none calc(infinity * 1%) 50%)",
            "hsl(none calc(infinity * 1%) 50%)",
        ),
        (
            "hsl(none 50% calc(infinity * 1%))",
            "hsl(none 50% calc(infinity * 1%))",
        ),
        ("hsl(none calc(-infinity * 1%) 50%)", "hsl(none 0% 50%)"),
        ("hsl(none calc(nan * 1%) 50%)", "hsl(none 0% 50%)"),
        (
            "color(from hsl(0 150% 75%) srgb r g b)",
            "color(srgb 1.125 0.375 0.375)",
        ),
        (
            "color-mix(in srgb, hsl(0 150% 75%), white)",
            "color(srgb 1.0625 0.6875 0.6875)",
        ),
        (
            "color-mix(in hsl, hsl(0 150% 75%), white)",
            "color(srgb 0.96875 0.78125 0.78125)",
        ),
        // 传统逗号语法仍钳制 [0%, 100%]
        ("hsl(0, 150%, 75%)", "rgb(255, 128, 128)"),
        ("hsla(0, 150%, 75%, 0.5)", "rgba(255, 128, 128, 0.5)"),
        ("hsl(0, 200%, 120%)", "rgb(255, 255, 255)"),
        ("hsl(0, 150%, 25%)", "rgb(128, 0, 0)"),
        ("hsl(0, calc(infinity * 1%), 50%)", "rgb(255, 0, 0)"),
        ("hsl(0, 50%, calc(infinity * 1%))", "rgb(255, 255, 255)"),
        (
            "color-mix(in srgb, hsl(0, 150%, 75%), white)",
            "color(srgb 1 0.75 0.75)",
        ),
    ];
    for (expr, want) in modern_cases {
        let tr = resolve_full_standalone(
            &format!("#e {{ color: {expr}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(tr.computed_value("color"), want, "color `{expr}`");
    }

    // 2. 同表混用逗号与空白 `hsl()` 以及简写展开不得共享 intern 键或丢失 `legacy_comma`。
    let mix_tr = resolve_full_standalone(
        "#e { border-top-color: hsl(0, 150%, 75%); border-bottom-color: hsl(0 150% 75%); border-left: 1px solid hsl(0, 150%, 75%); border-right: 1px solid hsl(0 150% 75%); }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(
        mix_tr.computed_value("border-top-color"),
        "rgb(255, 128, 128)"
    );
    assert_eq!(
        mix_tr.computed_value("border-bottom-color"),
        "rgb(255, 96, 96)"
    );
    assert_eq!(
        mix_tr.computed_value("border-left-color"),
        "rgb(255, 128, 128)"
    );
    assert_eq!(
        mix_tr.computed_value("border-right-color"),
        "rgb(255, 96, 96)"
    );

    // 3. 精确 IEEE-754 `f64` 相对 `hsl(from ...)` 全极点与非有限 S/L、`color-mix(in hsl, ...)` 与极坐标 `oklch`/`lch`
    //    无 `NaN` 加固策略：零值与通道符号对齐 Chrome 158，保留 `calc(±infinity)`（不复刻 Blink `f32` `±1.7e36` 截断与 `oklch`/`lch` `NaN` 泄漏）。
    let inf_cases = [
        ("hsl(from white 0 calc(infinity) l)", "color(srgb 1 1 1)"),
        ("hsl(from black 0 calc(infinity) l)", "color(srgb 0 0 0)"),
        ("hsl(from white 0 calc(-infinity) l)", "color(srgb 1 1 1)"),
        ("hsl(from black 0 calc(-infinity) l)", "color(srgb 0 0 0)"),
        (
            "hsl(from red h calc(infinity) 50%)",
            "color(srgb calc(infinity) calc(-infinity) calc(-infinity))",
        ),
        (
            "hsl(from red 30 calc(infinity) 50%)",
            "color(srgb calc(infinity) 0.5 calc(-infinity))",
        ),
        (
            "hsl(from red h calc(-infinity) 50%)",
            "color(srgb calc(-infinity) calc(infinity) calc(infinity))",
        ),
        (
            "hsl(from red 30 calc(-infinity) 50%)",
            "color(srgb calc(-infinity) 0.5 calc(infinity))",
        ),
        (
            "hsl(from red h 50% calc(infinity))",
            "color(srgb calc(infinity) calc(infinity) calc(infinity))",
        ),
        (
            "hsl(from red h 0% calc(infinity))",
            "color(srgb calc(infinity) calc(infinity) calc(infinity))",
        ),
        (
            "hsl(from red h 50% calc(-infinity))",
            "color(srgb calc(-infinity) calc(-infinity) calc(-infinity))",
        ),
        (
            "hsl(from red h 200% calc(infinity))",
            "color(srgb calc(-infinity) calc(infinity) calc(infinity))",
        ),
        (
            "hsl(from red h 100% calc(-infinity))",
            "color(srgb calc(-infinity) 0 0)",
        ),
        (
            "hsl(from red h calc(infinity) calc(infinity))",
            "color(srgb calc(-infinity) calc(infinity) calc(infinity))",
        ),
        (
            "hsl(from red h calc(-infinity) calc(infinity))",
            "color(srgb calc(infinity) calc(-infinity) calc(-infinity))",
        ),
        (
            "hsl(from red h calc(infinity) calc(-infinity))",
            "color(srgb calc(-infinity) calc(infinity) calc(infinity))",
        ),
        (
            "hsl(from red h calc(-infinity) calc(-infinity))",
            "color(srgb calc(infinity) calc(-infinity) calc(-infinity))",
        ),
        (
            "hsl(from red 30 calc(infinity) 150%)",
            "color(srgb calc(-infinity) 1.5 calc(infinity))",
        ),
        (
            "hsl(from red 30 calc(infinity) -50%)",
            "color(srgb calc(-infinity) -0.5 calc(infinity))",
        ),
        (
            "color-mix(in hsl, hsl(from red h calc(infinity) 50%), white)",
            "color(srgb calc(infinity) calc(-infinity) calc(-infinity))",
        ),
        (
            "oklab(from oklch(0.5 calc(infinity) 0) l a b)",
            "oklab(0.5 calc(infinity) 0)",
        ),
        (
            "lab(from lch(50 calc(infinity) 0) l a b)",
            "lab(50 calc(infinity) 0)",
        ),
    ];
    for (expr, want) in inf_cases {
        let tr = resolve_full_standalone(
            &format!("#e {{ color: {expr}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(tr.computed_value("color"), want, "inf color `{expr}`");
    }
}

#[test]
fn attr_type_syntax_eof_recovery_taint_container_query_and_budget() {
    let env = Environment::full_cascade();

    // 1. 标准属性、自定义属性、延迟 font-size/em 与嵌套 attr() 的 EOF 恢复均匹配 Chrome 158。
    let pos_tr = resolve_full_standalone(
        "#e {\n\
           --c: green;\n\
           --a: 5px;\n\
           font-size: 20px;\n\
           --em: 1em;\n\
           width: attr(data-calc type(<length>), 99px);\n\
           color: attr(data-rgb type(<color>), blue);\n\
           border-top-color: attr(data-rgb-nofb type(<color>));\n\
           border-bottom-color: attr(data-comment-col type(<color>), blue);\n\
           min-width: attr(data-calc-comment type(<length>), 99px);\n\
           content: attr(data-str type(<string>), \"fb\");\n\
           --str-bs: attr(data-str-bs type(<string>), \"fb\");\n\
           --var-fb: attr(data-var-fb type(*), fb);\n\
           border-left-color: attr(data-var-ref type(<color>), blue);\n\
           max-width: attr(data-calc-var type(<length>), 99px);\n\
           height: attr(data-nested-a type(<length>), 99px);\n\
           --x: attr(data-x type(*), fb);\n\
           min-height: var(--x);\n\
           --empty-c: attr(data-only-comment type(*), fb);\n\
           --empty-probe: var(--empty-c, WAS-IACVT);\n\
           padding-top: attr(data-only-comment type(<length>), 99px);\n\
           --bs: attr(data-bs type(<custom-ident>), fb);\n\
           --bs-nl: attr(data-bs-nl type(*), fb);\n\
           padding-bottom: attr(data-em type(<length>), 99px);\n\
           --deferred-ref: attr(data-def-var type(<length>), 99px);\n\
           margin-top: var(--deferred-ref);\n\
         }",
        NodeFacts::new("div")
            .with_id("e")
            .with_attr("data-calc", "calc(10px + 5px")
            .with_attr("data-rgb", "rgb(0, 128, 0")
            .with_attr("data-rgb-nofb", "rgb(0, 128, 0")
            .with_attr("data-comment-col", "green /* unclosed")
            .with_attr("data-calc-comment", "calc(10px + 5px /* unclosed")
            .with_attr("data-str", "\"hello")
            .with_attr("data-str-bs", "\"hello\\")
            .with_attr("data-var-fb", "var(--miss, 42")
            .with_attr("data-var-ref", "var(--c")
            .with_attr("data-calc-var", "calc(10px + var(--a")
            .with_attr("data-nested-a", "attr(data-nested-b type(<length>), 5px")
            .with_attr("data-nested-b", "calc(1px + 2px")
            .with_attr("data-x", "calc(10px + 20px")
            .with_attr("data-only-comment", "/* unclosed")
            .with_attr("data-bs", "foo\\")
            .with_attr("data-bs-nl", "foo\\\n/* unclosed")
            .with_attr("data-em", "calc(1em + 2px")
            .with_attr("data-def-var", "calc(var(--em) + 4px"),
        &env,
    );
    assert_eq!(pos_tr.computed_value("width"), "15px");
    assert_eq!(pos_tr.computed_value("color"), "rgb(0, 128, 0)");
    assert_eq!(pos_tr.computed_value("border-top-color"), "rgb(0, 128, 0)");
    assert_eq!(
        pos_tr.computed_value("border-bottom-color"),
        "rgb(0, 128, 0)"
    );
    assert_eq!(pos_tr.computed_value("min-width"), "15px");
    assert_eq!(pos_tr.computed_value("content"), "\"hello\"");
    assert_eq!(pos_tr.computed_value("--str-bs"), "\"hello\"");
    assert_eq!(pos_tr.computed_value("--var-fb"), "42");
    assert_eq!(pos_tr.computed_value("border-left-color"), "rgb(0, 128, 0)");
    assert_eq!(pos_tr.computed_value("max-width"), "15px");
    assert_eq!(pos_tr.computed_value("height"), "3px");
    assert_eq!(pos_tr.computed_value("min-height"), "30px");
    assert_eq!(pos_tr.computed_value("--empty-c"), "");
    assert_eq!(pos_tr.computed_value("--empty-probe"), "");
    assert_eq!(pos_tr.computed_value("padding-top"), "99px");
    assert_eq!(pos_tr.computed_value("--bs"), "foo\u{FFFD}");
    assert_eq!(pos_tr.computed_value("--bs-nl"), "foo\\\n");
    assert_eq!(pos_tr.computed_value("padding-bottom"), "22px");
    assert_eq!(pos_tr.computed_value("margin-top"), "24px");

    // 1b. 延迟 `font-size` 展开路径（`expand_non_deferred_for_font`）内 `attr(... type(<length>))` EOF 恢复。
    let fs_sheet = CompiledSheet::parse_css(
        "#p { font-size: 20px; }\n\
         #c { --base: 1em; --fs: attr(data-fs type(<length>), 10px); font-size: var(--fs); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let fs_layers = StyleLayers {
        utilities: &[&fs_sheet],
        ..StyleLayers::EMPTY
    };
    let mut fs_tree = ElementTree::new();
    let fs_p = fs_tree
        .add_node(None, NodeFacts::new("div").with_id("p"))
        .unwrap();
    let fs_c = fs_tree
        .add_node(
            Some(fs_p),
            NodeFacts::new("div")
                .with_id("c")
                .with_attr("data-fs", "calc(var(--base) + 4px"),
        )
        .unwrap();
    let fs_arc = Arc::new(fs_tree);
    let fs_p_tr = Resolve::resolve_layers_with_trace(
        &fs_layers,
        &Facts::in_tree(Arc::clone(&fs_arc), fs_p),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let fs_c_tr = Resolve::resolve_layers_with_trace(
        &fs_layers,
        &Facts::in_tree(fs_arc, fs_c),
        &Inherited::from_parent(&fs_p_tr.style),
        Some(&fs_p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(fs_c_tr.computed_value("font-size"), "24px");

    // 2. URL 污点保持：EOF 恢复的 `url(foo` / `url(foo\` 仍为 IACVT，而畸形 `url(a b)` 触发回退。
    let taint_tr = resolve_full_standalone(
        "#e {\n\
           background-image: attr(data-u1 type(*), linear-gradient(rgb(0, 255, 0), rgb(0, 255, 0)));\n\
           --u: attr(data-u2 type(*), none);\n\
           --bg-via-var: var(--u);\n\
         }\n\
         #e2 {\n\
           --u: attr(data-u1 type(*), none);\n\
           background-image: var(--u);\n\
         }\n\
         #e3 {\n\
           background-image: attr(data-badurl type(*), linear-gradient(rgb(0, 255, 0), rgb(0, 255, 0)));\n\
         }",
        NodeFacts::new("div")
            .with_id("e")
            .with_attr("data-u1", "url(foo")
            .with_attr("data-u2", "url(foo\\"),
        &env,
    );
    assert_eq!(taint_tr.computed_value("background-image"), "none");
    let taint_via_var = resolve_full_standalone(
        "#e2 { --u: attr(data-u1 type(*), none); background-image: var(--u); }",
        NodeFacts::new("div")
            .with_id("e2")
            .with_attr("data-u1", "url(foo"),
        &env,
    );
    assert_eq!(taint_via_var.computed_value("background-image"), "none");
    let bad_url_fb = resolve_full_standalone(
        "#e3 { background-image: attr(data-badurl type(*), linear-gradient(rgb(0, 255, 0), rgb(0, 255, 0))); }",
        NodeFacts::new("div")
            .with_id("e3")
            .with_attr("data-badurl", "url(a b)"),
        &env,
    );
    assert!(
        bad_url_fb
            .computed_value("background-image")
            .contains("linear-gradient"),
        "bad-url must trigger fallback, got {}",
        bad_url_fb.computed_value("background-image")
    );

    // 3. 负向守卫：顶层 `;`/`!`、错配闭括号、换行坏串、bad-url、含 `!important` 的 var、CSS-wide 均走回退。
    for bad in [
        "10px;",
        "10px !important",
        "10px)",
        "\"bad\n",
        "\"bad\r\n   ",
        "'bad\r",
        "url(a b)",
        "var(--c !important",
        "var(--miss, 10px !important",
        "var(--miss, 10px; 20px",
        "calc(10px) )",
        "initial /* unclosed",
    ] {
        let tr = resolve_full_standalone(
            "#e { --c: 5px; --v: attr(data-v type(*), fb); width: attr(data-v type(<length>), 99px); }",
            NodeFacts::new("div").with_id("e").with_attr("data-v", bad),
            &env,
        );
        assert_eq!(tr.computed_value("--v"), "fb", "custom bad `{bad:?}`");
        assert_eq!(tr.computed_value("width"), "99px", "standard bad `{bad:?}`");
    }

    // 4. `@container style(...)` 内 `attr(... type(<syntax>))` 同样执行 EOF 恢复。
    let cq_sheet = CompiledSheet::parse_css(
        "@property --reg-len { syntax: \"<length>\"; inherits: true; initial-value: 0px; }\n\
         #p { --reg-len: 10px; --raw: 10px; }\n\
         @container style(--reg-len: attr(data-len type(<length>), 99px)) { .c { color: rgb(0, 128, 0); } }\n\
         @container style(--raw: attr(data-raw type(*), 99px)) { .c { border-top-color: rgb(0, 0, 255); } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let cq_layers = StyleLayers {
        utilities: &[&cq_sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let p = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_id("p")
                .with_attr("data-len", "calc(4px + 6px")
                .with_attr("data-raw", "10px /* unclosed"),
        )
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
    assert_eq!(c_tr.computed_value("color"), "rgb(0, 128, 0)");
    assert_eq!(c_tr.computed_value("border-top-color"), "rgb(0, 0, 255)");

    // 5. 硬预算 DoS 守卫：NUL 3× 扩展、括号超深、EOF 收口后超 `MAX_VAR_EXPANDED_BYTES` 均触发 `EvalDepthExceeded`。
    let nul_bomb = "\0".repeat(30_000);
    let deep_parens = "(".repeat(70);
    let mut exact_overflow = String::with_capacity(MAX_VAR_EXPANDED_BYTES);
    exact_overflow.push('(');
    exact_overflow.push_str(&"a".repeat(MAX_VAR_EXPANDED_BYTES - 1));
    assert_eq!(exact_overflow.len(), MAX_VAR_EXPANDED_BYTES);

    for payload in [&nul_bomb, &deep_parens, &exact_overflow] {
        for css in [
            "#e { width: attr(data-v type(<length>), 99px); }",
            "#e { --x: attr(data-v type(*), fb); }",
        ] {
            let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
            let layers = StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            };
            let err = Resolve::resolve_layers_with_trace(
                &layers,
                &Facts::standalone(
                    NodeFacts::new("div")
                        .with_id("e")
                        .with_attr("data-v", payload),
                ),
                &Inherited::root(&env),
                None,
                &env,
            )
            .expect_err("budget bomb must fail closed with EvalDepthExceeded");
            assert!(
                matches!(err, ResolveError::EvalDepthExceeded { .. }),
                "expected EvalDepthExceeded, got {err:?}"
            );
        }
    }

    // 容器样式查询同样按 NUL 扩展与 EOF 收口预算 fail-closed（不误匹配回退值）。
    let cq_bomb_sheet = CompiledSheet::parse_css(
        "#p { --raw: fb; }\n\
         @container style(--raw: attr(data-v type(*), fb)) { .c { order: 9; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let cq_bomb_layers = StyleLayers {
        utilities: &[&cq_bomb_sheet],
        ..StyleLayers::EMPTY
    };
    for payload in [&nul_bomb, &deep_parens, &exact_overflow] {
        let mut t = ElementTree::new();
        let pid = t
            .add_node(
                None,
                NodeFacts::new("div")
                    .with_id("p")
                    .with_attr("data-v", payload),
            )
            .unwrap();
        let cid = t
            .add_node(Some(pid), NodeFacts::new("div").with_class("c"))
            .unwrap();
        let t_arc = Arc::new(t);
        let pt = Resolve::resolve_layers_with_trace(
            &cq_bomb_layers,
            &Facts::in_tree(Arc::clone(&t_arc), pid),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        let ct = Resolve::resolve_layers_with_trace(
            &cq_bomb_layers,
            &Facts::in_tree(t_arc, cid),
            &Inherited::from_parent(&pt.style),
            Some(&pt.style),
            &env,
        )
        .unwrap();
        assert_eq!(
            ct.style.layout.order, 0,
            "style query budget bomb must not match fallback"
        );
    }
}

#[test]
fn eof_layer_statement_orders_cascade_across_layers_and_media() {
    let env = Environment::full_cascade();
    // 1. 顶层 EOF `@layer a, b` 确立跨表层序 `a < b`。
    let s1 = CompiledSheet::parse_css("@layer a, b", CapabilityMatrix::FULL_CASCADE).unwrap();
    let s2 = CompiledSheet::parse_css(
        "@layer b { #e { color: rgb(1, 0, 0); } }\n\
         @layer a { #e { color: rgb(0, 1, 0); } }",
        CapabilityMatrix::FULL_CASCADE,
    )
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
    assert_eq!(tr.computed_value("color"), "rgb(1, 0, 0)");

    // 2. `@media` 与外层 `@layer` 未闭合块内的 EOF `@layer` 语句同样确立层序。
    let sm1 = CompiledSheet::parse_css(
        "@media (min-width: 1px) { @layer ma, mb",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let sm2 = CompiledSheet::parse_css(
        "@layer mb { #e { color: rgb(2, 0, 0); } }\n\
         @layer ma { #e { color: rgb(0, 2, 0); } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_m = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sm1, &sm2],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_id("e")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_m.computed_value("color"), "rgb(2, 0, 0)");

    let sl1 = CompiledSheet::parse_css(
        "@layer outer { @layer i1, i2",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let sl2 = CompiledSheet::parse_css(
        "@layer outer.i2 { #e { color: rgb(3, 0, 0); } }\n\
         @layer outer.i1 { #e { color: rgb(0, 3, 0); } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_l = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sl1, &sl2],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_id("e")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_l.computed_value("color"), "rgb(3, 0, 0)");
}
