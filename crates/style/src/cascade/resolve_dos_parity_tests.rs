//! DoS/OOM/栈深度/驻留池隔离/全树索引与 Chrome 158 规格对齐回归测试。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::deferred_math::{DeferredMathNode, MathF64};
use super::types::{FixedPx, MathLengthId};
use super::{
    CapabilityMatrix, ColorRgba, CompiledSheet, ContainerTypeFact, Decl, ElementTree, Environment,
    Facts, ForcedColorsPref, Inherited, InlineDecl, NodeFacts, PseudoStateFlags, Resolve,
    ResolveError, SheetBuilder, StyleLayers, ThemeVars,
};

fn resolve_one(css: &str, node: NodeFacts) -> super::ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let env = Environment::full_cascade();
    let facts = Facts::standalone(node);
    Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(&env), None, &env).unwrap()
}

#[test]
fn sheet_builder_caps_cumulative_rules_and_layers_without_quadratic_blowup() {
    let mut builder = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    let layers = (0..5_000)
        .map(|i| format!("l{i:04}"))
        .collect::<Vec<_>>()
        .join(", ");
    builder
        .push_stylesheet(&format!("@media (min-width: 1px) {{ @layer {layers}; }}"))
        .expect("5k conditional layers should ingest cleanly");
    let sheet = builder.build();
    assert_eq!(sheet.rule_count(), 0);

    // 跨多次 `push_stylesheet` 累计超过 MAX_PARSED_RULES_PER_SHEET 时返回错误而非无界增长。
    let mut overflow_builder = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    let chunk = ".a { color: red; }\n".repeat(4_096);
    let mut hit_err = false;
    for _ in 0..20 {
        if overflow_builder.push_stylesheet(&chunk).is_err() {
            hit_err = true;
            break;
        }
    }
    assert!(
        hit_err,
        "SheetBuilder must cap cumulative rules across repeated push_stylesheet calls"
    );
}

#[test]
fn standalone_theme_vars_resolution_enforces_element_custom_prop_byte_budget() {
    // 构造指数展开的 ThemeVars，总展开字节数超过 1 MiB，非根独立节点触发 resolve_theme_var_fallback 时必须报错而非 OOM。
    let mut css = String::from(":root { --a0: xxxxxxxxxxxxxxxx;");
    for i in 1..=11 {
        css.push_str(&format!("--a{i}: var(--a{0}) var(--a{0});", i - 1));
    }
    for i in 0..40 {
        css.push_str(&format!("--v{i}: var(--a11);"));
    }
    css.push('}');
    let theme = ThemeVars::parse_theme_css(&css).unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let facts = Facts::standalone(NodeFacts::new("div"));
    let res = Resolve::resolve_layers(
        &StyleLayers::EMPTY,
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    assert!(
        matches!(res, Err(ResolveError::EvalDepthExceeded { .. })),
        "ThemeVars expansion past 1 MiB must fail cleanly with EvalDepthExceeded, got {res:?}"
    );
}

#[test]
fn deferred_math_node_handles_deep_trees_iteratively_and_rejects_oversized_interning() {
    let mut deep = DeferredMathNode::Px(FixedPx::from_px_i32(1));
    for _ in 0..4_000 {
        deep = DeferredMathNode::Add(
            Box::new(deep),
            Box::new(DeferredMathNode::Px(FixedPx::from_px_i32(1))),
        );
    }
    let cloned = deep.clone();
    assert_eq!(deep, cloned);
    let mut h1 = DefaultHasher::new();
    deep.hash(&mut h1);
    let mut h2 = DefaultHasher::new();
    cloned.hash(&mut h2);
    assert_eq!(h1.finish(), h2.finish());
    assert!((deep.evaluate_px(100.0) - 4_001.0).abs() < 1e-6);
    assert!(deep.to_css_string().starts_with("calc("));
    assert!(MathLengthId::try_intern(deep).is_none());
    drop(cloned);

    // 解析层同样拦截嵌套括号放大 `calc()`（同时覆盖 CURRENT 与 FULL_CASCADE）。
    let mut expr = "1px".to_owned();
    for _ in 0..10 {
        expr = format!("({expr}{})", " + 1px".repeat(10));
    }
    let css = format!("view {{ width: calc({expr}); }}");
    assert!(CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT).is_err());
    assert!(CompiledSheet::parse_css(&css, CapabilityMatrix::FULL_CASCADE).is_err());

    // 正常小型 DeferredMathNode 仍可驻留并精确求值。
    let small = DeferredMathNode::Min(vec![
        DeferredMathNode::Percent(super::types::FixedPercent::from_f64_percent(50.0)),
        DeferredMathNode::Px(FixedPx::from_px_i32(20)),
    ]);
    let id = MathLengthId::try_intern(small).expect("small node should intern");
    assert!((id.resolve_px(100.0) - 20.0).abs() < 1e-4);
    assert!((id.resolve_px(20.0) - 10.0).abs() < 1e-4);
    let _ = MathF64::from_f64(1.0);
}

