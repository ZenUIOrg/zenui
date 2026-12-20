//! DoS/OOM/栈深度/驻留池隔离/全树索引与 Chrome 158 规格对齐回归测试。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

use super::deferred_math::{DeferredMathNode, MathF64};
use super::property::CustomPropId;
use super::sheet::SheetParseError;
use super::types::{FixedPx, MathLengthId};
use super::value::{DeclInternError, MAX_INTERNED_VALUE_BYTES};
use super::{
    CapabilityMatrix, ColorRgba, CompiledSheet, ContainerTypeFact, Decl, ElementTree, Environment,
    Facts, ForcedColorsPref, Inherited, InlineDecl, NodeFacts, PseudoStateFlags, Resolve,
    ResolveError, SheetBuilder, StyleLayers, ThemeVars,
};

fn resolve_one_result(css: &str, node: NodeFacts) -> Result<super::ResolveTrace, ResolveError> {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let env = Environment::full_cascade();
    let facts = Facts::standalone(node);
    Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(&env), None, &env)
}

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

#[test]
fn property_initial_value_substitution_invalidates_rule_while_malformed_descriptor_recovers() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --p1 { syntax: "*"; inherits: false; initial-value: var(--x); }
        @property --p2 { syntax: "*"; inherits: false; initial-value: attr(data-x); }
        @property --p3 { syntax: "<color>"; inherits: true; initial-value: red; initial-value: var(--x); }
        @property --p4 { syntax: "<color>"; inherits: true; initial-value: red; initial-value: attr(data-x); }
        @property --ok1 { syntax: "<color>"; inherits: true; initial-value: red; initial-value: var(); }
        @property --ok2 { syntax: "<color>"; inherits: true; initial-value: red; initial-value: ); }
        @property --ok3 { syntax: "<color>"; inherits: true; initial-value: red; initial-value: 10px !important; }
        @property --ok4 { syntax: "<color>"; inherits: true; initial-value: var(--x); initial-value: green; }
        #parent { --p1: blue; --p2: blue; }
        #child {
            color: var(--p1, green);
            background-color: var(--p2, green);
            border-top-color: var(--p3, green);
            border-right-color: var(--p4, green);
            border-bottom-color: var(--ok1, blue);
            border-left-color: var(--ok2, blue);
            outline-color: var(--ok3, blue);
            text-decoration-color: var(--ok4, blue);
        }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let p = tree
        .add_node(None, NodeFacts::new("div").with_id("parent"))
        .unwrap();
    let c = tree
        .add_node(Some(p), NodeFacts::new("div").with_id("child"))
        .unwrap();
    let tree = Arc::new(tree);
    let parent_style = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), p),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let child_inherited = Inherited::from_parent(&parent_style);
    let tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, c),
        &child_inherited,
        Some(&parent_style),
        &env,
    )
    .unwrap();
    assert_eq!(tr.computed_value("color"), "rgb(0, 0, 255)");
    assert_eq!(tr.computed_value("background-color"), "rgb(0, 0, 255)");
    assert_eq!(tr.computed_value("border-top-color"), "rgb(0, 128, 0)");
    assert_eq!(tr.computed_value("border-right-color"), "rgb(0, 128, 0)");
    assert_eq!(tr.computed_value("border-bottom-color"), "rgb(255, 0, 0)");
    assert_eq!(tr.computed_value("border-left-color"), "rgb(255, 0, 0)");
    assert_eq!(tr.computed_value("outline-color"), "rgb(255, 0, 0)");
    assert_eq!(tr.computed_value("text-decoration-color"), "rgb(0, 128, 0)");
}

