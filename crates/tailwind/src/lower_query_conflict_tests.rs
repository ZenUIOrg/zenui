use std::sync::Arc;

use zenui_style::cascade::{
    CapabilityMatrix, CascadePseudoElement, ContainerTypeFact, ElementTree, Environment, Facts,
    FixedPx, Inherited, NodeFacts, Resolve, StyleLayers, ThemeVars, ZIndexVal,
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

#[test]
fn not_compound_variants_preserve_unforgiving_selector_list_parity() {
    use zenui_style::cascade::CapabilityMatrix;

    let env = tailwind_theme_env(Environment::full_cascade());
    let mut ds = DesignSystem::new();

    // 1. 含组合器的 `not-[...]` 保持 Selectors 4 不可宽恕 `:not(<complex-selector-list>)` 语义：
    //    任意无效分支（`:unknown-pseudo` 或空逗号分支）使整条选择器失效，不得被合成 `:is(...)` 宽恕。
    for invalid_cls in [
        "not-[&_.a,_:unknown-pseudo]:p-4",
        "not-[&>.a,]:p-4",
        "not-not-[&_.a,_:unknown-pseudo]:p-4",
        "not-*:p-4",
        "not-[&::before]:p-4",
    ] {
        let lowered = ds.lower_candidates(&[invalid_cls]).unwrap();
        assert_eq!(
            lowered.sheet.rule_count(),
            0,
            "`{invalid_cls}` must be pruned under unforgiving :not()"
        );
        let tr = resolve_lowered_classes(
            &[invalid_cls],
            &Facts::standalone(NodeFacts::new("div").with_class(invalid_cls)),
            &env,
        );
        assert_eq!(tr.computed_value("padding-top"), "0px", "`{invalid_cls}`");
    }

    // 2. 不含 `&` 的 `not-[.a,:unknown-pseudo]` 本身由 Tailwind 包裹 `&:is(...)`，保持宽恕语义。
    for forgiving_cls in [
        "not-[.a,:unknown-pseudo]:p-4",
        "not-[:hover,:unknown-pseudo]:p-4",
    ] {
        let tr = resolve_lowered_classes(
            &[forgiving_cls],
            &Facts::standalone(NodeFacts::new("div").with_class(forgiving_cls)),
            &env,
        );
        assert_eq!(
            tr.computed_value("padding-top"),
            "16px",
            "`{forgiving_cls}`"
        );
    }

    // 3. 合法复杂组合器 `not-*` 端到端求值命中/未命中与 `not-in-*` / `not-group-*` / `not-has-*` 一致。
    let mut tree = ElementTree::new();
    let ancestor_a = tree
        .add_node(None, NodeFacts::new("div").with_class("a"))
        .unwrap();
    let inside_a = tree
        .add_node(
            Some(ancestor_a),
            NodeFacts::new("div")
                .with_class("not-[.a_&]:p-4")
                .with_class("not-[.a_>_&]:p-4")
                .with_class("not-in-[.a]:p-4")
                .with_class("not-[&_.a]:p-4")
                .with_class("not-[&>.a]:p-4"),
        )
        .unwrap();
    let outside_a = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_class("not-[.a_&]:p-4")
                .with_class("not-[.a_>_&]:p-4")
                .with_class("not-in-[.a]:p-4")
                .with_class("not-[&_.a]:p-4")
                .with_class("not-[&>.a]:p-4"),
        )
        .unwrap();
    let tree_arc = Arc::new(tree);

    for cls in ["not-[.a_&]:p-4", "not-[.a_>_&]:p-4", "not-in-[.a]:p-4"] {
        let tr_in = resolve_lowered_classes(
            &[cls],
            &Facts::in_tree(Arc::clone(&tree_arc), inside_a),
            &env,
        );
        assert_eq!(
            tr_in.computed_value("padding-top"),
            "0px",
            "inside .a `{cls}`"
        );
        let tr_out = resolve_lowered_classes(
            &[cls],
            &Facts::in_tree(Arc::clone(&tree_arc), outside_a),
            &env,
        );
        assert_eq!(
            tr_out.computed_value("padding-top"),
            "16px",
            "outside .a `{cls}`"
        );
    }

    // `not-[&_.a]` 对应 `:not(* .a)`（匹配非 `.a` 元素）；带 `.a` 类的元素被排除。
    let tr_non_a = resolve_lowered_classes(
        &["not-[&_.a]:p-4"],
        &Facts::in_tree(Arc::clone(&tree_arc), inside_a),
        &env,
    );
    assert_eq!(tr_non_a.computed_value("padding-top"), "16px");
    let mut tree_a_child = ElementTree::new();
    let p_div = tree_a_child.add_node(None, NodeFacts::new("div")).unwrap();
    let c_is_a = tree_a_child
        .add_node(
            Some(p_div),
            NodeFacts::new("div")
                .with_class("a")
                .with_class("not-[&_.a]:p-4")
                .with_class("not-[&>.a]:p-4"),
        )
        .unwrap();
    let a_child_arc = Arc::new(tree_a_child);
    for cls in ["not-[&_.a]:p-4", "not-[&>.a]:p-4"] {
        let tr = resolve_lowered_classes(
            &[cls],
            &Facts::in_tree(Arc::clone(&a_child_arc), c_is_a),
            &env,
        );
        assert_eq!(tr.computed_value("padding-top"), "0px", "child .a `{cls}`");
    }

    // 4. `CapabilityMatrix::CURRENT` 仍严格拒绝 `:not(...)` 内的复杂组合器选择器。
    assert!(
        ds.lower_candidates_checked(&["not-[&_.a]:p-4"], CapabilityMatrix::CURRENT)
            .is_err()
    );
}

