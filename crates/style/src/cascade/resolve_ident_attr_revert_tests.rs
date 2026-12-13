//! 大小写敏感 `<custom-ident>`、统一 `var()`/`attr()` 校验与展开、自定义属性回退胜者归因及 `@supports` 引擎忠实度测试。

use std::sync::Arc;

use super::computed::{Inherited, ZIndexVal};
use super::facts::{ContainerTypeFact, ElementTree, Environment, Facts, NodeFacts, ThemeVars};
use super::resolve::ResolveTrace;
use super::sheet::{CompiledSheet, SheetBuilder};
use super::types::{
    CascadeDirection, CascadePseudoElement, ColorRgba, FixedPx, LengthPercentage,
    LengthPercentageOrAuto,
};
use super::{CapabilityMatrix, Resolve, StyleLayers};

fn resolve_css(css: &str, facts: &Facts, env: &Environment) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, env.capability).expect("parse stylesheet");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(&layers, facts, &Inherited::root(env), None, env)
        .expect("resolve stylesheet")
}

#[test]
fn case_sensitive_custom_idents_preserve_casing_across_color_collisions_and_properties() {
    let env = Environment::full_cascade();
    let sheet = CompiledSheet::parse_css(
        r#"
        @property --ids {
            syntax: "<custom-ident>+";
            inherits: false;
            initial-value: Red Blue Canvas currentColor;
        }
        .host {
            container: Field / inline-size;
            font-size: 20px;
        }
        @container Field (width >= 10em) { .child { z-index: 9; } }
        @container field (width >= 1px) { .child { z-index: 99; } }
        .target {
            container-name: Red Canvas currentColor;
            animation-name: None, Red, "None", CurrentColor;
            transition-property: Color, Transform, Field, Red, Canvas, CurrentColor, All, --MyVar;
            will-change: Scroll-Position, Contents, Transform, Color, Foo, Red, Field, --MyVar;
            grid-column: Red / Field;
            grid-row: Red;
            grid-template-columns: [Red Field] 100px [Canvas CurrentColor];
            list-style: Field INSIDE;
            color-scheme: ONLY Field Canvas;
            font-family: Red Hat Display, Canvas, currentColor, SANS-SERIF;
            content: counter(Red) " " counter(Field, UPPER-ROMAN) " " counter(Canvas, Red) " " counter(Red, DECIMAL) " " counters(CurrentColor, ".", Red);
        }
        .anim-shorthand { animation: Red 1s; }
        .anim-none { animation: 1s none NONE; }
        .trans-custom { transition: Field 1s; }
        .trans-known { transition: Color 1s; }
        .will-auto { will-change: Auto; }
        .cn-none { container-name: None; }
        .lst-upper { list-style-type: Upper-Roman; }
        .cs-light { color-scheme: Light Red Only; }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let mut tree = ElementTree::new();
    let host = tree
        .add_node(
            None,
            NodeFacts::new("div").with_class("host").with_container(
                ContainerTypeFact::InlineSize,
                vec!["Field".to_owned()],
                Some((FixedPx::from_px_i32(200), FixedPx::from_px_i32(100))),
            ),
        )
        .unwrap();
    let child = tree
        .add_node(Some(host), NodeFacts::new("div").with_class("child"))
        .unwrap();
    let tree = Arc::new(tree);

    let host_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), host),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(host_tr.style.props.container_name.as_deref(), Some("Field"));

    // `@container Field (width >= 10em)` 按宿主 `20px` 计算 `10em == 200px` 命中，`@container field` 不命中。
    let child_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, child),
        &Inherited::from_parent(&host_tr.style),
        Some(&host_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(child_tr.style.layout.z_index, ZIndexVal::Integer(9));

    let tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("target")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr.style.props.container_name.as_deref(),
        Some("Red Canvas currentColor")
    );
    assert_eq!(
        tr.computed_value("animation-name"),
        "none, Red, \"None\", CurrentColor"
    );
    assert_eq!(
        tr.computed_value("transition-property"),
        "color, transform, Field, Red, Canvas, CurrentColor, all, --MyVar"
    );
    assert_eq!(
        tr.computed_value("will-change"),
        "scroll-position, contents, Transform, Color, Foo, Red, Field, --MyVar"
    );
    assert_eq!(tr.computed_value("grid-column-start"), "Red");
    assert_eq!(tr.computed_value("grid-column-end"), "Field");
    assert_eq!(tr.computed_value("grid-row-start"), "Red");
    assert_eq!(tr.computed_value("grid-row-end"), "Red");
    assert_eq!(
        tr.computed_value("grid-template-columns"),
        "[Red Field] 100px [Canvas CurrentColor]"
    );
    assert_eq!(tr.computed_value("list-style-type"), "Field");
    assert_eq!(tr.computed_value("list-style-position"), "inside");
    assert_eq!(tr.computed_value("color-scheme"), "Field Canvas only");
    assert_eq!(
        tr.computed_value("font-family"),
        "\"Red Hat Display\", Canvas, currentColor, sans-serif"
    );
    assert_eq!(
        tr.computed_value("content"),
        "counter(Red) \" \" counter(Field, upper-roman) \" \" counter(Canvas, Red) \" \" counter(Red) \" \" counters(CurrentColor, \".\", Red)"
    );
    assert_eq!(tr.computed_value("--ids"), "Red Blue Canvas currentColor");

    for (cls, prop, expected) in [
        ("anim-shorthand", "animation-name", "Red"),
        ("anim-none", "animation-name", "none"),
        ("trans-custom", "transition-property", "Field"),
        ("trans-known", "transition-property", "color"),
        ("will-auto", "will-change", "auto"),
        ("cn-none", "container-name", "none"),
        ("lst-upper", "list-style-type", "upper-roman"),
        ("cs-light", "color-scheme", "light Red only"),
    ] {
        let sub_tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(
            sub_tr.computed_value(prop),
            expected,
            "class `.{cls}` property `{prop}`"
        );
    }
}