#[test]
fn text_decoration_rejects_discontinuous_lines_and_transition_accepts_keyword_property_names() {
    for bad in [
        "underline red overline",
        "underline solid overline",
        "underline 2px overline",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(&format!("(text-decoration: {bad})"))
                .unwrap(),
            "@supports must reject discontinuous text-decoration `{bad}`"
        );
    }
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(text-decoration: underline overline red)")
            .unwrap()
    );

    let css = r#"
        .a { text-decoration: solid blue; text-decoration: underline red overline; }
        .b { --d: underline red overline; text-decoration: var(--d); }
        .c { text-decoration: underline overline red; }
        .t1 { transition: ease ease; }
        .t2 { transition: ease linear; }
        .t3 { transition: normal normal; }
        .t4 { transition: allow-discrete allow-discrete; }
    "#;
    let tr_a = resolve_one(css, NodeFacts::new("div").with_class("a"));
    assert_eq!(tr_a.computed_value("text-decoration-line"), "none");
    assert_eq!(
        tr_a.computed_value("text-decoration-color"),
        "rgb(0, 0, 255)"
    );

    let tr_b = resolve_one(css, NodeFacts::new("div").with_class("b"));
    assert_eq!(tr_b.computed_value("text-decoration-line"), "none");
    assert_eq!(tr_b.computed_value("text-decoration-color"), "rgb(0, 0, 0)");

    let tr_c = resolve_one(css, NodeFacts::new("div").with_class("c"));
    assert_eq!(
        tr_c.computed_value("text-decoration-line"),
        "underline overline"
    );
    assert_eq!(
        tr_c.computed_value("text-decoration-color"),
        "rgb(255, 0, 0)"
    );

    for (cls, expected_prop) in [
        ("t1", "ease"),
        ("t2", "linear"),
        ("t3", "normal"),
        ("t4", "allow-discrete"),
    ] {
        let tr = resolve_one(css, NodeFacts::new("div").with_class(cls));
        assert_eq!(tr.computed_value("transition-property"), expected_prop);
    }
}

#[test]
fn fallback_longhands_clip_path_grid_tracks_and_transform_canonicalize_zero_and_case() {
    let css = r#"
        .a {
            vertical-align: 0;
            table-layout: FIXED;
            border-collapse: COLLAPSE;
            caption-side: BOTTOM;
            appearance: AUTO;
            scroll-behavior: SMOOTH;
            contain: LAYOUT STYLE PAINT;
            break-inside: AVOID;
            mask-repeat: REPEAT NO-REPEAT;
            mask-clip: PADDING-BOX;
            mask-mode: ALPHA;
            mask-composite: SUBTRACT;
            transition-behavior: ALLOW-DISCRETE;
            field-sizing: CONTENT;
            scrollbar-gutter: STABLE BOTH-EDGES;
            clip-path: CONTENT-BOX INSET(0);
            animation-timeline: SCROLL(ROOT INLINE), --MyTimeline;
            animation-range-start: ENTRY 0;
            animation-range-end: EXIT 100%;
            grid-template-columns: [LineA] REPEAT(2, 10PX) 0 [LineB] AUTO;
            grid-template-rows: [RowA] REPEAT(AUTO-FILL, 10PX) 0 [RowB];
            column-count: 1000000;
            transform: PERSPECTIVE(NONE) TRANSLATE(0) ROTATE(0) SCALE(0);
            opacity: 0;
            z-index: 0;
        }
        .b {
            vertical-align: TOP;
            clip-path: CIRCLE(50% AT CENTER);
            contain: SIZE LAYOUT STYLE PAINT;
            grid-template-columns: NONE;
            animation-timeline: VIEW(10PX 0 INLINE);
            animation-range-start: ENTRY 0%;
        }
        .c {
            clip-path: POLYGON(NONZERO, 0 0, 100% 0, 100% 100%);
            contain: PAINT LAYOUT;
        }
        .d {
            clip-path: PATH(NONZERO, "M 0 0 L 10 10 Z");
        }
        .e {
            clip-path: XYWH(0 0 10px 20px);
        }
    "#;
    let tr_a = resolve_one(css, NodeFacts::new("div").with_class("a"));
    assert_eq!(tr_a.computed_value("vertical-align"), "0px");
    assert_eq!(tr_a.computed_value("table-layout"), "fixed");
    assert_eq!(tr_a.computed_value("border-collapse"), "collapse");
    assert_eq!(tr_a.computed_value("caption-side"), "bottom");
    assert_eq!(tr_a.computed_value("appearance"), "auto");
    assert_eq!(tr_a.computed_value("scroll-behavior"), "smooth");
    assert_eq!(tr_a.computed_value("contain"), "content");
    assert_eq!(tr_a.computed_value("break-inside"), "avoid");
    assert_eq!(tr_a.computed_value("mask-repeat"), "repeat-x");
    assert_eq!(tr_a.computed_value("mask-clip"), "padding-box");
    assert_eq!(tr_a.computed_value("mask-mode"), "alpha");
    assert_eq!(tr_a.computed_value("mask-composite"), "subtract");
    assert_eq!(tr_a.computed_value("transition-behavior"), "allow-discrete");
    assert_eq!(tr_a.computed_value("field-sizing"), "content");
    assert_eq!(tr_a.computed_value("scrollbar-gutter"), "stable both-edges");
    assert_eq!(tr_a.computed_value("clip-path"), "inset(0px) content-box");
    assert_eq!(
        tr_a.computed_value("animation-timeline"),
        "scroll(root inline), --MyTimeline"
    );
    assert_eq!(tr_a.computed_value("animation-range-start"), "entry 0px");
    assert_eq!(tr_a.computed_value("animation-range-end"), "exit");
    assert_eq!(
        tr_a.computed_value("grid-template-columns"),
        "[LineA] repeat(2, 10px) 0px [LineB] auto"
    );
    assert_eq!(
        tr_a.computed_value("grid-template-rows"),
        "[RowA] repeat(auto-fill, 10px) 0px [RowB]"
    );
    assert_eq!(tr_a.computed_value("column-count"), "65535");
    assert_eq!(
        tr_a.computed_value("transform"),
        "perspective(none) translate(0px) rotate(0deg) scale(0)"
    );
    assert_eq!(tr_a.computed_value("opacity"), "0");
    assert_eq!(tr_a.computed_value("z-index"), "0");

    let tr_b = resolve_one(css, NodeFacts::new("div").with_class("b"));
    assert_eq!(tr_b.computed_value("vertical-align"), "top");
    assert_eq!(tr_b.computed_value("clip-path"), "circle(50% at 50% 50%)");
    assert_eq!(tr_b.computed_value("contain"), "strict");
    assert_eq!(tr_b.computed_value("grid-template-columns"), "none");
    assert_eq!(
        tr_b.computed_value("animation-timeline"),
        "view(inline 10px 0px)"
    );
    assert_eq!(tr_b.computed_value("animation-range-start"), "entry");

    let tr_c = resolve_one(css, NodeFacts::new("div").with_class("c"));
    assert_eq!(
        tr_c.computed_value("clip-path"),
        "polygon(0px 0px, 100% 0px, 100% 100%)"
    );
    assert_eq!(tr_c.computed_value("contain"), "layout paint");

    let tr_d = resolve_one(css, NodeFacts::new("div").with_class("d"));
    assert_eq!(
        tr_d.computed_value("clip-path"),
        "path(\"M 0 0 L 10 10 Z\")"
    );

    let tr_e = resolve_one(css, NodeFacts::new("div").with_class("e"));
    assert_eq!(
        tr_e.computed_value("clip-path"),
        "inset(0px calc(100% - 10px) calc(100% - 20px) 0px)"
    );
}

