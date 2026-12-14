use std::sync::Arc;

use zenui_style::cascade::{
    CascadePseudoElement, ContainerTypeFact, ElementTree, Environment, Facts, FixedPx, Inherited,
    NodeFacts, Resolve, StyleLayers, ThemeVars, ZIndexVal,
};

use crate::lower_conflicts::{NormalizedConflictRule, detect_class_conflicts_from_rules};
use crate::order::AstNode;
use crate::utility::DesignSystem;

fn tailwind_theme_env(env: Environment) -> Environment {
    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    theme.insert("--tw-content", "\"\"").unwrap();
    Environment {
        theme_vars: Arc::new(theme),
        ..env
    }
}

fn resolve_lowered_classes(
    candidates: &[&str],
    facts: &Facts,
    env: &Environment,
) -> zenui_style::cascade::ResolveTrace {
    let mut ds = DesignSystem::new();
    let lowered = ds.lower_candidates(candidates).unwrap();
    let layers = StyleLayers {
        utilities: &[&lowered.sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(&layers, facts, &Inherited::root(env), None, env).unwrap()
}

#[test]
fn arbitrary_media_and_container_queries_match_full_cascade_forgiving_and_general_enclosed() {
    let env = tailwind_theme_env(Environment::full_cascade());

    // 1. 混合 `<bad-url>` 的 `@media` 逗号列表仅降级坏分支为 `not all`，合法 `(min-width:1px)` 完整存活；
    //    容错 `:is(.a,url(a(b)))` 任意变体同样仅丢弃坏分支并命中 `.a`。
    let bad_url_cls = "[@media_(min-width:1px),_url(a(b))]:z-10";
    let bad_url_facts = Facts::standalone(NodeFacts::new("div").with_class(bad_url_cls));
    let bad_url_tr = resolve_lowered_classes(&[bad_url_cls], &bad_url_facts, &env);
    assert_eq!(bad_url_tr.style.layout.z_index, ZIndexVal::Integer(10));

    let forgiving_bad_url_cls = r#"[&:is(.a,url(a""b))]:z-10"#;
    let forgiving_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class(forgiving_bad_url_cls)
            .with_class("a"),
    );
    let forgiving_tr = resolve_lowered_classes(&[forgiving_bad_url_cls], &forgiving_facts, &env);
    assert_eq!(forgiving_tr.style.layout.z_index, ZIndexVal::Integer(10));

    // `url(a(b)` 在首个 `)` 处即结束 `<bad-url>`，导致外层多出悬空 `)` 使整个选择器失效（与 Chrome 158 一致）。
    let stray_paren_cls = "[&:is(.a,url(a(b)))]:z-10";
    let stray_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class(stray_paren_cls)
            .with_class("a"),
    );
    let stray_tr = resolve_lowered_classes(&[stray_paren_cls], &stray_facts, &env);
    assert_eq!(stray_tr.style.layout.z_index, ZIndexVal::Auto);

    // 2. `@media` `<general-enclosed>`（未知函数、空括号）经 `or` 组合后与合法分支正常命中。
    for cls in [
        "[@media_(unknown-fn(1))_or_(min-width:1px)]:z-10",
        "[@media_unknown-fn(1)_or_(min-width:1px)]:z-10",
        "[@media_()_or_(min-width:1px)]:z-10",
    ] {
        let facts = Facts::standalone(NodeFacts::new("div").with_class(cls));
        let tr = resolve_lowered_classes(&[cls], &facts, &env);
        assert_eq!(
            tr.style.layout.z_index,
            ZIndexVal::Integer(10),
            "expected `{cls}` to match via general-enclosed `or` branch"
        );
    }

    // 3. 含未闭合括号的 `@media` 前奏整条裁剪为 0 规则（与 CSS Syntax 3 一致）；未闭合注释同样裁剪。
    let mut ds = DesignSystem::new();
    ds.register_static_utility(
        "probe-unbalanced-media",
        vec![AstNode::at_rule(
            "@media",
            "(min-width: 1px), (",
            vec![AstNode::decl("z-index", "10")],
        )],
    );
    let unbalanced = ds.lower_candidates(&["probe-unbalanced-media"]).unwrap();
    assert_eq!(unbalanced.sheet.rule_count(), 0);

    let unterminated = ds
        .lower_candidates(&["[@media_(min-width:/*)]:p-4"])
        .unwrap();
    assert_eq!(unterminated.sheet.rule_count(), 0);

    // 4. `@container` 逗号分隔多查询列表任一分支命中即生效。
    let cq_cls = "[@container_(min-width:10px),(min-height:10px)]:z-10";
    let eval_cq = |w: i32, h: i32| -> ZIndexVal {
        let mut tree = ElementTree::new();
        let host = tree
            .add_node(
                None,
                NodeFacts::new("div").with_container(
                    ContainerTypeFact::Size,
                    Vec::new(),
                    Some((FixedPx::from_px_i32(w), FixedPx::from_px_i32(h))),
                ),
            )
            .unwrap();
        let child = tree
            .add_node(Some(host), NodeFacts::new("div").with_class(cq_cls))
            .unwrap();
        let tr = resolve_lowered_classes(&[cq_cls], &Facts::in_tree(Arc::new(tree), child), &env);
        tr.style.layout.z_index
    };
    assert_eq!(eval_cq(50, 5), ZIndexVal::Integer(10));
    assert_eq!(eval_cq(5, 50), ZIndexVal::Integer(10));
    assert_eq!(eval_cq(5, 5), ZIndexVal::Auto);
}