#[test]
fn malformed_subst_in_unused_fallbacks_supports_and_theme_vars_fails_closed() {
    let env = Environment::full_cascade();
    let box_facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let tr = resolve_css(
        r#"
        .box {
            --ok: 10px;
            --v: var(--ok, attr());
            width: 20px;
            width: var(--ok, attr());
            content: "prev";
            content: var(--ok, attr(123));
        }
        @supports (--a: var()) { .box { z-index: 1; } }
        @supports (--a: attr()) { .box { z-index: 2; } }
        @supports (--a: var(--ok, attr())) { .box { z-index: 3; } }
        @supports (--a: attr(data-ok, var())) { .box { z-index: 4; } }
        @supports (width: var(--ok, attr())) { .box { z-index: 5; } }
        "#,
        &box_facts,
        &env,
    );
    assert_eq!(tr.computed_value("--v"), "");
    assert_eq!(tr.computed_value("width"), "20px");
    assert_eq!(tr.computed_value("content"), "\"prev\"");
    assert_eq!(tr.style.layout.z_index, ZIndexVal::Auto);

    for cond in [
        "(--a: var())",
        "(--a: attr())",
        "(--a: var(--ok, attr()))",
        "(--a: attr(data-ok, var()))",
        "(width: var(--ok, attr()))",
        "(width: attr())",
        "(width: attr(data-x a b, 10px))",
        "(width: attr(data-x type(<bogus>), 10px))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(cond)
                .unwrap(),
            "FULL_CASCADE `@supports {cond}` must be false"
        );
        assert!(
            !CapabilityMatrix::CURRENT
                .evaluate_supports_css(cond)
                .unwrap(),
            "CURRENT `@supports {cond}` must be false"
        );
    }

    let mut theme = ThemeVars::new();
    theme.insert("--ok", "10px").unwrap();
    theme.insert("--bad-var", "var(--ok, var())").unwrap();
    theme.insert("--bad-attr", "var(--ok, attr())").unwrap();
    let theme_env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let theme_tr = resolve_css(
        ".box { width: var(--bad-var, 33px); height: var(--bad-attr, 44px); }",
        &box_facts,
        &theme_env,
    );
    assert_eq!(theme_tr.computed_value("--bad-var"), "");
    assert_eq!(theme_tr.computed_value("--bad-attr"), "");
    assert_eq!(theme_tr.computed_value("width"), "33px");
    assert_eq!(theme_tr.computed_value("height"), "44px");
}