#[test]
fn custom_property_budget_enforced_on_iacvt_cycle_fallback_and_property_initial_value_cap() {
    // 1. 单条超过 64 KiB 的 `@property initial-value` 在构表期即被容量上限拒绝。
    let huge_css = format!(
        "@property --huge {{ syntax: \"*\"; inherits: false; initial-value: {}; }}",
        "a".repeat(MAX_INTERNED_VALUE_BYTES + 16)
    );
    assert!(matches!(
        CompiledSheet::parse_css(&huge_css, CapabilityMatrix::FULL_CASCADE),
        Err(SheetParseError::Intern(DeclInternError::ValueCapacity))
    ));

    // 2. 20×60 KB `@property` 经 IACVT 回退填满 `RegisteredProps` 时触发 1 MiB 预算报错。
    let mut iacvt_css = String::new();
    let payload = "a".repeat(60_000);
    for i in 0..20 {
        iacvt_css.push_str(&format!(
            "@property --p{i} {{ syntax: \"<string>\"; inherits: false; initial-value: \"{payload}\"; }}\n"
        ));
    }
    iacvt_css.push_str(".box {");
    for i in 0..20 {
        iacvt_css.push_str(&format!("--p{i}: var(--missing);"));
    }
    iacvt_css.push('}');
    assert!(matches!(
        resolve_one_result(&iacvt_css, NodeFacts::new("div").with_class("box")),
        Err(ResolveError::EvalDepthExceeded { .. })
    ));

    // 3. 20×60 KB 循环自定义属性在破环回退时同样受 1 MiB 预算约束。
    let mut cycle_css = String::new();
    for i in 0..20 {
        cycle_css.push_str(&format!(
            "@property --c{i} {{ syntax: \"<string>\"; inherits: false; initial-value: \"{payload}\"; }}\n"
        ));
    }
    cycle_css.push_str(".box {");
    for i in 0..20 {
        let next = (i + 1) % 20;
        cycle_css.push_str(&format!("--c{i}: var(--c{next});"));
    }
    cycle_css.push('}');
    assert!(matches!(
        resolve_one_result(&cycle_css, NodeFacts::new("div").with_class("box")),
        Err(ResolveError::EvalDepthExceeded { .. })
    ));

    // 4. 预算内的正常 IACVT 回退继续生效。
    let tr_ok = resolve_one(
        r#"@property --small { syntax: "<color>"; inherits: false; initial-value: green; }
           .box { --small: var(--missing); color: var(--small); }"#,
        NodeFacts::new("div").with_class("box"),
    );
    assert_eq!(tr_ok.computed_value("color"), "rgb(0, 128, 0)");
}