#[test]
fn empty_comma_branches_match_tailwind_flattening_and_css_nesting_rejection() {
    let env = tailwind_theme_env(Environment::full_cascade());

    // 1. 顶层非嵌套任意选择器变体：`[&.a,]` / `[,&.a]` / `[&.a,,&.b]` 的空分支展开为裸类选择器，
    //    既命中携带附加类的元素也命中裸元素，且不误伤未携带该 Tailwind 类的无关元素。
    for cls in ["[&.a,]:z-10", "[,&.a]:z-10", "[&.a,,&.b]:z-10"] {
        let with_a = Facts::standalone(NodeFacts::new("div").with_class(cls).with_class("a"));
        let bare = Facts::standalone(NodeFacts::new("div").with_class(cls));
        let unrelated = Facts::standalone(NodeFacts::new("div").with_class("a"));

        assert_eq!(
            resolve_lowered_classes(&[cls], &with_a, &env)
                .style
                .layout
                .z_index,
            ZIndexVal::Integer(10),
            "`{cls}` should match element with `.a`"
        );
        assert_eq!(
            resolve_lowered_classes(&[cls], &bare, &env)
                .style
                .layout
                .z_index,
            ZIndexVal::Integer(10),
            "`{cls}` should match bare element via empty branch"
        );
        assert_eq!(
            resolve_lowered_classes(&[cls], &unrelated, &env)
                .style
                .layout
                .z_index,
            ZIndexVal::Auto,
            "`{cls}` must not leak to unrelated element"
        );
    }

    let with_b = Facts::standalone(
        NodeFacts::new("div")
            .with_class("[&.a,,&.b]:z-10")
            .with_class("b"),
    );
    assert_eq!(
        resolve_lowered_classes(&["[&.a,,&.b]:z-10"], &with_b, &env)
            .style
            .layout
            .z_index,
        ZIndexVal::Integer(10)
    );

    // 2. CSS Nesting 内（如 `before:[&.a,]:z-10`）：保留外层 `::before { content: var(--tw-content); }`，
    //    但含空逗号分支的嵌套选择器规则整条失效，不得泄漏 `z-index: 10`。
    let nested_cls = "before:[&.a,]:z-10";
    let mut ds = DesignSystem::new();
    let lowered = ds.lower_candidates(&[nested_cls]).unwrap();
    assert_eq!(lowered.sheet.rule_count(), 1);
    let layers = StyleLayers {
        utilities: &[&lowered.sheet],
        ..StyleLayers::EMPTY
    };
    for has_a in [false, true] {
        let mut node = NodeFacts::new("div").with_class(nested_cls);
        if has_a {
            node = node.with_class("a");
        }
        let mut tree = ElementTree::new();
        let host = tree.add_node(None, node).unwrap();
        let before_facts = Facts::in_tree(Arc::new(tree), host)
            .with_pseudo_element(Some(CascadePseudoElement::Before));
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &before_facts,
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(tr.computed_value("content"), "\"\"");
        assert_eq!(tr.style.layout.z_index, ZIndexVal::Auto);
    }
}

