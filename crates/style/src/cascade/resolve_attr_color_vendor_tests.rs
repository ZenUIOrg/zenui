//! 供应商前缀拒收、转义 `color-scheme`、`NodeFacts` 属性投影、全形态 `attr()` 环检测、
//! 传统 sRGB 8-bit alpha / HSL / HWB 舍入与 OKLCH/LCH 无效色相阈值的回归测试。

use std::sync::Arc;

use super::{
    CapabilityMatrix, CascadePseudoElement, CascadeWideKeyword, ColorRgba, ColorSchemePref,
    CompiledSheet, Decl, ElementTree, Environment, Facts, Inherited, InlineDecl, NodeFacts,
    PropertyId, Resolve, ResolveTrace, StandardProperty, StyleLayers, Value,
};

fn resolve_full_standalone(css: &str, node: NodeFacts, env: &Environment) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect("parse css");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let facts = Facts::standalone(node);
    Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(env), None, env)
        .expect("resolve")
}

#[test]
fn rejected_vendor_properties_drop_wide_var_attr_supports_and_preserve_transition_property_case() {
    let env = Environment::full_cascade();

    // 1. 样式表与 `@supports` 对三个遗留供应商前缀属性连同 CSS-wide / `var()` / `attr()` 一律拒绝。
    let css = r#"
        @supports (-webkit-hyphens: initial) { #e { --s1: yes; } }
        @supports (-webkit-hyphens: var(--x)) { #e { --s2: yes; } }
        @supports (-webkit-backdrop-filter: inherit) { #e { --s3: yes; } }
        @supports (-webkit-backdrop-filter: var(--x)) { #e { --s4: yes; } }
        @supports (-moz-osx-font-smoothing: unset) { #e { --s5: yes; } }
        @supports (-moz-osx-font-smoothing: revert-layer) { #e { --s6: yes; } }
        @supports (-webkit-backdrop-filter: attr(data-v)) { #e { --s7: yes; } }
        @supports (-webkit-user-select: initial) { #e { --ok1: yes; } }
        @supports (-webkit-user-select: var(--x)) { #e { --ok2: yes; } }
        #e {
            --x: blur(4px);
            -webkit-hyphens: initial;
            -webkit-backdrop-filter: var(--x);
            -moz-osx-font-smoothing: revert;
            -webkit-user-select: var(--u, text);
            transition-property: -WEBKIT-BACKDROP-FILTER, -WEBKIT-HYPHENS, -MOZ-OSX-FONT-SMOOTHING, -WEBKIT-USER-SELECT;
            will-change: OPACITY, -WEBKIT-BACKDROP-FILTER, -WEBKIT-USER-SELECT;
        }
    "#;
    let tr = resolve_full_standalone(
        css,
        NodeFacts::new("div")
            .with_id("e")
            .with_attr("data-v", "blur(2px)"),
        &env,
    );
    for neg in ["--s1", "--s2", "--s3", "--s4", "--s5", "--s6", "--s7"] {
        assert_eq!(
            tr.computed_value(neg),
            "",
            "@supports must be false for {neg}"
        );
    }
    assert_eq!(tr.computed_value("--ok1"), "yes");
    assert_eq!(tr.computed_value("--ok2"), "yes");
    assert_eq!(tr.computed_value("-webkit-user-select"), "text");
    assert_eq!(tr.computed_value("-webkit-hyphens"), "");
    assert_eq!(tr.computed_value("-webkit-backdrop-filter"), "");
    assert_eq!(tr.computed_value("-moz-osx-font-smoothing"), "");
    assert_eq!(
        tr.computed_value("transition-property"),
        "-WEBKIT-BACKDROP-FILTER, -WEBKIT-HYPHENS, -MOZ-OSX-FONT-SMOOTHING, -webkit-user-select"
    );
    assert_eq!(
        tr.computed_value("will-change"),
        "OPACITY, -WEBKIT-BACKDROP-FILTER, -WEBKIT-USER-SELECT"
    );

    // 2. 样式表编译后零残留声明，且 `InlineDecl::parse_css` 与 `InlineDecl::from_decl` 同步拒收。
    let compiled = CompiledSheet::parse_css(
        "#e { -webkit-hyphens: initial; -webkit-backdrop-filter: var(--x); -moz-osx-font-smoothing: inherit; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("compile vendor-only");
    let parsed_inline = InlineDecl::parse_css(
        "-webkit-hyphens: initial; -webkit-backdrop-filter: var(--x); -moz-osx-font-smoothing: unset;",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse inline");
    assert!(parsed_inline.is_empty());

    let var_val = Value::try_from_css_with_raw(
        &zenui_css_value_parse::value::parse_value("var(--x)").expect("parse var"),
        Some("var(--x)"),
    )
    .expect("intern var");
    let manual_inline = vec![
        InlineDecl::from_decl(Decl::new(
            PropertyId::Standard(StandardProperty::WebkitBackdropFilter),
            Value::Wide(CascadeWideKeyword::Initial),
            false,
        )),
        InlineDecl::from_decl(Decl::new(
            PropertyId::Standard(StandardProperty::WebkitHyphens),
            var_val,
            false,
        )),
        InlineDecl::from_decl(Decl::new(
            PropertyId::Standard(StandardProperty::MozOsxFontSmoothing),
            Value::Wide(CascadeWideKeyword::Inherit),
            false,
        )),
    ];
    let layers = StyleLayers {
        utilities: &[&compiled],
        inline: &manual_inline,
        ..StyleLayers::EMPTY
    };
    let tr_manual = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_id("e")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve manual inline");
    assert!(!tr_manual.properties.contains_key("-webkit-backdrop-filter"));
    assert!(!tr_manual.properties.contains_key("-webkit-hyphens"));
    assert!(!tr_manual.properties.contains_key("-moz-osx-font-smoothing"));
    assert_eq!(compiled.rule_count(), 0);
}

#[test]
fn color_scheme_escaped_custom_idents_do_not_misclassify_used_scheme() {
    let dark_env = Environment {
        color_scheme: ColorSchemePref::Dark,
        ..Environment::full_cascade()
    };
    let light_env = Environment {
        color_scheme: ColorSchemePref::Light,
        ..Environment::full_cascade()
    };

    let cases: &[(&str, &Environment, &str)] = &[
        (
            r"#e { color-scheme: a\ dark; color: light-dark(rgb(1, 2, 3), rgb(4, 5, 6)); }",
            &dark_env,
            "rgb(1, 2, 3)",
        ),
        (
            r"#e { color-scheme: light\20 dark; color: light-dark(rgb(1, 2, 3), rgb(4, 5, 6)); }",
            &dark_env,
            "rgb(1, 2, 3)",
        ),
        (
            r"#e { color-scheme: only\ dark; color: light-dark(rgb(1, 2, 3), rgb(4, 5, 6)); }",
            &dark_env,
            "rgb(1, 2, 3)",
        ),
        (
            r"#e { color-scheme: dark a\ light; color: light-dark(rgb(1, 2, 3), rgb(4, 5, 6)); }",
            &light_env,
            "rgb(4, 5, 6)",
        ),
        (
            r"#e { color-scheme: \64 ark; color: light-dark(rgb(1, 2, 3), rgb(4, 5, 6)); }",
            &light_env,
            "rgb(4, 5, 6)",
        ),
    ];
    for &(css, env, expected) in cases {
        let tr = resolve_full_standalone(css, NodeFacts::new("div").with_id("e"), env);
        assert_eq!(tr.computed_value("color"), expected, "case `{css}`");
    }
}

#[test]
fn node_facts_id_and_classes_synthesize_html_attrs_for_selectors_attr_and_style_queries() {
    let env = Environment::full_cascade();

    // 1. 独立节点的 `[id]`/`[class]`/`[class~=]` 选择器与 `attr(id)`/`attr(class)`。
    let css = r#"
        [id="hero"] { --hit-id: ok; }
        [class="a b"] { --hit-cls-exact: ok; }
        [class~="b"] { --hit-cls-word: ok; }
        div {
            --a-id: attr(id);
            --a-cls: attr(class);
            content: attr(id) " / " attr(class);
        }
    "#;
    let node = NodeFacts::new("div")
        .with_id("hero")
        .with_classes(["a", "b"]);
    let tr = resolve_full_standalone(css, node, &env);
    assert_eq!(tr.computed_value("--hit-id"), "ok");
    assert_eq!(tr.computed_value("--hit-cls-exact"), "ok");
    assert_eq!(tr.computed_value("--hit-cls-word"), "ok");
    assert_eq!(tr.computed_value("--a-id"), "\"hero\"");
    assert_eq!(tr.computed_value("--a-cls"), "\"a b\"");
    assert_eq!(tr.computed_value("content"), "\"hero / a b\"");

    // 2. 显式 `with_attr("class", ...)` 优先于 `classes` 合成值（保留原始空白）。
    let explicit_node = NodeFacts::new("div")
        .with_id("hero")
        .with_classes(["a", "b"])
        .with_attr("class", "  a   b  ");
    let tr_explicit = resolve_full_standalone("div { --a-cls: attr(class); }", explicit_node, &env);
    assert_eq!(tr_explicit.computed_value("--a-cls"), "\"  a   b  \"");

    // 3. `@container style()` 在具名祖先快照路径与直接父级 / `::before` 路径下均识别合成 `id` 与 `class`。
    let mut tree = ElementTree::new();
    let gp = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_id("hero-gp")
                .with_classes(["gp1", "gp2"])
                .with_attr("data-role", "gp"),
        )
        .unwrap();
    let p = tree
        .add_node(
            Some(gp),
            NodeFacts::new("div")
                .with_id("hero-p")
                .with_classes(["p1", "p2"]),
        )
        .unwrap();
    let c = tree
        .add_node(Some(p), NodeFacts::new("div").with_id("child"))
        .unwrap();
    let tree = Arc::new(tree);

    let cq_css_exact = r#"
        [data-role="gp"] { container-name: outer; --tag-id: hero-gp; --tag-cls: gp1 gp2; }
        #hero-p { --p-id: hero-p; --p-cls: p1 p2; }
        @container outer style(--tag-id: attr(id type(*))) {
            #child { --outer-id: hit; }
        }
        @container outer style(--tag-cls: attr(class type(*))) {
            #child { --outer-cls: hit; }
        }
        @container style(--p-id: attr(id type(*))) {
            #child { --direct-id: hit; }
            #hero-p::before { --pseudo-id: hit; }
        }
        @container style(--p-cls: attr(class type(*))) {
            #child { --direct-cls: hit; }
            #hero-p::before { --pseudo-cls: hit; }
        }
    "#;
    let sheet =
        CompiledSheet::parse_css(cq_css_exact, CapabilityMatrix::FULL_CASCADE).expect("parse");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let gp_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), gp),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let p_inherited = Inherited::from_parent(&gp_tr.style);
    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), p),
        &p_inherited,
        Some(&gp_tr.style),
        &env,
    )
    .unwrap();
    let c_inherited = Inherited::from_parent(&p_tr.style);
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), c),
        &c_inherited,
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_tr.computed_value("--outer-id"), "hit");
    assert_eq!(c_tr.computed_value("--outer-cls"), "hit");
    assert_eq!(c_tr.computed_value("--direct-id"), "hit");
    assert_eq!(c_tr.computed_value("--direct-cls"), "hit");

    // 刻意构造无 `parent_attrs` 的直接父级 `Inherited`（模拟直连节点属性回退路径）验证 `::before`。
    let mut pseudo_inherited = Inherited::from_parent(&p_tr.style);
    if let Some(r) = pseudo_inherited.rare.as_mut() {
        Arc::make_mut(r).parent_attrs = None;
    }
    let pseudo_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), p)
            .with_pseudo_element(Some(CascadePseudoElement::Before)),
        &pseudo_inherited,
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(pseudo_tr.computed_value("--pseudo-id"), "hit");
    assert_eq!(pseudo_tr.computed_value("--pseudo-cls"), "hit");

    // 4. DOM `id`/`class` 快照不影响 `ComputedStyle` 结构 `Eq`（类排列顺序不变），
    //    同时 `Inherited::from_parent` 保留精确属性快照差异。
    let perm_a = resolve_full_standalone(
        ".a { z-index: 1; } .b { order: 2; }",
        NodeFacts::new("div").with_classes(["a", "b"]),
        &env,
    );
    let perm_b = resolve_full_standalone(
        ".a { z-index: 1; } .b { order: 2; }",
        NodeFacts::new("div").with_classes(["b", "a"]),
        &env,
    );
    assert_eq!(perm_a.style, perm_b.style);
    assert_ne!(
        Inherited::from_parent(&perm_a.style),
        Inherited::from_parent(&perm_b.style)
    );
}

