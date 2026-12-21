use std::sync::Arc;

use super::{
    CapabilityMatrix, CapabilityStatus, CompiledSheet, ContainerTypeFact, ElementTree, Environment,
    Facts, FixedPx, FontVariantCapsVal, Inherited, NodeFacts, Resolve, SheetBuilder, StyleLayers,
    ThemeVars, ZIndexVal,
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

    // S08：`CapabilityMatrix::CURRENT` 已放行 `font-variant-caps` 全部 7 个合法关键字并拒绝非法值。
    assert!(
        CapabilityMatrix::CURRENT
            .check_declaration_css("font-variant-caps", "small-caps")
            .is_ok()
    );
    assert!(matches!(
        CapabilityMatrix::CURRENT
            .check_declaration_css("font-variant-caps", "bogus-caps")
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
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

#[test]
fn name_only_container_queries_match_normal_ancestors_without_hijacking_size_or_cq_units() {
    use super::{CascadePseudoElement, ContainerTypeFact, FixedPx, ZIndexVal};

    let env = Environment::full_cascade();
    let css = r#"
        .p-implicit { container-name: foo; }
        .p-normal   { container-name: foo; container-type: normal; }
        .p-short1   { container: foo / normal; }
        .p-short2   { container: foo; }
        .p-esc      { container-name: foo\/bar a\ b; container-type: normal; }
        .outer-sz   { container-name: foo; container-type: inline-size; --x: 1; }
        .inner-norm { container-name: foo; container-type: normal; --x: 2; }
        .outer-cq   { container-name: bar; container-type: inline-size; }
        .inner-cq   { container-name: foo; container-type: normal; }
        .child      { color: rgb(255, 0, 0); }

        @container foo {
            .child  { color: rgb(0, 0, 255); }
            .p-self { color: rgb(0, 0, 255); }
            .p-self::before { color: rgb(0, 0, 255); }
            .c-cq   { width: 10cqw; }
        }
        @container foo (min-width: 100px) {
            .c-shadow { z-index: 10; }
        }
        @container foo (min-width: 100px) and style(--x: 1) {
            .c-shadow { min-width: 11px; }
        }
        @container foo (min-width: 100px) and style(--x: 2) {
            .c-shadow { min-height: 99px; }
        }
        @container foo style(--x: 2) {
            .c-shadow { max-width: 13px; }
        }
        @container foo style(--x: 1) {
            .c-shadow { max-height: 99px; }
        }
        @container foo not (min-width: 9999px) {
            .c-neg { order: 99; }
        }
        @container foo (unknown-fn(1)) {
            .c-neg { z-index: 99; }
        }
        @container foo not (unknown-fn(1)) {
            .c-neg { min-width: 99px; }
        }
        @container foo (min-width: 10px) or style(--a: 1) {
            .c-neg { max-width: 99px; }
        }
        @container foo not style(--missing: 1) {
            .c-neg { padding-right: 4px; }
        }
        @container bar, foo {
            .c-list { order: 1; }
        }
        @container (unknown-fn(1)), foo {
            .c-list { padding-left: 2px; }
        }
        @container foo\/bar {
            .c-esc { order: 3; }
        }
        @container a\ b {
            .c-esc { z-index: 4; }
        }
        @container foo {
            .c-esc { min-width: 99px; }
        }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    // 1. `ElementTree` 上显式 `ContainerTypeFact::Normal`（即使传入 `Inherited::root`）与纯 CSS `container-name` 均命中 `@container foo`。
    let mut tree = ElementTree::new();
    let n_parent = tree
        .add_node(
            None,
            NodeFacts::new("div").with_class("p-self").with_container(
                ContainerTypeFact::Normal,
                vec!["foo".to_owned()],
                None,
            ),
        )
        .unwrap();
    let n_child = tree
        .add_node(Some(n_parent), NodeFacts::new("div").with_class("child"))
        .unwrap();
    let n_unmeasured_inline = tree
        .add_node(
            None,
            NodeFacts::new("div").with_container(
                ContainerTypeFact::InlineSize,
                vec!["foo".to_owned()],
                None,
            ),
        )
        .unwrap();
    let n_unmeasured_child = tree
        .add_node(
            Some(n_unmeasured_inline),
            NodeFacts::new("div").with_class("child"),
        )
        .unwrap();
    let tree_arc = Arc::new(tree);

    let child_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_arc), n_child),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(child_tr.computed_value("color"), "rgb(0, 0, 255)");

    let unmeasured_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_arc), n_unmeasured_child),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(unmeasured_tr.computed_value("color"), "rgb(0, 0, 255)");

    // 容器自身永不命中 `@container foo`，而宿主伪元素 `::before` 命中。
    let self_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_arc), n_parent),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(self_tr.computed_value("color"), "rgb(0, 0, 0)");

    let before_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_arc), n_parent)
            .with_pseudo_element(Some(CascadePseudoElement::Before)),
        &Inherited::from_parent(&self_tr.style),
        Some(&self_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(before_tr.computed_value("color"), "rgb(0, 0, 255)");

    // 2. 纯 CSS 声明（隐式 normal / 显式 normal / `container` 简写）经 `Inherited::from_parent` 在 standalone 子节点上也命中。
    for cls in ["p-implicit", "p-normal", "p-short1", "p-short2"] {
        let ps = Resolve::resolve_layers(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        let cs = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class("child")),
            &Inherited::from_parent(&ps),
            Some(&ps),
            &env,
        )
        .unwrap();
        assert_eq!(
            cs.computed_value("color"),
            "rgb(0, 0, 255)",
            "parent `{cls}`"
        );
    }

    // 3. 遮蔽与尺寸回跳：`outer(foo, inline-size, 400px, --x:1) > inner(foo, normal, --x:2) > c-shadow`。
    let mut shadow_tree = ElementTree::new();
    let outer = shadow_tree
        .add_node(
            None,
            NodeFacts::new("div").with_class("outer-sz").with_container(
                ContainerTypeFact::InlineSize,
                vec!["foo".to_owned()],
                Some((FixedPx::from_f64_px(400.0), FixedPx::from_f64_px(300.0))),
            ),
        )
        .unwrap();
    let inner = shadow_tree
        .add_node(
            Some(outer),
            NodeFacts::new("div")
                .with_class("inner-norm")
                .with_container(ContainerTypeFact::Normal, vec!["foo".to_owned()], None),
        )
        .unwrap();
    let leaf = shadow_tree
        .add_node(
            Some(inner),
            NodeFacts::new("div")
                .with_class("c-shadow")
                .with_class("c-list"),
        )
        .unwrap();
    let shadow_arc = Arc::new(shadow_tree);
    let outer_st = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&shadow_arc), outer),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let inner_st = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&shadow_arc), inner),
        &Inherited::from_parent(&outer_st),
        Some(&outer_st),
        &env,
    )
    .unwrap();
    let leaf_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&shadow_arc), leaf),
        &Inherited::from_parent(&inner_st),
        Some(&inner_st),
        &env,
    )
    .unwrap();
    assert_eq!(leaf_tr.style.layout.z_index, ZIndexVal::Integer(10));
    assert_eq!(leaf_tr.computed_value("min-width"), "11px");
    assert_eq!(leaf_tr.computed_value("min-height"), "auto");
    assert_eq!(leaf_tr.computed_value("max-width"), "13px");
    assert_eq!(leaf_tr.computed_value("max-height"), "none");
    assert_eq!(leaf_tr.style.layout.order, 1);
    assert_eq!(leaf_tr.computed_value("padding-left"), "2px");

    // 4. `normal` 容器上的否定/未知/混合尺寸查询均不匹配，仅纯 `not style(...)` 匹配；转义名称精确匹配。
    let mut neg_tree = ElementTree::new();
    let np = neg_tree
        .add_node(
            None,
            NodeFacts::new("div").with_class("p-normal").with_container(
                ContainerTypeFact::Normal,
                vec!["foo".to_owned()],
                None,
            ),
        )
        .unwrap();
    let nc = neg_tree
        .add_node(Some(np), NodeFacts::new("div").with_class("c-neg"))
        .unwrap();
    let neg_arc = Arc::new(neg_tree);
    let np_st = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&neg_arc), np),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let nc_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&neg_arc), nc),
        &Inherited::from_parent(&np_st),
        Some(&np_st),
        &env,
    )
    .unwrap();
    assert_eq!(nc_tr.style.layout.order, 0);
    assert_eq!(nc_tr.style.layout.z_index, ZIndexVal::Auto);
    assert_eq!(nc_tr.computed_value("min-width"), "auto");
    assert_eq!(nc_tr.computed_value("max-width"), "none");
    assert_eq!(nc_tr.computed_value("padding-right"), "4px");

    let esc_p = Resolve::resolve_layers(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("p-esc")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let esc_c = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("c-esc")),
        &Inherited::from_parent(&esc_p),
        Some(&esc_p),
        &env,
    )
    .unwrap();
    assert_eq!(esc_c.style.layout.order, 3);
    assert_eq!(esc_c.style.layout.z_index, ZIndexVal::Integer(4));
    assert_eq!(esc_c.computed_value("min-width"), "auto");

    // 5. `normal` 容器绝不劫持 `cqw` 单位基准：外层 400px `inline-size` > 内层 100px `normal` -> `10cqw == 40px`。
    let mut cq_tree = ElementTree::new();
    let cq_outer = cq_tree
        .add_node(
            None,
            NodeFacts::new("div").with_class("outer-cq").with_container(
                ContainerTypeFact::InlineSize,
                vec!["bar".to_owned()],
                Some((FixedPx::from_f64_px(400.0), FixedPx::from_f64_px(200.0))),
            ),
        )
        .unwrap();
    let cq_inner = cq_tree
        .add_node(
            Some(cq_outer),
            NodeFacts::new("div").with_class("inner-cq").with_container(
                ContainerTypeFact::Normal,
                vec!["foo".to_owned()],
                Some((FixedPx::from_f64_px(100.0), FixedPx::from_f64_px(100.0))),
            ),
        )
        .unwrap();
    let cq_leaf = cq_tree
        .add_node(Some(cq_inner), NodeFacts::new("div").with_class("c-cq"))
        .unwrap();
    let cq_arc = Arc::new(cq_tree);
    let cq_outer_st = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&cq_arc), cq_outer),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let cq_inner_st = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&cq_arc), cq_inner),
        &Inherited::from_parent(&cq_outer_st),
        Some(&cq_outer_st),
        &env,
    )
    .unwrap();
    let cq_leaf_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(cq_arc, cq_leaf),
        &Inherited::from_parent(&cq_inner_st),
        Some(&cq_inner_st),
        &env,
    )
    .unwrap();
    assert_eq!(cq_leaf_tr.computed_value("width"), "40px");
}