#[test]
fn conflict_detector_scales_linearly_on_ten_thousand_same_slot_candidates() {
    // 1. 公开 `DesignSystem::lower_candidates` 端到端 10,000 个同槽位候选（`z-[0]`..`z-[9999]`），
    //    产出精确 9,999 条线性告警，不产生 O(K^2) 配对膨胀。
    let candidates: Vec<String> = (0..10_000).map(|i| format!("z-[{i}]")).collect();
    let refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
    let mut ds = DesignSystem::new();
    let lowered = ds.lower_candidates(&refs).unwrap();
    assert_eq!(lowered.sheet.rule_count(), 10_000);
    assert_eq!(lowered.conflicts.len(), 9_999);
    assert!(
        lowered
            .conflicts
            .iter()
            .all(|w| w.property == "z-index" && w.completely_shadowed)
    );

    // 2. 带共享长变体前缀与自定义属性槽位的 1,000 个竞争候选验证变体缓存与告警字段完整性。
    let variant_cands: Vec<String> = (0..1_000)
        .map(|i| format!("hover:focus:[&>span]:[--shared:{i}px]"))
        .collect();
    let variant_refs: Vec<&str> = variant_cands.iter().map(String::as_str).collect();
    let lowered_var = ds.lower_candidates(&variant_refs).unwrap();
    assert_eq!(lowered_var.conflicts.len(), 999);
    assert!(lowered_var.conflicts.iter().all(|w| {
        w.property == "--shared"
            && w.variants == ["hover", "focus", "[&>span]"]
            && w.completely_shadowed
    }));

    // 3. 长选择器桶键（4 KiB）下 10,000 条规则直接走 `detect_class_conflicts_from_rules` 无桶克隆退化。
    let long_selector = format!("&:is({})", vec![".slot"; 800].join(","));
    let rules: Vec<NormalizedConflictRule> = (0..10_000)
        .map(|i| NormalizedConflictRule {
            class_raw: format!("[--shared:{i}px]"),
            emission_order: i,
            selector_pattern: long_selector.clone(),
            sorted_at_rules: vec![("@media".to_owned(), "(min-width: 1px)".to_owned())],
            decls: vec![("--shared".to_owned(), format!("{i}px"), false)],
            skip_synthetic_tw_content: false,
        })
        .collect();
    let warnings = detect_class_conflicts_from_rules(&rules);
    assert_eq!(warnings.len(), 9_999);
    assert!(
        warnings
            .iter()
            .all(|w| w.property == "--shared" && w.winner == "[--shared:9999px]")
    );
}

#[test]
fn container_style_general_enclosed_and_font_small_caps_lower_and_conflict() {
    let env = tailwind_theme_env(Environment::full_cascade());

    // 1. 合法 `@container` 逗号列表含 `<general-enclosed>` `style(...)` 降级分支，同行 `(width>100px)` 正常命中。
    for cls in [
        "[@container_style(),_(width>100px)]:z-10",
        "[@container_style(not_foo),_(width>100px)]:z-10",
        "[@container_style((--x:1)_or_()),_(width>100px)]:z-10",
    ] {
        let mut tree = ElementTree::new();
        let host = tree
            .add_node(
                None,
                NodeFacts::new("div").with_container(
                    ContainerTypeFact::InlineSize,
                    Vec::new(),
                    Some((FixedPx::from_px_i32(200), FixedPx::from_px_i32(100))),
                ),
            )
            .unwrap();
        let child = tree
            .add_node(Some(host), NodeFacts::new("div").with_class(cls))
            .unwrap();
        let tr = resolve_lowered_classes(&[cls], &Facts::in_tree(Arc::new(tree), child), &env);
        assert_eq!(
            tr.style.layout.z_index,
            ZIndexVal::Integer(10),
            "expected `{cls}` to match via `(width>100px)` branch"
        );
    }

    // 2. 含 `<bad-url>` 的 `@container style(foo(url(a b))), (width>100px)` 整条裁剪为 0 规则。
    let mut ds = DesignSystem::new();
    let bad_url_cq = ds
        .lower_candidates(&["[@container_style(foo(url(a_b))),_(width>100px)]:z-10"])
        .unwrap();
    // 注意：Tailwind 的 `decode_arbitrary_value` 保留 `url(...)` 内下划线，故同时构造带真实空格的 `AstNode`。
    let _ = bad_url_cq;
    ds.register_static_utility(
        "probe-bad-style-url",
        vec![AstNode::at_rule(
            "@container",
            "style(foo(url(a b))), (width > 100px)",
            vec![AstNode::decl("z-index", "10")],
        )],
    );
    let pruned = ds.lower_candidates(&["probe-bad-style-url"]).unwrap();
    assert_eq!(pruned.sheet.rule_count(), 0);

    // 3. `[font:small-caps_16px_serif]` 产出 `font-variant-caps: small-caps` 并与 `[font-variant-caps:normal]` 检出冲突。
    let font_cls = "[font:small-caps_16px_serif]";
    let font_tr = resolve_lowered_classes(
        &[font_cls],
        &Facts::standalone(NodeFacts::new("div").with_class(font_cls)),
        &env,
    );
    assert_eq!(font_tr.computed_value("font-variant-caps"), "small-caps");

    let lowered_conflict = ds
        .lower_candidates(&[font_cls, "[font-variant-caps:normal]"])
        .unwrap();
    assert!(
        lowered_conflict
            .conflicts
            .iter()
            .any(|w| w.property == "font-variant-caps"),
        "expected conflict on `font-variant-caps`, got {:?}",
        lowered_conflict.conflicts
    );
}
