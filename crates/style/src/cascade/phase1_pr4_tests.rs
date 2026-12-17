//! S01 PR 4（事实与失效）核心单元与不变量回归测试。
//!
//! 覆盖：
//! - 有界 256 位内联 + >256 位堆溢出 [`RelationBitset`] 与规范等价性；
//! - 隔离实例 [`CompoundPool`] 容量上限 [`RelationCapacityError`] 与零污染探针；
//! - `.group:hover` / `:where(.group):hover` / `:hover.group` 规范驻留同位；
//! - 全部 8 条关系轴的位集快速路径与无位集结构匹配器差分一致性（含嵌套 `.group` 与高扇出兄弟）；
//! - [`MatchDepRecorder`] 多组合符链与 `@container` 咨询节点反向边记录；
//! - 窗口化 `For` [`LogicalSiblingPosition`]、合成 spacer 摘链与未挂载断档兄弟分段隔离；
//! - `ElementTree::set_interaction_states` 保留惰性 `TreeIndex` 不重建。

use std::collections::BTreeSet;
use std::sync::Arc;

use zenui_css::selector::{CompoundSelector, SelectorList, SelectorProfile, parse_selector_list};

use super::relation::{CompoundPool, lookup_existing_compound, try_canonicalize_local_compound};
use super::{
    CapabilityMatrix, ColorRgba, CompiledSheet, Compose, ComposeInput, CompoundId, ElementTree,
    Environment, Facts, INLINE_RELATION_BITS, Inherited, LegacyCoexistence, LogicalSiblingPosition,
    LoweredSheetBuilder, LoweredSheetChecker, MAX_INTERNED_RELATION_COMPOUNDS, MatchDepRecorder,
    NodeFacts, NodeId, PropertyId, PseudoStateFlags, RelationBitset, RelationCapacityError,
    RelationDeps, Resolve, ResolveInput, Sheet, SheetParseError, StyleLayers, ThemeGeneration,
};

fn parse_compound(sel: &str) -> CompoundSelector {
    let list: SelectorList =
        parse_selector_list(sel, SelectorProfile::FullCascade).expect("valid selector");
    assert_eq!(list.selectors.len(), 1);
    assert!(list.selectors[0].tail.is_empty());
    list.selectors[0].head.clone()
}

#[test]
fn relation_bitset_inline_256_and_heap_spill_canonical_eq() {
    let mut a = RelationBitset::EMPTY;
    let b = RelationBitset::EMPTY;
    assert_eq!(a, b);
    assert!(a.is_empty());

    let id_0 = CompoundId::from_index(0).expect("id 0");
    let id_255 = CompoundId::from_index(INLINE_RELATION_BITS - 1).expect("id 255");
    let id_256 = CompoundId::from_index(INLINE_RELATION_BITS).expect("id 256");
    let id_700 = CompoundId::from_index(700).expect("id 700");

    assert!(a.insert(id_0));
    assert!(a.insert(id_255));
    assert!(!a.insert(id_255));
    assert!(a.contains(id_0));
    assert!(a.contains(id_255));
    assert!(!a.contains(id_256));

    // 溢出到堆后再清除高位比特，须规范缩回内联并与从未溢出的同内容位集严格 `Eq` + 同哈希。
    let mut spilled = a.clone();
    assert!(spilled.insert(id_256));
    assert!(spilled.insert(id_700));
    assert!(spilled.contains(id_256));
    assert!(spilled.contains(id_700));
    assert_eq!(
        spilled.iter_ones().collect::<Vec<_>>(),
        vec![id_0, id_255, id_256, id_700]
    );
    assert!(spilled.remove(id_700));
    assert!(spilled.remove(id_256));
    assert_eq!(spilled, a);

    let xor = spilled.xor(&a);
    assert!(xor.is_empty());
    assert!(!spilled.intersects(&RelationBitset::EMPTY));
    assert!(spilled.intersects(&a));
}

#[test]
fn isolated_compound_pool_enforces_hard_cap_and_is_atomic_on_overflow() {
    let mut pool = CompoundPool::new(4);
    let batch1 = vec![
        try_canonicalize_local_compound(&parse_compound(".a:hover")).expect("local"),
        try_canonicalize_local_compound(&parse_compound(".b:hover")).expect("local"),
        try_canonicalize_local_compound(&parse_compound(".c:hover")).expect("local"),
    ];
    let ids1 = pool.try_intern_batch(&batch1).expect("within cap");
    assert_eq!(ids1.len(), 3);
    assert_eq!(pool.len(), 3);

    // 重复键不消耗额外槽位。
    let dup = vec![try_canonicalize_local_compound(&parse_compound(".b:hover")).expect("local")];
    let dup_ids = pool.try_intern_batch(&dup).expect("duplicate fits");
    assert_eq!(dup_ids, vec![ids1[1]]);
    assert_eq!(pool.len(), 3);

    // 越界批（需要 2 个新槽但仅剩 1 个）须原子失败且保持长度不变（零污染）。
    let overflow = vec![
        try_canonicalize_local_compound(&parse_compound(".d:hover")).expect("local"),
        try_canonicalize_local_compound(&parse_compound(".e:hover")).expect("local"),
    ];
    let err = pool.try_intern_batch(&overflow).expect_err("must overflow");
    assert_eq!(err, RelationCapacityError { limit: 4 });
    assert_eq!(pool.len(), 3);
}

