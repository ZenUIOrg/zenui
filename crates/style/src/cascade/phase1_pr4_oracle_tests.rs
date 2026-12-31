//! S01 PR 4 自重入依赖分析、嵌套分支过滤、合成 spacer 子树差分与容量错误分类回归测试。

use std::collections::BTreeSet;
use std::sync::Arc;

use zenui_css_parse::selector::{SelectorProfile, parse_selector_list};

use super::relation::{lookup_existing_compound, try_canonicalize_local_compound};
use super::{
    CapabilityMatrix, CompiledSheet, ElementTree, Environment, Facts, Inherited,
    LoweredSheetBuilder, LoweredSheetChecker, MAX_INTERNED_RELATION_COMPOUNDS, NodeFacts,
    PseudoStateFlags, RelationDeps, Resolve, SheetBuilder, SheetParseError, StyleLayers,
};

#[test]
fn self_reentry_and_full_cascade_self_states_soundness_and_tightness() {
    // 1. CURRENT: 非主体 `:has()` 自重入必须记录主体 `:hover`，负对照不得误污染，纯单向关系保持空集。
    let reentry = CompiledSheet::parse_css(
        ".prev:has(+ .target:hover) + .target { opacity: 0.5; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("reentry");
    let target = NodeFacts::new("view").with_class("target");
    assert!(
        reentry
            .effective_deps_for_node(&target)
            .self_states
            .contains(PseudoStateFlags::HOVER),
        "non-subject :has(+ .target:hover) must record HOVER in .target self_states"
    );

    let neg = CompiledSheet::parse_css(
        ".prev:has(+ .other:hover) + .target { opacity: 0.5; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("neg reentry");
    assert!(
        !neg.effective_deps_for_node(&target)
            .self_states
            .contains(PseudoStateFlags::HOVER),
        "non-matching inner compound .other:hover must NOT pollute .target self_states"
    );
    let target_other = NodeFacts::new("view")
        .with_class("target")
        .with_class("other");
    assert!(
        neg.effective_deps_for_node(&target_other)
            .self_states
            .contains(PseudoStateFlags::HOVER),
        ".target.other statically matches .other:hover and must record HOVER"
    );

    for (css, cls) in [
        (".group:hover .row { opacity: 0.5; }", "row"),
        (".peer:hover ~ .row { opacity: 0.5; }", "row"),
        (".card:has(> .badge:hover) { opacity: 0.5; }", "card"),
    ] {
        let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect(css);
        let deps = sheet.effective_deps_for_node(&NodeFacts::new("view").with_class(cls));
        assert_eq!(
            deps.self_states,
            PseudoStateFlags::EMPTY,
            "pure non-reentrant rule `{css}` must keep self_states empty"
        );
    }

    // 2. FULL_CASCADE: `:nth-*-child(... of S)`、`:host-context()`、`:has()` 反向回环、
    //    `:read-only`/`:read-write`、`:scope` 与 `@starting-style`。
    let nth_self = CompiledSheet::parse_css(
        ".item:nth-child(1 of .item:hover) { opacity: 0.5; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("nth-child of");
    assert!(
        nth_self
            .effective_deps_for_node(&NodeFacts::new("view").with_class("item"))
            .self_states
            .contains(PseudoStateFlags::HOVER)
    );

    let nth_last = CompiledSheet::parse_css(
        ".item:nth-last-child(1 of .item:focus) { opacity: 0.5; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("nth-last-child of");
    assert!(
        nth_last
            .effective_deps_for_node(&NodeFacts::new("view").with_class("item"))
            .self_states
            .contains(PseudoStateFlags::FOCUS)
    );

    let nth_sib = CompiledSheet::parse_css(
        ".a:nth-child(1 of .b:hover) ~ .b { opacity: 0.5; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("non-subject nth-child of");
    assert!(
        nth_sib
            .effective_deps_for_node(&NodeFacts::new("view").with_class("b"))
            .self_states
            .contains(PseudoStateFlags::HOVER)
    );
    assert_eq!(
        nth_sib
            .effective_deps_for_node(&NodeFacts::new("view").with_class("c"))
            .self_states,
        PseudoStateFlags::EMPTY
    );

    let host_ctx = CompiledSheet::parse_css(
        ".box:host-context(.dark:hover) { opacity: 0.5; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("host-context");
    let box_dark = NodeFacts::new("view").with_class("box").with_class("dark");
    let box_only = NodeFacts::new("view").with_class("box");
    assert_eq!(
        host_ctx.effective_deps_for_node(&box_dark).self_states,
        PseudoStateFlags::HOST.union(PseudoStateFlags::HOVER)
    );
    assert_eq!(
        host_ctx.effective_deps_for_node(&box_only).self_states,
        PseudoStateFlags::HOST
    );

    let has_back = CompiledSheet::parse_css(
        ".a:has(> .b:is(.a:hover > *)) { opacity: 0.5; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("has backward reentry");
    assert!(
        has_back
            .effective_deps_for_node(&NodeFacts::new("view").with_class("a"))
            .self_states
            .contains(PseudoStateFlags::HOVER)
    );

    let ro_rw = CompiledSheet::parse_css(
        "input:read-only { opacity: 0.5; } input:read-write { opacity: 0.8; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("ro/rw");
    let expected_rw = PseudoStateFlags::READ_ONLY
        .union(PseudoStateFlags::READ_WRITE)
        .union(PseudoStateFlags::DISABLED);
    assert_eq!(
        ro_rw
            .effective_deps_for_node(&NodeFacts::new("input"))
            .self_states,
        expected_rw
    );

    let scope_sheet =
        CompiledSheet::parse_css(":scope { opacity: 0.5; }", CapabilityMatrix::FULL_CASCADE)
            .expect("scope");
    assert_eq!(
        scope_sheet
            .effective_deps_for_node(&NodeFacts::new("view"))
            .self_states,
        PseudoStateFlags::SCOPE.union(PseudoStateFlags::ROOT)
    );

    let starting = CompiledSheet::parse_css(
        "@starting-style { .box { opacity: 0; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("starting-style");
    assert_eq!(
        starting.effective_deps_for_node(&box_only).self_states,
        PseudoStateFlags::STARTING_STYLE
    );
    assert_eq!(
        starting
            .effective_deps_for_node(&NodeFacts::new("view").with_class("other"))
            .self_states,
        PseudoStateFlags::EMPTY
    );

    let has_ancestor_states = CompiledSheet::parse_css(
        ".a:has(.b:scope) { opacity: 0.5; } fieldset:has(input:read-only) { opacity: 0.7; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("has ancestor states");
    assert!(
        has_ancestor_states
            .effective_deps_for_node(&NodeFacts::new("view").with_class("a"))
            .self_states
            .contains(PseudoStateFlags::SCOPE)
    );
    assert!(
        has_ancestor_states
            .effective_deps_for_node(&NodeFacts::new("fieldset"))
            .self_states
            .contains(PseudoStateFlags::DISABLED)
    );
}

#[test]
fn nested_is_where_not_branch_filtering_prunes_unrelated_sibling_deps() {
    let decls = [(String::from("opacity"), String::from("0.5"), false)];
    let mut lowered = LoweredSheetBuilder::new(CapabilityMatrix::CURRENT);
    lowered
        .push_lowered_rule(
            0,
            ":is(.inner-a:hover + .inner-b, .row-shell)",
            &[],
            &decls,
            None,
        )
        .expect("nested is");
    lowered
        .push_lowered_rule(
            1,
            ":where(.a ~ .b, :is(.c + .d, .row-shell))",
            &[],
            &decls,
            None,
        )
        .expect("nested where/is");
    let sheet = lowered.finish().expect("finish lowered");

    let shell_deps = sheet.effective_deps_for_node(&NodeFacts::new("view").with_class("row-shell"));
    assert!(!shell_deps.has_sibling_relation_selectors);
    assert!(shell_deps.prev_sibling_bits().is_empty());
    assert!(shell_deps.preceding_bits().is_empty());

    for cls in ["inner-b", "b", "d"] {
        let deps = sheet.effective_deps_for_node(&NodeFacts::new("view").with_class(cls));
        assert!(
            deps.has_sibling_relation_selectors,
            "matching sibling branch `.{cls}` must retain sibling flag"
        );
        assert!(
            !deps.prev_sibling_bits().is_empty() || !deps.preceding_bits().is_empty(),
            "matching sibling branch `.{cls}` must retain sibling relation bits"
        );
    }

    let not_sheet = CompiledSheet::parse_css(
        ".row-shell:not(.inner-a:hover + .inner-b) { opacity: 0.5; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("not sibling");
    let shell_not =
        not_sheet.effective_deps_for_node(&NodeFacts::new("view").with_class("row-shell"));
    assert!(!shell_not.has_sibling_relation_selectors);
    assert!(shell_not.prev_sibling_bits().is_empty());
    let both_not = not_sheet.effective_deps_for_node(
        &NodeFacts::new("view")
            .with_class("row-shell")
            .with_class("inner-b"),
    );
    assert!(both_not.has_sibling_relation_selectors);
    assert!(!both_not.prev_sibling_bits().is_empty());

    // 嵌套于非主体或回环伪类内的兄弟组合符与 `:has(+/~)` 也应一致上报 `has_sibling_relation_selectors`。
    for (css, cls) in [
        (":is(.a + .b) .c { opacity: 0.5; }", "c"),
        (".group:has(+ .other) .row { opacity: 0.5; }", "row"),
        (
            ".row:nth-child(1 of .a:has(+ .row)) { opacity: 0.5; }",
            "row",
        ),
        (
            ".row:nth-child(1 of :is(.a ~ .row)) { opacity: 0.5; }",
            "row",
        ),
        (".card:has(.a + .b) { opacity: 0.5; }", "card"),
    ] {
        let s = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect(css);
        assert!(
            s.relation_deps().has_sibling_relation_selectors,
            "sheet relation_deps must mark sibling relation for `{css}`"
        );
        assert!(
            s.effective_deps_for_node(&NodeFacts::new("view").with_class(cls))
                .has_sibling_relation_selectors,
            "effective deps on `.{cls}` must mark sibling relation for `{css}`"
        );
    }
}

#[test]
fn synthetic_spacer_subtree_matches_oracle_across_all_eight_axes_and_updates() {
    let sheet = CompiledSheet::parse_css(
        r#"
        .sp:hover > .c1 { z-index: 1; }
        .r:hover .c1 { z-index: 2; }
        .c1:hover + .c2 { z-index: 3; }
        .c1:hover ~ .c2 { z-index: 4; }
        .c1:has(+ .c2:hover) { z-index: 5; }
        .c1:has(~ .c2:hover) { z-index: 6; }
        .sp:has(> .c1:hover) { z-index: 7; }
        .sp:has(.c2:hover) { z-index: 8; }
        .r:has(> .sp:hover) { z-index: 9; }
        .r:has(.c1:hover) { z-index: 10; }
        .sa:hover + .sb { z-index: 11; }
        .sa:hover ~ .sb { z-index: 12; }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("spacer 8-axis sheet");

    let mut fast = ElementTree::new();
    let root = fast
        .add_node(None, NodeFacts::new("view").with_class("r"))
        .unwrap();
    let sib_a = fast
        .add_node(Some(root), NodeFacts::new("view").with_class("sa"))
        .unwrap();
    let spacer = fast
        .add_node(Some(root), NodeFacts::new("view").with_class("sp"))
        .unwrap();
    let child1 = fast
        .add_node(Some(spacer), NodeFacts::new("view").with_class("c1"))
        .unwrap();
    let child2 = fast
        .add_node(Some(spacer), NodeFacts::new("view").with_class("c2"))
        .unwrap();
    let sib_b = fast
        .add_node(Some(root), NodeFacts::new("view").with_class("sb"))
        .unwrap();
    fast.set_synthetic_spacer(spacer);

    let env = Environment::full_cascade();
    let all_nodes = [root, sib_a, spacer, child1, child2, sib_b];
    let deps: Vec<RelationDeps> = all_nodes
        .iter()
        .map(|&id| sheet.effective_deps_for_node(fast.node(id).unwrap()))
        .collect();
    fast.init_relation_facts(deps, &env);
    let mut fast_arc = Arc::new(fast);

    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::default()
    };
    let inherited = Inherited::root(&env);
    let assert_oracle_parity = |arc: &Arc<ElementTree>, tag: &str| {
        // `ElementTree::clone` 清空 `relation_facts`，产出纯结构匹配器参考基准。
        let oracle_arc = Arc::new((**arc).clone());
        for &id in &all_nodes {
            let f = Resolve::resolve_layers(
                &layers,
                &Facts::in_tree(Arc::clone(arc), id),
                &inherited,
                None,
                &env,
            )
            .unwrap();
            let o = Resolve::resolve_layers(
                &layers,
                &Facts::in_tree(Arc::clone(&oracle_arc), id),
                &inherited,
                None,
                &env,
            )
            .unwrap();
            assert_eq!(
                f.layout.z_index, o.layout.z_index,
                "{tag}: mismatch on {id:?}"
            );
        }
    };

    assert_oracle_parity(&fast_arc, "initial");
    for (label, target) in [
        ("hover spacer", spacer),
        ("hover child1", child1),
        ("hover child2", child2),
        ("hover root", root),
        ("hover sib_a", sib_a),
    ] {
        let mut dirty = BTreeSet::new();
        Arc::get_mut(&mut fast_arc)
            .expect("unique arc")
            .set_interaction_states(target, PseudoStateFlags::HOVER, &env, &mut dirty);
        assert_oracle_parity(&fast_arc, label);
    }

    let root_out = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&fast_arc), root),
        &inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        root_out.layout.z_index,
        super::ZIndexVal::Auto,
        "root:has(.c1:hover) and root:has(> .sp:hover) must stay blocked by synthetic spacer"
    );
    let sp_out = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&fast_arc), spacer),
        &inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        sp_out.layout.z_index,
        super::ZIndexVal::Integer(8),
        "spacer itself still sees its own non-spacer children via :has()"
    );
}

#[test]
fn preceding_and_following_min_max_boundary_transitions_dirty_subscriber() {
    let env = Environment::full_cascade();
    let prec_sheet = CompiledSheet::parse_css(
        ".hit:hover ~ .hit { opacity: 0.5; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("prec");
    let prec_layers = StyleLayers {
        utilities: &[&prec_sheet],
        ..StyleLayers::default()
    };
    let mut tree = ElementTree::new();
    let root = tree.add_node(None, NodeFacts::new("view")).unwrap();
    let a = tree
        .add_node(
            Some(root),
            NodeFacts::new("view")
                .with_class("hit")
                .with_states(PseudoStateFlags::HOVER),
        )
        .unwrap();
    let b = tree
        .add_node(
            Some(root),
            NodeFacts::new("view")
                .with_class("hit")
                .with_states(PseudoStateFlags::HOVER),
        )
        .unwrap();
    let deps: Vec<_> = [root, a, b]
        .iter()
        .map(|&id| prec_sheet.effective_deps_for_node(tree.node(id).unwrap()))
        .collect();
    tree.init_relation_facts(deps, &env);
    let mut tree_arc = Arc::new(tree);

    let mut dirty = BTreeSet::new();
    Arc::get_mut(&mut tree_arc)
        .expect("unique")
        .set_interaction_states(a, PseudoStateFlags::EMPTY, &env, &mut dirty);
    assert!(dirty.contains(&b), "old_min 0->1 must dirty b at ordinal 1");
    let inherited = Inherited::root(&env);
    let out_b = Resolve::resolve_layers(
        &prec_layers,
        &Facts::in_tree(Arc::clone(&tree_arc), b),
        &inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(out_b.paint.opacity, super::FixedFactor::ONE);

    dirty.clear();
    Arc::get_mut(&mut tree_arc)
        .expect("unique")
        .set_interaction_states(a, PseudoStateFlags::HOVER, &env, &mut dirty);
    assert!(dirty.contains(&b), "old_min 1->0 must dirty b at ordinal 1");
    let out_b2 = Resolve::resolve_layers(
        &prec_layers,
        &Facts::in_tree(Arc::clone(&tree_arc), b),
        &inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(out_b2.paint.opacity, super::FixedFactor::from_f64(0.5));

    // Following: old_max = Some(2) -> Some(1) -> Some(2)
    let foll_sheet = CompiledSheet::parse_css(
        ".hit:has(~ .hit:hover) { opacity: 0.5; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("foll");
    let mut ftree = ElementTree::new();
    let froot = ftree.add_node(None, NodeFacts::new("view")).unwrap();
    let fa = ftree
        .add_node(Some(froot), NodeFacts::new("view").with_class("hit"))
        .unwrap();
    let fb = ftree
        .add_node(
            Some(froot),
            NodeFacts::new("view")
                .with_class("hit")
                .with_states(PseudoStateFlags::HOVER),
        )
        .unwrap();
    let fc = ftree
        .add_node(
            Some(froot),
            NodeFacts::new("view")
                .with_class("hit")
                .with_states(PseudoStateFlags::HOVER),
        )
        .unwrap();
    let fdeps: Vec<_> = [froot, fa, fb, fc]
        .iter()
        .map(|&id| foll_sheet.effective_deps_for_node(ftree.node(id).unwrap()))
        .collect();
    ftree.init_relation_facts(fdeps, &env);

    dirty.clear();
    ftree.set_interaction_states(fc, PseudoStateFlags::EMPTY, &env, &mut dirty);
    assert!(
        dirty.contains(&fb),
        "old_max 2->1 must dirty fb at ordinal 1"
    );
    assert!(!dirty.contains(&fa), "fa still sees fb at ordinal 1");
    dirty.clear();
    ftree.set_interaction_states(fc, PseudoStateFlags::HOVER, &env, &mut dirty);
    assert!(
        dirty.contains(&fb),
        "old_max 1->2 must dirty fb at ordinal 1"
    );
}

#[test]
fn relation_capacity_error_classification_and_multi_call_sheet_builder_parity() {
    let mut css = String::new();
    for i in 0..=MAX_INTERNED_RELATION_COMPOUNDS {
        css.push_str(&format!(".rc-err-{i}:hover .t {{ opacity: 0.5; }}\n"));
    }
    assert_eq!(
        CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT).unwrap_err(),
        SheetParseError::RelationCapacity {
            limit: MAX_INTERNED_RELATION_COMPOUNDS,
        },
        "CURRENT parse_css must classify 4097 relation compounds as RelationCapacity"
    );
    assert_eq!(
        CompiledSheet::parse_css(&css, CapabilityMatrix::FULL_CASCADE).unwrap_err(),
        SheetParseError::RelationCapacity {
            limit: MAX_INTERNED_RELATION_COMPOUNDS,
        }
    );

    // 单条 4,097 分支下沉规则在 CURRENT 与 FULL_CASCADE 下同样必须返回 RelationCapacity。
    let single_rule_sel = (0..=MAX_INTERNED_RELATION_COMPOUNDS)
        .map(|i| format!(".sr-{i}:hover .t"))
        .collect::<Vec<_>>()
        .join(", ");
    let decls = [(String::from("opacity"), String::from("0.5"), false)];
    for matrix in [CapabilityMatrix::CURRENT, CapabilityMatrix::FULL_CASCADE] {
        assert_eq!(
            LoweredSheetBuilder::new(matrix)
                .push_lowered_rule(0, &single_rule_sel, &[], &decls, None)
                .unwrap_err(),
            SheetParseError::RelationCapacity {
                limit: MAX_INTERNED_RELATION_COMPOUNDS,
            }
        );
        assert_eq!(
            LoweredSheetChecker::new(matrix)
                .check_lowered_rule(&single_rule_sel, &[], &decls)
                .unwrap_err(),
            SheetParseError::RelationCapacity {
                limit: MAX_INTERNED_RELATION_COMPOUNDS,
            }
        );
    }

    // 多次调用 SheetBuilder::push_lowered_rule / push_css_rule 跨调用累计 4,096 上限且失败原子回滚：
    // 先提交 1 个复合选择器，再单批传入 4,096 个互异新复合选择器（累计 1 + 4,096 = 4,097 > 4,096），
    // 在 Phase 1 立即触发 RelationCapacity 并回滚，绝不向全局池写入这 4,096 个溢出条目（并行测试零污染）。
    let mut sb_lowered = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    let mut sb_css = SheetBuilder::new(CapabilityMatrix::CURRENT);
    sb_lowered
        .push_lowered_rule(0, ".mc-seed:hover .t", &[], &decls, None)
        .expect("seed lowered compound");
    sb_css
        .push_css_rule(0, ".mc-seed:hover .t { opacity: 0.5; }", None)
        .expect("seed css compound");

    let batch_4096_sel = (0..MAX_INTERNED_RELATION_COMPOUNDS)
        .map(|i| format!(".mc-b-{i}:hover .t"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut batch_4096_css = String::new();
    for i in 0..MAX_INTERNED_RELATION_COMPOUNDS {
        batch_4096_css.push_str(&format!(".mc-c-{i}:hover .t {{ opacity: 0.5; }}\n"));
    }
    assert_eq!(
        sb_lowered
            .push_lowered_rule(1, &batch_4096_sel, &[], &decls, None)
            .unwrap_err(),
        SheetParseError::RelationCapacity {
            limit: MAX_INTERNED_RELATION_COMPOUNDS,
        },
        "1 committed + 4096 new compounds must fail cumulative SheetBuilder::push_lowered_rule cap"
    );
    assert_eq!(
        sb_css.push_stylesheet(&batch_4096_css).unwrap_err(),
        SheetParseError::RelationCapacity {
            limit: MAX_INTERNED_RELATION_COMPOUNDS,
        },
        "1 committed + 4096 new compounds must fail cumulative SheetBuilder::push_stylesheet cap"
    );
    // 只读探测全局池：溢出批次中的新复合选择器零写入全局池。
    for probe in [".mc-b-0:hover", ".mc-c-0:hover"] {
        let parsed = parse_selector_list(probe, SelectorProfile::FullCascade).expect("probe");
        let canonical = try_canonicalize_local_compound(&parsed.selectors[0].head).expect("local");
        assert!(
            lookup_existing_compound(&canonical).is_none(),
            "rejected overflow compound `{probe}` must never pollute the global relation pool"
        );
    }
    // 回滚后复用已提交复合选择器仍可成功追加并构建，且先前规则完好无损。
    sb_lowered
        .push_lowered_rule(2, ".mc-seed:hover .t", &[], &decls, None)
        .expect("reused compound after rollback");
    sb_css
        .push_css_rule(2, ".mc-seed:hover .t { opacity: 0.25; }", None)
        .expect("reused css compound after rollback");
    assert_eq!(sb_lowered.build().rule_count(), 2);
    assert_eq!(sb_css.build().rule_count(), 2);
}