#[test]
fn direct_css_values_5_attr_fallbacks_typed_units_shorthands_and_supports() {
    let env = Environment::full_cascade();
    let css = r#"
        .c1 { content: "prev"; content: attr(data-missing, none); }
        .c2 { content: "prev"; content: attr(data-missing, open-quote); }
        .c3 { content: "prev"; content: attr(data-missing, counter(c)); }
        .c4 { content: "prev"; content: attr(data-missing, "a" / "alt"); }
        .c5 { content: "prev"; content: attr(data-ok, "a", "b"); }
        .c6 { content: "prev"; content: attr(data-missing, 123); }
        .w1 { width: 20px; width: attr(data-missing, 10px); }
        .w2 { margin: 1px; margin: attr(data-missing, 10px 20px); }
        .w3 { width: attr(data-w px, 30px); height: attr(data-h type(<length>), 12px); }
        .w4 { width: calc(attr(data-w px, 10px) + 5px); color: attr(data-missing, red); }
        .w5 { direction: attr(data-missing, rtl); margin-inline-start: 15px; }
        .w6 { color: rgb(1, 2, 3); padding-top: 9px; all: attr(data-missing, unset); }
    "#;
    let sheet = CompiledSheet::parse_css(css, env.capability).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    for (cls, attr_pair, expected, expect_iacvt) in [
        ("c1", None, "none", false),
        ("c2", None, "open-quote", false),
        ("c3", None, "counter(c)", false),
        ("c4", None, "\"a\" / \"alt\"", false),
        ("c5", Some(("data-ok", "ok")), "\"ok\"", false),
        ("c5", None, "normal", true),
        ("c6", None, "normal", true),
    ] {
        let mut node = NodeFacts::new("div").with_class(cls);
        if let Some((k, v)) = attr_pair {
            node = node.with_attr(k, v);
        }
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(node),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(tr.computed_value("content"), expected, "class `.{cls}`");
        assert_eq!(
            tr.properties["content"].invalid_at_computed_value_time, expect_iacvt,
            "IACVT flag for `.{cls}`"
        );
    }

    let tr_w1 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("w1")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_w1.computed_value("width"), "10px");

    let tr_w2 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("w2")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_w2.style.layout.margin.top,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(10)))
    );
    assert_eq!(
        tr_w2.style.layout.margin.right,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(20)))
    );

    let tr_w3 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(
            NodeFacts::new("div")
                .with_class("w3")
                .with_attr("data-w", "42")
                .with_attr("data-h", "24px"),
        ),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_w3.computed_value("width"), "42px");
    assert_eq!(tr_w3.computed_value("height"), "24px");

    let tr_w4 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(
            NodeFacts::new("div")
                .with_class("w4")
                .with_attr("data-w", "42"),
        ),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_w4.computed_value("width"), "47px");
    assert_eq!(tr_w4.style.text.color, ColorRgba::new(255, 0, 0, 255));

    let tr_w5 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("w5")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_w5.style.props.direction, CascadeDirection::Rtl);
    assert_eq!(tr_w5.computed_value("margin-right"), "15px");

    let tr_w6 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("w6")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_w6.style.text.color, ColorRgba::BLACK);
    assert_eq!(tr_w6.computed_value("padding-top"), "0px");

    for cond in [
        "(content: attr(data-missing, none))",
        "(content: attr(data-missing, open-quote))",
        "(content: attr(data-missing, counter(c)))",
        "(content: attr(data-missing, 123))",
        r#"(content: attr(data-ok, "a", "b"))"#,
        "(width: attr(data-missing, 10px))",
        "(width: calc(attr(data-w px, 10px) + 5px))",
        "(all: attr(data-missing, unset))",
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(cond)
                .unwrap(),
            "FULL_CASCADE `@supports {cond}` must be true"
        );
    }
    assert!(
        CompiledSheet::parse_css(
            ".x { width: attr(data-m, 10px); }",
            CapabilityMatrix::CURRENT
        )
        .is_err(),
        "CURRENT must keep rejecting direct `attr()` on standard properties"
    );
}