#[test]
fn parse_failure_never_leaks_relation_compounds_or_custom_props() {
    // 含非法属性的整表解析失败时，前面合法规则中的哨兵复合选择器与自定义属性绝不写入全局池。
    let sentinel_compound = ".pr4-zero-leak-sentinel-98123:hover";
    let sentinel_prop = "--pr4-zero-leak-prop-98123";
    let bad_css = format!(
        "{sentinel_compound} .target {{ {sentinel_prop}: 12px; color: rgb(1, 2, 3); }}
         .bad {{ animation-timeline: view(); }}"
    );
    let err = CompiledSheet::parse_css(&bad_css, CapabilityMatrix::CURRENT)
        .expect_err("unsupported CURRENT property must reject whole sheet");
    assert!(matches!(err, SheetParseError::Capability(_)));
    assert!(
        lookup_existing_compound(&parse_compound(sentinel_compound)).is_none(),
        "failed sheet must not leak relation compound into global pool"
    );
    assert!(
        PropertyId::lookup_existing(sentinel_prop).is_none(),
        "failed sheet must not leak custom property into global interner"
    );
}

#[test]
fn canonical_local_compound_shares_id_between_tailwind_and_handwritten_css() {
    let s1 = CompiledSheet::parse_css(
        ".pr4-canon-grp:hover .item { color: rgb(10, 20, 30); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("handwritten");
    let mut lowered = LoweredSheetBuilder::new(CapabilityMatrix::CURRENT);
    lowered
        .push_lowered_rule(
            0,
            ":is(:where(.pr4-canon-grp):hover .item)",
            &[],
            &[("color".to_owned(), "rgb(10, 20, 30)".to_owned(), false)],
            None,
        )
        .expect("tailwind lowered");
    let s2 = lowered.finish().expect("finish lowered");
    let s3 = CompiledSheet::parse_css(
        ":hover.pr4-canon-grp .item { color: rgb(10, 20, 30); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("reordered");

    assert_eq!(
        s1.relation_deps().ancestor_bits,
        s2.relation_deps().ancestor_bits
    );
    assert_eq!(
        s1.relation_deps().ancestor_bits,
        s3.relation_deps().ancestor_bits
    );
    assert_eq!(s1.relation_deps().ancestor_bits.iter_ones().count(), 1);
    const { assert!(MAX_INTERNED_RELATION_COMPOUNDS >= 4_096) };
}

#[test]
fn bitset_fast_path_matches_structural_matcher_across_all_eight_axes_and_nested_groups() {
    let mut lowered = LoweredSheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    for (order, (sel, val)) in [
        (".parent-lit:hover > .c-parent", "0.9"),
        (":is(:where(.grp-lit):hover .c-ancestor)", "0.8"),
        (".prev-lit:checked + .c-prev", "0.7"),
        (":is(:where(.peer-lit):checked ~ .c-prec)", "0.6"),
        (".c-child:has(> .k-on:checked)", "0.5"),
        (".c-desc:has(.d-on:focus)", "0.4"),
        (".c-next:has(+ .n-on:hover)", "0.3"),
        (".c-foll:has(~ .f-on:active)", "0.2"),
    ]
    .into_iter()
    .enumerate()
    {
        lowered
            .push_lowered_rule(
                order as u32,
                sel,
                &[],
                &[("opacity".to_owned(), val.to_owned(), false)],
                None,
            )
            .expect("push 8-axis rule");
    }
    let sheet = lowered.finish().expect("8-axis sheet");

    let env = Environment::full_cascade();
    let build_tree = || -> (ElementTree, Vec<NodeId>) {
        let mut tree = ElementTree::new();
        let root = tree
            .add_node(None, NodeFacts::new("view").with_class("grp-lit"))
            .unwrap();
        let inner_grp = tree
            .add_node(
                Some(root),
                NodeFacts::new("view")
                    .with_class("grp-lit")
                    .with_class("parent-lit")
                    .with_class("c-child")
                    .with_class("c-desc"),
            )
            .unwrap();
        let p_sib = tree
            .add_node(
                Some(inner_grp),
                NodeFacts::new("view")
                    .with_class("prev-lit")
                    .with_class("peer-lit")
                    .with_class("k-on")
                    .with_class("c-next")
                    .with_class("c-foll"),
            )
            .unwrap();
        let mid = tree
            .add_node(
                Some(inner_grp),
                NodeFacts::new("view")
                    .with_class("c-parent")
                    .with_class("c-ancestor")
                    .with_class("c-prev")
                    .with_class("n-on"),
            )
            .unwrap();
        let deep = tree
            .add_node(Some(mid), NodeFacts::new("view").with_class("d-on"))
            .unwrap();
        let tail = tree
            .add_node(
                Some(inner_grp),
                NodeFacts::new("view")
                    .with_class("c-prec")
                    .with_class("f-on"),
            )
            .unwrap();
        (tree, vec![root, inner_grp, p_sib, mid, deep, tail])
    };

    let (mut fast_tree, ids) = build_tree();
    let (mut oracle_tree, _) = build_tree();
    let node_deps: Vec<RelationDeps> = ids
        .iter()
        .map(|&id| sheet.effective_deps_for_node(fast_tree.node(id).unwrap()))
        .collect();
    assert!(fast_tree.init_relation_facts(node_deps, &env));

    // 多步交替翻转各节点伪类（覆盖嵌套 `.group` 掩盖/揭开与 8 条关系轴翻转），
    // 每步校验：1) 脏集覆盖全部真实结果变化的节点；2) 启用位集的求值与无位集结构匹配器逐节点全等。
    let mutations: &[(usize, PseudoStateFlags)] = &[
        (0, PseudoStateFlags::HOVER),
        (1, PseudoStateFlags::HOVER),
        (0, PseudoStateFlags::EMPTY),
        (1, PseudoStateFlags::EMPTY),
        (2, PseudoStateFlags::CHECKED),
        (4, PseudoStateFlags::FOCUS),
        (3, PseudoStateFlags::HOVER),
        (5, PseudoStateFlags::ACTIVE),
        (2, PseudoStateFlags::EMPTY),
        (4, PseudoStateFlags::EMPTY),
        (3, PseudoStateFlags::EMPTY),
        (5, PseudoStateFlags::EMPTY),
    ];

    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::default()
    };
    let resolve_all = |tree: &ElementTree| -> Vec<i32> {
        let arc = Arc::new(tree.clone());
        let inherited = Inherited::root(&env);
        ids.iter()
            .map(|&id| {
                let st = Resolve::resolve_layers(
                    &layers,
                    &Facts::in_tree(Arc::clone(&arc), id),
                    &inherited,
                    None,
                    &env,
                )
                .expect("resolve");
                st.paint.opacity.raw()
            })
            .collect()
    };
    let resolve_all_fast = |tree: &Arc<ElementTree>| -> Vec<i32> {
        let inherited = Inherited::root(&env);
        ids.iter()
            .map(|&id| {
                let st = Resolve::resolve_layers(
                    &layers,
                    &Facts::in_tree(Arc::clone(tree), id),
                    &inherited,
                    None,
                    &env,
                )
                .expect("resolve fast");
                st.paint.opacity.raw()
            })
            .collect()
    };

    let mut prev_vals = resolve_all(&oracle_tree);
    let mut fast_arc = Arc::new(fast_tree);
    assert_eq!(resolve_all_fast(&fast_arc), prev_vals);

    for &(idx, next_state) in mutations {
        let target = ids[idx];
        let mut dirty = BTreeSet::new();
        let changed = Arc::make_mut(&mut fast_arc)
            .set_interaction_states(target, next_state, &env, &mut dirty);
        if changed != PseudoStateFlags::EMPTY {
            dirty.insert(target);
        }
        oracle_tree.node_mut(target).unwrap().states = next_state;

        let oracle_vals = resolve_all(&oracle_tree);
        let fast_vals = resolve_all_fast(&fast_arc);
        assert_eq!(
            fast_vals, oracle_vals,
            "bitset fast path diverged from structural oracle after mutating idx={idx}"
        );
        for (i, &id) in ids.iter().enumerate() {
            if oracle_vals[i] != prev_vals[i] {
                assert!(
                    dirty.contains(&id),
                    "dirty set missed affected node {id:?} after mutating idx={idx}"
                );
            }
        }
        prev_vals = oracle_vals;
    }
}

#[test]
fn match_dep_recorder_tracks_multi_combinator_chains_and_set_interaction_preserves_tree_index() {
    let sheet_static: &'static Sheet = Sheet::try_intern_compiled(
        CompiledSheet::parse_css(
            ".a:hover > .b > .c { color: rgb(255, 0, 0); }",
            CapabilityMatrix::CURRENT,
        )
        .expect("chain sheet"),
    )
    .expect("intern sheet");
    let ss = Compose::run(ComposeInput::new().with_scope(sheet_static)).expect("compose");

    let mut tree = ElementTree::new();
    let a = tree
        .add_node(None, NodeFacts::new("view").with_class("a"))
        .unwrap();
    let b = tree
        .add_node(Some(a), NodeFacts::new("view").with_class("b"))
        .unwrap();
    let c = tree
        .add_node(Some(b), NodeFacts::new("view").with_class("c"))
        .unwrap();

    let env = Environment::new();
    let tree_arc = Arc::new(tree);
    let mut rec = MatchDepRecorder::new();
    let out = Resolve::run_with_coexistence_and_deps(
        ResolveInput::new(
            ss,
            &Facts::in_tree(Arc::clone(&tree_arc), c),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &[],
        Some(&mut rec),
    )
    .expect("resolve c");
    assert_ne!(out.style.text.color, ColorRgba::new(255, 0, 0, 255));
    let (consulted, exhausted) = rec.into_consulted_excluding(c);
    assert!(!exhausted);
    assert!(consulted.contains(&b));
    assert!(consulted.contains(&a));

    // `set_interaction_states` 仅切换 `:hover` 时不得清空惰性 `TreeIndex` 指针。
    let mut tree_arc = tree_arc;
    let index_ptr_before = std::ptr::from_ref(tree_arc.tree_index());
    let mut dirty = BTreeSet::new();
    Arc::make_mut(&mut tree_arc).set_interaction_states(
        a,
        PseudoStateFlags::HOVER,
        &env,
        &mut dirty,
    );
    let index_ptr_after = std::ptr::from_ref(tree_arc.tree_index());
    assert_eq!(
        index_ptr_before, index_ptr_after,
        "hover state flip must preserve TreeIndex without O(N) rebuild"
    );
}

#[test]
fn logical_sibling_position_spacer_exclusion_and_windowed_segment_isolation() {
    let sheet = CompiledSheet::parse_css(
        "
        .row:first-child { opacity: 0.1; }
        .row:last-child { opacity: 0.2; }
        .row:nth-child(odd) { z-index: 1; }
        .row:nth-child(even) { z-index: 2; }
        .peer:checked ~ .after { opacity: 0.5; }
        .host:empty { z-index: 9; }
        ",
        CapabilityMatrix::CURRENT,
    )
    .expect("windowed sheet");
    let env = Environment::new();

    // 1. 仅含合成 spacer 的容器视作 `:empty`；相邻兄弟链自动跳过 spacer。
    let mut empty_tree = ElementTree::new();
    let host = empty_tree
        .add_node(None, NodeFacts::new("view").with_class("host"))
        .unwrap();
    let sp = empty_tree
        .add_node(Some(host), NodeFacts::new("view"))
        .unwrap();
    empty_tree.set_synthetic_spacer(sp);
    let empty_arc = Arc::new(empty_tree);
    let host_style = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::default()
        },
        &Facts::in_tree(empty_arc, host),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("host");
    assert_eq!(host_style.layout.z_index, super::ZIndexVal::Integer(9));

    // 2. 窗口化行带 `[before(checked), top_spacer, row_10, row_11, bottom_spacer, after]`：
    //    - `row_10` 逻辑 1-based 为 11（odd，非 first-child）；`row_11` 为 12（even，非 last-child）；
    //    - `before` 与 `after` 之间存在未挂载行断档，`peer:checked ~ .after` 绝不跨断档命中。
    let mut tree = ElementTree::new();
    let list = tree.add_node(None, NodeFacts::new("view")).unwrap();
    let before = tree
        .add_node(
            Some(list),
            NodeFacts::new("view")
                .with_class("peer")
                .with_states(PseudoStateFlags::CHECKED),
        )
        .unwrap();
    let top_sp = tree.add_node(Some(list), NodeFacts::new("view")).unwrap();
    let row_10 = tree
        .add_node(Some(list), NodeFacts::new("view").with_class("row"))
        .unwrap();
    let row_11 = tree
        .add_node(Some(list), NodeFacts::new("view").with_class("row"))
        .unwrap();
    let bot_sp = tree.add_node(Some(list), NodeFacts::new("view")).unwrap();
    let after = tree
        .add_node(Some(list), NodeFacts::new("view").with_class("after"))
        .unwrap();

    tree.set_synthetic_spacer(top_sp);
    tree.set_synthetic_spacer(bot_sp);
    tree.break_sibling_chain_before(row_10);
    tree.break_sibling_chain_before(after);
    tree.set_logical_sibling_position(
        row_10,
        LogicalSiblingPosition {
            index_1based: 11,
            total: 100,
            of_type_from_start: None,
            of_type_from_end: None,
        },
    );
    tree.set_logical_sibling_position(
        row_11,
        LogicalSiblingPosition {
            index_1based: 12,
            total: 100,
            of_type_from_start: None,
            of_type_from_end: None,
        },
    );

    let deps: Vec<RelationDeps> = (0..tree.len())
        .map(|i| sheet.effective_deps_for_node(tree.node(NodeId::from_index(i)).unwrap()))
        .collect();
    tree.init_relation_facts(deps, &env);

    let arc = Arc::new(tree);
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::default()
    };
    let inherited = Inherited::root(&env);
    let r10 = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&arc), row_10),
        &inherited,
        None,
        &env,
    )
    .unwrap();
    let r11 = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&arc), row_11),
        &inherited,
        None,
        &env,
    )
    .unwrap();
    let aft = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&arc), after),
        &inherited,
        None,
        &env,
    )
    .unwrap();

    assert_eq!(r10.layout.z_index, super::ZIndexVal::Integer(1));
    assert_eq!(r11.layout.z_index, super::ZIndexVal::Integer(2));
    assert_eq!(
        r10.paint.opacity,
        super::FixedFactor::ONE,
        "logical row 11 must not match :first-child"
    );
    assert_eq!(
        r11.paint.opacity,
        super::FixedFactor::ONE,
        "logical row 12 must not match :last-child"
    );
    assert_eq!(
        aft.paint.opacity,
        super::FixedFactor::ONE,
        "peer:checked ~ .after must not cross unmounted windowed For gap"
    );
    let _ = before;
}