#[test]
fn revert_layer_unwinding_stays_linear_across_theme_custom_and_standard_properties() {
    let layers_count = 3_000usize;

    // 1. `ThemeVars::parse_theme_css` 大层数 `revert-layer` 展开保持线性耗时。
    let mut theme_css = String::from("@layer l0 { :root { --x: 12px; } }\n");
    for i in 1..layers_count {
        theme_css.push_str(&format!(
            "@layer l{i} {{ :root {{ --x: revert-layer; }} }}\n"
        ));
    }
    let t0 = Instant::now();
    let tv = ThemeVars::parse_theme_css(&theme_css).unwrap();
    assert!(t0.elapsed().as_millis() < 5_000);
    let x_id = CustomPropId::lookup_existing("--x").unwrap();
    assert_eq!(tv.get(x_id), Some("12px"));

    // 2. 自定义属性（直接 + 间接 `var()`）与标准属性（含 `direction`）大层数展开线性完成且保留语义。
    let mut css = String::from(
        "@layer base { .box { --v: 18px; --d: 24px; padding-top: 22px; direction: rtl; } }\n",
    );
    for i in 1..layers_count {
        css.push_str(&format!(
            "@layer s{i} {{ .box {{ --v: var(--missing, revert-layer); --d: revert-layer; padding-top: revert-layer; direction: revert-layer; }} }}\n"
        ));
    }
    let t1 = Instant::now();
    let tr = resolve_one(&css, NodeFacts::new("div").with_class("box"));
    assert!(t1.elapsed().as_millis() < 5_000);
    assert_eq!(tr.computed_value("--v"), "18px");
    assert_eq!(tr.computed_value("--d"), "24px");
    assert_eq!(tr.computed_value("padding-top"), "22px");
    assert_eq!(tr.computed_value("direction"), "rtl");

    // 3. `!important` 反转层序下的 `revert-layer` 展开语义与线性游标完全一致。
    let imp_css = r#"
        @layer a, b, c;
        @layer a { .box { color: red; color: revert-layer !important; } }
        @layer b { .box { color: blue !important; } }
        @layer c { .box { color: green; } }
    "#;
    let tr_imp = resolve_one(imp_css, NodeFacts::new("div").with_class("box"));
    assert_eq!(tr_imp.computed_value("color"), "rgb(0, 0, 0)");
}