#[test]
fn eof_trailing_backslash_resolves_cleanly_across_vars_property_attr_and_theme() {
    use super::ThemeVars;

    let mut theme = ThemeVars::new();
    theme.insert("--th", r"foo\").unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };

    // 1. 样式表 EOF 闭合 `var(--missing, foo\` 与 `font-family: var(--missing, foo\` 不把 `)` 转义。
    let tr_var_odd = resolve_css_trace(
        r"#e { --x: var(--missing, foo\",
        "",
        &Facts::standalone(NodeFacts::new("div").with_id("e")),
        &env,
    );
    assert_eq!(tr_var_odd.computed_value("--x"), "foo\u{FFFD}");

    let tr_ff_odd = resolve_css_trace(
        r"#e { font-family: var(--missing, foo\",
        "",
        &Facts::standalone(NodeFacts::new("div").with_id("e")),
        &env,
    );
    assert_eq!(tr_ff_odd.computed_value("font-family"), "foo\u{FFFD}");

    let tr_ff_even = resolve_css_trace(
        r"#e { font-family: var(--missing, foo\\",
        "",
        &Facts::standalone(NodeFacts::new("div").with_id("e")),
        &env,
    );
    assert_eq!(tr_ff_even.computed_value("font-family"), r#""foo\\""#);

    // 2. 跨样式表 `var(--x), serif` 与 `@property initial-value: foo\` 均不转义后续 `,`。
    let s_odd =
        CompiledSheet::parse_css(r"#e { --x: foo /*c*/ bar\", CapabilityMatrix::FULL_CASCADE)
            .unwrap();
    let s_even =
        CompiledSheet::parse_css(r"#e { --x2: foo\\", CapabilityMatrix::FULL_CASCADE).unwrap();
    let s_triple =
        CompiledSheet::parse_css(r"#e { --x3: foo\\\", CapabilityMatrix::FULL_CASCADE).unwrap();
    let s_prop = CompiledSheet::parse_css(
        r#"@property --px { syntax: "*"; inherits: false; initial-value: foo\"#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let s_use = CompiledSheet::parse_css(
        r#"
        #e {
            --y1: var(--x), serif;
            --y2: var(--x2), serif;
            --y3: var(--x3), serif;
            --yp: var(--px), serif;
            --yt: var(--th), serif;
            --a1: attr(data-odd type(*));
            --a2: attr(data-even type(*));
            --a3: attr(data-triple type(*));
            --ac: attr(data-odd type(<custom-ident>));
            --ay1: var(--a1), serif;
            font-family: var(--a1), serif;
            --fsize: attr(data-odd type(*));
            font-size: 16px;
        }
        @container style(--a1: attr(data-odd type(*))) {
            #c { order: 7; }
        }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&s_odd, &s_even, &s_triple, &s_prop, &s_use],
        ..StyleLayers::EMPTY
    };

    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_id("e")
                .with_attr("data-odd", r"foo\")
                .with_attr("data-even", r"foo\\")
                .with_attr("data-triple", r"foo\\\"),
        )
        .unwrap();
    let child = tree
        .add_node(Some(parent), NodeFacts::new("div").with_id("c"))
        .unwrap();
    let tree_arc = Arc::new(tree);

    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_arc), parent),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(p_tr.computed_value("--x"), "foo /*c*/ bar\u{FFFD}");
    assert_eq!(p_tr.computed_value("--y1"), "foo /*c*/ bar\u{FFFD}, serif");
    assert_eq!(p_tr.computed_value("--y2"), r"foo\\, serif");
    assert_eq!(p_tr.computed_value("--y3"), "foo\\\\\u{FFFD}, serif");
    assert_eq!(p_tr.computed_value("--px"), "foo\u{FFFD}");
    assert_eq!(p_tr.computed_value("--yp"), "foo\u{FFFD}, serif");
    assert_eq!(p_tr.computed_value("--yt"), "foo\u{FFFD}, serif");
    assert_eq!(p_tr.computed_value("--a1"), "foo\u{FFFD}");
    assert_eq!(p_tr.computed_value("--a2"), r"foo\\");
    assert_eq!(p_tr.computed_value("--a3"), "foo\\\\\u{FFFD}");
    assert_eq!(p_tr.computed_value("--ac"), "foo\u{FFFD}");
    assert_eq!(p_tr.computed_value("--ay1"), "foo\u{FFFD}, serif");
    assert_eq!(p_tr.computed_value("font-family"), "foo\u{FFFD}, serif");
    assert_eq!(p_tr.computed_value("--fsize"), "foo\u{FFFD}");

    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree_arc, child),
        &Inherited::from_parent(&p_tr.style),
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_tr.style.layout.order, 7);
}