#[test]
fn escaped_trailing_space_preserved_across_tailwind_lower_and_capability_checks() {
    use zenui_style::cascade::CapabilityMatrix;

    use crate::lower_at_rules::{
        NormalizedAtRules, collect_hoisted_at_root, normalize_or_prune_at_rules,
    };
    use crate::lower_selector::{
        combine_nested_selector, desugar_nested_parent_for_amp, prune_dead_selector_branches,
    };

    // 1. at-rule 规范化保留 `@container`/`@layer`/`@supports` 的转义尾空格。
    let Ok(NormalizedAtRules::Live(at_rules)) = normalize_or_prune_at_rules(vec![
        ("@layer".to_owned(), r"  foo\   ".to_owned()),
        ("@container".to_owned(), r"  foo\   ".to_owned()),
        ("@supports".to_owned(), r"(--\ : 1)".to_owned()),
    ]) else {
        panic!("expected live at-rules");
    };
    assert_eq!(at_rules[0], ("@layer".to_owned(), r"foo\ ".to_owned()));
    assert_eq!(at_rules[1], ("@container".to_owned(), r"foo\ ".to_owned()));
    assert_eq!(
        at_rules[2],
        ("@supports".to_owned(), r"(--\ : 1)".to_owned())
    );

    // 2. 选择器组合、死分支裁剪与嵌套父选择器展开保留转义尾空格。
    assert_eq!(
        combine_nested_selector(".p", r"  #id\   ").unwrap(),
        r".p #id\ "
    );
    assert_eq!(
        prune_dead_selector_branches(r"  #id\   ")
            .unwrap()
            .as_deref(),
        Some(r"#id\ ")
    );
    assert_eq!(
        desugar_nested_parent_for_amp(r"  #id\   , .a::before").unwrap(),
        r"#id\ "
    );

    // 3. `@root @property` 提升收集保留带转义尾空格的自定义属性名。
    let mut hoisted = Vec::new();
    collect_hoisted_at_root(
        &AstNode::AtRoot {
            nodes: vec![AstNode::AtRule {
                name: "@property".to_owned(),
                params: r"  --foo\   ".to_owned(),
                nodes: vec![
                    AstNode::Declaration {
                        property: "syntax".to_owned(),
                        value: Some("\"*\"".to_owned()),
                        important: false,
                    },
                    AstNode::Declaration {
                        property: "inherits".to_owned(),
                        value: Some("false".to_owned()),
                        important: false,
                    },
                ],
            }],
        },
        &mut hoisted,
        0,
    )
    .unwrap();
    assert_eq!(hoisted[0].0, r"--foo\ ");

    // 4. 能力门禁在 `CapabilityMatrix::CURRENT` 下放行转义尾空格选择器与 `@supports (--\ : 1)`。
    let mut ds = DesignSystem::new();
    assert!(
        ds.lower_candidates_checked(&[r"[#id\_]:p-4"], CapabilityMatrix::CURRENT)
            .is_ok()
    );
    assert!(
        ds.lower_candidates_checked(&[r"[@supports_(--\_:1)]:p-4"], CapabilityMatrix::CURRENT)
            .is_ok()
    );

    // 5. Tailwind `[columns:2/100px]` 下沉至 `FULL_CASCADE` 正常展开 `column-count` / `column-height` 并重置 `column-wrap`。
    let env = tailwind_theme_env(Environment::full_cascade());
    let tr = resolve_lowered_classes(
        &["[columns:2/100px]"],
        &Facts::standalone(NodeFacts::new("div").with_class("[columns:2/100px]")),
        &env,
    );
    assert_eq!(tr.computed_value("column-count"), "2");
    assert_eq!(tr.computed_value("column-width"), "auto");
    assert_eq!(tr.computed_value("column-height"), "100px");
    assert_eq!(tr.computed_value("column-wrap"), "auto");
}

