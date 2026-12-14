use std::sync::Arc;

use super::{
    CapabilityMatrix, CapabilityStatus, CompiledSheet, ElementTree, Environment, Facts,
    FontVariantCapsVal, Inherited, NodeFacts, Resolve, SheetBuilder, StyleLayers,
};

fn resolve_css_trace(
    css: &str,
    inline: &str,
    facts: &Facts,
    env: &Environment,
) -> super::ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, env.capability).unwrap();
    let inline_decls = if inline.is_empty() {
        Vec::new()
    } else {
        super::InlineDecl::parse_css(inline, env.capability).unwrap()
    };
    let layers = StyleLayers {
        utilities: &[&sheet],
        inline: &inline_decls,
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(&layers, facts, &Inherited::root(env), None, env).unwrap()
}

#[test]
fn escaped_property_and_attr_literal_ident_syntax_resolution() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --esc-pipe {
            syntax: "foo\\|bar";
            inherits: false;
            initial-value: foo\|bar;
        }
        @property --esc-plus {
            syntax: "foo\\+";
            inherits: false;
            initial-value: foo\+;
        }
        @property --esc-hash {
            syntax: "foo\\#";
            inherits: false;
            initial-value: foo\#;
        }
        @property --esc-plus-list {
            syntax: "foo\\++";
            inherits: false;
            initial-value: foo\+ foo\+;
        }
        @property --esc-angle {
            syntax: "\\<length\\>";
            inherits: false;
            initial-value: \<length\>;
        }
        @property --esc-star {
            syntax: "\\*";
            inherits: false;
            initial-value: \*;
        }
        @property --bad-comment {
            syntax: "/*c*/ <length>";
            inherits: false;
            initial-value: 10px;
        }
        .box {
            --p1: var(--esc-pipe);
            --p2: var(--esc-plus);
            --p3: var(--esc-hash);
            --p4: var(--esc-plus-list);
            --p5: var(--esc-angle);
            --p6: var(--esc-star);
            --p-bad: var(--bad-comment, fallback);
            --a1: attr(data-pipe type(foo\|bar), miss);
            --a2: attr(data-plus type(foo\++), miss);
            --a3: attr(data-hash type(foo\##), miss);
            --a4: attr(data-angle type(\<length\>), miss);
            --a5: attr(data-star type(\*), miss);
            --a6: attr(data-wrong type(foo\|bar), fallback);
        }
    "#;
    let facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-pipe", r"foo\|bar")
            .with_attr("data-plus", r"foo\+ foo\+")
            .with_attr("data-hash", r"foo\#, foo\#")
            .with_attr("data-angle", r"\<length\>")
            .with_attr("data-star", r"\*")
            .with_attr("data-wrong", "other"),
    );
    let tr = resolve_css_trace(css, "", &facts, &env);
    assert_eq!(tr.computed_value("--p1"), r"foo\|bar");
    assert_eq!(tr.computed_value("--p2"), r"foo\+");
    assert_eq!(tr.computed_value("--p3"), r"foo\#");
    assert_eq!(tr.computed_value("--p4"), r"foo\+ foo\+");
    assert_eq!(tr.computed_value("--p5"), r"\<length\>");
    assert_eq!(tr.computed_value("--p6"), r"\*");
    assert_eq!(tr.computed_value("--p-bad"), "fallback");

    assert_eq!(tr.computed_value("--a1"), r"foo\|bar");
    assert_eq!(tr.computed_value("--a2"), r"foo\+ foo\+");
    assert_eq!(tr.computed_value("--a3"), r"foo\#, foo\#");
    assert_eq!(tr.computed_value("--a4"), r"\<length\>");
    assert_eq!(tr.computed_value("--a5"), r"\*");
    assert_eq!(tr.computed_value("--a6"), "fallback");
}