#[test]
fn escaped_trailing_space_survives_custom_props_attr_supports_container_layer_and_fonts() {
    let env = Environment::full_cascade();

    // 1. 原始自定义属性、@property <custom-ident>（\20 / \a / \9 / \\ ）与 attr() / font-family / @supports / @container。
    let sheet = CompiledSheet::parse_css(
        r#"
        @property --cx { syntax: "<custom-ident>"; inherits: true; initial-value: none; }
        @property --id1 { syntax: "<custom-ident>"; inherits: false; initial-value: fallback; }
        @property --id2 { syntax: "<custom-ident>"; inherits: true; initial-value: foo\20 ; }
        @property --id3 { syntax: "<custom-ident>"; inherits: true; initial-value: foo\a ; }
        @property --id4 { syntax: "<custom-ident>"; inherits: true; initial-value: foo\9 ; }
        @property --id5 { syntax: "<custom-ident>"; inherits: true; initial-value: foo\\ ; }
        @property --id6 { syntax: "<custom-ident>"; inherits: true; initial-value: \ ; }
        .p {
            container-name: a\ ;
            --cx: foo\20 ;
            --raw-sp: foo\ ;
            --id1: foo\20 ;
            --t1: attr(data-s type(foo\ ), fallback);
            --t2: attr(data-s type(<custom-ident>), fallback);
            --t3: attr(data-sp type(<custom-ident>), fallback);
            --t4: attr(data-pad type(<custom-ident>), fallback);
            --t5: attr(data-bs2 type(<custom-ident>), fallback);
            --t6: attr(data-bs3 type(<custom-ident>), fallback);
            --t7: attr(data-y type(<custom-ident>), fallback);
            --t8: attr(data-y type(foo\ ), fallback);
            --t9: attr(data-missing type(*), foo\ );
            animation-name: attr(data-y type(foo\ ));
            font-family: attr(data-s type(<custom-ident>), fallback), serif;
        }
        @container a\  { .c { order: 11; } }
        .c { @container a\  { z-index: 22; } }
        @container style(--cx: attr(data-s type(<custom-ident>))) {
            .c { min-width: 13px; }
        }
        @supports (--\ : 1) { .c { min-height: 14px; } }
        @supports (--\20 : 1) { .c { max-width: 15px; } }
        @supports (animation-name: foo\ ) { .c { max-height: 16px; } }
        .f { font-family: "Inter ", serif; }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();

    // 2. CapabilityMatrix::CURRENT 下转义尾空格 ID 选择器与结构化下沉 @container/@layer。
    let restricted_sheet = CompiledSheet::parse_css(
        r"#esc_id\  { padding-top: 42px; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let mut lowered_builder = SheetBuilder::for_lowered_rules();
    lowered_builder
        .push_lowered_rule(
            0,
            ".c",
            &[
                ("@layer".to_owned(), r"lay\ ".to_owned()),
                ("@container".to_owned(), r"a\ ".to_owned()),
            ],
            &[("padding-left".to_owned(), "9px".to_owned(), false)],
            None,
        )
        .unwrap();
    let lowered_sheet = lowered_builder.build();

    let mut tree = ElementTree::new();
    let p_id = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_class("p")
                .with_attr("data-s", r"foo\ ")
                .with_attr("data-sp", r"\ ")
                .with_attr("data-pad", r"  foo\   ")
                .with_attr("data-bs2", r"foo\\ ")
                .with_attr("data-bs3", r"foo\\\ ")
                .with_attr("data-y", "var(--id2)"),
        )
        .unwrap();
    let c_id = tree
        .add_node(Some(p_id), NodeFacts::new("div").with_class("c"))
        .unwrap();
    let tree_arc = Arc::new(tree);

    let layers = StyleLayers {
        utilities: &[&sheet, &lowered_sheet],
        ..StyleLayers::EMPTY
    };
    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_arc), p_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(p_tr.computed_value("--raw-sp"), r"foo\ ");
    assert_eq!(p_tr.properties["--raw-sp"].value, r"foo\ ");
    assert_eq!(p_tr.computed_value("--id1"), r"foo\ ");
    assert_eq!(p_tr.properties["--id1"].value, r"foo\ ");
    assert_eq!(p_tr.computed_value("--id2"), r"foo\ ");
    assert_eq!(p_tr.computed_value("--id3"), r"foo\a ");
    assert_eq!(p_tr.computed_value("--id4"), r"foo\9 ");
    assert_eq!(p_tr.computed_value("--id5"), r"foo\\");
    assert_eq!(p_tr.computed_value("--id6"), r"\ ");
    assert_eq!(p_tr.computed_value("--t1"), r"foo\ ");
    assert_eq!(p_tr.computed_value("--t2"), r"foo\ ");
    assert_eq!(p_tr.computed_value("--t3"), r"\ ");
    assert_eq!(p_tr.computed_value("--t4"), r"foo\ ");
    assert_eq!(p_tr.computed_value("--t5"), r"foo\\");
    assert_eq!(p_tr.computed_value("--t6"), r"foo\\\ ");
    assert_eq!(p_tr.computed_value("--t7"), r"foo\ ");
    assert_eq!(p_tr.computed_value("--t8"), r"foo\ ");
    assert_eq!(p_tr.computed_value("--t9"), r"foo\ ");
    assert_eq!(p_tr.computed_value("animation-name"), r"foo\ ");
    assert_eq!(p_tr.computed_value("font-family"), "\"foo \", serif");

    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree_arc, c_id),
        &Inherited::from_parent(&p_tr.style),
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_tr.style.layout.order, 11);
    assert_eq!(c_tr.style.layout.z_index, ZIndexVal::Integer(22));
    assert_eq!(c_tr.computed_value("min-width"), "13px");
    assert_eq!(c_tr.computed_value("min-height"), "14px");
    assert_eq!(c_tr.computed_value("max-width"), "15px");
    assert_eq!(c_tr.computed_value("max-height"), "16px");
    assert_eq!(c_tr.computed_value("padding-left"), "9px");

    let id_layers = StyleLayers {
        utilities: &[&restricted_sheet],
        ..StyleLayers::EMPTY
    };
    let id_tr = Resolve::resolve_layers_with_trace(
        &id_layers,
        &Facts::standalone(NodeFacts::new("div").with_id("esc_id ")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(id_tr.computed_value("padding-top"), "42px");

    let font_env_spaced = Environment {
        registered_fonts: Some(Arc::from(["Inter ".to_owned()])),
        ..Environment::full_cascade()
    };
    let font_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("f")),
        &Inherited::root(&font_env_spaced),
        None,
        &font_env_spaced,
    )
    .unwrap();
    assert_eq!(font_tr.computed_value("font-family"), "\"Inter \", serif");

    // 已解码字体名 `"Inter "` 与 `"   "` 绝不可被 `.trim_ascii()` 混同于 `"Inter"` 或空串绕过白名单。
    let font_env_plain = Environment {
        registered_fonts: Some(Arc::from(["Inter".to_owned()])),
        ..Environment::full_cascade()
    };
    assert!(
        Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class("f")),
            &Inherited::root(&font_env_plain),
            None,
            &font_env_plain,
        )
        .is_err()
    );
    let ws_font_sheet = CompiledSheet::parse_css(
        r#".wsf { font-family: "   ", serif; }"#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let ws_layers = StyleLayers {
        utilities: &[&ws_font_sheet],
        ..StyleLayers::EMPTY
    };
    assert!(
        Resolve::resolve_layers_with_trace(
            &ws_layers,
            &Facts::standalone(NodeFacts::new("div").with_class("wsf")),
            &Inherited::root(&font_env_plain),
            None,
            &font_env_plain,
        )
        .is_err()
    );
}