#[test]
fn overflowing_literals_and_new_grid_flex_mask_range_shorthands_lower_and_detect_conflicts() {
    let env = tailwind_theme_env(Environment::full_cascade());
    let big_int = "9".repeat(310);
    let z_cls = format!("z-[{big_int}]");

    // 1. 合法大数值字面量任意值候选正常下沉，不中断下沉批次，并保留非规范单位与角度余量。
    let big_candidates = [
        "[--big:1e400]",
        "w-[1e400px]",
        "min-w-[calc(1e400*1px)]",
        "max-w-[min(1e400px,10px)]",
        "h-[calc(1e400in-1e400in+50px)]",
        "opacity-[1e400]",
        z_cls.as_str(),
        "bg-[hsl(1e400deg_50%_50%)]",
        "text-[rgb(1e400_0_0)]",
        "duration-[1e400s]",
    ];
    let mut big_node = NodeFacts::new("div");
    for c in &big_candidates {
        big_node = big_node.with_class(*c);
    }
    let big_tr = resolve_lowered_classes(&big_candidates, &Facts::standalone(big_node), &env);
    assert_eq!(big_tr.computed_value("--big"), "1e400");
    assert_eq!(big_tr.computed_value("width"), "3.35544e+07px");
    assert_eq!(big_tr.computed_value("min-width"), "3.35544e+07px");
    assert_eq!(big_tr.computed_value("max-width"), "10px");
    assert_eq!(big_tr.computed_value("height"), "50px");
    assert_eq!(big_tr.computed_value("opacity"), "1");
    assert_eq!(big_tr.style.layout.z_index, ZIndexVal::Integer(i32::MAX));
    assert_eq!(
        big_tr.computed_value("background-color"),
        "rgb(191, 64, 64)"
    );
    assert_eq!(big_tr.computed_value("color"), "rgb(255, 0, 0)");
    assert_eq!(big_tr.computed_value("transition-duration"), "3.40282e+38s");

    // 侧边圆角工具类直接下沉为真实逐角长手，不依赖非标准侧边圆角属性（`rounded-t-*` 在属性排序上晚于 `rounded-s-*`）。
    let mut rounded_theme = ThemeVars::new();
    rounded_theme.insert("--radius-sm", "0.25rem").unwrap();
    rounded_theme.insert("--radius-lg", "0.5rem").unwrap();
    let rounded_env = Environment {
        theme_vars: Arc::new(rounded_theme),
        ..Environment::full_cascade()
    };
    let rounded_candidates = ["rounded-t-lg", "rounded-s-sm"];
    let rounded_node = NodeFacts::new("div")
        .with_class("rounded-t-lg")
        .with_class("rounded-s-sm");
    let rounded_tr = resolve_lowered_classes(
        &rounded_candidates,
        &Facts::standalone(rounded_node),
        &rounded_env,
    );
    assert_eq!(rounded_tr.computed_value("border-top-left-radius"), "8px");
    assert_eq!(rounded_tr.computed_value("border-top-right-radius"), "8px");
    assert_eq!(
        rounded_tr.computed_value("border-bottom-left-radius"),
        "4px"
    );
    assert_eq!(
        rounded_tr.computed_value("border-bottom-right-radius"),
        "0px"
    );

    // 2. 新注册标准简写经 Tailwind 任意属性下沉并正确展开长手。
    let sh_candidates = [
        "[flex-flow:column_wrap]",
        "[grid-area:1/2/3/4]",
        "[grid:auto-flow_dense/200px]",
        "[animation-range:entry_0%_exit_100%]",
        "[mask:none]",
    ];
    let mut sh_node = NodeFacts::new("div");
    for c in &sh_candidates {
        sh_node = sh_node.with_class(*c);
    }
    let sh_tr = resolve_lowered_classes(&sh_candidates, &Facts::standalone(sh_node), &env);
    assert_eq!(sh_tr.computed_value("flex-direction"), "column");
    assert_eq!(sh_tr.computed_value("flex-wrap"), "wrap");
    assert_eq!(sh_tr.computed_value("grid-row-start"), "1");
    assert_eq!(sh_tr.computed_value("grid-column-start"), "2");
    assert_eq!(sh_tr.computed_value("grid-row-end"), "3");
    assert_eq!(sh_tr.computed_value("grid-column-end"), "4");
    assert_eq!(sh_tr.computed_value("grid-template-columns"), "200px");
    assert_eq!(sh_tr.computed_value("grid-auto-flow"), "dense");
    assert_eq!(sh_tr.computed_value("animation-range-start"), "entry");
    assert_eq!(sh_tr.computed_value("animation-range-end"), "exit");
    assert_eq!(sh_tr.computed_value("mask-image"), "none");

    let gt_tr = resolve_lowered_classes(
        &["[grid-template:100px/200px]"],
        &Facts::standalone(NodeFacts::new("div").with_class("[grid-template:100px/200px]")),
        &env,
    );
    assert_eq!(gt_tr.computed_value("grid-template-rows"), "100px");
    assert_eq!(gt_tr.computed_value("grid-template-columns"), "200px");

    // 3. 冲突检测识别新简写与对应长手工具类的属性槽位冲突。
    let mut ds = DesignSystem::new();
    for pair in [
        ["[grid-template:100px/200px]", "grid-cols-2"],
        ["[grid:auto-flow_dense/100px]", "grid-flow-col"],
        ["[mask:none]", "mask-no-repeat"],
        [
            "[animation-range:entry_0%_exit_100%]",
            "[animation-range-start:cover]",
        ],
        ["[user-select:text]", "[-webkit-user-select:none]"],
    ] {
        let lowered = ds.lower_candidates(&pair).unwrap();
        assert!(
            !lowered.conflicts.is_empty(),
            "expected shorthand/longhand conflict for {pair:?}"
        );
    }

    // 4. Tailwind 供应商前缀成对工具类被规范属性覆写时，不会因枚举顺序被低优先级前缀反覆写。
    let vendor_tr = resolve_lowered_classes(
        &[
            "select-none",
            "[user-select:text]",
            "hyphens-none",
            "[hyphens:auto]",
            "antialiased",
            "[-webkit-font-smoothing:auto]",
            "backdrop-blur-xs",
            "[backdrop-filter:blur(8px)]",
        ],
        &Facts::standalone(
            NodeFacts::new("div")
                .with_class("select-none")
                .with_class("[user-select:text]")
                .with_class("hyphens-none")
                .with_class("[hyphens:auto]")
                .with_class("antialiased")
                .with_class("[-webkit-font-smoothing:auto]")
                .with_class("backdrop-blur-xs")
                .with_class("[backdrop-filter:blur(8px)]"),
        ),
        &env,
    );
    assert_eq!(vendor_tr.computed_value("user-select"), "text");
    assert_eq!(vendor_tr.computed_value("-webkit-user-select"), "text");
    assert_eq!(vendor_tr.computed_value("hyphens"), "auto");
    assert_eq!(vendor_tr.computed_value("-webkit-hyphens"), "");
    assert_eq!(vendor_tr.computed_value("-webkit-font-smoothing"), "auto");
    assert_eq!(vendor_tr.computed_value("-moz-osx-font-smoothing"), "");
    assert_eq!(vendor_tr.computed_value("backdrop-filter"), "blur(8px)");
    assert_eq!(vendor_tr.computed_value("-webkit-backdrop-filter"), "");
}