#[test]
fn selector_match_budget_and_indexed_class_lookup_bound_standalone_and_tree_matching() {
    let env = Environment::full_cascade();

    // 1. 大量 class × 大量 `.missing{i}` 规则借助排序索引在 standalone 与 tree 上均线性完成。
    let n = 8_000usize;
    let mut multi_rule_css = String::new();
    for i in 0..n {
        multi_rule_css.push_str(&format!(".missing{i} {{ color: red; }}\n"));
    }
    multi_rule_css.push_str(".hit { color: green; }\n");
    let sheet = CompiledSheet::parse_css(&multi_rule_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let big_node = NodeFacts::new("div")
        .with_classes((0..n).map(|i| format!("c{i}")))
        .with_class("hit");

    let t0 = Instant::now();
    let tr_standalone = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(big_node.clone()),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_standalone.computed_value("color"), "rgb(0, 128, 0)");
    assert!(t0.elapsed().as_millis() < 5_000);

    let mut tree = ElementTree::new();
    let root = tree.add_node(None, big_node).unwrap();
    let tree = Arc::new(tree);
    let t1 = Instant::now();
    let tr_tree = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, root),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_tree.computed_value("color"), "rgb(0, 128, 0)");
    assert!(t1.elapsed().as_millis() < 5_000);

    // 2. standalone `:not(...)` 触及 `MatchBudget` 时 fail-closed，绝不翻转误命中。
    let huge_not_branches = (0..40_000)
        .map(|i| format!(".nope{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let tr_not = resolve_one(
        &format!("div:not({huge_not_branches}) {{ color: red; }}"),
        NodeFacts::new("div"),
    );
    assert_eq!(tr_not.computed_value("color"), "rgb(0, 0, 0)");

    // 3. 大小写无关子串属性选择器 `[data-big*="NEEDLE" i]` 零堆拷贝正确匹配大属性。
    let mut big_attr = "a".repeat(200_000);
    big_attr.push_str("NeEdLe");
    let tr_sub = resolve_one(
        r#"div[data-big*="needle" i] { color: green; }"#,
        NodeFacts::new("div").with_attr("data-big", big_attr),
    );
    assert_eq!(tr_sub.computed_value("color"), "rgb(0, 128, 0)");
}

#[test]
fn attr_substitution_rejects_oversized_attributes_before_allocation() {
    let huge = "x".repeat(2 * 1024 * 1024);
    let ctrl_amp = "\0".repeat(20_000);

    for (css, val) in [
        (".box { --v: attr(data-big); }", huge.as_str()),
        (".box { --v: attr(data-big raw-string); }", huge.as_str()),
        (".box { --v: attr(data-big type(*)); }", huge.as_str()),
        (".box { content: attr(data-big); }", huge.as_str()),
        (
            ".box { content: attr(data-big type(<string>)); }",
            huge.as_str(),
        ),
        (".box { --v: attr(data-big); }", ctrl_amp.as_str()),
        (
            ".box { content: attr(data-big raw-string); }",
            ctrl_amp.as_str(),
        ),
    ] {
        let res = resolve_one_result(
            css,
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("data-big", val),
        );
        assert!(
            matches!(res, Err(ResolveError::EvalDepthExceeded { .. })),
            "expected EvalDepthExceeded for `{css}`, got {res:?}"
        );
    }
}

#[test]
fn direction_var_substitution_enforces_current_capability_matrix() {
    use super::{CapabilityError, CapabilityStatus};
    // S02 已解锁 `direction`；此处继续验证未审 FULL_CASCADE 表中的 S04/S05 延后属性（`isolation`）
    // 含 `var()` 时绝不绕过 CURRENT 门禁，同时验证 `direction: var(--d)` 走 S02 正常解析。
    let dir_sheet = CompiledSheet::parse_css(
        ".box { --d: rtl; direction: var(--d); }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let env_cur = Environment::new();
    let dir_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&dir_sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("box")),
        &Inherited::root(&env_cur),
        None,
        &env_cur,
    )
    .expect("S02 direction: var(--d) resolves cleanly");
    assert_eq!(dir_tr.computed_value("direction"), "rtl");

    let iso_sheet = CompiledSheet::parse_css(
        ".box { --i: isolate; isolation: var(--i); }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let iso_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&iso_sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("box")),
        &Inherited::root(&env_cur),
        None,
        &env_cur,
    )
    .expect("S04 isolation: var(--i) resolves cleanly");
    assert_eq!(iso_tr.computed_value("isolation"), "isolate");

    let sheet = CompiledSheet::parse_css(
        ".box { --f: revert-layer; backdrop-filter: var(--f); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let err = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("view").with_class("box")),
        &Inherited::root(&env_cur),
        None,
        &env_cur,
    )
    .expect_err(
        "unchecked FULL_CASCADE sheet with Deferred(S09) `backdrop-filter` must fail CURRENT resolve",
    );
    assert!(
        matches!(
            err,
            ResolveError::Capability(CapabilityError {
                status: CapabilityStatus::Deferred { step: "S09", .. },
                ..
            })
        ),
        "expected Deferred(S09) CapabilityError for `backdrop-filter`, got {err:?}"
    );
}