#[test]
fn container_unknown_boolean_feature_poisons_or_branches_matching_chrome_158() {
    let env = Environment::full_cascade();
    let sheet = CompiledSheet::parse_css(
        r#"
        .p-size { container-type: inline-size; --x: 1; }
        .p-norm { --x: 1; }
        @container (unknown-bool) or (width > 100px) { .c { order: 1; } }
        @container (unknown-bool) or style(--x: 1) { .c { z-index: 2; } }
        @container (min-width) or (width > 100px) { .c { min-width: 3px; } }
        @container (color) or (width > 100px) { .c { min-height: 4px; } }
        @container not (unknown-bool) { .c { max-width: 5px; } }
        @container ((unknown-bool) or (width > 100px)) { .c { max-height: 6px; } }
        @container (unknown-bool), (width > 100px) { .c { padding-top: 7px; } }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    for (cls, size_box, want_pad_top) in
        [("p-size", Some((400, 200)), "7px"), ("p-norm", None, "0px")]
    {
        let mut tree = ElementTree::new();
        let mut p_node = NodeFacts::new("div").with_class(cls);
        if let Some((w, h)) = size_box {
            p_node = p_node.with_container(
                ContainerTypeFact::InlineSize,
                Vec::new(),
                Some((FixedPx::from_px_i32(w), FixedPx::from_px_i32(h))),
            );
        }
        let p_id = tree.add_node(None, p_node).unwrap();
        let c_id = tree
            .add_node(Some(p_id), NodeFacts::new("div").with_class("c"))
            .unwrap();
        let tree_arc = Arc::new(tree);
        let p_tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(Arc::clone(&tree_arc), p_id),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        let c_tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(tree_arc, c_id),
            &Inherited::from_parent(&p_tr.style),
            Some(&p_tr.style),
            &env,
        )
        .unwrap();
        assert_eq!(c_tr.style.layout.order, 0, "{cls}");
        assert_eq!(c_tr.style.layout.z_index, ZIndexVal::Auto, "{cls}");
        assert_eq!(c_tr.computed_value("min-width"), "auto", "{cls}");
        assert_eq!(c_tr.computed_value("min-height"), "auto", "{cls}");
        assert_eq!(c_tr.computed_value("max-width"), "none", "{cls}");
        assert_eq!(c_tr.computed_value("max-height"), "none", "{cls}");
        assert_eq!(c_tr.computed_value("padding-top"), want_pad_top, "{cls}");
    }
}

