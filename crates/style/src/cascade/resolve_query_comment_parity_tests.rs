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