#[test]
fn formatting_large_calc_percentages_avoids_math_length_interning() {
    // 选取非对称超大百分比哨兵（314159.25%），验证纯字符串格式化路径不向全局 `MATH_LENGTHS` 驻留。
    let sentinel = DeferredMathNode::Add(
        Box::new(DeferredMathNode::PercentExact(MathF64::from_f64(
            314_159.25,
        ))),
        Box::new(DeferredMathNode::Px(FixedPx::from_px_i32(7))),
    );
    assert!(!MathLengthId::contains_node(&sentinel));

    let css = r#"
        @property --lp { syntax: "<length-percentage>"; inherits: false; initial-value: 0px; }
        .box {
            --lp: calc(314159.25% + 7px);
            object-position: calc(314159.25% + 7px) 0px;
            mask-position: calc(314159.25% + 7px) 0px;
            mask-size: calc(314159.25% + 7px) auto;
            grid-template-columns: calc(314159.25% + 7px);
            vertical-align: calc(314159.25% + 7px);
        }
    "#;
    let tr = resolve_one(css, NodeFacts::new("div").with_class("box"));
    assert_eq!(tr.computed_value("--lp"), "calc(314159% + 7px)");
    assert_eq!(tr.computed_value("vertical-align"), "calc(314159% + 7px)");
    assert!(
        !MathLengthId::contains_node(&sentinel),
        "text-only length-percentage formatting must not intern into global MATH_LENGTHS"
    );
}