#[test]
fn relation_bitset_spills_past_256_compounds_with_oracle_parity_and_static_subject_pruning() {
    // 构造 270 条不同的 `.gN:hover .tN` 规则，强制跨越 256-bit 内联阈值进入堆溢位模式。
    let mut css = String::new();
    for i in 0..270usize {
        css.push_str(&format!(".g{i}:hover .t{i} {{ opacity: 0.25; }}\n"));
    }
    let sheet = CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT).expect("270-rule sheet");
    let sheet_static: &'static Sheet =
        Sheet::try_intern_compiled(sheet).expect("intern 270-rule sheet");
    let ss = Compose::run(ComposeInput::new().with_scope(sheet_static)).expect("compose");

    let mut oracle_tree = ElementTree::new();
    let mut fast_tree = ElementTree::new();
    let root_o = oracle_tree.add_node(None, NodeFacts::new("view")).unwrap();
    let root_f = fast_tree.add_node(None, NodeFacts::new("view")).unwrap();
    let mut groups = Vec::with_capacity(270);
    let mut targets = Vec::with_capacity(270);
    for i in 0..270usize {
        let g_facts = NodeFacts::new("view").with_class(format!("g{i}"));
        let t_facts = NodeFacts::new("view").with_class(format!("t{i}"));
        let go = oracle_tree.add_node(Some(root_o), g_facts.clone()).unwrap();
        let to = oracle_tree.add_node(Some(go), t_facts.clone()).unwrap();
        let gf = fast_tree.add_node(Some(root_f), g_facts).unwrap();
        let tf = fast_tree.add_node(Some(gf), t_facts).unwrap();
        assert_eq!(go, gf);
        assert_eq!(to, tf);
        groups.push(gf);
        targets.push(tf);
    }
    // 额外添加一个完全不匹配任何规则的节点，验证静态主体裁剪不会为其附加 270 条冗余依赖。
    let bystander_o = oracle_tree
        .add_node(Some(root_o), NodeFacts::new("view").with_class("unrelated"))
        .unwrap();
    let bystander_f = fast_tree
        .add_node(Some(root_f), NodeFacts::new("view").with_class("unrelated"))
        .unwrap();
    assert_eq!(bystander_o, bystander_f);

    let env = Environment::new();
    let bystander_deps = ss
        .try_effective_deps_for_tree_node(&fast_tree, bystander_f)
        .expect("bystander deps");
    assert!(
        bystander_deps.all_relation_compounds().is_empty(),
        "unrelated node must be pruned by static subject filter"
    );

    let mut node_deps = Vec::with_capacity(fast_tree.len());
    for i in 0..fast_tree.len() {
        let nid = NodeId::from_index(i);
        node_deps.push(
            ss.try_effective_deps_for_tree_node(&fast_tree, nid)
                .unwrap_or_default(),
        );
    }
    fast_tree.init_relation_facts(node_deps, &env);
    let mut fast_arc = Arc::new(fast_tree);

    // 翻转第 265 号（明确位于堆溢位字索引 >= 4）的悬停态，断言精确脏集与差分一致。
    let probe = 265usize;
    let mut dirty = BTreeSet::new();
    Arc::make_mut(&mut fast_arc).set_interaction_states(
        groups[probe],
        PseudoStateFlags::HOVER,
        &env,
        &mut dirty,
    );
    oracle_tree.node_mut(groups[probe]).unwrap().states = PseudoStateFlags::HOVER;
    assert_eq!(
        dirty.into_iter().collect::<Vec<_>>(),
        vec![targets[probe]],
        "heap-spilled bitset (>256 compounds) must dirty only the exact matching target"
    );

    let oracle_arc = Arc::new(oracle_tree);
    for idx in [0usize, 128, 255, 256, probe, 269] {
        let f_out = Resolve::run_with_coexistence_and_deps(
            ResolveInput::new(
                ss,
                &Facts::in_tree(Arc::clone(&fast_arc), targets[idx]),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence::EMPTY,
            &[],
            None,
        )
        .expect("fast resolve");
        let o_out = Resolve::run_with_coexistence_and_deps(
            ResolveInput::new(
                ss,
                &Facts::in_tree(Arc::clone(&oracle_arc), targets[idx]),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence::EMPTY,
            &[],
            None,
        )
        .expect("oracle resolve");
        assert_eq!(f_out.style.paint.opacity, o_out.style.paint.opacity);
        let expected = if idx == probe {
            super::FixedFactor::from_f64(0.25)
        } else {
            super::FixedFactor::ONE
        };
        assert_eq!(f_out.style.paint.opacity, expected);
    }
}

#[test]
fn multi_root_element_tree_never_matches_sibling_relations_and_matches_structural_oracle() {
    let sheet = CompiledSheet::parse_css(
        r#"
        .a ~ .b { opacity: 0.5; }
        .a + .b { background-color: rgb(255, 0, 0); }
        .a:has(~ .b) { color: rgb(0, 255, 0); }
        .a:has(+ .b) { border-top-width: 4px; }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse multi-root sheet");
    let env = Environment::full_cascade();
    let mut fast = ElementTree::new();
    let r0 = fast
        .add_node(None, NodeFacts::new("view").with_class("a"))
        .expect("r0");
    let r1 = fast
        .add_node(None, NodeFacts::new("view").with_class("b"))
        .expect("r1");
    let r2 = fast
        .add_node(None, NodeFacts::new("view").with_class("b"))
        .expect("r2");
    fast.break_sibling_chain_before(r1);
    let oracle = fast.clone();

    let deps: Vec<RelationDeps> = [r0, r1, r2]
        .iter()
        .map(|&id| sheet.effective_deps_for_node(fast.node(id).unwrap()))
        .collect();
    assert!(fast.init_relation_facts(deps, &env));

    let fast_arc = Arc::new(fast);
    let oracle_arc = Arc::new(oracle);
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let inherited = Inherited::root(&env);
    for id in [r0, r1, r2] {
        let f_out = Resolve::resolve_layers(
            &layers,
            &Facts::in_tree(Arc::clone(&fast_arc), id),
            &inherited,
            None,
            &env,
        )
        .expect("fast");
        let o_out = Resolve::resolve_layers(
            &layers,
            &Facts::in_tree(Arc::clone(&oracle_arc), id),
            &inherited,
            None,
            &env,
        )
        .expect("oracle");
        assert_eq!(
            f_out, o_out,
            "multi-root node {id:?} must match structural oracle"
        );
        assert_eq!(f_out.paint.opacity, super::FixedFactor::ONE);
    }

    // CURRENT 档位下同样验证独立根节点永不跨根匹配 `~` 与 `+`。
    let cur_sheet = CompiledSheet::parse_css(
        ".a ~ .b { opacity: 0.5; } .a + .b { background-color: rgb(255, 0, 0); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse current multi-root");
    let cur_env = Environment::new();
    let mut cur_fast = ElementTree::new();
    let c0 = cur_fast
        .add_node(None, NodeFacts::new("view").with_class("a"))
        .unwrap();
    let c1 = cur_fast
        .add_node(None, NodeFacts::new("view").with_class("b"))
        .unwrap();
    let cur_oracle = cur_fast.clone();
    let cur_deps = vec![
        cur_sheet.effective_deps_for_node(cur_fast.node(c0).unwrap()),
        cur_sheet.effective_deps_for_node(cur_fast.node(c1).unwrap()),
    ];
    assert!(cur_fast.init_relation_facts(cur_deps, &cur_env));
    let cur_layers = StyleLayers {
        utilities: &[&cur_sheet],
        ..StyleLayers::EMPTY
    };
    let cur_inherited = Inherited::root(&cur_env);
    let cf = Resolve::resolve_layers(
        &cur_layers,
        &Facts::in_tree(Arc::new(cur_fast), c1),
        &cur_inherited,
        None,
        &cur_env,
    )
    .unwrap();
    let co = Resolve::resolve_layers(
        &cur_layers,
        &Facts::in_tree(Arc::new(cur_oracle), c1),
        &cur_inherited,
        None,
        &cur_env,
    )
    .unwrap();
    assert_eq!(cf, co);
    assert_eq!(cf.paint.opacity, super::FixedFactor::ONE);
}

#[test]
fn non_local_compound_never_hits_relation_bitset_fast_path() {
    // 1. CURRENT 下沉剖面允许顶层 `:is()` 内带组合符：非局部头 `:is(.x .y)` 绝不可被降维为 `.x`。
    let mut builder = LoweredSheetBuilder::new(CapabilityMatrix::CURRENT);
    builder
        .push_lowered_rule(
            0,
            ":is(.x .y) :is(.x .a)",
            &[],
            &[(String::from("opacity"), String::from("0.5"), false)],
            None,
        )
        .expect("push lowered rule");
    let sheet = builder.finish().expect("finish lowered sheet");
    let env = Environment::new();
    let mut fast = ElementTree::new();
    let x = fast
        .add_node(None, NodeFacts::new("view").with_class("x"))
        .expect("x");
    let a = fast
        .add_node(Some(x), NodeFacts::new("view").with_class("a"))
        .expect("a");
    let oracle = fast.clone();
    let deps = vec![
        sheet.effective_deps_for_node(fast.node(x).unwrap()),
        sheet.effective_deps_for_node(fast.node(a).unwrap()),
    ];
    let _ = fast.init_relation_facts(deps, &env);
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let inherited = Inherited::root(&env);
    let f_out = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::new(fast), a),
        &inherited,
        None,
        &env,
    )
    .expect("fast");
    let o_out = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::new(oracle), a),
        &inherited,
        None,
        &env,
    )
    .expect("oracle");
    assert_eq!(o_out.paint.opacity, super::FixedFactor::ONE);
    assert_eq!(f_out.paint.opacity, o_out.paint.opacity);

    // 2. FULL_CASCADE 下同规则同时存在纯局部 `.a > .y` 与非局部 `:is(.a .b) > .x`，以及
    //    同主体 `.a > .x, :is(.a .b) > .x`：校验关系位集激活时假阳性与假阴性两端均与结构匹配器一致。
    let fc_sheet = CompiledSheet::parse_css(
        r#"
        .a > .y, :is(.a .b) > .x { opacity: 0.25; }
        .a > .z, :is(.a .b) > .z { background-color: rgb(1, 2, 3); }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse fc");
    let fc_env = Environment::full_cascade();
    let mut fc_tree = ElementTree::new();
    let root_a = fc_tree
        .add_node(None, NodeFacts::new("view").with_class("a"))
        .unwrap();
    let direct_y = fc_tree
        .add_node(Some(root_a), NodeFacts::new("view").with_class("y"))
        .unwrap();
    let direct_x = fc_tree
        .add_node(Some(root_a), NodeFacts::new("view").with_class("x"))
        .unwrap();
    let mid_b = fc_tree
        .add_node(Some(root_a), NodeFacts::new("view").with_class("b"))
        .unwrap();
    let nested_x = fc_tree
        .add_node(Some(mid_b), NodeFacts::new("view").with_class("x"))
        .unwrap();
    let nested_z = fc_tree
        .add_node(Some(mid_b), NodeFacts::new("view").with_class("z"))
        .unwrap();
    let fc_oracle = fc_tree.clone();
    let fc_deps: Vec<RelationDeps> = [root_a, direct_y, direct_x, mid_b, nested_x, nested_z]
        .iter()
        .map(|&id| fc_sheet.effective_deps_for_node(fc_tree.node(id).unwrap()))
        .collect();
    assert!(fc_tree.init_relation_facts(fc_deps, &fc_env));
    let fc_layers = StyleLayers {
        utilities: &[&fc_sheet],
        ..StyleLayers::EMPTY
    };
    let fc_inherited = Inherited::root(&fc_env);
    let fc_fast_arc = Arc::new(fc_tree);
    let fc_oracle_arc = Arc::new(fc_oracle);
    for (id, expected) in [
        (direct_x, super::FixedFactor::ONE),
        (nested_x, super::FixedFactor::from_f64(0.25)),
    ] {
        let f = Resolve::resolve_layers(
            &fc_layers,
            &Facts::in_tree(Arc::clone(&fc_fast_arc), id),
            &fc_inherited,
            None,
            &fc_env,
        )
        .unwrap();
        let o = Resolve::resolve_layers(
            &fc_layers,
            &Facts::in_tree(Arc::clone(&fc_oracle_arc), id),
            &fc_inherited,
            None,
            &fc_env,
        )
        .unwrap();
        assert_eq!(o.paint.opacity, expected);
        assert_eq!(f.paint.opacity, o.paint.opacity);
    }
    let fz = Resolve::resolve_layers(
        &fc_layers,
        &Facts::in_tree(Arc::clone(&fc_fast_arc), nested_z),
        &fc_inherited,
        None,
        &fc_env,
    )
    .unwrap();
    let oz = Resolve::resolve_layers(
        &fc_layers,
        &Facts::in_tree(Arc::clone(&fc_oracle_arc), nested_z),
        &fc_inherited,
        None,
        &fc_env,
    )
    .unwrap();
    assert_eq!(oz.paint.background_color, ColorRgba::new(1, 2, 3, 255));
    assert_eq!(fz.paint.background_color, oz.paint.background_color);
}