#[test]
fn eof_backslash_newline_comment_and_theme_vars_eof_recovery_match_chrome_158() {
    let base_env = Environment::full_cascade();

    // 1. 样式表 EOF 闭合：\<newline>/*c*/ 后跟尾随空白保留 `\` 与换行定界（不转义合成闭界符，亦不坍缩为 EOF 转义 `U+FFFD`）。
    for (css, prop, want) in [
        (".e { --x: var(--missing, foo\\\n/*c*/ ", "--x", "foo\\\n"),
        (".e { --a: (foo\\\n/*c*/ ", "--a", "(foo\\\n)"),
        (".e { --a: [foo\\\n/*c*/ ", "--a", "[foo\\\n]"),
        (".e { --a: {foo\\\n/*c*/ ", "--a", "{foo\\\n}"),
        (".e { --a: (foo\\\r\n/*c*/ ", "--a", "(foo\\\r\n)"),
    ] {
        let s = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
        let layers = StyleLayers {
            utilities: &[&s],
            ..StyleLayers::EMPTY
        };
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class("e")),
            &Inherited::root(&base_env),
            None,
            &base_env,
        )
        .unwrap();
        assert_eq!(tr.computed_value(prop), want, "css `{css:?}`");
    }

    // 2. ThemeVars::insert 与样式表统一执行 CSS Syntax 3 EOF 恢复，同时保持坏输入 IACVT。
    let mut theme = ThemeVars::new();
    theme.insert("--u1", r"url(foo\").unwrap();
    theme.insert("--u2", "url(foo").unwrap();
    theme.insert("--s1", "\"abc").unwrap();
    theme.insert("--s2", "\"abc\\").unwrap();
    theme.insert("--c1", "calc(1px + 2px").unwrap();
    theme.insert("--p1", "(1 + 2").unwrap();
    theme.insert("--b1", "[a").unwrap();
    theme.insert("--r1", "{a").unwrap();
    theme.insert("--cm1", "/* unclosed").unwrap();
    theme.insert("--cm2", "10px /* unclosed").unwrap();
    theme.insert("--bad1", "bad)").unwrap();
    theme.insert("--bad2", "10px;").unwrap();
    theme.insert("--bad3", "10px !important").unwrap();
    theme.insert("--bad4", "\"abc\n").unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..base_env
    };
    let use_sheet = CompiledSheet::parse_css(
        r#"
        :root {
            background-image: var(--u1);
            content: var(--s2);
            padding-top: var(--c1);
            padding-right: var(--cm2);
            --out-u2: var(--u2, fb);
            --out-s1: var(--s1, fb);
            --out-p1: var(--p1, fb);
            --out-b1: var(--b1, fb);
            --out-r1: var(--r1, fb);
            --out-cm1: var(--cm1, fb);
            --out-bad1: var(--bad1, fb);
            --out-bad2: var(--bad2, fb);
            --out-bad3: var(--bad3, fb);
            --out-bad4: var(--bad4, fb);
        }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&use_sheet],
        ..StyleLayers::EMPTY
    };
    let mut root_tree = ElementTree::new();
    let root_id = root_tree.add_node(None, NodeFacts::new("html")).unwrap();
    let tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::new(root_tree), root_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr.computed_value("background-image"),
        "url(\"foo\u{FFFD}\")"
    );
    assert_eq!(tr.computed_value("content"), "\"abc\"");
    assert_eq!(tr.computed_value("padding-top"), "3px");
    assert_eq!(tr.computed_value("padding-right"), "10px");
    assert_eq!(tr.computed_value("--out-u2"), "url(\"foo\")");
    assert_eq!(tr.computed_value("--out-s1"), "\"abc\"");
    assert_eq!(tr.computed_value("--out-p1"), "(1 + 2)");
    assert_eq!(tr.computed_value("--out-b1"), "[a]");
    assert_eq!(tr.computed_value("--out-r1"), "{a}");
    assert_eq!(tr.computed_value("--out-cm1"), "");
    assert_eq!(tr.computed_value("--out-bad1"), "fb");
    assert_eq!(tr.computed_value("--out-bad2"), "fb");
    assert_eq!(tr.computed_value("--out-bad3"), "fb");
    assert_eq!(tr.computed_value("--out-bad4"), "fb");
}