#[test]
fn attr_cycle_detection_covers_all_attr_kinds_fallbacks_and_deferred_font_paths() {
    let env = Environment::full_cascade();

    // 1. 全部 6 种 `AttrKind` 终止的直接自环均冒泡至外层 `attr()` 回退（标准属性 + 自定义属性）。
    for (attr_val, prop, decl, expected) in [
        (
            "attr(data-s)",
            "content",
            r#"content: attr(data-s type(*), "fb");"#,
            "\"fb\"",
        ),
        (
            "attr(data-s raw-string)",
            "--x",
            "--x: attr(data-s type(*), fb);",
            "fb",
        ),
        (
            "attr(data-s raw-string, inner)",
            "--x",
            "--x: attr(data-s type(*), fb);",
            "fb",
        ),
        (
            "attr(data-s px, 9px)",
            "--x",
            "--x: attr(data-s type(*), 12px);",
            "12px",
        ),
        (
            "attr(data-s number, 9)",
            "--x",
            "--x: attr(data-s type(*), 12);",
            "12",
        ),
        (
            "attr(data-s bogus, 9px)",
            "--x",
            "--x: attr(data-s type(*), 12px);",
            "12px",
        ),
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ {decl} }}"),
            NodeFacts::new("div")
                .with_id("e")
                .with_attr("data-s", attr_val),
            &env,
        );
        assert_eq!(
            tr.computed_value(prop),
            expected,
            "direct cycle `{attr_val}`"
        );
    }

    // 2. 互循环 `data-a -> data-b -> data-a` 跳过中间回退、冒泡至 `data-a`；
    //    而语法非法 `type(<bogus>)` 在环检测前失败，仅触发 `data-b` 局部回退。
    let mutual = resolve_full_standalone(
        "#e { --x: attr(data-a type(*), outer); --y: attr(data-c type(*), outer-c); }",
        NodeFacts::new("div")
            .with_id("e")
            .with_attr("data-a", "attr(data-b type(*), mid)")
            .with_attr("data-b", "attr(data-a px, 9px)")
            .with_attr("data-c", "attr(data-d type(*), mid-d)")
            .with_attr("data-d", "attr(data-c type(<bogus>), inner)"),
        &env,
    );
    assert_eq!(mutual.computed_value("--x"), "outer");
    assert_eq!(mutual.computed_value("--y"), "mid-d");

    // 3. 大小写不同的 `data-s` 与 `DATA-S` 不视为同一环（与 Chrome 158 精确 raw-case 环键一致）。
    let case_tr = resolve_full_standalone(
        "#e { --x: attr(data-s type(*), fb); }",
        NodeFacts::new("div")
            .with_id("e")
            .with_attr("data-s", "attr(DATA-S)"),
        &env,
    );
    assert_eq!(case_tr.computed_value("--x"), "\"attr(DATA-S)\"");

    // 4. 回退分支内部自引用构成循环并产生 guaranteed-invalid（IACVT），且不污染外层无关 `attr()`。
    let fb_cyc = resolve_full_standalone(
        r#"
        #e {
            --m1: attr(data-missing, attr(data-missing, ok));
            --m2: attr(data-missing px, attr(data-missing px, 9px));
            --m3: attr(data-s type(<length>), attr(data-s raw-string));
            --m4: attr(data-missing, attr(data-other, ok));
            --m5: attr(data-other) attr(data-other);
            --m6: attr(data-wrap type(*), outer-ok);
            content: attr(data-missing, attr(data-missing, "ok"));
        }
        "#,
        NodeFacts::new("div")
            .with_id("e")
            .with_attr("data-s", "not-a-length")
            .with_attr("data-other", "hi")
            .with_attr("data-wrap", "attr(data-inner, attr(data-inner, ok))"),
        &env,
    );
    assert_eq!(fb_cyc.computed_value("--m1"), "");
    assert_eq!(fb_cyc.computed_value("--m2"), "");
    assert_eq!(fb_cyc.computed_value("--m3"), "");
    assert_eq!(fb_cyc.computed_value("--m4"), "\"hi\"");
    assert_eq!(fb_cyc.computed_value("--m5"), "\"hi\" \"hi\"");
    assert_eq!(fb_cyc.computed_value("--m6"), "outer-ok");
    assert_eq!(fb_cyc.computed_value("content"), "normal");

    // 5. Tarjan SCC / `collect_active_var_ids` 与 `font-size` 延迟展开路径与求值器保持同语义。
    let scc_and_font = resolve_full_standalone(
        r#"
        @property --len { syntax: "<length>"; inherits: false; initial-value: 10px; }
        #e {
            --y: rgb(7, 8, 9);
            --x: attr(data-a type(*), var(--y));
            color: var(--x);
            --len: 1em;
            font: attr(data-f type(<length>), 20px) / 1.5 sans-serif;
        }
        "#,
        NodeFacts::new("div")
            .with_id("e")
            .with_attr("data-a", "attr(data-a)")
            .with_attr("data-f", "attr(data-f px, 9px)"),
        &env,
    );
    assert_eq!(scc_and_font.computed_value("color"), "rgb(7, 8, 9)");
    assert_eq!(scc_and_font.computed_value("font-size"), "20px");

    // 6. `@container style()` 内 `attr()` 遵循相同的全类型环检测与回退活跃栈规则。
    let cq_attr_css = r#"
        #p { --x: fb; --z: ok; }
        @container style(--x: attr(data-s type(*), fb)) { #c { --hit1: yes; } }
        @container style(--z: attr(data-missing, attr(data-missing, ok))) { #c { --hit2: bad; } }
    "#;
    let sheet = CompiledSheet::parse_css(cq_attr_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let p = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_id("p")
                .with_attr("data-s", "attr(data-s)"),
        )
        .unwrap();
    let c = tree
        .add_node(Some(p), NodeFacts::new("div").with_id("c"))
        .unwrap();
    let tree = Arc::new(tree);
    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), p),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), c),
        &Inherited::from_parent(&p_tr.style),
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_tr.computed_value("--hit1"), "yes");
    assert_eq!(c_tr.computed_value("--hit2"), "");
}