#[test]
fn rejected_vendor_properties_are_dropped_during_lowering_without_spurious_conflicts() {
    let mut ds = DesignSystem::new();

    // 1. 仅含被拒供应商前缀属性的任意属性工具类在下沉阶段直接丢弃（0 条规则）。
    let only_vendor = ds
        .lower_candidates(&[
            "[-webkit-backdrop-filter:var(--x)]",
            "[-webkit-hyphens:initial]",
            "[-moz-osx-font-smoothing:inherit]",
        ])
        .expect("lower rejected vendor");
    assert_eq!(only_vendor.sheet.rule_count(), 0);
    assert!(only_vendor.conflicts.is_empty());

    // 2. `backdrop-blur-xs` 下沉后不包含 `-webkit-backdrop-filter`，与被拒任意属性组合不产生虚假冲突。
    let pair = ds
        .lower_candidates(&["backdrop-blur-xs", "[-webkit-backdrop-filter:var(--x)]"])
        .expect("lower backdrop pair");
    assert!(pair.conflicts.is_empty(), "got: {:?}", pair.conflicts);
    assert_eq!(pair.sheet.rule_count(), 1);
}

#[test]
fn physical_and_logical_shorthand_conflict_detection_uses_ltr_rtl_intersection() {
    let mut ds = DesignSystem::new();

    // 1. 全边物理简写与行内/块轴逻辑简写或单侧长手在 LTR ∩ RTL 下必然重叠，必须检出冲突。
    let positive_pairs: &[(&[&str], &str)] = &[
        (&["p-4", "px-2"], "padding-inline"),
        (&["p-4", "py-2"], "padding-block"),
        (&["p-4", "ps-2"], "padding-inline-start"),
        (&["m-4", "mx-2"], "margin-inline"),
        (&["inset-0", "inset-x-2"], "inset-inline"),
        (&["inset-0", "start-2"], "inset-inline-start"),
        (&["border", "border-x-2"], "border-inline-width"),
        (
            &["border-red-500", "border-x-blue-500"],
            "border-inline-color",
        ),
        (&["rounded-md", "rounded-s-lg"], "border-start-start-radius"),
        (&["scroll-p-4", "scroll-px-2"], "scroll-padding-inline"),
        (&["scroll-m-4", "scroll-mx-2"], "scroll-margin-inline"),
        (&["overflow-hidden", "[overflow-inline:auto]"], "overflow-x"),
        (
            &["overscroll-contain", "[overscroll-behavior-inline:none]"],
            "overscroll-behavior-x",
        ),
        (&["w-4", "[inline-size:10px]"], "width"),
        (&["px-2", "pl-6"], "padding-left"),
    ];
    for &(cands, want_prop) in positive_pairs {
        let out = ds.lower_candidates(cands).expect("lower positive");
        assert!(
            out.conflicts.iter().any(|w| w.property == want_prop),
            "expected `{want_prop}` conflict for {cands:?}, got: {:?}",
            out.conflicts
        );
    }

    // 2. `p-4` 同时被 `px-2` 与 `py-2` 覆盖全部 4 条物理边时，`p-4` 标记为 `completely_shadowed`。
    let full_shadow = ds
        .lower_candidates(&["p-4", "px-2", "py-2"])
        .expect("lower full shadow");
    assert_eq!(full_shadow.conflicts.len(), 2);
    assert!(
        full_shadow
            .conflicts
            .iter()
            .all(|w| w.overridden == "p-4" && w.completely_shadowed),
        "expected p-4 completely_shadowed, got: {:?}",
        full_shadow.conflicts
    );

    // 3. 仅在 LTR 下重合、RTL 下分槽的方向相关物理/逻辑对不得误报冲突。
    let negative_pairs: &[&[&str]] = &[
        &["ps-2", "pl-4"],
        &["pe-2", "pr-4"],
        &["start-2", "left-4"],
        &["rounded-ss-lg", "rounded-tl-sm"],
    ];
    for &cands in negative_pairs {
        let out = ds.lower_candidates(cands).expect("lower negative");
        assert!(
            out.conflicts.is_empty(),
            "expected zero conflicts for direction-dependent {cands:?}, got: {:?}",
            out.conflicts
        );
    }
}