#[test]
fn custom_prop_revert_unwinding_updates_trace_winner_and_supports_honors_engine_registry() {
    let env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("x"));

    // 1. 多跳 `revert-layer`（hi -> mid -> lo）将胜者归因精确更新到 `lo-rule`。
    let mut b = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    b.push_css_rule(0, "@layer lo, mid, hi;", None).unwrap();
    b.push_css_rule(1, "@layer lo { .x { --v: 10px; } }", Some("lo-rule"))
        .unwrap();
    b.push_css_rule(
        2,
        "@layer mid { .x { --v: attr(data-m, revert-layer); } }",
        Some("mid-rule"),
    )
    .unwrap();
    b.push_css_rule(
        3,
        "@layer hi { .x { --v: var(--missing, revert-layer); } }",
        Some("hi-rule"),
    )
    .unwrap();
    let sheet = b.build();
    let tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr.computed_value("--v"), "10px");
    assert_eq!(tr.properties["--v"].winner.as_deref(), Some("lo-rule"));

    // 2. 回退越过全部匹配规则（`revert-layer` 耗尽与 `Base` 内 `attr(..., revert)`）胜者归因为 `None`。
    let mut b_none = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    b_none
        .push_css_rule(
            0,
            "@layer hi { .x { --v: var(--missing, revert-layer); } }",
            Some("hi-only"),
        )
        .unwrap();
    let sheet_none = b_none.build();
    let tr_none = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet_none],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_none.computed_value("--v"), "");
    assert_eq!(tr_none.properties["--v"].winner, None);

    let mut b_base = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    b_base
        .push_css_rule(0, ".x { --v: attr(data-m, revert); }", Some("base-rule"))
        .unwrap();
    let sheet_base = b_base.build();
    let tr_base = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            base: &[&sheet_base],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_base.computed_value("--v"), "");
    assert_eq!(tr_base.properties["--v"].winner, None);

    // 3. W3C CSS Conditional Rules 3 诚实双条件：未收录于 `StandardProperty` 的属性在解析期被丢弃且 `@supports` 返回 `false`。
    let unsupported = CompiledSheet::parse_css(
        ".x { view-transition-name: none; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    assert_eq!(unsupported.rule_count(), 0);
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(view-transition-name: none)")
            .unwrap()
    );
}