#[test]
fn legacy_srgb_alpha_serialization_matches_8bit_roundtrip_table_and_preserves_modern_spaces() {
    let env = Environment::full_cascade();

    // 1. 典型 8-bit 往返边界值与 `hsl()`/`hwb()` 传统色空间。
    let legacy_cases = [
        ("#abcd", "rgba(170, 187, 204, 0.867)"),
        ("#01234580", "rgba(1, 35, 69, 0.5)"),
        ("#0000007f", "rgba(0, 0, 0, 0.498)"),
        ("rgba(10.4 20.6 30.5 / 0.123456)", "rgba(10, 21, 31, 0.12)"),
        ("rgba(0, 0, 0, 0.00196)", "rgba(0, 0, 0, 0)"),
        ("rgba(0, 0, 0, 0.00197)", "rgba(0, 0, 0, 0.004)"),
        ("rgba(0, 0, 0, 0.998039)", "rgba(0, 0, 0, 0.996)"),
        ("rgba(0, 0, 0, 0.99804)", "rgb(0, 0, 0)"),
        ("hsl(120 100% 50% / 0.501961)", "rgba(0, 255, 0, 0.5)"),
        ("hwb(120 0% 0% / 0.866667)", "rgba(0, 255, 0, 0.867)"),
    ];
    for (input, expected) in legacy_cases {
        let tr = resolve_full_standalone(
            &format!("#e {{ color: {input}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(tr.computed_value("color"), expected, "legacy `{input}`");
    }

    // 2. 全量 256 字节（8 位十六进制 alpha 通道 0x00..=0xff）均满足可无损往返该 8-bit 字节的最短 2/3 位小数。
    for byte in 0u16..=255 {
        let css = format!("#e {{ color: #000000{byte:02x}; }}");
        let tr = resolve_full_standalone(&css, NodeFacts::new("div").with_id("e"), &env);
        let got = tr.computed_value("color");
        if byte == 255 {
            assert_eq!(got, "rgb(0, 0, 0)");
        } else if byte == 0 {
            assert_eq!(got, "rgba(0, 0, 0, 0)");
        } else {
            let alpha_str = got
                .strip_prefix("rgba(0, 0, 0, ")
                .and_then(|s| s.strip_suffix(')'))
                .unwrap_or_else(|| panic!("unexpected `{got}` for byte {byte}"));
            let parsed: f64 = alpha_str.parse().expect("alpha float");
            let roundtrip = (parsed * 255.0 + 0.5).floor() as u16;
            assert_eq!(
                roundtrip, byte,
                "roundtrip mismatch for byte {byte}: `{got}`"
            );
            let frac_len = alpha_str.split('.').nth(1).map_or(0, str::len);
            assert!((1..=3).contains(&frac_len), "frac len for `{got}`");
        }
    }

    // 3. 现代色空间、相对色与含 `none` 的色值保持浮点序列化，不按 8-bit 截断。
    let modern_cases = [
        (
            "color(srgb 0 0 0 / 0.123456)",
            "color(srgb 0 0 0 / 0.123456)",
        ),
        (
            "oklch(0.5 0.1 120 / 0.123456)",
            "oklch(0.5 0.1 120 / 0.123456)",
        ),
        (
            "rgb(from red r g b / 0.123456)",
            "color(srgb 1 0 0 / 0.123456)",
        ),
    ];
    for (input, expected) in modern_cases {
        let tr = resolve_full_standalone(
            &format!("#e {{ color: {input}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(tr.computed_value("color"), expected, "modern `{input}`");
    }
}

#[test]
fn hsl_hwb_legacy_rounding_and_oklch_lch_powerless_hue_thresholds() {
    let env = Environment::full_cascade();

    // 1. 传统 `hsl()` / `hwb()` 8-bit 舍入精确对齐 Blink（含 `hsl(6 50% 50%)`、`hwb(200 10% 20%)` 与 `.5` 边界）。
    let legacy_rgb_cases = [
        (
            "hsl(6 50% 50%)",
            "rgb(191, 77, 64)",
            ColorRgba::new(191, 77, 64, 255),
        ),
        (
            "hwb(200 10% 20%)",
            "rgb(26, 145, 204)",
            ColorRgba::new(26, 145, 204, 255),
        ),
        (
            "hsl(14 50% 50%)",
            "rgb(191, 93, 64)",
            ColorRgba::new(191, 93, 64, 255),
        ),
        (
            "hsl(0 150% 75%)",
            "rgb(255, 96, 96)",
            ColorRgba::new(255, 96, 96, 255),
        ),
        (
            "hwb(0 150% 50%)",
            "rgb(191, 191, 191)",
            ColorRgba::new(191, 191, 191, 255),
        ),
    ];
    for (input, want_css, want_rgba) in legacy_rgb_cases {
        let tr = resolve_full_standalone(
            &format!("#e {{ color: {input}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(tr.computed_value("color"), want_css, "css `{input}`");
        assert_eq!(tr.style.text.color, want_rgba, "rgba8 `{input}`");
    }

    // 2. OKLCH `4e-6` 与 LCH `1e-4` 无效色相阈值：纯白/中性灰置 `none` 且保留 `C`，
    //    真实低彩度色（如 `oklab(0.5 0.000005 0)` 与 `color(srgb 0.5 0.5002 0.5)`）保留真实色相。
    let white_oklch = resolve_full_standalone(
        "#e { color: oklch(from rgb(255, 255, 255) l c h); }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert!(
        white_oklch.computed_value("color").ends_with(" none)"),
        "white oklch hue must be none: {}",
        white_oklch.computed_value("color")
    );
    let white_lch = resolve_full_standalone(
        "#e { color: lch(from rgb(255, 255, 255) l c h); }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert!(
        white_lch.computed_value("color").ends_with(" none)"),
        "white lch hue must be none: {}",
        white_lch.computed_value("color")
    );
    let below_eps = resolve_full_standalone(
        "#e { color: oklch(from oklab(0.5 0.000003 0) l c h); }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(
        below_eps.computed_value("color"),
        "oklch(0.5 0.000003 none)"
    );

    let above_eps = resolve_full_standalone(
        "#e { color: oklch(from oklab(0.5 0.000005 0) l c h); }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(above_eps.computed_value("color"), "oklch(0.5 0.000005 0)");

    let low_chroma = resolve_full_standalone(
        "#e { color: oklch(from color(srgb 0.5 0.5002 0.5) l c h); }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert!(
        !low_chroma.computed_value("color").contains("none"),
        "low-chroma green must retain hue above 4e-6: {}",
        low_chroma.computed_value("color")
    );
}

#[test]
fn registered_url_and_image_syntax_quotes_url_function_strings() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --u { syntax: "<url>"; inherits: false; initial-value: url(http://x/a); }
        @property --img { syntax: "<image>"; inherits: false; initial-value: url(http://x/init.png); }
        #init {}
        #authored { --u: url(http://x/b.png); --img: url(http://x/c.png); }
    "#;
    let tr_init = resolve_full_standalone(css, NodeFacts::new("div").with_id("init"), &env);
    assert_eq!(tr_init.computed_value("--u"), "url(\"http://x/a\")");
    assert_eq!(
        tr_init.computed_value("--img"),
        "url(\"http://x/init.png\")"
    );

    let tr_auth = resolve_full_standalone(css, NodeFacts::new("div").with_id("authored"), &env);
    assert_eq!(tr_auth.computed_value("--u"), "url(\"http://x/b.png\")");
    assert_eq!(tr_auth.computed_value("--img"), "url(\"http://x/c.png\")");
}

#[test]
fn computed_style_eq_stays_transparent_to_container_ancestor_attrs_and_host_propagation_carriers() {
    let env = Environment::full_cascade();
    let css = r#"
        .a { container-type: inline-size; container-name: card; }
        .b { order: 1; }
        .use-cqw { width: 50cqw; }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect("parse");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    // 1. 具名/尺寸容器父节点类顺序重排（`["a", "b"]` vs `["b", "a"]`）与未使用的 `id`/`data-x` 差异：
    //    父、子、孙三层的 `ComputedStyle` 均保持结构 `Eq`，而 `Inherited::from_parent` 保持差异敏感。
    let parent_a = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(
            NodeFacts::new("div")
                .with_id("p-a")
                .with_classes(["a", "b"])
                .with_attr("data-unused", "1"),
        ),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let parent_b = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(
            NodeFacts::new("div")
                .with_id("p-b")
                .with_classes(["b", "a"])
                .with_attr("data-unused", "2"),
        ),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(parent_a.style, parent_b.style);
    let child_inherited_a = Inherited::from_parent(&parent_a.style);
    let child_inherited_b = Inherited::from_parent(&parent_b.style);
    assert_ne!(child_inherited_a, child_inherited_b);

    let child_a = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("span")),
        &child_inherited_a,
        Some(&parent_a.style),
        &env,
    )
    .unwrap();
    let child_b = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("span")),
        &child_inherited_b,
        Some(&parent_b.style),
        &env,
    )
    .unwrap();
    assert_eq!(child_a.style, child_b.style);
    let grand_inherited_a = Inherited::from_parent(&child_a.style);
    let grand_inherited_b = Inherited::from_parent(&child_b.style);
    assert_ne!(grand_inherited_a, grand_inherited_b);

    let grand_a = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("em")),
        &grand_inherited_a,
        Some(&child_a.style),
        &env,
    )
    .unwrap();
    let grand_b = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("em")),
        &grand_inherited_b,
        Some(&child_b.style),
        &env,
    )
    .unwrap();
    assert_eq!(grand_a.style, grand_b.style);
    assert_ne!(
        Inherited::from_parent(&grand_a.style),
        Inherited::from_parent(&grand_b.style)
    );

    // 2. 容器实测尺寸变化（300px vs 500px）不破坏容器自身与无关子节点的 `ComputedStyle::Eq`，
    //    同时 `Inherited::from_parent` 灵敏感知尺寸变化并让 `50cqw` 子节点更新为 150px / 250px。
    let sized_300 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("a").with_container(
            super::ContainerTypeFact::InlineSize,
            vec!["card".to_owned()],
            Some((
                super::FixedPx::from_px_i32(300),
                super::FixedPx::from_px_i32(200),
            )),
        )),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let sized_500 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("a").with_container(
            super::ContainerTypeFact::InlineSize,
            vec!["card".to_owned()],
            Some((
                super::FixedPx::from_px_i32(500),
                super::FixedPx::from_px_i32(200),
            )),
        )),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(sized_300.style, sized_500.style);
    let sized_inherited_300 = Inherited::from_parent(&sized_300.style);
    let sized_inherited_500 = Inherited::from_parent(&sized_500.style);
    assert_ne!(sized_inherited_300, sized_inherited_500);

    let plain_child_300 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div")),
        &sized_inherited_300,
        Some(&sized_300.style),
        &env,
    )
    .unwrap();
    let plain_child_500 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div")),
        &sized_inherited_500,
        Some(&sized_500.style),
        &env,
    )
    .unwrap();
    assert_eq!(plain_child_300.style, plain_child_500.style);

    let cqw_child_300 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("use-cqw")),
        &sized_inherited_300,
        Some(&sized_300.style),
        &env,
    )
    .unwrap();
    let cqw_child_500 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("use-cqw")),
        &sized_inherited_500,
        Some(&sized_500.style),
        &env,
    )
    .unwrap();
    assert_eq!(cqw_child_300.computed_value("width"), "150px");
    assert_eq!(cqw_child_500.computed_value("width"), "250px");
}