#[test]
fn amp_splicing_matches_tailwind_4_3_5_replace_selector_and_chrome_158() {
    use zenui_style::cascade::{
        ElementTree, Environment, Facts, Inherited, NodeFacts, PseudoStateFlags, Resolve,
        StyleLayers, ThemeVars,
    };

    let mut ds = DesignSystem::new();
    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };

    // 1. 同一复合选择器中 `&` 后续任一兄弟含通配符 `*` 或类型/黏连续段时包裹 `:is(...)` 并按 CSS 语法失效剪枝，
    //    绝不黏连伪造 hook；复合后缀 `[data-a]div.cls` / `:hoverdiv.cls` 同理按非法选择器剪枝。
    for bad in [
        "[&x]:p-4",
        "[&.foo]:[&bar]:p-4",
        "[&_d]:[&iv]:p-4",
        "[&:focus]:[&-within]:p-4",
        r"[&\31]:p-4",
        "[&a,&b]:p-4",
        "[&*]:p-4",
        "[&|div]:p-4",
        "[&/foo/]:p-4",
        "[&1]:p-4",
        "[&--foo]:p-4",
        "[&-foo]:p-4",
        "[&div]:p-4",
        "[&.foo*]:p-4",
        "[&:hover*]:p-4",
        "[&[a]div]:p-4",
        "[&:is(.a)x]:p-4",
        "[div&]:[&x]:p-4",
        "[div&]:[&*]:p-4",
        "[div&]:[[data-a]&]:p-4",
        "[div&]:[:hover&]:p-4",
        "[:is(&x)]:p-4",
        "[:not(&x)]:p-4",
        "[&:is(&x)]:p-4",
        "group-[&x]:p-4",
        "peer-[&x]:p-4",
        "[&x]:before:p-4",
    ] {
        let lowered = ds.lower_candidates(&[bad]).expect("lower bad amp");
        assert_eq!(
            lowered.sheet.rule_count(),
            0,
            "invalid `&` continuation `{bad}` must prune to 0 live rules"
        );
        assert!(
            lowered.sheet.hooks().is_empty(),
            "invalid `{bad}` must not fabricate hooks: {:?}",
            lowered.sheet.hooks()
        );
    }

    // 验证即使节点刻意携带黏连后的假类名、后代 `<div>` 或 `:focus-within` 也不得命中。
    let bad_all = ds
        .lower_candidates(&[
            "[&x]:p-4",
            "[&.foo]:[&bar]:p-4",
            "[&_d]:[&iv]:p-4",
            "[&:focus]:[&-within]:p-4",
        ])
        .expect("lower bad batch");
    let layers = StyleLayers {
        utilities: &[&bad_all.sheet],
        ..StyleLayers::EMPTY
    };
    let tr_mutated = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(
            NodeFacts::new("div")
                .with_classes([
                    "[&x]:p-4x",
                    "[&.foo]:[&bar]:p-4",
                    "foobar",
                    "[&:focus]:[&-within]:p-4",
                ])
                .with_states(PseudoStateFlags::FOCUS_WITHIN),
        ),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_mutated.computed_value("padding-top"), "0px");

    // 2. 合法的 `&` 后接复合起首/组合符/伪类、以及前导冗余 `*` 剥离与属性 `*=` 均保持存活。
    for ok in [
        "[&.foo]:p-4",
        "[&#id]:p-4",
        "[&:hover]:p-4",
        "[&::before]:p-4",
        "[&[data-x]]:p-4",
        "[&[data-a*=foo]]:p-4",
        "[&[data-a_*=_foo]]:p-4",
        "[&>div]:p-4",
        "[&+div]:p-4",
        "[&~div]:p-4",
        "[&_div]:p-4",
        "[&:is(&)]:p-4",
        "[&&]:p-4",
        "[&]:p-4",
        "[div&]:p-4",
        "[.foo&]:p-4",
        "[*&]:p-4",
        "[**&]:p-4",
        "[*div&]:p-4",
        "[&_*.foo]:p-4",
        "[div&]:[*&]:p-4",
        "[div_&]:[*&]:p-4",
        "[div_&]:[.foo&]:p-4",
        "[&>div]:[.foo&]:p-4",
        "[.foo&]:[div&]:p-4",
        "[div&]:[&:hover]:p-4",
        "[&_div]:[span&]:p-4",
        "has-[&x]:p-4",
    ] {
        let lowered = ds.lower_candidates(&[ok]).expect("lower valid amp");
        assert!(
            lowered.sheet.rule_count() >= 1,
            "valid `{ok}` must remain live"
        );
    }

    // 3. 精确对齐 Tailwind 4.3.5 `replaceSelector` + Chrome 158：
    //    `div.cls` 属于 compound（非裸类型/通配符），在复合末尾 `&` 处直接拼接而非包裹 `:is(...)`；
    //    `*&` / `**&` 的前导冗余 `*` 由 `exit()` 剥离，使 `[*&]:[.foo&]` / `[*&]:[div&]` 正常命中。
    let chained = ds
        .lower_candidates(&[
            "[div&]:[.foo&]:p-4",
            "[div&]:[span&]:p-4",
            "[div&]:[&&]:p-4",
            "[div&]:[#id&]:p-4",
            "[*&]:[.foo&]:p-4",
            "[*&]:[div&]:p-4",
            "[**&]:p-4",
        ])
        .expect("lower chained amp variants");
    let c_layers = StyleLayers {
        utilities: &[&chained.sheet],
        ..StyleLayers::EMPTY
    };

    // `[div&]:[.foo&]:p-4` => `.foodiv.cls`：`<div class="foo ...">` 不命中，`<span/div class="foodiv ...">` 命中。
    let no_div_foo = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["[div&]:[.foo&]:p-4", "foo"])),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(no_div_foo.computed_value("padding-top"), "0px");

    let match_span_foodiv = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(NodeFacts::new("span").with_classes(["[div&]:[.foo&]:p-4", "foodiv"])),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(match_span_foodiv.computed_value("padding-top"), "16px");

    let match_div_foodiv = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["[div&]:[.foo&]:p-4", "foodiv"])),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(match_div_foodiv.computed_value("padding-top"), "16px");

    // `[div&]:[span&]:p-4` => `spandiv.cls`：命中 `<spandiv>`，不命中 `<div>`。
    let match_spandiv = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(NodeFacts::new("spandiv").with_class("[div&]:[span&]:p-4")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(match_spandiv.computed_value("padding-top"), "16px");

    let no_div_span = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("[div&]:[span&]:p-4")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(no_div_span.computed_value("padding-top"), "0px");

    // `[div&]:[&&]:p-4` => `div.clsdiv.cls`：不命中 `<div class="[div&]:[&&]:p-4">`。
    let no_div_double = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("[div&]:[&&]:p-4")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(no_div_double.computed_value("padding-top"), "0px");

    // `[div&]:[#id&]:p-4` => `#iddiv.cls`：命中 `#iddiv`，不命中 `<div id="id">`。
    let match_iddiv = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(
            NodeFacts::new("span")
                .with_id("iddiv")
                .with_class("[div&]:[#id&]:p-4"),
        ),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(match_iddiv.computed_value("padding-top"), "16px");

    let no_id_div = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(
            NodeFacts::new("div")
                .with_id("id")
                .with_class("[div&]:[#id&]:p-4"),
        ),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(no_id_div.computed_value("padding-top"), "0px");

    // `[*&]:[.foo&]:p-4` / `[*&]:[div&]:p-4` / `[**&]:p-4` 因前导 `*` 剥离而正常存活命中。
    let match_star_foo = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(NodeFacts::new("section").with_classes(["[*&]:[.foo&]:p-4", "foo"])),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(match_star_foo.computed_value("padding-top"), "16px");

    let match_star_div = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("[*&]:[div&]:p-4")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(match_star_div.computed_value("padding-top"), "16px");

    let match_double_star = Resolve::resolve_layers_with_trace(
        &c_layers,
        &Facts::standalone(NodeFacts::new("span").with_class("[**&]:p-4")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(match_double_star.computed_value("padding-top"), "16px");

    // 4. `substitute_amp_checked` 裸类型/通配符 vs 复合/复杂/命名空间/属性选择器直接契约验证。
    use super::lower_selector::substitute_amp_checked;
    assert_eq!(
        substitute_amp_checked(".foo&", "div").unwrap(),
        ".foo:is(div)"
    );
    assert_eq!(substitute_amp_checked(".foo&", "*").unwrap(), ".foo:is(*)");
    assert_eq!(
        substitute_amp_checked(".foo&", "div.cls").unwrap(),
        ".foodiv.cls"
    );
    assert_eq!(
        substitute_amp_checked(".foo&", "div .cls").unwrap(),
        ".foo:is(div .cls)"
    );
    assert_eq!(
        substitute_amp_checked("*&", "div .cls").unwrap(),
        "div .cls"
    );
    assert_eq!(
        substitute_amp_checked("*|div&", ".cls").unwrap(),
        "*|div.cls"
    );
    assert_eq!(
        substitute_amp_checked("&[data-a *= foo]", ".cls").unwrap(),
        ".cls[data-a *= foo]"
    );
    assert_eq!(
        substitute_amp_checked("&.foo*", ".cls").unwrap(),
        ":is(.cls).foo*"
    );
    assert_eq!(
        substitute_amp_checked("&[a]div", ".cls").unwrap(),
        ":is(.cls)[a]div"
    );
    assert_eq!(
        substitute_amp_checked("&:is(.a)x", ".cls").unwrap(),
        ":is(.cls):is(.a)x"
    );

    // 5. 后代选择器 `[&_d]:[&iv]:p-4` 在真实树中也不得匹配 `<section><div></section>`。
    let mut tree = ElementTree::new();
    let root = tree
        .add_node(
            None,
            NodeFacts::new("section").with_class("[&_d]:[&iv]:p-4"),
        )
        .unwrap();
    let child = tree.add_node(Some(root), NodeFacts::new("div")).unwrap();
    let tree = Arc::new(tree);
    let child_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), child),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(child_tr.computed_value("padding-top"), "0px");
}