#[test]
fn lowered_outer_layer_records_order_on_rejected_inner_at_rule_and_respects_doc_conditions() {
    let env = Environment {
        capability: CapabilityMatrix::FULL_CASCADE,
        ..Environment::default()
    };
    let mut b = SheetBuilder::for_lowered_rules();
    // 1. 外层 `@layer early` 内嵌套非法 `@media )` 时，已打开的外层 `@layer early` 仍须登记顺序。
    let r0 = b
        .push_lowered_rule(
            0,
            ".x",
            &[
                ("@layer".to_owned(), "early".to_owned()),
                ("@media".to_owned(), ")".to_owned()),
            ],
            &[("margin-top".to_owned(), "1px".to_owned(), false)],
            None,
        )
        .unwrap();
    assert!(r0.is_empty());
    b.push_lowered_rule(
        1,
        ".x",
        &[("@layer".to_owned(), "late".to_owned())],
        &[("margin-top".to_owned(), "20px".to_owned(), false)],
        None,
    )
    .unwrap();
    b.push_lowered_rule(
        2,
        ".x",
        &[("@layer".to_owned(), "early".to_owned())],
        &[("margin-top".to_owned(), "10px".to_owned(), false)],
        None,
    )
    .unwrap();

    // 2. 外层假文档条件 `@media (max-width: 0px)` 内的 `@layer gated` 不应激活层顺序，
    //    使 `gated` 在后方声明时胜过 `mid`；而外层 `@container` 不门控层顺序。
    b.push_lowered_rule(
        3,
        ".y",
        &[
            ("@media".to_owned(), "(max-width: 0px)".to_owned()),
            ("@layer".to_owned(), "gated".to_owned()),
            ("@supports".to_owned(), ")".to_owned()),
        ],
        &[("padding-top".to_owned(), "1px".to_owned(), false)],
        None,
    )
    .unwrap();
    b.push_lowered_rule(
        4,
        ".y",
        &[("@layer".to_owned(), "mid".to_owned())],
        &[("padding-top".to_owned(), "30px".to_owned(), false)],
        None,
    )
    .unwrap();
    b.push_lowered_rule(
        5,
        ".y",
        &[("@layer".to_owned(), "gated".to_owned())],
        &[("padding-top".to_owned(), "40px".to_owned(), false)],
        None,
    )
    .unwrap();

    // 3. 嵌套双层 `@layer a` -> `@layer b` 后接非法 `@container )`，同时保留 `a` 与 `a.b` 顺序。
    b.push_lowered_rule(
        6,
        ".z",
        &[
            ("@layer".to_owned(), "a".to_owned()),
            ("@layer".to_owned(), "b".to_owned()),
            ("@container".to_owned(), ")".to_owned()),
        ],
        &[("padding-left".to_owned(), "1px".to_owned(), false)],
        None,
    )
    .unwrap();
    b.push_lowered_rule(
        7,
        ".z",
        &[("@layer".to_owned(), "a.c".to_owned())],
        &[("padding-left".to_owned(), "50px".to_owned(), false)],
        None,
    )
    .unwrap();
    b.push_lowered_rule(
        8,
        ".z",
        &[("@layer".to_owned(), "a.b".to_owned())],
        &[("padding-left".to_owned(), "15px".to_owned(), false)],
        None,
    )
    .unwrap();

    let sheet = b.build();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let tr_x = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("x")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_x.computed_value("margin-top"), "20px");

    let tr_y = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("y")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_y.computed_value("padding-top"), "40px");

    let tr_z = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("z")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_z.computed_value("padding-left"), "50px");
}

#[test]
fn ascii_whitespace_preserves_nbsp_vt_and_ideographic_space_in_values_attr_and_supports() {
    let env = Environment {
        capability: CapabilityMatrix::FULL_CASCADE,
        ..Environment::default()
    };
    let css = r#"
        .t {
            color: attr(data-c type(<color>), rgb(0, 128, 0));
            --k: attr(data-k type(*), fallback);
            animation-name: attr(data-i type(<custom-ident>), fallback);
            padding-top: attr(data-ff type(<length>), 5px);
            padding-bottom: attr(data-vt type(<length>), 5px);
            padding-left: attr(data-ideo type(<length>), 5px);
        }
    "#;
    let node = NodeFacts::new("div")
        .with_class("t")
        .with_attr("data-c", "\u{00A0}red")
        .with_attr("data-k", "\u{00A0}initial")
        .with_attr("data-i", "\u{00A0}")
        .with_attr("data-ff", "\x0C12px\x0C")
        .with_attr("data-vt", "\x0B12px")
        .with_attr("data-ideo", "\u{3000}12px");
    let tr = resolve_css(css, &Facts::standalone(node), &env);
    // U+00A0、U+000B、U+3000 在 CSS Syntax 3 中不是空白；只有 ASCII 空白（含 U+000C）可被裁剪。
    assert_eq!(tr.computed_value("color"), "rgb(0, 128, 0)");
    assert_eq!(tr.computed_value("--k"), "\u{00A0}initial");
    assert_eq!(tr.computed_value("animation-name"), "\u{00A0}");
    assert_eq!(tr.computed_value("padding-top"), "12px");
    assert_eq!(tr.computed_value("padding-bottom"), "5px");
    assert_eq!(tr.computed_value("padding-left"), "5px");

    // `@supports` 中 U+000C 视作空白而 NBSP / VT / U+3000 不视作空白。
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(color: \x0Cred)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(color: \u{00A0}red)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(color: \x0Bred)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(color: \u{3000}red)")
            .unwrap()
    );
}