#[test]
fn deferred_font_shorthand_attr_type_syntax_validates_before_cycle_breaking() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --em { syntax: "<length>"; inherits: false; initial-value: 10px; }
        @property --lh { syntax: "<length>"; inherits: false; initial-value: 13px; }
        #a { --em: 2em; font: attr(data-a type(<color>), 20px) sans-serif; }
        #b { --em: 2em; --f: attr(data-a type(<color>), 20px) sans-serif; font: var(--f); }
        #c { --em: 2em; font: attr(data-a type(<length>), 20px) sans-serif; }
        #d { --em: 2em; font: attr(data-a type(*), 20px) sans-serif; }
        #e { --em: 2em; font: attr(data-a type(<length>), 20px) sans-serif; }
        #f { --lh: 2lh; font: 20px / attr(data-a type(<color>), 1.5) sans-serif; }
        #f-cyc { --lh: 2lh; font: 20px / attr(data-a type(<length>), 1.5) sans-serif; }
        #g { --em: 2em; font: attr(data-a type(<length> | <color>), 20px) sans-serif; }
        #h { --em: 2em; font: attr(data-a type(<length>), 20px) sans-serif; }
        #i { --em: 2em; font: attr(data-a type(<color>), 20px) sans-serif; }
        #mid-ok { --em: 2em; --mid: var(--em); font: attr(data-a type(<color>), 20px) sans-serif; }
        #fb-cyc { --em: 2em; font: attr(data-a type(<color>), var(--em)) sans-serif; }
        #unreg-ok { --u: 2em; font: attr(data-a type(<color>), 20px) sans-serif; }
    "#;

    // 1. 语法不匹配时走回退分支，绝不误断 `--em` / `--lh` / 包装变量或触发 `font` 简写 IACVT。
    let tr_a = resolve_full_standalone(
        css,
        NodeFacts::new("div")
            .with_id("a")
            .with_attr("data-a", "var(--em)"),
        &env,
    );
    assert_eq!(tr_a.computed_value("font-size"), "20px");
    assert_eq!(tr_a.computed_value("font-family"), "sans-serif");
    assert_eq!(tr_a.computed_value("--em"), "40px");

    let tr_b = resolve_full_standalone(
        css,
        NodeFacts::new("div")
            .with_id("b")
            .with_attr("data-a", "var(--em)"),
        &env,
    );
    assert_eq!(tr_b.computed_value("font-size"), "20px");
    assert_eq!(tr_b.computed_value("--f"), "20px sans-serif");
    assert_eq!(tr_b.computed_value("--em"), "40px");

    let tr_e = resolve_full_standalone(
        css,
        NodeFacts::new("div")
            .with_id("e")
            .with_attr("data-a", "var(--em) red"),
        &env,
    );
    assert_eq!(tr_e.computed_value("font-size"), "20px");
    assert_eq!(tr_e.computed_value("--em"), "40px");

    let tr_f = resolve_full_standalone(
        css,
        NodeFacts::new("div")
            .with_id("f")
            .with_attr("data-a", "var(--lh)"),
        &env,
    );
    assert_eq!(tr_f.computed_value("font-size"), "20px");
    assert_eq!(tr_f.computed_value("line-height"), "30px");
    assert_eq!(tr_f.computed_value("--lh"), "60px");

    let tr_i = resolve_full_standalone(
        css,
        NodeFacts::new("div")
            .with_id("i")
            .with_attr("data-a", "calc(var(--em) + 4px)"),
        &env,
    );
    assert_eq!(tr_i.computed_value("font-size"), "20px");
    assert_eq!(tr_i.computed_value("--em"), "40px");

    let tr_mid = resolve_full_standalone(
        css,
        NodeFacts::new("div")
            .with_id("mid-ok")
            .with_attr("data-a", "var(--mid)"),
        &env,
    );
    assert_eq!(tr_mid.computed_value("font-size"), "20px");
    assert_eq!(tr_mid.computed_value("--em"), "40px");

    let tr_unreg = resolve_full_standalone(
        css,
        NodeFacts::new("div")
            .with_id("unreg-ok")
            .with_attr("data-a", "var(--u)"),
        &env,
    );
    assert_eq!(tr_unreg.computed_value("font-size"), "20px");

    // 2. 真实循环（语法匹配或回退自身引用延迟变量）必须继续正确破环并使 `font` 简写 IACVT。
    for (id, attr_val) in [
        ("c", "var(--em)"),
        ("d", "var(--em)"),
        ("g", "var(--em)"),
        ("h", "calc(var(--em) + 4px)"),
        ("fb-cyc", "var(--em)"),
    ] {
        let tr = resolve_full_standalone(
            css,
            NodeFacts::new("div")
                .with_id(id)
                .with_attr("data-a", attr_val),
            &env,
        );
        assert_eq!(
            tr.computed_value("font-size"),
            "16px",
            "real font-size cycle `#{id}` must break to IACVT"
        );
        assert_eq!(
            tr.computed_value("--em"),
            "10px",
            "real cycle `#{id}` must reset --em to initial-value"
        );
    }

    let tr_f_cyc = resolve_full_standalone(
        css,
        NodeFacts::new("div")
            .with_id("f-cyc")
            .with_attr("data-a", "var(--lh)"),
        &env,
    );
    assert_eq!(tr_f_cyc.computed_value("font-size"), "16px");
    assert_eq!(tr_f_cyc.computed_value("--lh"), "13px");
}