#[test]
fn functional_pseudo_ampersand_unwrapping_brackets_and_comma_lists_match_tailwind_v4() {
    use super::lower_selector::{combine_nested_selector, substitute_amp_checked};

    // 1. `substitute_amp_checked` 与 Tailwind 4.3.5 `w(k, A)` / `ce(e)` 逐案对齐。
    let direct_cases = [
        (":has(&)", ".a > .c", ":has(.a > .c)"),
        (":has(&.x)", ".a > .c", ":has(.a > .c.x)"),
        (":has(& .b, .c)", ".a > .d", ":has(.a > .d .b, .c)"),
        (":has(&.x, .c)", ".a > .d", ":has(.a > .d.x, .c)"),
        (":has(&, .b)", ".a > .d", ":has(:is(.a > .d), .b)"),
        (":has(.b, &)", ".c", ":has(.b, :is(.c))"),
        (":has(*&, .b)", ".a > .d", ":has(.a > .d, .b)"),
        (":has(>&)", ".a > .d", ":has(>:is(.a > .d))"),
        (":has(.b &)", ".a > .d", ":has(.b :is(.a > .d))"),
        (":has(.b&)", ".a > .d", ":has(.b:is(.a > .d))"),
        (":is(&)", ".a > .c", ":is(.a > .c)"),
        (":not(&)", ".a > .c", ":not(.a > .c)"),
        (":where(&)", ".a > .c", ":where(.a > .c)"),
        (
            ":nth-child(2n of &)",
            ".a > .c",
            ":nth-child(2n of .a > .c)",
        ),
        (
            ":nth-child(2n of &, .b)",
            ".a > .c",
            ":nth-child(2n of :is(.a > .c), .b)",
        ),
        ("&[data-x=&]", ".a > .c", ".a > .c[data-x=&]"),
    ];
    for (tpl, rep, expected) in direct_cases {
        assert_eq!(
            substitute_amp_checked(tpl, rep).unwrap(),
            expected,
            "substitute_amp_checked({tpl:?}, {rep:?})"
        );
    }

    // 2. 非选择器函数不替换 `&` 并回退为后代组合符；多分支逗号列表中的裸 `&` 保持 `:is(...)`。
    assert_eq!(
        combine_nested_selector(".a > .c", ":lang(&)").unwrap(),
        ".a > .c :lang(&)"
    );
    assert_eq!(
        combine_nested_selector(".x #a, :is(.x)", "&,.c").unwrap(),
        ":is(.x #a, :is(.x)), :is(.x #a, :is(.x)) .c"
    );
    assert_eq!(
        combine_nested_selector(".x #a, :is(.x)", "&").unwrap(),
        ".x #a, :is(.x)"
    );

    // 3. 端到端 DOM 语义验证（对齐 Chrome 158 + Tailwind 4.3.5）：
    //    `<section><div class="a"><span class="C x"></span></div></section>`
    //    - `[.a>&]:[:has(&)]:z-10` → `:has(.a > .C)` 不匹配 `<div class="a">` 本身，但匹配外层 `<section>`；
    //    - `[.a>&]:[:has(&.x)]:z-20` → `:has(.a > .C.x)` 不匹配 `<div class="a">`，匹配 `<section>`；
    //    - `in-[.a]:[:has(&)]:z-30` → `:has(:where(:is(.a)) .C)` 不匹配 `<div class="a">`，匹配 `<section>`；
    //    - `[.a>&]:[:has(&,.b)]:z-40` → `:has(:is(.a > .C), .b)` 匹配 `<div class="a">` 与 `<section>`。
    let mut ds = DesignSystem::new();
    let candidates = [
        "[.a>&]:[:has(&)]:z-10",
        "[.a>&]:[:has(&.x)]:z-20",
        "in-[.a]:[:has(&)]:z-30",
        "[.a>&]:[:has(&,.b)]:z-40",
    ];
    let lowered = ds.lower_candidates(&candidates).unwrap();
    let env = Environment::full_cascade();
    let layers = StyleLayers {
        utilities: &[&lowered.sheet],
        ..StyleLayers::EMPTY
    };

    for (cand, expected_on_host, expected_on_section) in [
        ("[.a>&]:[:has(&)]:z-10", "auto", "10"),
        ("[.a>&]:[:has(&.x)]:z-20", "auto", "20"),
        ("in-[.a]:[:has(&)]:z-30", "auto", "30"),
        ("[.a>&]:[:has(&,.b)]:z-40", "40", "40"),
    ] {
        let mut tree = ElementTree::new();
        let section = tree.add_node(None, NodeFacts::new("section")).unwrap();
        let host = tree
            .add_node(Some(section), NodeFacts::new("div").with_class("a"))
            .unwrap();
        let _leaf = tree
            .add_node(Some(host), NodeFacts::new("span").with_classes([cand, "x"]))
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
        assert_eq!(
            host_tr.computed_value("z-index"),
            expected_on_host,
            "host `<div class=\"a\">` mismatch for `{cand}`"
        );

        let section_tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(Arc::clone(&tree), section),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(
            section_tr.computed_value("z-index"),
            expected_on_section,
            "outer `<section>` mismatch for `{cand}`"
        );
    }
}

