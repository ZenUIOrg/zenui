//! `@container style()` 注释/空白保真、`@media`/`@container` `<general-enclosed>`、
//! 逗号分隔 `@container` 列表、容错 `:is()`/`:where()` 坏记号与 `attr()` 污点 `@property` 回归测试。

use std::sync::Arc;

use super::computed::ZIndexVal;
use super::facts::{ContainerTypeFact, ElementTree, Environment, Facts, NodeFacts};
use super::resolve::ResolveTrace;
use super::sheet::{CompiledSheet, StyleLayers};
use super::types::FixedPx;
use super::{CapabilityMatrix, Inherited, Resolve};

fn resolve_css(css: &str, facts: &Facts, inherited: &Inherited, env: &Environment) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, env.capability).expect("stylesheet should parse");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(&layers, facts, inherited, None, env)
        .expect("resolve should succeed")
}

#[test]
fn style_query_and_custom_properties_preserve_comments_whitespace_and_var_gaps() {
    let env = Environment::full_cascade();
    let css = r#"
        #p {
            --a: 1;
            --p0: (1);
            --x1: a/*c*/b;
            --x2: 1 /* c */ 2;
            --x3: (1)/*c*/(2);
            --x4: /*a*/ 1 /*b*/;
            --x5: /*only*/;
            --x6: a/*c*/b !important;
            --x7: 1/*tail*/ !/*c*/important;
            --v1: var(--a)/*c*/b;
            --v2: a/*c*/var(--a);
            --v3: (0)/*c*/var(--p0);
            --v4: a /*c*/ var(--a);
            --v5: var(--p0)/*c*/(2);
        }
        @container style(--x1: a/*c*/b) { #c { order: 1; } }
        @container style(--x1: a/**/b) { #c { order: 91; } }
        @container style(--x1: a/*other*/b) { #c { order: 92; } }
        @container style(--x1: ab) { #c { order: 93; } }
        @container style(--x2: 1 /* c */ 2) { #c { z-index: 2; } }
        @container style(--x2: 1 2) { #c { z-index: 94; } }
        @container style(--x3: (1)/*c*/(2)) { #c { padding-top: 3px; } }
        @container style(--x3: (1)(2)) { #c { padding-top: 95px; } }
        @container style(--x4: 1) { #c { padding-right: 4px; } }
        @container style(--x4: /*a*/ 1 /*b*/) { #c { padding-bottom: 4px; } }
        @container style(--x5: /*other*/) { #c { padding-left: 5px; } }
        @container style(--x6: a/*c*/b !important) { #c { margin-top: 6px; } }
        @container style(--x7: 1/*tail*/ !/*c*/important) { #c { margin-right: 7px; } }
        @container style(--v1: var(--a)/*c*/b) { #c { margin-bottom: 8px; } }
        @container style(--v1: 1/*c*/b) { #c { margin-bottom: 98px; } }
        @container style(--v4: a /*c*/ var(--a)) { #c { margin-left: 9px; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let p_facts = Facts::standalone(NodeFacts::new("div").with_id("p"));
    let p_tr =
        Resolve::resolve_layers_with_trace(&layers, &p_facts, &Inherited::root(&env), None, &env)
            .unwrap();
    assert_eq!(p_tr.computed_value("--x1"), "a/*c*/b");
    assert_eq!(p_tr.computed_value("--x2"), "1 /* c */ 2");
    assert_eq!(p_tr.computed_value("--x3"), "(1)/*c*/(2)");
    assert_eq!(p_tr.computed_value("--x4"), "1");
    assert_eq!(p_tr.computed_value("--x5"), "");
    assert_eq!(p_tr.computed_value("--x6"), "a/*c*/b");
    assert_eq!(p_tr.computed_value("--x7"), "1");
    assert_eq!(p_tr.computed_value("--v1"), "1/**//*c*/b");
    assert_eq!(p_tr.computed_value("--v2"), "a/**/1");
    assert_eq!(p_tr.computed_value("--v3"), "(0)(1)");
    assert_eq!(p_tr.computed_value("--v4"), "a /*c*/ 1");
    assert_eq!(p_tr.computed_value("--v5"), "(1)/*c*/(2)");

    let c_inherited = Inherited::from_parent(&p_tr.style);
    let c_facts = Facts::standalone(NodeFacts::new("div").with_id("c"));
    let c_tr =
        Resolve::resolve_layers_with_trace(&layers, &c_facts, &c_inherited, None, &env).unwrap();
    assert_eq!(c_tr.style.layout.order, 1);
    assert_eq!(c_tr.style.layout.z_index, ZIndexVal::Integer(2));
    assert_eq!(c_tr.computed_value("padding-top"), "3px");
    assert_eq!(c_tr.computed_value("padding-right"), "4px");
    assert_eq!(c_tr.computed_value("padding-bottom"), "4px");
    assert_eq!(c_tr.computed_value("padding-left"), "5px");
    assert_eq!(c_tr.computed_value("margin-top"), "6px");
    assert_eq!(c_tr.computed_value("margin-right"), "7px");
    assert_eq!(c_tr.computed_value("margin-bottom"), "8px");
    assert_eq!(c_tr.computed_value("margin-left"), "9px");

    // 反向负向对照：`--x: 1 2` 不得误匹配 `style(--x: 1 /* c */ 2)`，`--x: a/**/b` 不得误匹配 `style(--x: a/*c*/b)`。
    let neg_css = r#"
        #p { --s1: 1 2; --s2: a/**/b; }
        @container style(--s1: 1 /* c */ 2) { #c { order: 50; } }
        @container style(--s2: a/*c*/b) { #c { z-index: 50; } }
    "#;
    let neg_sheet = CompiledSheet::parse_css(neg_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let neg_layers = StyleLayers {
        utilities: &[&neg_sheet],
        ..StyleLayers::EMPTY
    };
    let np =
        Resolve::resolve_layers(&neg_layers, &p_facts, &Inherited::root(&env), None, &env).unwrap();
    let nc = Resolve::resolve_layers(
        &neg_layers,
        &c_facts,
        &Inherited::from_parent(&np),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(nc.layout.order, 0);
    assert_eq!(nc.layout.z_index, ZIndexVal::Auto);
}

#[test]
fn media_general_enclosed_kleene_logic_and_forgiving_is_where_bad_tokens() {
    let env = Environment::full_cascade();
    let css = r#"
        @media (unknown-fn(1)) or (min-width: 1px) { #a { order: 1; } }
        @media unknown-fn(1) or (min-width: 1px) { #a { z-index: 2; } }
        @media (resolution >= 1dppx) or (min-width: 1px) { #a { padding-top: 3px; } }
        @media (unknown-feat >= 1px) or (min-width: 1px) { #a { padding-right: 4px; } }
        @media (foo bar) or (min-width: 1px) { #a { padding-bottom: 5px; } }
        @media (1px + 2px) or (min-width: 1px) { #a { padding-left: 6px; } }
        @media (hover: 123px) or (min-width: 1px) { #a { margin-top: 7px; } }
        @media () or (min-width: 1px) { #a { margin-right: 8px; } }
        @media not ((unknown-fn(1)) and (max-width: 1px)) { #a { margin-bottom: 9px; } }
        @media not print and unknown-fn(1) { #a { margin-left: 10px; } }
        @media not (unknown-fn(1)) { #a { order: 99; } }
        @media not unknown-fn(1) { #a { z-index: 99; } }
        @media not () { #a { padding-top: 99px; } }
        @media screen and unknown-fn(1) { #a { padding-right: 99px; } }
        @media (bad-url: url(a b)) or (min-width: 1px) { #a { padding-bottom: 99px; } }
        @media url(foo) or (min-width: 1px) { #a { padding-left: 99px; } }
        :is([a=url(a b)], #l1) { order: 41; }
        :where([a="bad
], #l1) { z-index: 42; }
        :not([a=url(a b)], #l1) { padding-top: 99px; }
    "#;
    let tr_a = resolve_css(
        css,
        &Facts::standalone(NodeFacts::new("div").with_id("a")),
        &Inherited::root(&env),
        &env,
    );
    assert_eq!(tr_a.style.layout.order, 1);
    assert_eq!(tr_a.style.layout.z_index, ZIndexVal::Integer(2));
    assert_eq!(tr_a.computed_value("padding-top"), "3px");
    assert_eq!(tr_a.computed_value("padding-right"), "4px");
    assert_eq!(tr_a.computed_value("padding-bottom"), "5px");
    assert_eq!(tr_a.computed_value("padding-left"), "6px");
    assert_eq!(tr_a.computed_value("margin-top"), "7px");
    assert_eq!(tr_a.computed_value("margin-right"), "8px");
    assert_eq!(tr_a.computed_value("margin-bottom"), "9px");
    assert_eq!(tr_a.computed_value("margin-left"), "10px");

    let tr_l1 = resolve_css(
        css,
        &Facts::standalone(NodeFacts::new("div").with_id("l1")),
        &Inherited::root(&env),
        &env,
    );
    assert_eq!(tr_l1.style.layout.order, 41);
    assert_eq!(tr_l1.style.layout.z_index, ZIndexVal::Integer(42));
    assert_eq!(tr_l1.computed_value("padding-top"), "0px");
}

#[test]
fn container_comma_lists_per_branch_selection_and_general_enclosed_semantics() {
    let env = Environment::full_cascade();
    // 外层尺寸容器 `b` (300x200, size)，中层内联容器 `a` (250x50, inline-size)，叶节点 `#leaf`。
    let mut tree = ElementTree::new();
    let outer = tree
        .add_node(
            None,
            NodeFacts::new("div").with_id("outer").with_container(
                ContainerTypeFact::Size,
                vec!["b".to_owned()],
                Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200))),
            ),
        )
        .unwrap();
    let mid = tree
        .add_node(
            Some(outer),
            NodeFacts::new("div").with_id("mid").with_container(
                ContainerTypeFact::InlineSize,
                vec!["a".to_owned()],
                Some((FixedPx::from_px_i32(250), FixedPx::from_px_i32(50))),
            ),
        )
        .unwrap();
    let leaf = tree
        .add_node(Some(mid), NodeFacts::new("div").with_id("leaf"))
        .unwrap();
    let tree = Arc::new(tree);

    let css = r#"
        #outer { --x: 1; }
        #mid { --x: 2; }
        @container a (min-width: 500px), b (min-width: 200px) { #leaf { order: 11; } }
        @container (min-width: 260px), (min-height: 150px) { #leaf { z-index: 12; } }
        @container style(--x: 2), (min-width: 999px) { #leaf { padding-top: 13px; } }
        @container (unknown-fn(1)), (min-width: 10px) { #leaf { padding-right: 14px; } }
        @container (unknown-fn(1)) or (min-width: 1px) { #leaf { padding-bottom: 99px; } }
        @container (width: 123foo) or (min-width: 1px) { #leaf { padding-left: 99px; } }
        @container not ((unknown-fn(1)) and (max-width: 1px)) { #leaf { margin-top: 99px; } }
        @container (min-width: 10px), { #leaf { margin-right: 99px; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let s_outer = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), outer),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let s_mid = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), mid),
        &Inherited::from_parent(&s_outer),
        Some(&s_outer),
        &env,
    )
    .unwrap();
    let tr_leaf = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), leaf),
        &Inherited::from_parent(&s_mid),
        Some(&s_mid),
        &env,
    )
    .unwrap();

    assert_eq!(tr_leaf.style.layout.order, 11);
    assert_eq!(tr_leaf.style.layout.z_index, ZIndexVal::Integer(12));
    assert_eq!(tr_leaf.computed_value("padding-top"), "13px");
    assert_eq!(tr_leaf.computed_value("padding-right"), "14px");
    assert_eq!(tr_leaf.computed_value("padding-bottom"), "0px");
    assert_eq!(tr_leaf.computed_value("padding-left"), "0px");
    assert_eq!(tr_leaf.computed_value("margin-top"), "0px");
    assert_eq!(tr_leaf.computed_value("margin-right"), "0px");

    // `CapabilityMatrix::CURRENT` 拒绝逗号分隔 `@container` 与 `@media` `<general-enclosed>`。
    assert!(
        CapabilityMatrix::CURRENT
            .check_container_query_css("(min-width: 10px), (min-height: 10px)")
            .is_err()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_container_query_css("(min-width: 10px), (min-height: 10px)")
            .is_ok()
    );
}

#[test]
fn typed_property_attr_taint_matches_chrome_158_parse_drop_and_downstream_iacvt() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --pu { syntax: "<url>"; inherits: false; initial-value: url("https://example.com/fb.png"); }
        @property --pi { syntax: "<image>"; inherits: false; initial-value: url("https://example.com/fb.png"); }
        @property --pg { syntax: "<image>"; inherits: false; initial-value: url("https://example.com/fb.png"); }
        .box {
            --raw: attr(data-u);
            --pu: url(attr(data-u));
            --pi: url(var(--raw));
            --pg: linear-gradient(attr(data-c type(<color>)), blue);
            background-image: var(--pg);
        }
        .tainted {
            --pu: attr(data-url type(*));
            --pi: attr(data-url type(<image>));
            background-image: var(--pi);
            list-style-image: var(--pu);
        }
        @container style(--pu: attr(data-url type(*))) { .child { order: 7; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    // 1. `url(attr(...))` 与 `url(var(...))` 在词法期即作为 `<bad-url>` 丢弃，`--pu`/`--pi` 保持初始值；
    //    非 URL 形态 `linear-gradient(attr(data-c type(<color>)), blue)` 保持合法。
    let box_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-u", "https://evil.example/x.png")
            .with_attr("data-c", "green"),
    );
    let tr_box =
        Resolve::resolve_layers_with_trace(&layers, &box_facts, &Inherited::root(&env), None, &env)
            .unwrap();
    assert_eq!(
        tr_box.computed_value("--pu"),
        "url(\"https://example.com/fb.png\")"
    );
    assert_eq!(
        tr_box.computed_value("--pi"),
        "url(\"https://example.com/fb.png\")"
    );
    assert_eq!(
        tr_box.computed_value("background-image"),
        "linear-gradient(rgb(0, 128, 0), rgb(0, 0, 255))"
    );

    // 2. 合法语法 `attr(data-url type(*))` / `attr(data-url type(<image>))` 在 `@property` 上可存储并匹配
    //    `@container style(...)`，向下游标准 URL 属性传播整槽污点使其 IACVT 归回 `none`。
    let tainted_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("tainted")
            .with_attr("data-url", "url(\"https://evil.example/x.png\")"),
    );
    let tr_tainted = Resolve::resolve_layers_with_trace(
        &layers,
        &tainted_facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_tainted.computed_value("--pu"),
        "url(\"https://evil.example/x.png\")"
    );
    assert_eq!(
        tr_tainted.computed_value("--pi"),
        "url(\"https://evil.example/x.png\")"
    );
    assert_eq!(tr_tainted.computed_value("background-image"), "none");
    assert_eq!(tr_tainted.computed_value("list-style-image"), "none");

    let child_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("child")
            .with_attr("data-url", "url(\"https://evil.example/x.png\")"),
    );
    let child = Resolve::resolve_layers(
        &layers,
        &child_facts,
        &Inherited::from_parent(&tr_tainted.style),
        Some(&tr_tainted.style),
        &env,
    )
    .unwrap();
    assert_eq!(child.layout.order, 7);
}

#[test]
fn container_style_general_enclosed_branch_evaluation_matches_chrome() {
    let env = Environment::full_cascade();
    let css = r#"
        .host {
            container-type: inline-size;
            --x: 1;
        }
        @container style(), (width > 10px) { .c1 { order: 1; } }
        @container style(not foo), (width > 10px) { .c2 { order: 2; } }
        @container (width > 10px), style(not foo) { .c3 { order: 3; } }
        @container style((--x: 1) or ()), (width > 10px) { .c4 { order: 4; } }
        @container style(not foo) or (width > 10px) { .p1 { order: 91; } }
        @container (width > 10px) or style() { .p2 { order: 92; } }
        @container style((--x: 1) or ()) { .p3 { order: 93; } }
        @container style((--x: 1) or (color: red)) { .p4 { order: 94; } }
        @container style(--x: 1) or style(color: red) { .p5 { order: 95; } }
        @container style(foo(url(a b))), (width > 10px) { .bad { order: 96; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let mut tree = ElementTree::new();
    let host_id = tree
        .add_node(
            None,
            NodeFacts::new("div").with_class("host").with_container(
                ContainerTypeFact::InlineSize,
                Vec::new(),
                Some((FixedPx::from_px_i32(200), FixedPx::from_px_i32(100))),
            ),
        )
        .unwrap();
    let child_id = tree
        .add_node(
            Some(host_id),
            NodeFacts::new("div")
                .with_class("c1")
                .with_class("c2")
                .with_class("c3")
                .with_class("c4")
                .with_class("p1")
                .with_class("p2")
                .with_class("p3")
                .with_class("p4")
                .with_class("p5")
                .with_class("bad"),
        )
        .unwrap();
    let tree = Arc::new(tree);
    let host_res = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), host_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let inherited = Inherited::from_parent(&host_res);

    let eval_cls = |cls: &str| -> i32 {
        let mut t = ElementTree::new();
        let h = t
            .add_node(
                None,
                NodeFacts::new("div").with_class("host").with_container(
                    ContainerTypeFact::InlineSize,
                    Vec::new(),
                    Some((FixedPx::from_px_i32(200), FixedPx::from_px_i32(100))),
                ),
            )
            .unwrap();
        let c = t
            .add_node(Some(h), NodeFacts::new("div").with_class(cls))
            .unwrap();
        Resolve::resolve_layers(
            &layers,
            &Facts::in_tree(Arc::new(t), c),
            &inherited,
            Some(&host_res),
            &env,
        )
        .unwrap()
        .layout
        .order
    };
    let _ = child_id;
    assert_eq!(eval_cls("c1"), 1);
    assert_eq!(eval_cls("c2"), 2);
    assert_eq!(eval_cls("c3"), 3);
    assert_eq!(eval_cls("c4"), 4);
    assert_eq!(eval_cls("p1"), 0);
    assert_eq!(eval_cls("p2"), 0);
    assert_eq!(eval_cls("p3"), 0);
    assert_eq!(eval_cls("p4"), 0);
    assert_eq!(eval_cls("p5"), 0);
    assert_eq!(eval_cls("bad"), 0);
}

#[test]
fn attr_type_comments_and_empty_substitution_comment_gaps() {
    let env = Environment::full_cascade();
    let css = r#"
        .t {
            --a: 15px;
            --c1: attr(data-v /*c*/ type(/*c*/ <length> /*c*/), 20px);
            --c2: attr(data-v type(<length> /*c*/ | <percentage>), 20px);
            --c3: attr(data-v type(/*c*/ * /*c*/), fallback);
            --c4: attr(data-list type(<length>/*c*/+), 20px);
            --c5: attr(data-miss type(/*c*/ <length> /*c*/), 20px);
            --bad: attr(data-v type(<length> +), 20px);
            width: attr(data-outer type(*));
            padding-top: attr(/*c*/ data-num /*c*/ px /*c*/ , /*c*/ 9px /*c*/);
            margin-top: var(/*c*/ --a /*c*/ , /*c*/ 9px /*c*/);
            --g1: foo/*before*/var(--missing, )/*after*/bar;
            --g2: foo/*before*/attr(data-m type(*), )/*after*/bar;
            --g3: attr(data-gap-var type(*));
            --g4: attr(data-gap-attr type(*));
            --g5: attr(data-gap-nested type(*));
            --g6: foo var(--missing, )/*after*/bar;
            --g7: foo/*before*/var(--missing, /*c*/)/*after*/bar;
            --g8: foo/*before*/var(--missing,  mid )/*after*/bar;
            --font-gap: attr(data-font-gap type(*));
            font-size: 16px;
        }
        .cq-host { --x: 10px; }
        .cq-host-wrong { --x: 99px; }
        @container style(--x: attr(data-v type(/*c*/ <length> /*c*/), 99px)) {
            .cq-child { order: 11; }
        }
        @container style(--x: attr(data-v type(<url>), 99px)) {
            .cq-child { z-index: 99; }
        }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("t")
            .with_attr("data-v", "10px")
            .with_attr("data-list", "10px 20px")
            .with_attr("data-num", "15")
            .with_attr(
                "data-outer",
                "attr(data-v type(/*c*/ <length> /*c*/), 20px)",
            )
            .with_attr("data-gap-var", "foo/*before*/var(--missing, )/*after*/bar")
            .with_attr(
                "data-gap-attr",
                "foo/*before*/attr(data-m type(*), )/*after*/bar",
            )
            .with_attr(
                "data-gap-nested",
                "foo/*before*/attr(data-m type(*), var(--missing, ))/*after*/bar",
            )
            .with_attr(
                "data-font-gap",
                "foo/*before*/attr(data-m type(*), )/*after*/bar",
            ),
    );
    let tr =
        Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(&env), None, &env)
            .unwrap();
    assert_eq!(tr.computed_value("--c1"), "10px");
    assert_eq!(tr.computed_value("--c2"), "10px");
    assert_eq!(tr.computed_value("--c3"), "10px");
    assert_eq!(tr.computed_value("--c4"), "10px 20px");
    assert_eq!(tr.computed_value("--c5"), "20px");
    assert_eq!(tr.computed_value("--bad"), "");
    assert_eq!(tr.computed_value("width"), "10px");
    assert_eq!(tr.computed_value("padding-top"), "15px");
    assert_eq!(tr.computed_value("margin-top"), "15px");

    assert_eq!(tr.computed_value("--g1"), "foo/**//*after*/bar");
    assert_eq!(tr.computed_value("--g2"), "foo/**//*after*/bar");
    assert_eq!(tr.computed_value("--g3"), "foo/**//*after*/bar");
    assert_eq!(tr.computed_value("--g4"), "foo/**//*after*/bar");
    assert_eq!(tr.computed_value("--g5"), "foo/**//*after*/bar");
    assert_eq!(tr.computed_value("--g6"), "foo /*after*/bar");
    assert_eq!(tr.computed_value("--g7"), "foo/**//*after*/bar");
    assert_eq!(tr.computed_value("--g8"), "foo/**/mid/**//*after*/bar");
    assert_eq!(tr.computed_value("--font-gap"), "foo/**//*after*/bar");

    // `@container style(...)` 中带注释的 `attr(type(/*c*/ <length> /*c*/))` 正常命中且 `<url>` 不会回退误匹配。
    let check_cq = |host_cls: &str| -> (i32, ZIndexVal) {
        let mut tree = ElementTree::new();
        let h = tree
            .add_node(
                None,
                NodeFacts::new("div")
                    .with_class(host_cls)
                    .with_attr("data-v", "10px"),
            )
            .unwrap();
        let c = tree
            .add_node(Some(h), NodeFacts::new("div").with_class("cq-child"))
            .unwrap();
        let tree = Arc::new(tree);
        let hs = Resolve::resolve_layers(
            &layers,
            &Facts::in_tree(Arc::clone(&tree), h),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        let cs = Resolve::resolve_layers(
            &layers,
            &Facts::in_tree(tree, c),
            &Inherited::from_parent(&hs),
            Some(&hs),
            &env,
        )
        .unwrap();
        (cs.layout.order, cs.layout.z_index)
    };
    assert_eq!(check_cq("cq-host"), (11, ZIndexVal::Auto));
    assert_eq!(check_cq("cq-host-wrong"), (0, ZIndexVal::Auto));
}

#[test]
fn empty_whitespace_and_comment_custom_properties_match_chrome_158() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --u {
            syntax: "*";
            inherits: false;
            initial-value: ;
        }
        #p {
            --e: ;
            --s:   ;
            --c1:/*only*/;
            --c2: /*only*/;
            --empty:;
            --on: ;
            --off: initial;
            --br-e: [var(--e)];
            --br-s: [var(--s)];
            --br-c1: [var(--c1)];
            --br-c2: [var(--c2)];
            --br-empty: [var(--empty)];
            --br-u: [var(--u, FB)];
            --bridge: /var(--e)*;
            --sp: a var(--e) b;
            --gap: foo/*a*/var(--e)/*b*/bar;
            --gap-c2: foo/*a*/var(--c2)/*b*/bar;
            width: 99px;
            width: calc(10px +var(--e)5px);
            min-width: calc(10px + var(--e) 5px);
            color: var(--on) rgb(1, 2, 3);
            border: var(--e) 1px solid rgb(4, 5, 6);
        }
        #p-off {
            --off: initial;
            color: rgb(9, 8, 7);
            color: var(--off) rgb(1, 2, 3);
        }
        @container style(--br-e: [])   { #c { order: 1; } }
        @container style(--br-e: [ ])  { #c { order: 2; } }
        @container style(--e: )        { #c { z-index: 10; } }
        @container style(--e: /*c*/)   { #c { min-height: 11px; } }
        @container style(--e)          { #c { max-height: 12px; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(None, NodeFacts::new("div").with_id("p"))
        .unwrap();
    let child = tree
        .add_node(Some(parent), NodeFacts::new("div").with_id("c"))
        .unwrap();
    let off = tree
        .add_node(None, NodeFacts::new("div").with_id("p-off"))
        .unwrap();
    let tree = Arc::new(tree);

    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), parent),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    for name in ["--e", "--s", "--c1", "--c2", "--empty", "--u"] {
        assert_eq!(p_tr.computed_value(name), "", "prop `{name}`");
    }
    for name in [
        "--br-e",
        "--br-s",
        "--br-c1",
        "--br-c2",
        "--br-empty",
        "--br-u",
    ] {
        assert_eq!(p_tr.computed_value(name), "[]", "bracket `{name}`");
    }
    assert_eq!(p_tr.computed_value("--bridge"), "//**/*");
    assert_eq!(p_tr.computed_value("--sp"), "a  b");
    assert_eq!(p_tr.computed_value("--gap"), "foo/**//*b*/bar");
    assert_eq!(p_tr.computed_value("--gap-c2"), "foo/**//*b*/bar");
    assert_eq!(p_tr.computed_value("width"), "auto");
    assert_eq!(p_tr.computed_value("min-width"), "15px");
    assert_eq!(p_tr.computed_value("color"), "rgb(1, 2, 3)");
    assert_eq!(p_tr.computed_value("border-top-width"), "1px");
    assert_eq!(p_tr.computed_value("border-top-color"), "rgb(4, 5, 6)");

    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), child),
        &Inherited::from_parent(&p_tr.style),
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_tr.style.layout.order, 1);
    assert_eq!(c_tr.style.layout.z_index, ZIndexVal::Integer(10));
    assert_eq!(c_tr.computed_value("min-height"), "11px");
    assert_eq!(c_tr.computed_value("max-height"), "12px");

    let off_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, off),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(off_tr.computed_value("color"), "rgb(0, 0, 0)");
}

#[test]
fn attr_fallback_trims_trailing_whitespace_while_preserving_url_taint_parity() {
    let env = Environment::full_cascade();
    let css = r#"
        #p {
            --empty: ;
            --sp-lead: var(--empty) foo;
            --sp-trail: foo var(--empty);
            --a1: [attr(data-m type(*), foo )];
            --a2: [attr(data-m type(*),  foo  )];
            --a3: [attr(data-m type(*), /*c*/ foo /*d*/ )];
            --a4: [attr(data-m type(*), var(--empty) )];
            --a5: [attr(data-m type(*),  var(--empty)  )];
            --a6: [attr(data-m type(*), var(--empty) var(--empty))];
            --a7: [attr(data-m type(*), var(--sp-lead))];
            --a8: [attr(data-m type(*), var(--sp-trail))];
            --a9: foo/*a*/attr(data-m type(*), foo )/*b*/bar;
            width: 99px;
            width: calc(10px +attr(data-m type(*), var(--empty) )5px);
        }
        @container style(--a1: [foo])  { #c1 { order: 1; } }
        @container style(--a1: [foo ]) { #c2 { order: 2; } }
        @container style(--a4: [])     { #c3 { order: 3; } }
        @container style(--a1: [attr(data-m type(*), foo )]) { #c4 { order: 4; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let mut tree = ElementTree::new();
    let p = tree
        .add_node(None, NodeFacts::new("div").with_id("p"))
        .unwrap();
    let c1 = tree
        .add_node(Some(p), NodeFacts::new("div").with_id("c1"))
        .unwrap();
    let c2 = tree
        .add_node(Some(p), NodeFacts::new("div").with_id("c2"))
        .unwrap();
    let c3 = tree
        .add_node(Some(p), NodeFacts::new("div").with_id("c3"))
        .unwrap();
    let c4 = tree
        .add_node(Some(p), NodeFacts::new("div").with_id("c4"))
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
    assert_eq!(p_tr.computed_value("--a1"), "[foo]");
    assert_eq!(p_tr.computed_value("--a2"), "[foo]");
    assert_eq!(p_tr.computed_value("--a3"), "[foo]");
    assert_eq!(p_tr.computed_value("--a4"), "[]");
    assert_eq!(p_tr.computed_value("--a5"), "[]");
    assert_eq!(p_tr.computed_value("--a6"), "[]");
    assert_eq!(p_tr.computed_value("--a7"), "[ foo]");
    assert_eq!(p_tr.computed_value("--a8"), "[foo]");
    assert_eq!(p_tr.computed_value("--a9"), "foo/**/foo/**//*b*/bar");
    assert_eq!(p_tr.computed_value("width"), "auto");

    for (cid, want) in [(c1, 1), (c2, 0), (c3, 3), (c4, 4)] {
        let cs = Resolve::resolve_layers(
            &layers,
            &Facts::in_tree(Arc::clone(&tree), cid),
            &Inherited::from_parent(&p_tr.style),
            Some(&p_tr.style),
            &env,
        )
        .unwrap();
        assert_eq!(cs.layout.order, want);
    }

    // 污点矩阵：前导空白/注释不染污；首个非空白记号后的尾部或中间空白对间接自定义属性染污，直接属性放行。
    for (label, rule_body, want_bg) in [
        (
            "direct trailing ws",
            r#"--empty: ; background-image: url("https://example.com/x.png" attr(data-m type(*), var(--empty) ));"#,
            r#"url("https://example.com/x.png")"#,
        ),
        (
            "direct middle ws",
            r#"--empty: ; background-image: url("https://example.com/x.png" attr(data-m type(*), var(--empty) var(--empty)));"#,
            r#"url("https://example.com/x.png")"#,
        ),
        (
            "indirect leading ws only",
            r#"--empty: ; --e: attr(data-m type(*),  var(--empty)); --bg: var(--e) url("https://example.com/x.png"); background-image: var(--bg);"#,
            r#"url("https://example.com/x.png")"#,
        ),
        (
            "indirect leading comment + ws",
            r#"--empty: ; --e: attr(data-m type(*), /*c*/ var(--empty)); --bg: url("https://example.com/x.png" var(--e)); background-image: var(--bg);"#,
            r#"url("https://example.com/x.png")"#,
        ),
        (
            "indirect adjacent comment no ws",
            r#"--empty: ; --e: attr(data-m type(*), var(--empty)/*c*/); --bg: var(--e) url("https://example.com/x.png"); background-image: var(--bg);"#,
            r#"url("https://example.com/x.png")"#,
        ),
        (
            "indirect trailing ws",
            r#"--empty: ; --e: attr(data-m type(*), var(--empty) ); --bg: var(--e) url("https://example.com/x.png"); background-image: var(--bg);"#,
            "none",
        ),
        (
            "indirect trailing ws before comment",
            r#"--empty: ; --e: attr(data-m type(*), var(--empty) /*c*/); --bg: var(--e) url("https://example.com/x.png"); background-image: var(--bg);"#,
            "none",
        ),
        (
            "indirect middle ws",
            r#"--empty: ; --e: attr(data-m type(*), var(--empty) var(--empty)); --bg: url("https://example.com/x.png" var(--e)); background-image: var(--bg);"#,
            "none",
        ),
        (
            "indirect chained empty tainted",
            r#"--empty: ; --e: attr(data-m type(*), var(--empty) ); --e2: var(--e); --bg: url("https://example.com/x.png" var(--e2)); background-image: var(--bg);"#,
            "none",
        ),
    ] {
        let s = CompiledSheet::parse_css(
            &format!(".box {{ {rule_body} }}"),
            CapabilityMatrix::FULL_CASCADE,
        )
        .unwrap();
        let tr = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&s],
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(NodeFacts::new("div").with_class("box")),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(tr.computed_value("background-image"), want_bg, "{label}");
    }
}

#[test]
fn lang_pseudo_class_matches_rfc4647_subtag_syntax_and_chrome_158_boundaries() {
    let env = Environment::full_cascade();
    let css = r#"
        :lang(åå) { order: 1; }
        :lang("-") { order: 2; }
        :lang("-en") { order: 3; }
        :lang("en-") { order: 4; }
        :lang("en--us") { order: 5; }
        :lang("123") { order: 6; }
        :lang("en_US") { order: 7; }
        :lang("abcdefghi") { order: 8; }
        :lang("en-123456789") { order: 9; }
        :lang("*-123456789") { order: 10; }
        :lang("*") { z-index: 100; }
        :lang(en) { min-width: 5px; }
        :lang("*-Latn") { min-height: 6px; }
        :lang("*-CH") { max-width: 7px; }
        [lang|="åå"] { max-height: 8px; }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    // 畸形 RFC 4647 子标签语法（含首子标签带数字 `a1`/`en1`、长度 > 8、空段等）均合法解析但永不匹配。
    for bad_lang in [
        "åå",
        "-",
        "-en",
        "en-",
        "en--us",
        "a1",
        "en1",
        "123",
        "en_US",
        "abcdefghi",
        "en-123456789",
        "",
        "   ",
        "  en  ",
        "*",
    ] {
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_attr("lang", bad_lang)),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(tr.style.layout.order, 0, "malformed lang `{bad_lang}`");
        assert_eq!(
            tr.style.layout.z_index,
            ZIndexVal::Auto,
            "malformed lang `{bad_lang}` must not match :lang(*)"
        );
        assert_eq!(
            tr.computed_value("min-width"),
            "auto",
            "malformed lang `{bad_lang}` must not match :lang(en)"
        );
    }

    // 符合 RFC 4647 `1*8ALPHA *("-" 1*8ALPHANUM)` 的标签按扩展范围过滤正常匹配（对齐 Chrome 158，
    // 含 `en-a`/`en-1a`，且不做 IANA 注册表 `iw`→`he` 或 `zh-cmn`→`cmn` 改写）。
    let valid_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_attr("lang", "en-Latn-CH")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(valid_tr.style.layout.z_index, ZIndexVal::Integer(100));
    assert_eq!(valid_tr.computed_value("min-width"), "5px");
    assert_eq!(valid_tr.computed_value("min-height"), "6px");
    assert_eq!(valid_tr.computed_value("max-width"), "7px");

    let long_valid_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_attr("lang", "abcdefgh-12345678")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(long_valid_tr.style.layout.z_index, ZIndexVal::Integer(100));

    for chrome_ok in ["en-a", "en-1a"] {
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_attr("lang", chrome_ok)),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(tr.computed_value("min-width"), "5px", "{chrome_ok}");
    }

    let canon_sheet = CompiledSheet::parse_css(
        r":lang(he) { order: 1; } :lang(cmn) { z-index: 2; } :lang(zh) { min-width: 9px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let canon_layers = StyleLayers {
        utilities: &[&canon_sheet],
        ..StyleLayers::EMPTY
    };
    let iw_tr = Resolve::resolve_layers_with_trace(
        &canon_layers,
        &Facts::standalone(NodeFacts::new("div").with_attr("lang", "iw")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(iw_tr.style.layout.order, 0);
    let cmn_tr = Resolve::resolve_layers_with_trace(
        &canon_layers,
        &Facts::standalone(NodeFacts::new("div").with_attr("lang", "zh-cmn")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(cmn_tr.style.layout.z_index, ZIndexVal::Auto);
    assert_eq!(cmn_tr.computed_value("min-width"), "9px");

    // 子元素畸形 `lang="åå"` 遮蔽父元素 `lang="en"`，且字符串匹配 `[lang|="åå"]` 不受 RFC 4647 子标签语法限制。
    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(None, NodeFacts::new("div").with_attr("lang", "en"))
        .unwrap();
    let child = tree
        .add_node(
            Some(parent),
            NodeFacts::new("div").with_attr("lang", "åå-bar"),
        )
        .unwrap();
    let tree = Arc::new(tree);
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, child),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(c_tr.computed_value("min-width"), "auto");
    assert_eq!(c_tr.style.layout.z_index, ZIndexVal::Auto);
    assert_eq!(c_tr.computed_value("max-height"), "8px");
}

#[test]
fn var_substitution_token_separators_match_chrome_158_matrix() {
    let env = Environment::full_cascade();
    let css = r#"
        .t {
            --e: ;
            --id: foo;
            --num: 1;
            --dim: 1px;
            --hash: #abc;
            --atkw: @foo;
            --minus: -;
            --plus: +;
            --dot: .;
            --p-num-lp: var(--num)(x);
            --p-dim-lp: var(--dim)(x);
            --p-hash-lp: var(--hash)(x);
            --p-atkw-lp: var(--atkw)(x);
            --p-id-lp: var(--id)(x);
            --p-num-minus: var(--num)var(--minus);
            --p-num-neg2: var(--num)-2;
            --p-num-pos2: var(--num)+2;
            --p-num-pt5: var(--num).5;
            --p-num-dot: var(--num)var(--dot);
            --p-num-plus: var(--num)var(--plus);
            --p-num-pct: var(--num)%;
            --p-num-cdc: var(--num)-->;
            --p-dim-plus: var(--dim)var(--plus);
            --p-dim-dot: var(--dim)var(--dot);
            --p-dim-pct: var(--dim)%;
            --p-dim-minus: var(--dim)var(--minus);
            --p-id-c-plus: var(--id)/*c*/+;
            --p-num-c-lp: var(--num)/*c*/(x);
            --p-id-c-lp: var(--id)/*c*/(x);
            --p-trail-e: foo/*a*/var(--e);
        }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_class("t")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    for (prop, want) in [
        ("--p-num-lp", "1(x)"),
        ("--p-dim-lp", "1px(x)"),
        ("--p-hash-lp", "#abc(x)"),
        ("--p-atkw-lp", "@foo(x)"),
        ("--p-id-lp", "foo/**/(x)"),
        ("--p-num-minus", "1-"),
        ("--p-num-neg2", "1/**/-2"),
        ("--p-num-pos2", "1/**/+2"),
        ("--p-num-pt5", "1/**/.5"),
        ("--p-num-dot", "1."),
        ("--p-num-plus", "1+"),
        ("--p-num-pct", "1/**/%"),
        ("--p-num-cdc", "1/**/-->"),
        ("--p-dim-plus", "1px+"),
        ("--p-dim-dot", "1px."),
        ("--p-dim-pct", "1px%"),
        ("--p-dim-minus", "1px/**/-"),
        ("--p-id-c-plus", "foo/*c*/+"),
        ("--p-num-c-lp", "1/*c*/(x)"),
        ("--p-id-c-lp", "foo/**//*c*/(x)"),
        ("--p-trail-e", "foo"),
    ] {
        assert_eq!(tr.computed_value(prop), want, "prop `{prop}`");
    }
}