#[test]
fn bare_number_trig_uses_radians_and_handles_large_finite_radians_without_overflow() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --n { syntax: "<number>"; inherits: false; initial-value: 0; }
        #sin05 { opacity: calc(sin(0.5)); }
        #cos05 { opacity: calc(cos(0.5)); }
        #tan05 { opacity: calc(tan(0.5)); }
        #sinrad { opacity: sin(0.5rad); }
        #sindeg { opacity: sin(0.5deg); }
        #sinpi { --n: sin(pi); }
        #cospi2 { --n: cos(pi / 2); }
        #tanpi2 { --n: tan(pi / 2); }
        #invtanpi2 { --n: calc(1 / tan(pi / 2)); }
        #big { --n: calc(sin(1e307) + 10); }
        #big-def { width: calc(1px * (sin(1e307) + 10) + 10%); }
    "#;
    let check = |id: &str, prop: &str| {
        resolve_full_standalone(css, NodeFacts::new("div").with_id(id), &env).computed_value(prop)
    };
    assert_eq!(check("sin05", "opacity"), "0.479426");
    assert_eq!(check("cos05", "opacity"), "0.877583");
    assert_eq!(check("tan05", "opacity"), "0.546302");
    assert_eq!(check("sinrad", "opacity"), "0.479426");
    assert_eq!(check("sindeg", "opacity"), "0.00872654");
    assert_eq!(check("sinpi", "--n"), "0");
    assert_eq!(check("cospi2", "--n"), "0");
    // `tan(pi / 2)` 求得精确 `+inf`：注册 `<number>` 夹紧至 `f64::MAX`（`1.79769e+308`），
    // 且倒数 `1 / tan(pi / 2)` 精确归零（不会被裸 `f64::tan` 的 `1.63312e16` 污染）。
    assert_eq!(check("tanpi2", "--n"), "1.79769e+308");
    assert_eq!(check("invtanpi2", "--n"), "0");

    // 极大有限弧度（`|r| > 3.13e306`）不会因 `to_degrees()` 上溢退化为 `NaN` / `0`。
    let big_val: f64 = check("big", "--n").parse().expect("finite number");
    assert!(
        (9.0..=11.0).contains(&big_val),
        "sin(1e307) + 10 must stay finite in [9, 11], got {big_val}"
    );
    let big_def = check("big-def", "width");
    let px_str = big_def
        .strip_prefix("calc(10% + ")
        .and_then(|rest| rest.strip_suffix("px)"))
        .unwrap_or_else(|| panic!("expected `calc(10% + <finite>px)`, got `{big_def}`"));
    let big_def_px: f64 = px_str.parse().expect("finite px term");
    assert!(
        (9.0..=11.0).contains(&big_def_px),
        "deferred calc(1px * (sin(1e307) + 10) + 10%) px term must stay in [9, 11], got `{big_def}`"
    );
}