#[test]
fn full_cascade_fast_path_hard_limit_propagation_and_anon_layer_budget_parity() {
    let assert_all_five_reject = |ds: &mut DesignSystem, cand: &str| {
        let compiled = ds
            .compile_candidate(cand)
            .unwrap_or_else(|| panic!("expected `{cand}` to compile"));
        assert!(
            compiled
                .check_capability(CapabilityMatrix::FULL_CASCADE)
                .is_err(),
            "check_capability(FULL_CASCADE) must reject `{cand}`"
        );
        assert!(
            ds.compile_checked(cand, CapabilityMatrix::FULL_CASCADE)
                .is_err(),
            "compile_checked(FULL_CASCADE) must reject `{cand}`"
        );
        assert!(
            ds.compile_candidates_checked(&[cand], CapabilityMatrix::FULL_CASCADE)
                .is_err(),
            "compile_candidates_checked(FULL_CASCADE) must reject `{cand}`"
        );
        assert!(
            ds.lower_candidates_checked(&[cand], CapabilityMatrix::FULL_CASCADE)
                .is_err(),
            "lower_candidates_checked(FULL_CASCADE) must reject `{cand}`"
        );
        assert!(
            ds.lower_candidates(&[cand]).is_err(),
            "lower_candidates must reject `{cand}`"
        );
    };

    let mut ds = DesignSystem::new();

    // 1. Batch-independent anonymous `@layer` budget parity across 15 preceding anonymous rules.
    for i in 0..15 {
        ds.register_static_utility(
            format!("aa-anon-{i}"),
            vec![AstNode::at_rule(
                "@layer",
                "",
                vec![AstNode::decl("color", "red")],
            )],
        );
    }
    ds.register_static_utility(
        "zz-layer-ok",
        vec![AstNode::at_rule(
            "@layer",
            "a".repeat(1_012),
            vec![AstNode::at_rule(
                "@layer",
                "",
                vec![AstNode::decl("color", "red")],
            )],
        )],
    );
    ds.register_static_utility(
        "zz-layer-over",
        vec![AstNode::at_rule(
            "@layer",
            "a".repeat(1_013),
            vec![AstNode::at_rule(
                "@layer",
                "",
                vec![AstNode::decl("color", "red")],
            )],
        )],
    );
    let mut ok_batch: Vec<String> = (0..15).map(|i| format!("aa-anon-{i}")).collect();
    ok_batch.push("zz-layer-ok".to_owned());
    let ok_refs: Vec<&str> = ok_batch.iter().map(String::as_str).collect();
    assert!(
        ds.compile_candidates_checked(&ok_refs, CapabilityMatrix::FULL_CASCADE)
            .is_ok()
    );
    assert!(
        ds.lower_candidates_checked(&ok_refs, CapabilityMatrix::FULL_CASCADE)
            .is_ok()
    );
    assert!(ds.lower_candidates(&ok_refs).is_ok());
    assert_all_five_reject(&mut ds, "zz-layer-over");

    // 2. Flat fast-path escape expansion & short calc/min/hypot/depth resource-budget parity.
    let calc_ops_65 = format!("opacity-[calc(0{})]", "_+_0".repeat(65));
    let min_args_65 = format!("opacity-[min({}1)]", "1,".repeat(64));
    let hypot_args_65 = format!("opacity-[hypot({}1)]", "1,".repeat(64));
    let esc_prop_over = format!("[--{}:1]", "\\0".repeat(350));
    ds.register_static_utility(
        "u-deep-val",
        vec![AstNode::decl(
            "--x",
            format!("{}1px{}", "(".repeat(65), ")".repeat(65)),
        )],
    );
    for cand in [
        calc_ops_65.as_str(),
        min_args_65.as_str(),
        hypot_args_65.as_str(),
        esc_prop_over.as_str(),
        "u-deep-val",
    ] {
        assert_all_five_reject(&mut ds, cand);
    }

    // 3. Hard resource-limit propagation across `@supports`, `@media`, `@container`, and selectors.
    ds.register_static_utility(
        "u-sup-ops",
        vec![AstNode::at_rule(
            "@supports",
            vec!["(display: flex)"; 66].join(" and "),
            vec![AstNode::decl("display", "flex")],
        )],
    );
    ds.register_static_utility(
        "u-media-list",
        vec![AstNode::at_rule(
            "@media",
            vec!["screen"; 65].join(", "),
            vec![AstNode::decl("display", "flex")],
        )],
    );
    ds.register_static_utility(
        "u-cq-depth",
        vec![AstNode::at_rule(
            "@container",
            format!("{}(width >= 1px){}", "(".repeat(33), ")".repeat(33)),
            vec![AstNode::decl("display", "flex")],
        )],
    );
    let mut deep_sel_ast = vec![AstNode::decl("display", "flex")];
    for _ in 0..33 {
        deep_sel_ast = vec![AstNode::rule(":is(&)", deep_sel_ast)];
    }
    ds.register_static_utility("u-sel-depth", deep_sel_ast);
    let comb_65 = format!("[&{}]:flex", ">a".repeat(65));
    let nested_before_comb = format!("before:[&{}]:flex", ">a".repeat(65));
    for cand in [
        "u-sup-ops",
        "u-media-list",
        "u-cq-depth",
        "u-sel-depth",
        comb_65.as_str(),
        nested_before_comb.as_str(),
    ] {
        assert_all_five_reject(&mut ds, cand);
    }

    // Positive control: syntax-invalid at-rules and dead selectors are still pruned in `FULL_CASCADE`.
    for pruned in ["before:hover:flex", "[&::before:hover]:flex"] {
        assert!(
            ds.compile_checked(pruned, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some()
        );
        assert!(ds.lower_candidates(&[pruned]).is_ok());
    }
}

#[test]
fn compile_candidates_checked_matches_lowering_batch_rule_limit_for_both_profiles() {
    let mut ds = DesignSystem::new();

    // 1. Exact `65_536` passes; `65_537` fails in both `compile_candidates_checked` and `lower_candidates*`.
    let z_all: Vec<String> = (0..65_537).map(|i| format!("z-[{i}]")).collect();
    let z_ok: Vec<&str> = z_all[..65_536].iter().map(String::as_str).collect();
    let z_over: Vec<&str> = z_all.iter().map(String::as_str).collect();
    for matrix in [CapabilityMatrix::CURRENT, CapabilityMatrix::FULL_CASCADE] {
        assert_eq!(
            ds.compile_candidates_checked(&z_ok, matrix).unwrap().len(),
            65_536
        );
        assert!(ds.compile_candidates_checked(&z_over, matrix).is_err());
        assert!(ds.lower_candidates_checked(&z_over, matrix).is_err());
    }
    assert!(ds.lower_candidates(&z_over).is_err());

    // 2. Multi-rule expansion: `marker:z-[i]` (4 rules each) and `not-hover:z-[i]` (2 rules each).
    let marker_over: Vec<String> = (0..16_385).map(|i| format!("marker:z-[{i}]")).collect();
    let marker_ok_refs: Vec<&str> = marker_over[..16_384].iter().map(String::as_str).collect();
    let marker_over_refs: Vec<&str> = marker_over.iter().map(String::as_str).collect();
    assert!(
        ds.compile_candidates_checked(&marker_ok_refs, CapabilityMatrix::FULL_CASCADE)
            .is_ok()
    );
    assert!(
        ds.compile_candidates_checked(&marker_over_refs, CapabilityMatrix::FULL_CASCADE)
            .is_err()
    );
    assert!(
        ds.lower_candidates_checked(&marker_over_refs, CapabilityMatrix::FULL_CASCADE)
            .is_err()
    );

    let not_hover_over: Vec<String> = (0..32_769).map(|i| format!("not-hover:z-[{i}]")).collect();
    let not_hover_refs: Vec<&str> = not_hover_over.iter().map(String::as_str).collect();
    assert!(
        ds.compile_candidates_checked(&not_hover_refs, CapabilityMatrix::CURRENT)
            .is_err()
    );
    assert!(
        ds.lower_candidates_checked(&not_hover_refs, CapabilityMatrix::CURRENT)
            .is_err()
    );

    // 3. Non-emitting batches (`duplicates`, dead `@supports`, unknown props, order-independent tail) pass!
    let dups = vec!["z-[0]"; 65_537];
    assert_eq!(
        ds.compile_candidates_checked(&dups, CapabilityMatrix::CURRENT)
            .unwrap()
            .len(),
        1
    );
    let dead_sup: Vec<String> = (0..65_537)
        .map(|i| format!("supports-[backdrop-filter:blur(4px)]:z-[{i}]"))
        .collect();
    let dead_refs: Vec<&str> = dead_sup.iter().map(String::as_str).collect();
    assert!(
        ds.compile_candidates_checked(&dead_refs, CapabilityMatrix::CURRENT)
            .unwrap()
            .is_empty()
    );
    let mut order_indep: Vec<&str> = z_ok.clone();
    order_indep.push("[unknown-tail:1px]");
    assert!(
        ds.compile_candidates_checked(&order_indep, CapabilityMatrix::FULL_CASCADE)
            .is_ok()
    );
    let lowered_order_indep = ds
        .lower_candidates_checked(&order_indep, CapabilityMatrix::FULL_CASCADE)
        .expect("65536 valid + 1 unknown tail must succeed independent of sort order");
    assert_eq!(lowered_order_indep.sheet.rule_count(), 65_536);
}