#[test]
fn container_style_queries_match_custom_properties_named_ancestors_typed_vars_and_reject_in_current()
 {
    let env = Environment {
        capability: CapabilityMatrix::FULL_CASCADE,
        ..Environment::default()
    };
    let css = r#"
        @property --len {
            syntax: "<length>";
            inherits: true;
            initial-value: 10px;
        }
        @property --ni {
            syntax: "<length>";
            inherits: false;
            initial-value: 2px;
        }
        #root {
            --theme: dark;
            --same-as-parent: shared;
            --ni: 8px;
            font-size: 16px;
        }
        #card {
            container-name: card;
            --tone: warm;
            --empty: ;
            --spaced: a  b;
            --ref: 2em;
            --len: 40px;
            --ni: 8px;
            --same-as-parent: shared;
            font-size: 20px;
        }
        #mid {
            container-type: inline-size;
            container-name: box;
            --tone: cool;
            --flag: yes;
        }
        #child {
            padding-top: 1px;
            padding-right: 1px;
            padding-bottom: 1px;
            padding-left: 1px;
            margin-top: 1px;
            margin-right: 1px;
            margin-bottom: 1px;
            margin-left: 1px;
            border-top-width: 1px;
            border-top-style: solid;
            border-right-width: 1px;
            border-right-style: solid;
            border-bottom-width: 1px;
            border-bottom-style: solid;
            border-left-width: 1px;
            border-left-style: solid;
        }

        /* 1. 未具名直接父级 + `container-type: normal` + 布尔/值/空白/非继承 `@property` */
        @container style(--flag) { #child { padding-top: 11px; } }
        @container style(--tone: cool) { #child { padding-right: 12px; } }
        @container not style(--tone: warm) { #child { padding-bottom: 13px; } }
        @container style((--flag) and (not (--tone: warm))) { #child { padding-left: 14px; } }

        /* 2. 具名 `container-type: normal` 祖先查询 + var() + @property 相对单位 + 原始空白 + 空值 + 非继承属性 + inherit */
        @container card style(--tone: warm) { #child { margin-top: 21px; } }
        @container card style(--len: var(--ref)) { #child { margin-right: 22px; } }
        @container card style(--ni: 8px) { #child { margin-bottom: 23px; } }
        @container card style(--empty) and style(--spaced: a  b) and (not style(--spaced: a b)) {
            #child { margin-left: 24px; }
        }
        @container card style(--same-as-parent: inherit) and style(--ni: inherit) { #child { border-top-width: 25px; } }
        @container card style(--absent: initial) { #child { border-right-width: 26px; } }

        /* 3. 尺寸 + 样式组合查询同一容器选择；标准属性与 scroll-state/未知函数返回 Unknown/false */
        @container box (min-width: 200px) and style(--tone: cool) {
            #child { border-bottom-width: 27px; }
        }
        @container not style(color: red) {
            #child { border-left-width: 99px; }
        }
        @container scroll-state(scrollable: inline) or (min-width: 100px) {
            #child { border-left-width: 88px; }
        }

        /* 4. `:root` 不匹配任何 `@container style(...)`；伪元素将宿主作为首查询容器 */
        @container style(--theme: dark) { #root { padding-top: 99px; } }
        @container card style(--tone: warm) { #card::before { padding-top: 31px; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let mut tree = ElementTree::new();
    let root_id = tree
        .add_node(None, NodeFacts::new("div").with_id("root"))
        .unwrap();
    let card_id = tree
        .add_node(Some(root_id), NodeFacts::new("div").with_id("card"))
        .unwrap();
    let mid_id = tree
        .add_node(
            Some(card_id),
            NodeFacts::new("div").with_id("mid").with_container(
                ContainerTypeFact::InlineSize,
                vec!["box".to_owned()],
                Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(100))),
            ),
        )
        .unwrap();
    let child_id = tree
        .add_node(Some(mid_id), NodeFacts::new("div").with_id("child"))
        .unwrap();
    let tree = Arc::new(tree);

    let root_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), root_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(root_tr.computed_value("padding-top"), "0px");

    let card_inherited = Inherited::from_parent(&root_tr.style);
    let card_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), card_id),
        &card_inherited,
        Some(&root_tr.style),
        &env,
    )
    .unwrap();

    let pseudo_inherited = Inherited::from_parent(&card_tr.style);
    let pseudo_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), card_id)
            .with_pseudo_element(Some(CascadePseudoElement::Before)),
        &pseudo_inherited,
        Some(&card_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(pseudo_tr.computed_value("padding-top"), "31px");

    let mid_inherited = Inherited::from_parent(&card_tr.style);
    let mid_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), mid_id),
        &mid_inherited,
        Some(&card_tr.style),
        &env,
    )
    .unwrap();

    let child_inherited = Inherited::from_parent(&mid_tr.style);
    let child_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), child_id),
        &child_inherited,
        Some(&mid_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(child_tr.computed_value("padding-top"), "11px");
    assert_eq!(child_tr.computed_value("padding-right"), "12px");
    assert_eq!(child_tr.computed_value("padding-bottom"), "13px");
    assert_eq!(child_tr.computed_value("padding-left"), "14px");
    assert_eq!(child_tr.computed_value("margin-top"), "21px");
    assert_eq!(child_tr.computed_value("margin-right"), "22px");
    assert_eq!(child_tr.computed_value("margin-bottom"), "23px");
    assert_eq!(child_tr.computed_value("margin-left"), "24px");
    assert_eq!(child_tr.computed_value("border-top-width"), "25px");
    assert_eq!(child_tr.computed_value("border-right-width"), "26px");
    assert_eq!(child_tr.computed_value("border-bottom-width"), "27px");
    assert_eq!(child_tr.computed_value("border-left-width"), "1px");

    // `CapabilityMatrix::CURRENT` 明确拒绝 `@container style(...)`。
    assert!(
        CompiledSheet::parse_css(
            "@container style(--x: 1) { .a { color: red; } }",
            CapabilityMatrix::CURRENT,
        )
        .is_err()
    );
}