#[test]
fn ascii_case_insensitive_attr_substring_matches_pathological_needles_linearly() {
    // 1. 对抗重复前缀 haystack × needle：验证 KMP 线性时间匹配且不误报/漏报。
    let haystack_miss = "a".repeat(16_384);
    let needle_miss = format!("{}B", "a".repeat(4_096));
    let css_miss = format!(r#"[data-x*="{needle_miss}" i] {{ color: red; }}"#);
    let tr_miss = resolve_one(
        &css_miss,
        NodeFacts::new("div").with_attr("data-x", haystack_miss),
    );
    assert_eq!(tr_miss.computed_value("color"), "rgb(0, 0, 0)");

    let haystack_hit = format!("{}b", "A".repeat(16_384));
    let tr_hit = resolve_one(
        &css_miss,
        NodeFacts::new("div").with_attr("data-x", haystack_hit),
    );
    assert_eq!(tr_hit.computed_value("color"), "rgb(255, 0, 0)");

    // 2. 多字节 UTF-8 + ASCII 混合大小写精确边界匹配。
    let tr_utf8 = resolve_one(
        r#"[data-x*="文aBc" i] { color: green; }"#,
        NodeFacts::new("div").with_attr("data-x", "前缀中文AbC后缀"),
    );
    assert_eq!(tr_utf8.computed_value("color"), "rgb(0, 128, 0)");
}

#[test]
fn clip_path_shape_rect_and_xywh_canonical_serialization_matches_chrome_158() {
    let cases = [
        (
            "shape(nonzero from top left, line to right bottom)",
            "shape(from 0% 0%, line to 100% 100%)",
        ),
        (
            "shape(EVENODD from left 10px top 20px, line to right 10px bottom 20px)",
            "shape(evenodd from 10px 20px, line to calc(100% - 10px) calc(100% - 20px))",
        ),
        (
            "shape(from 10px 20px, hline to right, vline to bottom, hline to x-start, vline to y-end, hline to center, vline to center, close)",
            "shape(from 10px 20px, hline to 100%, vline to 100%, hline to 0%, vline to 100%, hline to 50%, vline to 50%, close)",
        ),
        (
            "shape(from 10px 20px, arc to 50px 50px of 10px 20px ccw small rotate 0deg)",
            "shape(from 10px 20px, arc to 50px 50px of 10px 20px)",
        ),
        (
            "shape(from 10px 20px, arc to 50px 50px of 10px 10px rotate 45deg large cw)",
            "shape(from 10px 20px, arc to 50px 50px of 10px 10px cw large rotate 45deg)",
        ),
        (
            "shape(from 0 0, arc to 50% 50% of 0% 0px rotate calc(NaN * 1deg), close)",
            "shape(from 0px 0px, arc to 50% 50% of 0px, close)",
        ),
        (
            "shape(from 10px 20px, curve to right bottom with top left / center)",
            "shape(from 10px 20px, curve to 100% 100% with 0% 0% / 50% 50%)",
        ),
        (
            "shape(from 0 0, curve to 10px 20px with 5px 5px from origin / 8px 8px from start, close)",
            "shape(from 0px 0px, curve to 10px 20px with 5px 5px / 8px 8px from start, close)",
        ),
        (
            "shape(from 0 0, curve by 10px 20px with 5px 5px from start / 8px 8px from origin, close)",
            "shape(from 0px 0px, curve by 10px 20px with 5px 5px / 8px 8px from origin, close)",
        ),
        (
            "rect(auto min(20px, 50%) auto 10px)",
            "inset(0% calc(100% - min(20px, 50%)) 0% 10px)",
        ),
        (
            "xywh(10px 20px min(20px, 50%) 40px)",
            "inset(20px calc(100% - 10px - min(20px, 50%)) calc(100% - 60px) 10px)",
        ),
    ];
    for (input, expected) in cases {
        let tr = resolve_one(
            &format!(".box {{ clip-path: {input}; }}"),
            NodeFacts::new("div").with_class("box"),
        );
        assert_eq!(
            tr.computed_value("clip-path"),
            expected,
            "clip-path canonical parity mismatch for `{input}`"
        );
    }
}

#[test]
fn animation_duration_auto_and_shorthand_interaction_with_animation_timeline() {
    let cases = [
        ("animation-duration: auto; animation-timeline: auto;", "0s"),
        (
            "animation-duration: auto; animation-timeline: scroll();",
            "auto",
        ),
        (
            "animation-duration: auto; animation-timeline: view();",
            "auto",
        ),
        (
            "animation-duration: auto; animation-timeline: none;",
            "auto",
        ),
        (
            "animation-duration: auto; animation-timeline: --my-tl;",
            "auto",
        ),
        ("animation-timeline: scroll();", "auto"),
        ("animation-timeline: auto, auto;", "auto"),
        (
            "animation-duration: auto, 2s; animation-timeline: auto;",
            "0s, 2s",
        ),
        (
            "animation-duration: auto, 2s; animation-timeline: scroll();",
            "auto, 2s",
        ),
        (
            "animation-duration: auto, auto; animation-timeline: scroll(), auto;",
            "auto, auto",
        ),
        (
            "animation-duration: 0s; animation-timeline: scroll();",
            "0s",
        ),
        ("animation: fade; animation-timeline: scroll();", "auto"),
        ("animation: fade 0s; animation-timeline: scroll();", "0s"),
        ("animation: none, spin 1s;", "0s, 1s"),
        (
            "animation: none, spin 1s; animation-timeline: scroll();",
            "auto, 1s",
        ),
    ];
    for (decls, expected) in cases {
        let tr = resolve_one(
            &format!(".box {{ {decls} }}"),
            NodeFacts::new("div").with_class("box"),
        );
        assert_eq!(
            tr.computed_value("animation-duration"),
            expected,
            "animation-duration mismatch for `{decls}`"
        );
    }

    // 继承链验证：`parent` 在 `animation-timeline: auto` 下计算为 `0s`，但携带未折叠 `auto`，
    // 子元素声明 `animation-duration: inherit; animation-timeline: scroll();` 按 Chrome 158 计算为 `auto`。
    let env = Environment::full_cascade();
    let sheet = CompiledSheet::parse_css(
        ".p { animation-duration: auto; animation-timeline: auto; }
         .c-scroll { animation-duration: inherit; animation-timeline: scroll(); }
         .p-scroll { animation-duration: auto; animation-timeline: scroll(); }
         .c-auto { animation-duration: inherit; animation-timeline: auto; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("p")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(p_tr.computed_value("animation-duration"), "0s");
    let c_scroll = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("c-scroll")),
        &Inherited::from_parent(&p_tr.style),
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_scroll.computed_value("animation-duration"), "auto");

    let p_scroll = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("p-scroll")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(p_scroll.computed_value("animation-duration"), "auto");
    let c_auto = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("c-auto")),
        &Inherited::from_parent(&p_scroll.style),
        Some(&p_scroll.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_auto.computed_value("animation-duration"), "0s");
}