#[test]
fn readonly_supports_and_shorthand_validation_never_leak_math_lengths_pool() {
    let probe_px = 771_234;
    let probe_node = DeferredMathNode::Min(vec![
        DeferredMathNode::Percent(super::types::FixedPercent::from_f64_percent(10.0)),
        DeferredMathNode::Px(FixedPx::from_px_i32(probe_px)),
    ]);
    assert!(
        !MathLengthId::contains_node(&probe_node),
        "sentinel node must not be pre-interned"
    );
    for i in 0..=super::MAX_INTERNED_MATH_LENGTHS {
        let px = probe_px + i as i32;
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(&format!("(width: min(10%, {px}px))"))
                .unwrap()
        );
    }
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css(&format!("(flex: 1 0 min(10%, {probe_px}px))"))
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css(&format!("(font: min(10%, {probe_px}px) sans-serif)"))
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(width: min(10%, 999999px))")
            .unwrap(),
        "valid @supports min() query must remain true after > MAX_INTERNED_MATH_LENGTHS read-only checks"
    );
    assert!(
        !MathLengthId::contains_node(&probe_node),
        "read-only @supports / shorthand validation must never intern into global MATH_LENGTHS pool"
    );
}

#[test]
fn tree_index_keeps_wide_sibling_and_deep_chain_whole_tree_resolves_linear_and_accurate() {
    let env = Environment::full_cascade();

    // 1. 宽兄弟树（3,000 个子节点）：遍历全部节点校验 `:last-child`、`:nth-last-of-type(2)`。
    let mut wide = ElementTree::new();
    let root = wide.add_node(None, NodeFacts::new("div")).unwrap();
    let mut children = Vec::with_capacity(3_000);
    for i in 0..3_000 {
        let tag = if i % 2 == 0 { "div" } else { "span" };
        children.push(
            wide.add_node(Some(root), NodeFacts::new(tag).with_class("x"))
                .unwrap(),
        );
    }
    let wide = Arc::new(wide);
    let wide_sheet = CompiledSheet::parse_css(
        ".x:last-child { color: rgb(1, 2, 3); } span.x:nth-last-of-type(2) { background-color: rgb(4, 5, 6); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let wide_layers = StyleLayers {
        utilities: &[&wide_sheet],
        ..StyleLayers::EMPTY
    };
    let root_inherited = Inherited::root(&env);
    for (idx, &id) in children.iter().enumerate() {
        let facts = Facts::in_tree(Arc::clone(&wide), id);
        let style =
            Resolve::resolve_layers(&wide_layers, &facts, &root_inherited, None, &env).unwrap();
        if idx == 2_999 {
            assert_eq!(style.text.color, ColorRgba::new(1, 2, 3, 255));
        } else {
            assert_eq!(style.text.color, ColorRgba::new(0, 0, 0, 255));
        }
        if idx == 2_997 {
            assert_eq!(style.paint.background_color, ColorRgba::new(4, 5, 6, 255));
        } else {
            assert_eq!(style.paint.background_color, ColorRgba::TRANSPARENT);
        }
    }

    // 2. 深链树（3,000 层）：空表 + `:lang()` + `:dir()` + `@container` 遍历全部节点保持线性且语义精确。
    let mut deep = ElementTree::new();
    let d_root = deep
        .add_node(
            None,
            NodeFacts::new("div")
                .with_attr("lang", "fr-CA")
                .with_attr("dir", "rtl")
                .with_container(
                    ContainerTypeFact::Size,
                    vec!["outer".to_owned()],
                    Some((FixedPx::from_px_i32(400), FixedPx::from_px_i32(300))),
                ),
        )
        .unwrap();
    let mut chain = vec![d_root];
    let mut parent = d_root;
    for i in 1..3_000 {
        let mut nf = NodeFacts::new("div");
        if i == 1_500 {
            nf = nf.with_attr("lang", "");
        }
        parent = deep.add_node(Some(parent), nf).unwrap();
        chain.push(parent);
    }
    let deep = Arc::new(deep);
    // 空样式表全树遍历（原 O(N²) resolve_container_unit_basis 路径）。
    for &id in &chain {
        let facts = Facts::in_tree(Arc::clone(&deep), id);
        let _ = Resolve::resolve_layers(&StyleLayers::EMPTY, &facts, &root_inherited, None, &env)
            .unwrap();
    }
    // 语义检查：1499 继承 lang="fr-CA" 与 dir="rtl" 与 400px 容器，1500 起被 `lang=""` 重置。
    let deep_sheet = CompiledSheet::parse_css(
        r#"
        div:lang(fr):dir(rtl) { color: rgb(11, 22, 33); }
        @container outer (width >= 400px) { div { width: 10cqw; } }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let deep_layers = StyleLayers {
        utilities: &[&deep_sheet],
        ..StyleLayers::EMPTY
    };
    let mid_before = Resolve::resolve_layers_with_trace(
        &deep_layers,
        &Facts::in_tree(Arc::clone(&deep), chain[1_499]),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(mid_before.computed_value("color"), "rgb(11, 22, 33)");
    assert_eq!(mid_before.computed_value("width"), "40px");

    let mid_reset = Resolve::resolve_layers_with_trace(
        &deep_layers,
        &Facts::in_tree(Arc::clone(&deep), chain[1_500]),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(mid_reset.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(mid_reset.computed_value("width"), "40px");
}

#[test]
fn attr_empty_and_whitespace_fallback_url_taint_matches_chrome_158() {
    let direct_cases = [
        (
            r#".box { --empty: ; background-image: url("https://example.com/x.png" attr(data-m type(*), var(--empty))); }"#,
            NodeFacts::new("div").with_class("box"),
            r#"url("https://example.com/x.png")"#,
        ),
        (
            r#".box { --empty: ; background-image: url("https://example.com/x.png" attr(data-m type(*), var(--empty) )); }"#,
            NodeFacts::new("div").with_class("box"),
            r#"url("https://example.com/x.png")"#,
        ),
        (
            r#".box { --e: attr(data-x type(*)); background-image: url("https://example.com/x.png" var(--e)); }"#,
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("data-x", " "),
            r#"url("https://example.com/x.png")"#,
        ),
        (
            r#".box { background-image: url("https://example.com/x.png" attr(data-m type(*), "x")); }"#,
            NodeFacts::new("div").with_class("box"),
            "none",
        ),
        // 自定义属性间接包裹 `url(...)`：仅纯空 `var(--empty)` 回退不染污；含字面空白或存在 `data-x=" "` 时整条染污。
        (
            r#".box { --empty: ; --u: url("https://example.com/x.png" attr(data-m type(*), var(--empty))); background-image: var(--u); }"#,
            NodeFacts::new("div").with_class("box"),
            r#"url("https://example.com/x.png")"#,
        ),
        (
            r#".box { --empty: ; --u: url("https://example.com/x.png" attr(data-m type(*), var(--empty) )); background-image: var(--u); }"#,
            NodeFacts::new("div").with_class("box"),
            "none",
        ),
        (
            r#".box { --u: url("https://example.com/x.png" attr(data-x type(*))); background-image: var(--u); }"#,
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("data-x", " "),
            "none",
        ),
    ];
    for (css, node, expected) in direct_cases {
        let tr = resolve_one(css, node);
        assert_eq!(
            tr.computed_value("background-image"),
            expected,
            "mismatch for `{css}`"
        );
    }
}

#[test]
fn caret_color_auto_resolves_against_final_color_and_inherits_symbolically() {
    let tr_default = resolve_one(
        ".box { color: blue; }",
        NodeFacts::new("div").with_class("box"),
    );
    assert_eq!(tr_default.computed_value("caret-color"), "rgb(0, 0, 255)");
    assert_eq!(tr_default.computed_value("accent-color"), "auto");

    let tr_auto = resolve_one(
        ".box { color: blue; caret-color: auto; }",
        NodeFacts::new("div").with_class("box"),
    );
    assert_eq!(tr_auto.computed_value("caret-color"), "rgb(0, 0, 255)");

    let tr_oklch = resolve_one(
        ".box { color: oklch(0.6 0.2 120); caret-color: auto; }",
        NodeFacts::new("div").with_class("box"),
    );
    assert_eq!(
        tr_oklch.computed_value("caret-color"),
        tr_oklch.computed_value("color")
    );
    assert!(tr_oklch.computed_value("caret-color").starts_with("oklch("));

    // 父节点 `color: red; caret-color: auto;` -> 子节点 `color: green` 无论省略还是显式 `inherit` 均解析为子自身绿色。
    let env = Environment::full_cascade();
    let sheet = CompiledSheet::parse_css(
        ".p { color: red; caret-color: auto; } .c1 { color: green; } .c2 { color: green; caret-color: inherit; } .p2 { caret-color: blue; } .c3 { color: green; caret-color: initial; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let parent_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("p")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(parent_tr.computed_value("caret-color"), "rgb(255, 0, 0)");
    let child_inherited = Inherited::from_parent(&parent_tr.style);
    for cls in ["c1", "c2"] {
        let ctr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &child_inherited,
            Some(&parent_tr.style),
            &env,
        )
        .unwrap();
        assert_eq!(ctr.computed_value("caret-color"), "rgb(0, 128, 0)");
    }

    let parent_blue = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("p2")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(parent_blue.computed_value("caret-color"), "rgb(0, 0, 255)");
    let child_init = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("c3")),
        &Inherited::from_parent(&parent_blue.style),
        Some(&parent_blue.style),
        &env,
    )
    .unwrap();
    assert_eq!(child_init.computed_value("caret-color"), "rgb(0, 128, 0)");

    // forced-colors: active 下 `caret-color: auto` 追踪值与系统 CanvasText 同步。
    let fc_env = Environment {
        forced_colors: ForcedColorsPref::Active,
        ..Environment::full_cascade()
    };
    let fc_sheet = CompiledSheet::parse_css(
        ".box { color: blue; caret-color: auto; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let fc_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&fc_sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_class("box")),
        &Inherited::root(&fc_env),
        None,
        &fc_env,
    )
    .unwrap();
    assert_eq!(
        fc_tr.computed_value("caret-color"),
        fc_tr.computed_value("color")
    );
}

#[test]
fn attribute_includes_matcher_treats_non_ascii_unicode_spaces_as_word_chars() {
    let tr_nbsp = resolve_one(
        r#"[data-x~="a\00a0 b"] { color: rgb(10, 20, 30); }"#,
        NodeFacts::new("div").with_attr("data-x", "a\u{00A0}b"),
    );
    assert_eq!(tr_nbsp.computed_value("color"), "rgb(10, 20, 30)");

    let tr_ideographic = resolve_one(
        r#"[data-x~="a\3000 b"] { color: rgb(40, 50, 60); }"#,
        NodeFacts::new("div").with_attr("data-x", "a\u{3000}b"),
    );
    assert_eq!(tr_ideographic.computed_value("color"), "rgb(40, 50, 60)");

    let tr_vtab = resolve_one(
        r#"[data-x~="a\000b b"] { color: rgb(70, 80, 90); }"#,
        NodeFacts::new("div").with_attr("data-x", "a\u{000B}b"),
    );
    assert_eq!(tr_vtab.computed_value("color"), "rgb(70, 80, 90)");

    let tr_ascii_space = resolve_one(
        r#"[data-x~="a b"] { color: rgb(10, 20, 30); }"#,
        NodeFacts::new("div").with_attr("data-x", "a b"),
    );
    assert_eq!(tr_ascii_space.computed_value("color"), "rgb(0, 0, 0)");
}

#[test]
fn inline_decl_from_decl_drops_invalid_static_values_pre_cascade_and_validates_content_alt() {
    let bad = Decl::parse_inline(
        r#"content: "a" / open-quote; scroll-snap-type: bogus; transform: bogus(123); color: notacolor;"#,
    )
    .unwrap();
    let inline: Vec<InlineDecl> = bad.into_iter().map(InlineDecl::from_decl).collect();
    let base = CompiledSheet::parse_css(
        ".box { color: green; scroll-snap-type: x mandatory; transform: translateX(10px); content: \"ok\"; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let env = Environment::full_cascade();
    let tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            base: &[&base],
            inline: &inline,
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_class("box")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr.computed_value("color"), "rgb(0, 128, 0)");
    assert_eq!(tr.computed_value("scroll-snap-type"), "x mandatory");
    assert_eq!(tr.computed_value("transform"), "translateX(10px)");
    assert_eq!(tr.computed_value("content"), r#""ok""#);

    // 经 `var()` 展开出的非法 alt-text（quote / url / 非法 counter）亦须在求值期拒绝（IACVT -> normal）。
    for bad_alt in [
        r#".box { --a: open-quote; content: "a" / var(--a); }"#,
        r#".box { --a: url("https://example.com/x.png"); content: "a" / var(--a); }"#,
        r#".box { --a: counter(123); content: "a" / var(--a); }"#,
    ] {
        let t = resolve_one(bad_alt, NodeFacts::new("div").with_class("box"));
        assert_eq!(t.computed_value("content"), "normal", "case `{bad_alt}`");
    }
    let ok_alt = resolve_one(
        r#".box { --a: "b" "c"; content: "a" / var(--a); }"#,
        NodeFacts::new("div").with_class("box"),
    );
    assert_eq!(ok_alt.computed_value("content"), r#""a" / "b" "c""#);
}

#[test]
fn full_precision_time_angle_stroke_numeric_bounds_and_multi_keyword_display_match_chrome_158() {
    let tr = resolve_one(
        r#"
        .a {
            transition-duration: 0.4ms;
            transition-delay: -0.4ms;
            animation-duration: calc(infinity * 1s);
            animation-delay: calc(-infinity * 1s);
            rotate: 0.0004deg;
            filter: hue-rotate(0.0004deg);
            stroke-width: 0.001;
            z-index: -2147483648;
            order: 1000000;
            grid-column-start: 100000000;
            grid-column-end: span 100000000;
            -webkit-line-clamp: 1000000;
            display: inline flex;
        }
        "#,
        NodeFacts::new("div").with_class("a"),
    );
    assert_eq!(tr.computed_value("transition-duration"), "0.0004s");
    assert_eq!(tr.computed_value("transition-delay"), "-0.0004s");
    assert_eq!(tr.computed_value("animation-duration"), "1.79769e+308s");
    assert_eq!(tr.computed_value("animation-delay"), "-1.79769e+308s");
    assert_eq!(tr.computed_value("rotate"), "0.0004deg");
    assert_eq!(tr.computed_value("filter"), "hue-rotate(0.0004deg)");
    assert_eq!(tr.computed_value("stroke-width"), "0.001px");
    assert_eq!(tr.computed_value("z-index"), "-2147483648");
    assert_eq!(tr.computed_value("order"), "1e+06");
    assert_eq!(tr.computed_value("grid-column-start"), "1e+07");
    assert_eq!(tr.computed_value("grid-column-end"), "span 1e+07");
    assert_eq!(tr.computed_value("-webkit-line-clamp"), "1e+06");
    assert_eq!(tr.computed_value("display"), "inline-flex");

    let tr2 = resolve_one(
        r#"
        .b {
            transition-duration: 0.6ms, 9999999999s, calc(-infinity * 1s);
            rotate: 1rad;
            filter: hue-rotate(calc(infinity * 1deg));
            display: inline flow-root;
        }
        "#,
        NodeFacts::new("div").with_class("b"),
    );
    assert_eq!(
        tr2.computed_value("transition-duration"),
        "0.0006s, 1e+10s, 0s"
    );
    assert_eq!(tr2.computed_value("rotate"), "57.2958deg");
    assert_eq!(tr2.computed_value("filter"), "hue-rotate(2.86708e+15deg)");
    assert_eq!(tr2.computed_value("display"), "inline-block");

    let tr3 = resolve_one(
        r#".c { rotate: calc(-infinity * 1deg); display: block flow-root; }"#,
        NodeFacts::new("div").with_class("c"),
    );
    assert_eq!(tr3.computed_value("rotate"), "-2.86708e+15deg");
    assert_eq!(tr3.computed_value("display"), "flow-root");

    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(display: inline flex)")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(display: block list-item)")
            .unwrap()
    );

    // End-to-end FullCascade `@property` 容错：无效 `!important` 与未知描述符不影响注册。
    let tr_prop = resolve_one(
        r#"
        @property --ok { syntax: "<color>"; inherits: false; initial-value: green; foo: bar !important; }
        @property --dup { syntax: "<color>"; inherits: false; initial-value: blue; initial-value: green !important; }
        @property --bad { syntax: "<color>"; inherits: false; initial-value: red; initial-value: notacolor; }
        .p { color: var(--ok, red); background-color: var(--dup, red); border-top-color: var(--bad, rgb(9, 8, 7)); }
        "#,
        NodeFacts::new("div")
            .with_class("p")
            .with_states(PseudoStateFlags::ROOT),
    );
    assert_eq!(tr_prop.computed_value("color"), "rgb(0, 128, 0)");
    assert_eq!(tr_prop.computed_value("background-color"), "rgb(0, 0, 255)");
    assert_eq!(tr_prop.computed_value("border-top-color"), "rgb(9, 8, 7)");
}