#[test]
fn lowered_rule_and_property_reject_malformed_inputs_under_current_capability() {
    // 1. `CapabilityMatrix::CURRENT` 下 `push_lowered_rule` 拒绝所有畸形声明，绝不静默返回 `Ok(vec![])`。
    for (prop, val, force_imp) in [
        ("123", "red", false),
        ("color", "red; width: 1px", false),
        ("color", "url(a b)", false),
        ("width", "calc(10px", false),
        ("color", "red !important", true),
        ("color", "", false),
    ] {
        let mut b = SheetBuilder::new(CapabilityMatrix::CURRENT);
        assert!(
            b.push_lowered_rule(0, ".a", &[], &[(prop.into(), val.into(), force_imp)], None)
                .is_err(),
            "CURRENT push_lowered_rule must reject (`{prop}`, `{val}`, {force_imp})"
        );
    }

    // 2. `CapabilityMatrix::CURRENT` 下 `push_lowered_property` 拒绝非法名、未知描述符、缺失必填项与 `var()` 初始值。
    let bad_props: &[(&str, &[(&str, &str)])] = &[
        ("not-custom", &[("syntax", r#""*""#), ("inherits", "false")]),
        ("--x", &[("syntax", r#""<length>""#), ("inherits", "false")]),
        (
            "--x",
            &[
                ("syntax", r#""<length>""#),
                ("inherits", "false"),
                ("initial-value", "10px"),
                ("bogus", "1"),
            ],
        ),
        (
            "--x",
            &[
                ("syntax", r#""<length>""#),
                ("inherits", "false"),
                ("initial-value", "var(--y)"),
            ],
        ),
        (
            "--x",
            &[
                ("syntax", r#""<length>""#),
                ("inherits", "false"),
                ("initial-value", "10px !important"),
            ],
        ),
    ];
    for &(name, descs) in bad_props {
        let mut b = SheetBuilder::new(CapabilityMatrix::CURRENT);
        let pairs: Vec<(String, String)> = descs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        assert!(
            b.push_lowered_property(name, &pairs).is_err(),
            "CURRENT push_lowered_property must reject `{name}`"
        );
    }

    // 3. `CapabilityMatrix::FULL_CASCADE` 仍保持容错，且 `check_media_query_css` 与 `parse_css` 对齐。
    let mut fc = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    let kept = fc
        .push_lowered_rule(
            0,
            ".a",
            &[],
            &[
                ("color".into(), "red; width: 1px".into(), false),
                ("height".into(), "12px".into(), false),
            ],
            None,
        )
        .unwrap();
    assert_eq!(kept, vec![1]);

    for ok_mq in [
        "",
        "(unknown-fn(1)) or (min-width: 1px)",
        "(min-width: 1px), (invalid $$$)",
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .check_media_query_css(ok_mq)
                .is_ok(),
            "FULL_CASCADE check_media_query_css must accept `{ok_mq}`"
        );
        assert!(
            CapabilityMatrix::CURRENT
                .check_media_query_css(ok_mq)
                .is_err(),
            "CURRENT check_media_query_css must reject `{ok_mq}`"
        );
    }
}

#[test]
fn font_shorthand_small_caps_and_font_variant_caps_cascade() {
    let env = Environment::full_cascade();
    let css = r#"
        .parent { font: small-caps 16px serif; }
        .reset-normal { font: 16px serif; }
        .reset-system { font: caption; }
        @supports (font: small-caps 16px serif) { .sup-ok { order: 1; } }
        @supports (font: all-small-caps 16px serif) { .sup-bad { order: 99; } }
        .k-all-small { font-variant-caps: all-small-caps; }
        .k-petite { font-variant-caps: petite-caps; }
        .k-all-petite { font-variant-caps: all-petite-caps; }
        .k-unicase { font-variant-caps: unicase; }
        .k-titling { font-variant-caps: titling-caps; }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let mut tree = ElementTree::new();
    let parent_id = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_class("parent")
                .with_class("sup-ok")
                .with_class("sup-bad"),
        )
        .unwrap();
    let child_inherited = tree
        .add_node(Some(parent_id), NodeFacts::new("span"))
        .unwrap();
    let child_reset = tree
        .add_node(
            Some(parent_id),
            NodeFacts::new("span").with_class("reset-normal"),
        )
        .unwrap();
    let child_sys = tree
        .add_node(
            Some(parent_id),
            NodeFacts::new("span").with_class("reset-system"),
        )
        .unwrap();
    let tree = Arc::new(tree);

    let parent_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), parent_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        parent_tr.style.text.font_variant_caps,
        FontVariantCapsVal::SmallCaps
    );
    assert_eq!(parent_tr.computed_value("font-variant-caps"), "small-caps");
    assert_eq!(parent_tr.style.layout.order, 1);

    let inherited_from_parent = Inherited::from_parent(&parent_tr.style);
    let inherited_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), child_inherited),
        &inherited_from_parent,
        Some(&parent_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(
        inherited_tr.style.text.font_variant_caps,
        FontVariantCapsVal::SmallCaps
    );
    assert_eq!(
        inherited_tr.computed_value("font-variant-caps"),
        "small-caps"
    );

    let reset_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), child_reset),
        &inherited_from_parent,
        Some(&parent_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(
        reset_tr.style.text.font_variant_caps,
        FontVariantCapsVal::Normal
    );
    assert_eq!(reset_tr.computed_value("font-variant-caps"), "normal");

    let sys_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, child_sys),
        &inherited_from_parent,
        Some(&parent_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(
        sys_tr.style.text.font_variant_caps,
        FontVariantCapsVal::Normal
    );

    for (cls, want_val, want_str) in [
        (
            "k-all-small",
            FontVariantCapsVal::AllSmallCaps,
            "all-small-caps",
        ),
        ("k-petite", FontVariantCapsVal::PetiteCaps, "petite-caps"),
        (
            "k-all-petite",
            FontVariantCapsVal::AllPetiteCaps,
            "all-petite-caps",
        ),
        ("k-unicase", FontVariantCapsVal::Unicase, "unicase"),
        ("k-titling", FontVariantCapsVal::TitlingCaps, "titling-caps"),
    ] {
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(tr.style.text.font_variant_caps, want_val);
        assert_eq!(tr.computed_value("font-variant-caps"), want_str);
    }

    // `CapabilityMatrix::CURRENT` 将 `font-variant-caps` 诚实延后至 S03。
    let err = CapabilityMatrix::CURRENT
        .check_declaration_css("font-variant-caps", "small-caps")
        .unwrap_err();
    assert!(matches!(
        err.status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
}

#[test]
fn eof_recovery_and_forgiving_simple_block_selectors_resolve_end_to_end() {
    let env = Environment::full_cascade();

    // 1. EOF 自动闭合 `@media` 与内联 `calc(`/`var(`。
    let media_eof = resolve_css_trace(
        "@media screen { .box { color: rgb(0, 0, 255); }",
        "--a: 15px; width: var(--a",
        &Facts::standalone(NodeFacts::new("div").with_class("box")),
        &env,
    );
    assert_eq!(media_eof.computed_value("color"), "rgb(0, 0, 255)");
    assert_eq!(media_eof.computed_value("width"), "15px");

    let inline_calc_eof = resolve_css_trace(
        "",
        "color: rgb(1, 2, 3); width: calc(10px + 20px",
        &Facts::standalone(NodeFacts::new("div")),
        &env,
    );
    assert_eq!(inline_calc_eof.computed_value("color"), "rgb(1, 2, 3)");
    assert_eq!(inline_calc_eof.computed_value("width"), "30px");

    // 2. 容错 `:is()`/`:where()` 含悬空 `]`/`}` 与嵌套括号内逗号不泄漏误匹配。
    let sel_css = r#"
        :is(], #s1) { order: 1; }
        :where(], #w1) { order: 2; }
        :is(}, #s3) { order: 3; }
        :is((a], #i1), #i2) { order: 4; }
        :is(:unknown(foo], .a1, bar), .b1) { order: 5; }
        :not(], #s6) { order: 99; }
    "#;
    let sheet = CompiledSheet::parse_css(sel_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let eval_id = |id: &str| {
        Resolve::resolve_layers(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_id(id)),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap()
        .layout
        .order
    };
    let eval_cls = |cls: &str| {
        Resolve::resolve_layers(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap()
        .layout
        .order
    };
    assert_eq!(eval_id("s1"), 1);
    assert_eq!(eval_id("w1"), 2);
    assert_eq!(eval_id("s3"), 3);
    assert_eq!(eval_id("i1"), 0);
    assert_eq!(eval_id("i2"), 4);
    assert_eq!(eval_cls("a1"), 0);
    assert_eq!(eval_cls("b1"), 5);
    assert_eq!(eval_id("s6"), 0);
}

#[test]
fn property_syntax_eof_escapes_dash_rules_and_attr_type_parity() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --eof1 {
            syntax: "a | foo\\";
            inherits: false;
            initial-value: a;
        }
        @property --eof2 {
            syntax: "\\";
            inherits: false;
            initial-value: \fffd;
        }
        @property --esc-dd {
            syntax: "\\--x";
            inherits: false;
            initial-value: --x;
        }
        @property --bad-dash {
            syntax: "-x";
            inherits: false;
            initial-value: -x;
        }
        @property --bad-dd {
            syntax: "--x";
            inherits: false;
            initial-value: --x;
        }
        @property --bad-dd2 {
            syntax: "--";
            inherits: false;
            initial-value: --;
        }
        @property --bad-eof-dash {
            syntax: "a | -\\";
            inherits: false;
            initial-value: a;
        }
        @property --bad-default {
            syntax: "a | default";
            inherits: false;
            initial-value: a;
        }
        #valid {
            --eof1: foo\fffd;
            --eof2: \fffd;
            --esc-dd: --x;
            --a1: attr(data-d type(--x), fb);
            --a2: attr(data-d2 type(--), fb);
            --a3: attr(data-n type(\31 a), fb);
            --a4: attr(data-raw-n type(\31 a), fb);
            --a-bad-def: attr(data-x type(default), fb);
            --a-bad-init: attr(data-x type(initial), fb);
        }
        #bad {
            --eof1: bad;
            --esc-dd: bad;
            --bad-dash: bad;
            --bad-dd: bad;
            --bad-dd2: bad;
            --bad-eof-dash: bad;
            --bad-default: bad;
        }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let valid_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_id("valid")
            .with_attr("data-d", "--x")
            .with_attr("data-d2", "--")
            .with_attr("data-n", r"\31 a")
            .with_attr("data-raw-n", "1a")
            .with_attr("data-x", "default"),
    );
    let tr_valid = Resolve::resolve_layers_with_trace(
        &layers,
        &valid_facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_valid.computed_value("--eof1"), "foo\u{FFFD}");
    assert_eq!(tr_valid.computed_value("--eof2"), "\u{FFFD}");
    assert_eq!(tr_valid.computed_value("--esc-dd"), "--x");
    assert_eq!(tr_valid.computed_value("--a1"), "--x");
    assert_eq!(tr_valid.computed_value("--a2"), "--");
    assert_eq!(tr_valid.computed_value("--a3"), r"\31 a");
    assert_eq!(tr_valid.computed_value("--a4"), "fb");
    assert_eq!(tr_valid.computed_value("--a-bad-def"), "");
    assert_eq!(tr_valid.computed_value("--a-bad-init"), "");

    let bad_facts = Facts::standalone(NodeFacts::new("div").with_id("bad"));
    let tr_bad =
        Resolve::resolve_layers_with_trace(&layers, &bad_facts, &Inherited::root(&env), None, &env)
            .unwrap();
    assert_eq!(tr_bad.computed_value("--eof1"), "a");
    assert_eq!(tr_bad.computed_value("--esc-dd"), "--x");
    // 非法 `@property` 未注册，因此按普通自定义属性保留原文本。
    assert_eq!(tr_bad.computed_value("--bad-dash"), "bad");
    assert_eq!(tr_bad.computed_value("--bad-dd"), "bad");
    assert_eq!(tr_bad.computed_value("--bad-dd2"), "bad");
    assert_eq!(tr_bad.computed_value("--bad-eof-dash"), "bad");
    assert_eq!(tr_bad.computed_value("--bad-default"), "bad");
}