#[test]
fn escaped_selector_keys_and_mixed_case_attrs_stay_injective_against_oracle() {
    let sheet = CompiledSheet::parse_css(
        r#"
        [a="b"][a\=\"b\"] > .c1 { opacity: 0.25; }
        :where([a\=\"b\"], [a="b"]) > .c2 { opacity: 0.5; }
        :where(.a\2c .b) > .c3 { opacity: 0.75; }
        [Data-Mix="yes"] > .c4 { opacity: 0.5; }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .expect("parse escaped attr sheet");
    let env = Environment::new();
    let mut fast = ElementTree::new();
    let mut parent_facts = NodeFacts::new("view").with_attr("a", "b").with_class("a");
    parent_facts
        .attrs
        .insert(String::from("Data-Mix"), String::from("yes"));
    let p = fast.add_node(None, parent_facts).unwrap();
    let c1 = fast
        .add_node(Some(p), NodeFacts::new("view").with_class("c1"))
        .unwrap();
    let c2 = fast
        .add_node(Some(p), NodeFacts::new("view").with_class("c2"))
        .unwrap();
    let c3 = fast
        .add_node(Some(p), NodeFacts::new("view").with_class("c3"))
        .unwrap();
    let c4 = fast
        .add_node(Some(p), NodeFacts::new("view").with_class("c4"))
        .unwrap();
    let oracle = fast.clone();
    let deps: Vec<RelationDeps> = [p, c1, c2, c3, c4]
        .iter()
        .map(|&id| sheet.effective_deps_for_node(fast.node(id).unwrap()))
        .collect();
    assert!(fast.init_relation_facts(deps, &env));

    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let inherited = Inherited::root(&env);
    let fast_arc = Arc::new(fast);
    let oracle_arc = Arc::new(oracle);
    for (id, expected) in [
        (c1, super::FixedFactor::ONE),
        (c2, super::FixedFactor::from_f64(0.5)),
        (c3, super::FixedFactor::ONE),
        (c4, super::FixedFactor::from_f64(0.5)),
    ] {
        let f = Resolve::resolve_layers(
            &layers,
            &Facts::in_tree(Arc::clone(&fast_arc), id),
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
        assert_eq!(o.paint.opacity, expected, "oracle mismatch for {id:?}");
        assert_eq!(
            f.paint.opacity, o.paint.opacity,
            "bitset diverged for {id:?}"
        );
    }
}

#[test]
fn add_node_after_synthetic_spacer_and_break_sibling_chain_preserves_links_and_segments() {
    let sheet = CompiledSheet::parse_css(
        r#"
        .a + .b { opacity: 0.5; }
        .a ~ .c { background-color: rgb(255, 0, 0); }
        .b ~ .d { opacity: 0.25; }
        .a ~ .d { color: rgb(0, 255, 0); }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .expect("parse");
    let env = Environment::new();
    let mut fast = ElementTree::new();
    let root = fast.add_node(None, NodeFacts::new("view")).unwrap();
    let a = fast
        .add_node(Some(root), NodeFacts::new("view").with_class("a"))
        .unwrap();
    let sp = fast.add_node(Some(root), NodeFacts::new("view")).unwrap();
    fast.set_synthetic_spacer(sp);
    // 在 synthetic spacer 后继续追加子节点：应跳过 spacer 直接接在 `a` 之后。
    let b = fast
        .add_node(Some(root), NodeFacts::new("view").with_class("b"))
        .unwrap();
    // 截断 `b` 之前形成新分段后再追加 `d`：`d` 应继承 `b` 的分段并接在 `b` 后，且与 `a` 隔离。
    let c = fast
        .add_node(Some(root), NodeFacts::new("view").with_class("c"))
        .unwrap();
    fast.break_sibling_chain_before(c);
    let d = fast
        .add_node(Some(root), NodeFacts::new("view").with_class("d"))
        .unwrap();
    let oracle = fast.clone();

    let all_ids = [root, a, sp, b, c, d];
    let deps: Vec<RelationDeps> = all_ids
        .iter()
        .map(|&id| sheet.effective_deps_for_node(fast.node(id).unwrap()))
        .collect();
    assert!(fast.init_relation_facts(deps, &env));

    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let inherited = Inherited::root(&env);
    let fast_arc = Arc::new(fast);
    let oracle_arc = Arc::new(oracle);
    for id in [b, c, d] {
        let f = Resolve::resolve_layers(
            &layers,
            &Facts::in_tree(Arc::clone(&fast_arc), id),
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
        assert_eq!(f, o, "bitset must match structural oracle on {id:?}");
    }
    let out_b = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&fast_arc), b),
        &inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        out_b.paint.opacity,
        super::FixedFactor::from_f64(0.5),
        "b appended after synthetic spacer must match `.a + .b`"
    );
    let out_d = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&fast_arc), d),
        &inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        out_d.paint.opacity,
        super::FixedFactor::ONE,
        "d appended after break before c must be isolated from b and a"
    );
}

#[test]
fn comma_separated_selector_list_filters_branch_deps_independently() {
    let sheet = CompiledSheet::parse_css(
        ".inner-a:hover + .inner-b, .row-shell { opacity: 0.5; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse comma selector list");
    let shell_deps = sheet.effective_deps_for_node(&NodeFacts::new("view").with_class("row-shell"));
    assert!(
        !shell_deps.has_sibling_relation_selectors,
        "non-sibling branch `.row-shell` must not inherit sibling flag from `.inner-a:hover + .inner-b`"
    );
    assert!(shell_deps.prev_sibling_bits.is_empty());

    let inner_b_deps = sheet.effective_deps_for_node(&NodeFacts::new("view").with_class("inner-b"));
    assert!(
        inner_b_deps.has_sibling_relation_selectors,
        "matching sibling branch `.inner-b` must keep sibling flag"
    );
    assert!(!inner_b_deps.prev_sibling_bits.is_empty());
}

#[test]
fn dry_run_checker_and_check_stylesheet_css_enforce_relation_compound_cap_parity() {
    let mut checker = LoweredSheetChecker::new(CapabilityMatrix::CURRENT);
    let mut builder = LoweredSheetBuilder::new(CapabilityMatrix::CURRENT);
    let mut css = String::new();
    let decls = [(String::from("opacity"), String::from("0.5"), false)];
    for i in 0..MAX_INTERNED_RELATION_COMPOUNDS {
        let sel = format!(".cap-par-{i}:hover .t");
        checker
            .check_lowered_rule(&sel, &[], &decls)
            .expect("within 4096 checker cap");
        builder
            .push_lowered_rule(i as u32, &sel, &[], &decls, None)
            .expect("within 4096 builder cap");
        css.push_str(&format!(".cap-par-{i}:hover .t {{ opacity: 0.5; }}\n"));
    }
    assert!(
        CapabilityMatrix::CURRENT.check_stylesheet_css(&css).is_ok(),
        "4096 distinct relation compounds must pass CURRENT check_stylesheet_css"
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_stylesheet_css(&css)
            .is_ok(),
        "4096 distinct relation compounds must pass FULL_CASCADE check_stylesheet_css"
    );

    let overflow_sel = format!(".cap-par-{MAX_INTERNED_RELATION_COMPOUNDS}:hover .t");
    assert_eq!(
        checker.check_lowered_rule(&overflow_sel, &[], &decls),
        Err(SheetParseError::RelationCapacity {
            limit: MAX_INTERNED_RELATION_COMPOUNDS,
        }),
        "LoweredSheetChecker must reject 4097th unique relation compound identically to builder"
    );
    assert_eq!(
        builder.push_lowered_rule(
            MAX_INTERNED_RELATION_COMPOUNDS as u32,
            &overflow_sel,
            &[],
            &decls,
            None,
        ),
        Err(SheetParseError::RelationCapacity {
            limit: MAX_INTERNED_RELATION_COMPOUNDS,
        })
    );
    css.push_str(&format!(
        ".cap-par-{MAX_INTERNED_RELATION_COMPOUNDS}:hover .t {{ opacity: 0.5; }}\n"
    ));
    assert!(
        CapabilityMatrix::CURRENT
            .check_stylesheet_css(&css)
            .is_err(),
        "4097th distinct relation compound must fail CURRENT check_stylesheet_css"
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_stylesheet_css(&css)
            .is_err(),
        "4097th distinct relation compound must fail FULL_CASCADE check_stylesheet_css"
    );
}