#[test]
fn font_metric_relative_units_use_deterministic_fallback_ratios_and_exact_line_height() {
    let env = Environment {
        capability: CapabilityMatrix::FULL_CASCADE,
        ..Environment::default()
    };
    let css = r#"
        #root {
            font-size: 20px;
            line-height: 30px;
        }
        #box {
            font-size: 16px;
            line-height: 24px;
            width: 10ch;
            min-width: 10ex;
            max-width: 10cap;
            height: 10ic;
            min-height: 2lh;
            max-height: 2rlh;
            padding-top: 10rch;
            padding-right: 10rex;
            padding-bottom: 10rcap;
            padding-left: 10ric;
        }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let root_id = tree
        .add_node(None, NodeFacts::new("div").with_id("root"))
        .unwrap();
    let box_id = tree
        .add_node(Some(root_id), NodeFacts::new("div").with_id("box"))
        .unwrap();
    let tree = Arc::new(tree);

    let root_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), root_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let box_inherited = Inherited::from_parent(&root_tr.style);
    let box_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), box_id),
        &box_inherited,
        Some(&root_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(box_tr.computed_value("width"), "80px");
    assert_eq!(box_tr.computed_value("min-width"), "80px");
    assert_eq!(box_tr.computed_value("max-width"), "112px");
    assert_eq!(box_tr.computed_value("height"), "160px");
    assert_eq!(box_tr.computed_value("min-height"), "48px");
    assert_eq!(box_tr.computed_value("max-height"), "60px");
    assert_eq!(box_tr.computed_value("padding-top"), "100px");
    assert_eq!(box_tr.computed_value("padding-right"), "100px");
    assert_eq!(box_tr.computed_value("padding-bottom"), "140px");
    assert_eq!(box_tr.computed_value("padding-left"), "200px");
}
