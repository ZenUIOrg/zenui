use std::sync::Arc;

use zenui_style::cascade::{
    CapabilityMatrix, CascadePseudoElement, ColorSchemePref, ContainerTypeFact, ElementTree,
    Environment, Facts, FixedPx, HoverPref, Inherited, LengthPercentage, NodeFacts,
    PseudoStateFlags, Resolve, StyleLayers, ThemeVars,
};

use crate::order::{AstNode, Variant};
use crate::utility::DesignSystem;

fn tailwind_theme_env(env: Environment) -> Environment {
    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    theme.insert("--color-red-500", "rgb(239, 68, 68)").unwrap();
    theme.insert("--tw-content", "\"\"").unwrap();
    Environment {
        theme_vars: Arc::new(theme),
        ..env
    }
}

fn resolve_lowered(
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
fn pseudo_element_nested_arbitrary_not_preserves_intermediate_specificity() {
    let env = tailwind_theme_env(Environment::full_cascade());
    // `before:[.a]:[.b:not(&)]:p-4`：中间 `&:is(.a)` 展开为 `:is():is(.a)`，
    // 内层 `.b:not(&)` 复活并命中 `<div class="b">`，且特异性 `(0,2,0)` 胜过 `div.b` `(0,1,1)`。
    let mut ds = DesignSystem::new();
    let lowered = ds
        .lower_candidates(&["before:[.a]:[.b:not(&)]:p-4"])
        .unwrap();
    let compete = zenui_style::cascade::CompiledSheet::parse_css(
        "div.b { padding-top: 2px; }",
        zenui_style::cascade::CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&lowered.sheet, &compete],
        ..StyleLayers::EMPTY
    };
    let target = Facts::standalone(NodeFacts::new("div").with_class("b"));
    let tr =
        Resolve::resolve_layers_with_trace(&layers, &target, &Inherited::root(&env), None, &env)
            .unwrap();
    assert_eq!(tr.computed_value("padding-top"), "16px");

    // 死分支 `before:[.a]:p-4` 与 `before:[&]:p-4` 仅保留外层 `content: var(--tw-content)` 规则。
    for dead in ["before:[.a]:p-4", "before:[&]:p-4", "after:[&]:p-4"] {
        let mut ds2 = DesignSystem::new();
        let l = ds2.lower_candidates(&[dead]).unwrap();
        assert_eq!(
            l.sheet.rule_count(),
            1,
            "`{dead}` must only emit the outer content rule"
        );
    }
}

#[test]
fn before_after_not_hover_kills_media_branch_while_other_pseudos_and_at_rules_stay_live() {
    let no_hover_env = tailwind_theme_env(Environment {
        hover: HoverPref::None,
        color_scheme: ColorSchemePref::Light,
        ..Environment::full_cascade()
    });
    for dead in [
        "before:not-hover:text-red-500",
        "after:not-hover:text-red-500",
        "before:not-group-hover:text-red-500",
        "before:not-peer-hover:text-red-500",
        "before:not-in-hover:text-red-500",
        "before:not-has-hover:text-red-500",
    ] {
        let mut ds = DesignSystem::new();
        let lowered = ds.lower_candidates(&[dead]).unwrap();
        assert_eq!(
            lowered.sheet.rule_count(),
            1,
            "`{dead}` must kill both De Morgan branches under ::before/::after"
        );
        let pseudo = if dead.starts_with("after:") {
            CascadePseudoElement::After
        } else {
            CascadePseudoElement::Before
        };
        let facts = Facts::standalone(NodeFacts::new("div").with_class(dead))
            .with_pseudo_element(Some(pseudo));
        let layers = StyleLayers {
            utilities: &[&lowered.sheet],
            ..StyleLayers::EMPTY
        };
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &facts,
            &Inherited::root(&no_hover_env),
            None,
            &no_hover_env,
        )
        .unwrap();
        assert_eq!(tr.computed_value("color"), "rgb(0, 0, 0)");
    }

    // 纯 at-rule 变体（无 `& { ... }` 外壳）在 `before:` 下继续生效。
    for live_before in ["before:not-dark:text-red-500", "before:md:text-red-500"] {
        let facts = Facts::standalone(NodeFacts::new("div").with_class(live_before))
            .with_pseudo_element(Some(CascadePseudoElement::Before));
        let tr = resolve_lowered(&[live_before], &facts, &no_hover_env);
        assert_eq!(
            tr.computed_value("color"),
            "rgb(239, 68, 68)",
            "`{live_before}` must stay live on ::before"
        );
    }

    // 无外层声明的伪元素（如 `placeholder:`）按 Tailwind 4.3.5 展平，其 `not-hover:` 在 `hover: none` 下保持生效。
    let ph_cls = "placeholder:not-hover:text-red-500";
    let ph_facts = Facts::standalone(NodeFacts::new("input").with_class(ph_cls))
        .with_pseudo_element(Some(CascadePseudoElement::Placeholder));
    let ph_tr = resolve_lowered(&[ph_cls], &ph_facts, &no_hover_env);
    assert_eq!(ph_tr.computed_value("color"), "rgb(239, 68, 68)");

    // `before:not-hover:[.b:not(&)]:p-4`：被杀死的 `&` 传给内层 `.b:not(&)` 后在 `hover: none` 下复活。
    let revived_tr = resolve_lowered(
        &["before:not-hover:[.b:not(&)]:p-4"],
        &Facts::standalone(NodeFacts::new("div").with_class("b")),
        &no_hover_env,
    );
    assert_eq!(revived_tr.computed_value("padding-top"), "16px");
}

#[test]
fn compound_group_peer_has_in_reject_not_at_rules_and_not_hover() {
    for rejected in [
        "group-not-dark:p-4",
        "group-not-md:p-4",
        "group-not-print:p-4",
        "group-not-hover:p-4",
        "group-not-group-hover:p-4",
        "group-not-supports-[display:flex]:p-4",
        "peer-not-md:p-4",
        "peer-not-hover:p-4",
        "has-not-dark:p-4",
        "has-not-hover:p-4",
        "in-not-hover:p-4",
        "in-not-supports-[display:flex]:p-4",
        "not-group-not-dark:p-4",
        "not-not-hover:p-4",
    ] {
        let mut ds = DesignSystem::new();
        let lowered = ds.lower_candidates(&[rejected]).unwrap();
        assert_eq!(
            lowered.sheet.rule_count(),
            0,
            "`{rejected}` must produce 0 rules to match Tailwind 4.3.5"
        );
    }

    for valid in [
        "group-not-disabled:p-4",
        "group-[&]:p-4",
        "group-not-[&]:p-4",
        "group-hover:p-4",
        "group-not-not-disabled:p-4",
        "peer-not-disabled:p-4",
        "has-not-disabled:p-4",
        "in-not-disabled:p-4",
    ] {
        let mut ds = DesignSystem::new();
        let lowered = ds.lower_candidates(&[valid]).unwrap();
        assert_eq!(
            lowered.sheet.rule_count(),
            1,
            "`{valid}` must remain valid with 1 rule"
        );
    }
}

#[test]
fn comma_separated_partial_amp_variants_never_leak_global_selectors() {
    let env = tailwind_theme_env(Environment::full_cascade());
    let candidates = [
        "[.a,&]:p-4",
        "[&_p,.a]:m-2",
        "hover:[.a,&]:p-4",
        "before:[.a,.b:not(&)]:p-4",
        "[:is(.a,.x),&]:pt-4",
    ];
    let mut ds = DesignSystem::new();
    let lowered = ds.lower_candidates(&candidates).unwrap();
    let layers = StyleLayers {
        utilities: &[&lowered.sheet],
        ..StyleLayers::EMPTY
    };

    // 无关 `<div class="a">` 绝不能被任何含逗号部分 `&` 的变体误命中。
    let unrelated_a = Facts::standalone(NodeFacts::new("div").with_class("a"));
    let tr_unrelated = Resolve::resolve_layers_with_trace(
        &layers,
        &unrelated_a,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_unrelated.computed_value("padding-top"), "0px");
    assert_eq!(tr_unrelated.computed_value("margin-top"), "0px");

    // 真实命中情形：作为 `[.a,&]:p-4` 后代的 `.a` 与携带该类的元素自身均命中。
    let mut tree = ElementTree::new();
    let host = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_classes(["[.a,&]:p-4", "[&_p,.a]:m-2"])
                .with_states(PseudoStateFlags::HOVER),
        )
        .unwrap();
    let child_a = tree
        .add_node(Some(host), NodeFacts::new("div").with_class("a"))
        .unwrap();
    let tree = Arc::new(tree);
    let tr_host = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), host),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_host.computed_value("padding-top"), "16px");
    let tr_child = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, child_a),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_child.computed_value("padding-top"), "16px");
    assert_eq!(tr_child.computed_value("margin-top"), "8px");

    // `before:[.a,.b:not(&)]:p-4` 的 `.b:not(:is())` 分支仍存活。
    let tr_b = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("b")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_b.computed_value("padding-top"), "16px");

    // `group-[.a,&]:p-4` 保留 Tailwind 4.3.5 `:is(:is(.a, :where(.group)) &)` 语义：
    // 祖先为 `.a`（无需同时为 `.group`）时命中携带 `group-[.a,&]:p-4` 的后代。
    let mut g_tree = ElementTree::new();
    let a_parent = g_tree
        .add_node(None, NodeFacts::new("div").with_class("a"))
        .unwrap();
    let g_child = g_tree
        .add_node(
            Some(a_parent),
            NodeFacts::new("div").with_class("group-[.a,&]:p-4"),
        )
        .unwrap();
    let g_tree = Arc::new(g_tree);
    let tr_g = resolve_lowered(
        &["group-[.a,&]:p-4"],
        &Facts::in_tree(g_tree, g_child),
        &env,
    );
    assert_eq!(tr_g.computed_value("padding-top"), "16px");
}

#[test]
fn chained_and_nested_pseudo_element_variants_match_tailwind_and_chrome() {
    let env = tailwind_theme_env(Environment::full_cascade());
    let b_facts = Facts::standalone(NodeFacts::new("div").with_class("b"));

    // 1. `before:` / `after:` 触发 CSS 嵌套块后，连续伪元素与嵌套任意 `:not(&)` 必须按宽容 `:is()` 复活。
    for cand in [
        "before:after:[.b:not(&)]:p-4",
        "before:before:[.b:not(&)]:p-4",
        "before:placeholder:[.b:not(&)]:p-4",
        "before:marker:[.b:not(&)]:p-4",
        "before:first-letter:[.b:not(&)]:p-4",
        "before:[&::after]:[.b:not(&)]:p-4",
        "before:hover:placeholder:[.b:not(&)]:p-4",
        "before:placeholder:hover:[.b:not(&)]:p-4",
    ] {
        let tr = resolve_lowered(&[cand], &b_facts, &env);
        assert_eq!(
            tr.computed_value("padding-top"),
            "16px",
            "`{cand}` must match `.b` via nested CSS forgiving `:is()` desugaring"
        );
    }

    // 2. 终端 `before:` / `after:` 与自定义嵌套规则工具组合同样保持 CSS 嵌套块语义。
    for cand in ["before:rev-u", "after:rev-u", "before:after:rev-u"] {
        let mut ds = DesignSystem::new();
        ds.register_static_utility(
            "rev-u",
            vec![AstNode::Rule {
                selector: ".b:not(&)".to_owned(),
                nodes: vec![AstNode::Declaration {
                    property: "padding-top".to_owned(),
                    value: Some("16px".to_owned()),
                    important: false,
                }],
            }],
        );
        let lowered = ds.lower_candidates(&[cand]).unwrap();
        let layers = StyleLayers {
            utilities: &[&lowered.sheet],
            ..StyleLayers::EMPTY
        };
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &b_facts,
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(
            tr.computed_value("padding-top"),
            "16px",
            "terminal `{cand}` with nested `.b:not(&)` utility must match `.b`"
        );
    }

    // 3. 多分支宽容剥离与跨层嵌套链对齐 Tailwind 4.3.5 + Chrome 158。
    let c_facts = Facts::standalone(NodeFacts::new("div").with_class("c"));
    let bc_facts = Facts::standalone(NodeFacts::new("div").with_classes(["b", "c"]));
    let tr_multi_c = resolve_lowered(
        &["before:[.b:not(&),&::after]:[.c:not(&)]:p-4"],
        &c_facts,
        &env,
    );
    let tr_multi_bc = resolve_lowered(
        &["before:[.b:not(&),&::after]:[.c:not(&)]:p-4"],
        &bc_facts,
        &env,
    );
    assert_eq!(tr_multi_c.computed_value("padding-top"), "16px");
    assert_eq!(tr_multi_bc.computed_value("padding-top"), "0px");

    let tr_chain_c = resolve_lowered(
        &["before:[.b:not(&)]:after:[.c:not(&)]:p-4"],
        &c_facts,
        &env,
    );
    let tr_chain_bc = resolve_lowered(
        &["before:[.b:not(&)]:after:[.c:not(&)]:p-4"],
        &bc_facts,
        &env,
    );
    assert_eq!(tr_chain_c.computed_value("padding-top"), "16px");
    assert_eq!(tr_chain_bc.computed_value("padding-top"), "16px");

    let b_after_facts = Facts::standalone(NodeFacts::new("div").with_class("b"))
        .with_pseudo_element(Some(CascadePseudoElement::After));
    let tr_b_after = resolve_lowered(&["before:[.b:not(&)]:after:p-4"], &b_after_facts, &env);
    assert_eq!(tr_b_after.computed_value("padding-top"), "16px");

    // 4. 外层扁平拼接产生非法双伪元素或死 `:is()` 分支时保持 0px（不误复活）。
    for dead in [
        "placeholder:before:[.b:not(&)]:p-4",
        "placeholder:after:[.b:not(&)]:p-4",
        "placeholder:placeholder:[.b:not(&)]:p-4",
        "[&::before]:[&::after]:[.b:not(&)]:p-4",
        "before:after:p-4",
        "before:after:not-hover:p-4",
        "before:placeholder:not-hover:p-4",
        "before:space-y-4",
    ] {
        let tr = resolve_lowered(&[dead], &b_facts, &env);
        assert_eq!(
            tr.computed_value("padding-top"),
            "0px",
            "`{dead}` must remain dead on `.b`"
        );
    }
}

#[test]
fn before_nested_selector_variants_follow_css_nesting_parity_with_tailwind_cli() {
    let mut ds = DesignSystem::new();
    let lowered = ds
        .lower_candidates(&[
            "before:[.group_&]:p-4",
            "before:group-hover:p-4",
            "[.group_&]:before:p-4",
            "file:hover:p-4",
        ])
        .expect("lower pseudo-element nested selector variants");

    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let util = [&lowered.sheet];
    let layers = StyleLayers {
        utilities: &util,
        ..StyleLayers::EMPTY
    };

    let mut tree = ElementTree::new();
    let grp = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_class("group")
                .with_states(PseudoStateFlags::HOVER),
        )
        .unwrap();
    let item = tree
        .add_node(
            Some(grp),
            NodeFacts::new("div").with_classes(["before:[.group_&]:p-4", "before:group-hover:p-4"]),
        )
        .unwrap();
    let live_item = tree
        .add_node(
            Some(grp),
            NodeFacts::new("div").with_classes(["[.group_&]:before:p-4"]),
        )
        .unwrap();
    let file_item = tree
        .add_node(
            Some(grp),
            NodeFacts::new("input")
                .with_classes(["file:hover:p-4"])
                .with_states(PseudoStateFlags::HOVER),
        )
        .unwrap();
    let tree = Arc::new(tree);

    let dead_pe = Facts::in_tree(Arc::clone(&tree), item)
        .with_pseudo_element(Some(CascadePseudoElement::Before));
    let tr_dead =
        Resolve::resolve_layers_with_trace(&layers, &dead_pe, &Inherited::root(&env), None, &env)
            .unwrap();
    assert_eq!(tr_dead.computed_value("content"), "\"\"");
    assert_eq!(
        tr_dead.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );

    let live_pe = Facts::in_tree(Arc::clone(&tree), live_item)
        .with_pseudo_element(Some(CascadePseudoElement::Before));
    let tr_live =
        Resolve::resolve_layers_with_trace(&layers, &live_pe, &Inherited::root(&env), None, &env)
            .unwrap();
    assert_eq!(
        tr_live.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    assert_eq!(
        ds.lower_candidates(&["file:hover:p-4"])
            .expect("lower file:hover:p-4")
            .sheet
            .rule_count(),
        1
    );
    assert_eq!(
        ds.lower_candidates(&["before:[.group_&]:p-4"])
            .expect("lower before:[.group_&]:p-4")
            .sheet
            .rule_count(),
        1
    );
    assert_eq!(
        ds.lower_candidates(&["before:[:not(&)]:p-4"])
            .expect("lower before:[:not(&)]:p-4")
            .sheet
            .rule_count(),
        2
    );
    let _ = (tree, file_item);
}

#[test]
fn programmatic_custom_utility_ast_dos_bounds_and_iterative_drop() {
    // 1. 构造 20,000 层深嵌套 `AstNode` 与 20,000 节点宽数组：注册安全拒绝并迭代释放，无栈溢出。
    let mut deep_nodes = vec![AstNode::decl("color", "red")];
    for _ in 0..20_000 {
        deep_nodes = vec![AstNode::rule("&", deep_nodes)];
    }
    let mut ds = DesignSystem::new();
    ds.register_static_utility("probe-deep", deep_nodes);
    assert!(ds.compile_candidate("probe-deep").is_none());
    assert!(ds.lower_candidates(&["probe-deep"]).is_err());
    assert!(ds.lower_candidates(&["hover:probe-deep"]).is_err());
    assert_eq!(ds.lower_candidates(&["p-4"]).unwrap().sheet.rule_count(), 1);

    // 用合法 AST 覆盖后自动恢复正常编译。
    ds.register_static_utility("probe-deep", vec![AstNode::decl("color", "red")]);
    assert_eq!(
        ds.lower_candidates(&["probe-deep"])
            .unwrap()
            .sheet
            .rule_count(),
        1
    );

    // 用超预算宽 AST 覆盖先前合法工具时，旧条目必须被清除并报错。
    let wide_nodes: Vec<AstNode> = (0..5_000)
        .map(|i| AstNode::decl(format!("--p{i}"), "1"))
        .collect();
    ds.register_static_utility("probe-deep", wide_nodes);
    assert!(ds.compile_candidate("probe-deep").is_none());
    assert!(ds.lower_candidates(&["probe-deep"]).is_err());

    // 2. 构造 20,000 层 `Variant::Compound` 并安全迭代释放，无栈溢出。
    let mut v = Arc::new(Variant::Static {
        root: "hover".to_owned(),
    });
    for _ in 0..20_000 {
        v = Arc::new(Variant::Compound {
            root: "not".to_owned(),
            variant: v,
            modifier: None,
        });
    }
    drop(v);
}

#[test]
fn negated_and_malformed_arbitrary_at_rules_degrade_to_dead_branches_and_container_field() {
    let mut ds = DesignSystem::new();
    // 1. 非法/未知任意 at-rule（含 `not-[@media_only_screen]:`、顶层 `;`/`{` 注入等）退化为死分支，不毒化同批合法候选。
    let dead_candidates = [
        "not-[@media_only_screen]:p-4",
        "not-[@media(width>=1px)_and_(height>=1px)]:p-4",
        "not-[@supports(display:grid)_and_(color:red)]:p-4",
        "not-[@container(width>=1px)_and_(height>=1px)]:p-4",
        "not-[@container_sidebar_(width>=1px)_and_(height>=1px)]:p-4",
        "not-[@container_none_(width>=1px)]:p-4",
        "[@unknown_foo]:p-4",
        "not-[@media_]:p-4",
        "[@media_invalid_foo_bar]:p-4",
        "[@media_screen;foo]:p-4",
    ];
    for dead in dead_candidates {
        let single = ds
            .lower_candidates(&[dead])
            .expect("single invalid arbitrary at-rule must degrade to dead branch");
        assert_eq!(
            single.sheet.rule_count(),
            0,
            "expected dead arbitrary at-rule `{dead}` to emit 0 rules"
        );
    }
    let mut batch: Vec<&str> = dead_candidates.to_vec();
    batch.push("p-2");
    let lowered = ds.lower_candidates(&batch).expect(
        "invalid arbitrary at-rules must degrade to dead branches instead of aborting batch",
    );
    assert_eq!(lowered.sheet.rule_count(), 1);
    assert!(lowered.conflicts.is_empty());

    // 1a. 合法具名取反 `@container sidebar not (width>=1px)` 保留并按容器宽度求值。
    let lowered_named_not = ds
        .lower_candidates(&["not-[@container_sidebar_(width>=1px)]:p-4", "p-2"])
        .expect("valid named negated container query must lower cleanly");
    assert_eq!(lowered_named_not.sheet.rule_count(), 2);
    let mut narrow_tree = ElementTree::new();
    let narrow_host = narrow_tree
        .add_node(
            None,
            NodeFacts::new("div").with_container(
                ContainerTypeFact::Size,
                vec!["sidebar".to_owned()],
                Some((FixedPx::from_px_i32(0), FixedPx::from_px_i32(100))),
            ),
        )
        .unwrap();
    let narrow_child = narrow_tree
        .add_node(
            Some(narrow_host),
            NodeFacts::new("div")
                .with_class("not-[@container_sidebar_(width>=1px)]:p-4")
                .with_class("p-2"),
        )
        .unwrap();
    let named_env = tailwind_theme_env(Environment::full_cascade());
    let narrow_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&lowered_named_not.sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(Arc::new(narrow_tree), narrow_child),
        &Inherited::root(&named_env),
        None,
        &named_env,
    )
    .unwrap();
    assert_eq!(
        narrow_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // 1b. 函数形态 `not-[@container_sidebar(width>=1px)]:p-4`（`<general-enclosed>`）不中断批下沉且按 Kleene 三值逻辑恒不匹配。
    let lowered_ge = ds
        .lower_candidates(&["not-[@container_sidebar(width>=1px)]:p-4", "p-2"])
        .expect("general-enclosed container function must not abort lowering");
    let mut ge_tree = ElementTree::new();
    let ge_host = ge_tree
        .add_node(
            None,
            NodeFacts::new("div").with_container(
                ContainerTypeFact::Size,
                vec!["sidebar".to_owned()],
                Some((FixedPx::from_px_i32(500), FixedPx::from_px_i32(500))),
            ),
        )
        .unwrap();
    let ge_child = ge_tree
        .add_node(
            Some(ge_host),
            NodeFacts::new("div")
                .with_class("not-[@container_sidebar(width>=1px)]:p-4")
                .with_class("p-2"),
        )
        .unwrap();
    let ge_env = tailwind_theme_env(Environment::full_cascade());
    let ge_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&lowered_ge.sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(Arc::new(ge_tree), ge_child),
        &Inherited::root(&ge_env),
        None,
        &ge_env,
    )
    .unwrap();
    assert_eq!(
        ge_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(8))
    );

    // 2. 空 `[@media_]:p-4` 无条件生效；逗号列表 `[@media_invalid_foo,screen]:p-4` 仅保留合法 `@media screen`。
    let env = tailwind_theme_env(Environment::full_cascade());
    let uncond_facts = Facts::standalone(NodeFacts::new("div").with_class("[@media_]:p-4"));
    let tr_uncond = resolve_lowered(&["[@media_]:p-4"], &uncond_facts, &env);
    assert_eq!(
        tr_uncond.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    let partial_facts =
        Facts::standalone(NodeFacts::new("div").with_class("[@media_invalid_foo,screen]:p-4"));
    let tr_partial = resolve_lowered(&["[@media_invalid_foo,screen]:p-4"], &partial_facts, &env);
    assert_eq!(
        tr_partial.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // 3. `before:not-[@media_only_screen]:p-4` 保留外层 `::before { content: var(--tw-content); }`，裁剪死内层 `@media`。
    let lowered_before = ds
        .lower_candidates(&["before:not-[@media_only_screen]:p-4"])
        .expect("before + dead at-rule must preserve outer ::before content rule");
    assert_eq!(lowered_before.sheet.rule_count(), 1);

    // 4. `@container/field` 在 `CapabilityMatrix::CURRENT` 下端到端编译并匹配 `@md/field:p-4`。
    let lowered_field = ds
        .lower_candidates_checked(
            &["@container/field", "@md/field:p-4"],
            CapabilityMatrix::CURRENT,
        )
        .expect("@container/field must pass S01 CURRENT capability matrix");
    let mut tree = ElementTree::new();
    let host = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_class("@container/field")
                .with_container(
                    ContainerTypeFact::InlineSize,
                    vec!["field".to_owned()],
                    Some((FixedPx::from_px_i32(500), FixedPx::from_px_i32(200))),
                ),
        )
        .unwrap();
    let child = tree
        .add_node(
            Some(host),
            NodeFacts::new("div").with_class("@md/field:p-4"),
        )
        .unwrap();
    let tree = Arc::new(tree);
    let layers = StyleLayers {
        utilities: &[&lowered_field.sheet],
        ..StyleLayers::EMPTY
    };
    let s01_env = tailwind_theme_env(Environment::new());
    let host_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), host),
        &Inherited::root(&s01_env),
        None,
        &s01_env,
    )
    .unwrap();
    assert_eq!(host_tr.style.props.container_name.as_deref(), Some("field"));
    let child_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, child),
        &Inherited::from_parent(&host_tr.style),
        Some(&host_tr.style),
        &s01_env,
    )
    .unwrap();
    assert_eq!(
        child_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
}

#[test]
fn lowered_declarations_isolate_comment_hidden_braces_prevent_rule_injection_and_skip_invalid_conflicts()
 {
    let env = Environment::full_cascade();

    // 1. 注释隐藏花括号不得逃逸注入全局规则、`@property` 或通用 `!important` 规则（含 checked FULL_CASCADE）。
    let injection_candidates = [
        r#"[color:red/*"*/}div{padding-top:99px}.x{/*"*/]"#,
        r#"[color:red/*"*/}@property_--p{syntax:"<color>";inherits:false;initial-value:rgb(1,2,3)}.x{/*"*/]"#,
        r#"[color/*"*/}div{padding-top:99px}.x{/*"*/:red]"#,
        r#"p-[10px/*"*/}div{padding-top:99px}.x{/*"*/]"#,
        r#"p-[length:4px/*"*/}*{color:rgb(255,0,0)_!important}.x{/*"*/]"#,
    ];
    for cls in injection_candidates {
        let mut ds = DesignSystem::new();
        let lowered = ds
            .lower_candidates(&[cls])
            .expect("isolated lowering must not abort");
        assert_eq!(
            lowered.sheet.rule_count(),
            0,
            "injected candidate `{cls}` must produce 0 rules"
        );
        let layers = StyleLayers {
            utilities: &[&lowered.sheet],
            ..StyleLayers::EMPTY
        };
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div")),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(tr.computed_value("padding-top"), "0px");
        assert_eq!(tr.computed_value("color"), "rgb(0, 0, 0)");

        let mut ds_checked = DesignSystem::new();
        let checked = ds_checked
            .lower_candidates_checked(&[cls], CapabilityMatrix::FULL_CASCADE)
            .expect("FULL_CASCADE checked lowering must not abort");
        assert_eq!(checked.sheet.rule_count(), 0);
    }

    // 2. 单个注释隐藏孤立花括号的畸形候选不得中止同批其余合法候选（如 `p-4`）。
    let mut ds_batch = DesignSystem::new();
    let batch = ds_batch
        .lower_candidates(&[r#"[color:/*"*/}/*"*/]"#, "p-4"])
        .expect("malformed sibling must not abort valid p-4");
    assert_eq!(batch.sheet.rule_count(), 1);
    let batch_layers = StyleLayers {
        utilities: &[&batch.sheet],
        ..StyleLayers::EMPTY
    };
    let batch_env = tailwind_theme_env(Environment::full_cascade());
    let tr_batch = Resolve::resolve_layers_with_trace(
        &batch_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("p-4")),
        &Inherited::root(&batch_env),
        None,
        &batch_env,
    )
    .unwrap();
    assert_eq!(tr_batch.computed_value("padding-top"), "16px");

    // 3. 被构表期过滤掉的无效字面量声明（如 `p-[bogus]`）不得与合法 `p-4` 产生误报类冲突告警。
    let mut ds_conflict = DesignSystem::new();
    let lowered_conflict = ds_conflict
        .lower_candidates(&["p-[bogus]", "p-4"])
        .expect("lowering invalid literal alongside valid candidate must succeed");
    assert_eq!(lowered_conflict.sheet.rule_count(), 1);
    assert!(
        lowered_conflict.conflicts.is_empty(),
        "dropped invalid declaration must not emit conflict warning: {:?}",
        lowered_conflict.conflicts
    );
}

#[test]
fn lower_candidates_recovers_unterminated_theme_comment_preserves_valid_hoisted_property_and_bounds_ast_stack()
 {
    let env = tailwind_theme_env(Environment::full_cascade());

    // 1. 含未闭合注释/字符串/url/括号的任意值或变体候选仅丢弃坏候选，同批合法 `p-4` 完整存活。
    for bad in [
        "[color:theme(x,/*a)_theme(--spacing,c(*/))]",
        "[color:/*unterminated]",
        "[color:\"unterminated]",
        "[color:url(abc]",
        "[color:rgb(1_2_3]",
        "[@media_(min-width:/*)]:p-4",
    ] {
        let mut ds = DesignSystem::new();
        let lowered = ds
            .lower_candidates(&[bad, "p-4"])
            .unwrap_or_else(|e| panic!("unterminated candidate `{bad}` must not abort batch: {e}"));
        let layers = StyleLayers {
            utilities: &[&lowered.sheet],
            ..StyleLayers::EMPTY
        };
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class("p-4")),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(
            tr.computed_value("padding-top"),
            "16px",
            "p-4 must survive alongside malformed `{bad}`"
        );
    }

    // 2. 提升 `@property` 先验后覆写：后续无效重复注册绝不擦除先前有效注册，有效重复注册 O(1) 原位更新。
    let mut ds_prop = DesignSystem::new();
    ds_prop.register_static_utility(
        "prop-valid-then-invalid",
        vec![
            AstNode::at_root(vec![
                AstNode::at_rule(
                    "@property",
                    "--tw-probe-color",
                    vec![
                        AstNode::decl("syntax", "\"<color>\""),
                        AstNode::decl("inherits", "false"),
                        AstNode::decl("initial-value", "rgb(255, 0, 0)"),
                    ],
                ),
                AstNode::at_rule(
                    "@property",
                    "--tw-probe-color",
                    vec![
                        AstNode::decl("syntax", "\"<bogus>\""),
                        AstNode::decl("inherits", "false"),
                        AstNode::decl("initial-value", "rgb(0, 0, 255)"),
                    ],
                ),
                AstNode::at_rule(
                    "@property",
                    "--tw-probe-color",
                    vec![
                        AstNode::decl("syntax", "\"<color>\""),
                        AstNode::decl("initial-value", "rgb(0, 128, 0)"),
                    ],
                ),
                AstNode::at_rule(
                    "@property",
                    "--tw-probe-color",
                    vec![
                        AstNode::decl("syntax", "\"<color>\""),
                        AstNode::decl("inherits", "false"),
                        AstNode::decl("initial-value", "not-a-color"),
                    ],
                ),
            ]),
            AstNode::decl("color", "var(--tw-probe-color)"),
        ],
    );
    let lowered_keep = ds_prop
        .lower_candidates(&["prop-valid-then-invalid"])
        .expect("hoisted invalid duplicate must not abort");
    assert_eq!(lowered_keep.sheet.property_count(), 1);
    let tr_keep = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&lowered_keep.sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_class("prop-valid-then-invalid")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_keep.computed_value("color"), "rgb(255, 0, 0)");

    // 有效重复提升按最后一次有效注册覆盖，且不重复膨胀 `property_count()`。
    let mut ds_override = DesignSystem::new();
    ds_override.register_static_utility(
        "prop-valid-twice",
        vec![
            AstNode::at_root(vec![
                AstNode::at_rule(
                    "@property",
                    "--tw-probe-override",
                    vec![
                        AstNode::decl("syntax", "\"<color>\""),
                        AstNode::decl("inherits", "false"),
                        AstNode::decl("initial-value", "rgb(255, 0, 0)"),
                    ],
                ),
                AstNode::at_rule(
                    "@property",
                    "--tw-probe-override",
                    vec![
                        AstNode::decl("syntax", "\"<color>\""),
                        AstNode::decl("inherits", "false"),
                        AstNode::decl("initial-value", "rgb(0, 0, 255)"),
                    ],
                ),
            ]),
            AstNode::decl("color", "var(--tw-probe-override)"),
        ],
    );
    let lowered_over = ds_override.lower_candidates(&["prop-valid-twice"]).unwrap();
    assert_eq!(lowered_over.sheet.property_count(), 1);
    let tr_over = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&lowered_over.sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_class("prop-valid-twice")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_over.computed_value("color"), "rgb(0, 0, 255)");

    // 3. `AstNode::within_bounds` 在压栈前即拦截超宽兄弟与超深子树，辅助栈不超预算。
    let mut ds_wide = DesignSystem::new();
    let wide_children: Vec<AstNode> = (0..5_000)
        .map(|i| AstNode::decl(format!("--k{i}"), "1"))
        .collect();
    assert!(!AstNode::within_bounds(&wide_children, 64, 4_096));
    assert!(!AstNode::within_bounds(
        &[AstNode::rule("&", vec![AstNode::decl("color", "red")])],
        1,
        16,
    ));
    assert!(AstNode::within_bounds(
        &[AstNode::rule("&", vec![AstNode::decl("color", "red")])],
        2,
        2,
    ));
    ds_wide.register_static_utility("wide-dos", vec![AstNode::rule("&", wide_children)]);
    let err_wide = ds_wide.lower_candidates(&["wide-dos"]).unwrap_err();
    assert!(
        err_wide.to_string().contains("exceeds AST depth"),
        "expected AST node budget error for wide-dos, got {err_wide}"
    );
}

#[test]
fn lowered_candidates_preserve_outer_layer_order_when_inner_selector_or_at_rule_pruned() {
    let env = tailwind_theme_env(Environment::full_cascade());
    let eval_padding_top = |candidates: &[&str]| -> String {
        let mut node = NodeFacts::new("div");
        for &c in candidates {
            node = node.with_class(c);
        }
        resolve_lowered(candidates, &Facts::standalone(node), &env).computed_value("padding-top")
    };

    // 死选择器与无效内层 at-rule 剪枝前均须保留外层合法 `@layer` 声明顺序：
    // Tailwind 变体位序中全部 `@...` 任意变体均早于 `[div&]`，而 `[div:where(*)&]` 晚于 `[div&]`；
    // 若剪枝候选正确登记了 `@layer early`，则层序为 `early < late`，故 `late` 的 `p-2 = 8px` 胜出。
    for (label, pruned_first) in [
        (
            "dead double pseudo",
            "[@layer_early]:[&::before::after]:p-1",
        ),
        (
            "invalid inner container",
            "[@layer_early]:[@container_bogus]:p-1",
        ),
        ("unknown inner at-rule", "[@layer_early]:[@unknown_foo]:p-1"),
        (
            "invalid inner supports",
            "[@layer_early]:[@supports_bogus]:p-1",
        ),
        (
            "invalid inner starting-style",
            "[@layer_early]:[@starting-style_bogus]:p-1",
        ),
        (
            "pruned negated media",
            "[@layer_early]:not-[@media_only_screen]:p-1",
        ),
        ("empty :is() dead branch", "[@layer_early]:[&:is()]:p-1"),
        (
            "pseudo-element trailing hover",
            "[@layer_early]:[&::before:hover]:p-1",
        ),
        (
            "chained before after pseudo",
            "[@layer_early]:[&::before]:before:p-1",
        ),
    ] {
        let got = eval_padding_top(&[
            pruned_first,
            "[@layer_late]:[div&]:p-2",
            "[@layer_early]:[div:where(*)&]:p-3",
        ]);
        assert_eq!(
            got, "8px",
            "outer `@layer early` must precede `late`: {label}"
        );
    }

    // 嵌套层 `@layer a { @layer b { ... } }` 被内层死选择器剪枝时须同时登记 `a` 与 `a.b`，使 `a.c` 胜过 `a.b`。
    let nested_layer = eval_padding_top(&[
        "[@layer_a]:[@layer_b]:[&::before::after]:p-1",
        "[@layer_a.c]:[div&]:p-2",
        "[@layer_a.b]:[div:where(*)&]:p-3",
    ]);
    assert_eq!(
        nested_layer, "8px",
        "nested `@layer a.b` must precede `a.c`"
    );

    // 假 `@media` 门控外层 `@layer` 不得在当前环境激活 `gated`；非法外层 `@supports bogus` 不得泄漏内层 `@layer gated`。
    for (label, gated_first) in [
        (
            "false media + invalid container",
            "[@media_(max-width:0px)]:[@layer_gated]:[@container_bogus]:p-1",
        ),
        (
            "false media + dead selector",
            "[@media_(max-width:0px)]:[@layer_gated]:[&::before::after]:p-1",
        ),
        (
            "invalid outer supports",
            "[@supports_bogus]:[@layer_gated]:p-1",
        ),
    ] {
        let got = eval_padding_top(&[
            gated_first,
            "[@media_(min-width:1px)]:[@layer_mid]:[div&]:p-2",
            "[@media_(min-width:1px)]:[@layer_gated]:[div:where(*)&]:p-3",
        ]);
        assert_eq!(
            got, "12px",
            "gated/invalid outer prefix must not register `gated` before `mid`: {label}"
        );
    }

    // 负向对照：Tailwind 自身在变体应用阶段直接拒绝 `not-[&::before]` 并产出零 CSS，绝不可登记 `@layer early`。
    for (label, rejected) in [
        (
            "direct rejected variant",
            "[@layer_early]:not-[&::before]:p-1",
        ),
        (
            "dead selector before rejected variant",
            "[@layer_early]:[&::before::after]:not-[&::before]:p-1",
        ),
    ] {
        let got = eval_padding_top(&[
            rejected,
            "[@layer_late]:[div&]:p-2",
            "[@layer_early]:[div:where(*)&]:p-3",
        ]);
        assert_eq!(
            got, "12px",
            "rejected candidate must not declare `@layer early`: {label}"
        );
    }

    // `CapabilityMatrix::CURRENT` 仍严格拒绝含 `@layer` 的候选。
    let mut ds_cur = DesignSystem::new();
    assert!(
        ds_cur
            .lower_candidates_checked(
                &["[@layer_early]:[&::before::after]:p-1"],
                CapabilityMatrix::CURRENT,
            )
            .is_err()
    );
}

#[test]
fn lowered_candidates_defer_hoisted_properties_on_rejected_variants_only() {
    let env = Environment::full_cascade();
    let probe = Facts::standalone(NodeFacts::new("div"));

    // 1. Tailwind 在变体阶段直接拒绝的候选不得向样式表提升任何 `@property`（`--tw-content` / `--tw-shadow*`）。
    for rejected in [
        "before:not-[&::before]:p-4",
        "not-[&::before]:shadow-md",
        "[@layer_early]:not-[&::before]:shadow-md",
        "group-not-dark:shadow-md",
        "[@layer_early]:[&::before::after]:not-[&::before]:shadow-md",
    ] {
        let mut ds = DesignSystem::new();
        let lowered = ds.lower_candidates(&[rejected]).unwrap();
        assert_eq!(
            lowered.sheet.property_count(),
            0,
            "rejected candidate `{rejected}` must not hoist @property"
        );
        let tr = resolve_lowered(&[rejected], &probe, &env);
        assert_eq!(tr.computed_value("--tw-content"), "");
        assert_eq!(tr.computed_value("--tw-shadow"), "");
    }

    // 2. 未被 Tailwind 拒绝、仅在浏览器解析期被剪枝的候选须按 Tailwind 4.3.5 语义继续提升 `@property`。
    for pruned_but_emitted in [
        "[@layer_early]:[&::before::after]:shadow-md",
        "not-[@media_only_screen]:shadow-md",
        "[&::before::after]:shadow-md",
        "[@container_bogus]:shadow-md",
        "[@supports_bogus]:shadow-md",
    ] {
        let mut ds = DesignSystem::new();
        let lowered = ds.lower_candidates(&[pruned_but_emitted]).unwrap();
        assert!(
            lowered.sheet.property_count() > 0,
            "emitted-then-pruned candidate `{pruned_but_emitted}` must hoist @property"
        );
        let tr = resolve_lowered(&[pruned_but_emitted], &probe, &env);
        assert_eq!(tr.computed_value("--tw-shadow"), "0 0 #0000");
    }
    let tr_before_pruned = resolve_lowered(&["[&::before::after]:before:p-4"], &probe, &env);
    assert_eq!(tr_before_pruned.computed_value("--tw-content"), "\"\"");
}

#[test]
fn lowered_candidates_hoist_layers_after_dead_selectors_and_preserve_ast_source_order() {
    let env = tailwind_theme_env(Environment::full_cascade());
    let eval_padding_top = |ds: &mut DesignSystem, candidates: &[&str]| -> String {
        let mut node = NodeFacts::new("div");
        for &c in candidates {
            node = node.with_class(c);
        }
        let lowered = ds.lower_candidates(candidates).unwrap();
        let layers = StyleLayers {
            utilities: &[&lowered.sheet],
            ..StyleLayers::EMPTY
        };
        Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(node),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap()
        .computed_value("padding-top")
    };

    // 1. 非嵌套态失效选择器后接 `@layer` / `@media` 变体，外层提升的 `@layer` 仍按 Tailwind 4.3.5 顺序注册。
    for (label, hoisted_candidate) in [
        ("dead then layer", "[&::before::after]:[@layer_early]:p-1"),
        (
            "dead then true media then layer",
            "[&::before::after]:[@media_(min-width:1px)]:[@layer_early]:p-1",
        ),
        (
            "dead then layer then before",
            "[&::before::after]:[@layer_early]:before:p-1",
        ),
    ] {
        let mut ds = DesignSystem::new();
        let got = eval_padding_top(
            &mut ds,
            &[
                hoisted_candidate,
                "[@layer_late]:[div&]:p-2",
                "[@layer_early]:[div:where(*)&]:p-3",
            ],
        );
        assert_eq!(got, "8px", "expected `early < late` for {label}");
    }
    // `[&::before::after]:[@layer_early]:before:p-1` 同时提升 `--tw-content`。
    {
        let mut ds = DesignSystem::new();
        let lowered = ds
            .lower_candidates(&["[&::before::after]:[@layer_early]:before:p-1"])
            .unwrap();
        assert!(lowered.sheet.property_count() > 0);
    }

    // 2. 跨失效选择器的嵌套层 `a` -> `a.b` 均须注册，使 `a.b < a.c`。
    {
        let mut ds = DesignSystem::new();
        let got = eval_padding_top(
            &mut ds,
            &[
                "[@layer_a]:[&::before::after]:[@layer_b]:p-1",
                "[@layer_a.c]:[div&]:p-2",
                "[@layer_a.b]:[div:where(*)&]:p-3",
            ],
        );
        assert_eq!(got, "8px", "nested `@layer a.b` across dead selector");
    }

    // 3. 失效选择器后的假 `@media`、非法 `@supports` 或进入 `before:` 嵌套后的 `@layer` 不得激活。
    for (label, suppressed_candidate) in [
        (
            "dead then false media then layer",
            "[&::before::after]:[@media_(max-width:0px)]:[@layer_early]:p-1",
        ),
        (
            "dead then invalid supports then layer",
            "[&::before::after]:[@supports_bogus]:[@layer_early]:p-1",
        ),
        (
            "dead then before then layer",
            "[&::before::after]:before:[@layer_early]:p-1",
        ),
        (
            "before then dead then layer",
            "before:[&::before::after]:[@layer_early]:p-1",
        ),
        (
            "single pseudo then before then layer",
            "[&::before]:before:[@layer_early]:p-1",
        ),
    ] {
        let mut ds = DesignSystem::new();
        let got = eval_padding_top(
            &mut ds,
            &[
                suppressed_candidate,
                "[@layer_late]:[div&]:p-2",
                "[@layer_early]:[div:where(*)&]:p-3",
            ],
        );
        assert_eq!(
            got, "12px",
            "expected suppressed `early` (so `late < early`) for {label}"
        );
    }

    // 4. `[@layer_a]` 在非法 `@supports` 或嵌套死选择器之前仍正常注册 `a`，而其后的 `[@layer_b]` 不得注册 `a.b`。
    for (label, partial_candidate) in [
        (
            "dead + layer_a + invalid supports + layer_b",
            "[&::before::after]:[@layer_a]:[@supports_bogus]:[@layer_b]:p-1",
        ),
        (
            "before + layer_a + dead + layer_b",
            "before:[@layer_a]:[&::before::after]:[@layer_b]:p-1",
        ),
    ] {
        let mut ds = DesignSystem::new();
        let got_a = eval_padding_top(
            &mut ds,
            &[
                partial_candidate,
                "[@layer_z]:[div&]:p-2",
                "[@layer_a]:[div:where(*)&]:p-3",
            ],
        );
        assert_eq!(got_a, "8px", "expected `a < z` for {label}");

        let mut ds_b = DesignSystem::new();
        let got_ab = eval_padding_top(
            &mut ds_b,
            &[
                partial_candidate,
                "[@layer_a.c]:[div&]:p-2",
                "[@layer_a.b]:[div:where(*)&]:p-3",
            ],
        );
        assert_eq!(got_ab, "12px", "expected `a.b` NOT registered for {label}");
    }

    // 5. 自定义工具：无直接声明时 `[&::before::after]:my-layered` 提升 `@layer uinner`；
    //    有直接声明时 `[&::before::after]:u-decl-then-layer` 滞留于失效规则内，不得注册 `afterdecl`。
    {
        let mut ds = DesignSystem::new();
        ds.register_static_utility(
            "my-layered",
            vec![AstNode::at_rule(
                "@layer",
                "uinner",
                vec![AstNode::decl("padding-top", "4px")],
            )],
        );
        ds.register_static_utility(
            "u-decl-then-layer",
            vec![
                AstNode::decl("color", "red"),
                AstNode::at_rule(
                    "@layer",
                    "afterdecl",
                    vec![AstNode::decl("padding-top", "4px")],
                ),
            ],
        );
        let got_hoisted = eval_padding_top(
            &mut ds,
            &[
                "[&::before::after]:my-layered",
                "[@layer_late]:[div&]:p-2",
                "[@layer_uinner]:[div:where(*)&]:p-3",
            ],
        );
        assert_eq!(got_hoisted, "8px", "utility-internal @layer must hoist");

        let got_nested = eval_padding_top(
            &mut ds,
            &[
                "[&::before::after]:u-decl-then-layer",
                "[@layer_late]:[div&]:p-2",
                "[@layer_afterdecl]:[div:where(*)&]:p-3",
            ],
        );
        assert_eq!(
            got_nested, "12px",
            "utility @layer after direct decl must not hoist"
        );
    }

    // 6. AST 源码顺序保真：`before:my-ordered` 中存活规则 `@layer first` 先于被剪枝的 `@layer second`，
    //    因而层序严格为 `first < second`（绝不可因剪枝标记提前冲刷而反转为 `second < first`）。
    {
        let mut ds = DesignSystem::new();
        ds.register_static_utility(
            "my-ordered",
            vec![
                AstNode::at_rule("@layer", "first", vec![AstNode::decl("padding-top", "4px")]),
                AstNode::at_rule(
                    "@layer",
                    "second",
                    vec![AstNode::rule(
                        "&::before::after",
                        vec![AstNode::decl("padding-top", "8px")],
                    )],
                ),
            ],
        );
        let got = eval_padding_top(
            &mut ds,
            &[
                "before:my-ordered",
                "[@layer_second]:[div&]:p-2",
                "[@layer_first]:[div:where(*)&]:p-3",
            ],
        );
        assert_eq!(
            got, "8px",
            "exact AST order must register `first < second` so `second` (8px) beats `first` (12px)"
        );
    }
}

#[test]
fn lower_candidates_checked_current_marks_checked_and_validates_hoisted_properties() {
    use zenui_style::cascade::{CapabilityError, CapabilityStatus};

    // 1. Valid CURRENT Tailwind candidates (including group/peer structural wrappers & hoisted @property)
    //    lower through `SheetBuilder::for_lowered_rules_with_matrix(CURRENT)` and resolve under `Environment::new()`.
    let mut ds = DesignSystem::new();
    let lowered = ds
        .lower_candidates_checked(
            &["flex", "font-[700]", "group-hover:opacity-50", "rtl:p-4"],
            CapabilityMatrix::CURRENT,
        )
        .expect("valid CURRENT Tailwind candidates must lower cleanly");
    assert!(lowered.sheet.property_count() > 0);
    let env = tailwind_theme_env(Environment::new());
    let layers = StyleLayers {
        utilities: &[&lowered.sheet],
        ..StyleLayers::EMPTY
    };
    let tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(
            NodeFacts::new("view")
                .with_class("flex")
                .with_class("font-[700]"),
        ),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("CURRENT-lowered sheet must resolve cleanly under Environment::new()");
    assert_eq!(tr.computed_value("display"), "flex");
    assert_eq!(tr.computed_value("font-weight"), "700");

    // 2. A custom utility emitting a 3D hoisted `AtRoot @property` fails `lower_candidates_checked(..., CURRENT)`
    //    with `LowerError::Capability` instead of silently bypassing via FULL_CASCADE builder.
    let mut ds_bad = DesignSystem::new();
    ds_bad.register_static_utility(
        "bad-3d-prop",
        vec![
            AstNode::at_root(vec![AstNode::at_rule(
                "@property",
                "--bad-3d",
                vec![
                    AstNode::decl("syntax", "\"<transform-function>\""),
                    AstNode::decl("inherits", "false"),
                    AstNode::decl("initial-value", "rotateX(45deg)"),
                ],
            )]),
            AstNode::decl("display", "flex"),
        ],
    );
    let err = ds_bad
        .lower_candidates_checked(&["bad-3d-prop"], CapabilityMatrix::CURRENT)
        .expect_err("3D hoisted @property must be rejected by lower_candidates_checked(CURRENT)");
    assert!(
        matches!(
            err,
            crate::lower::LowerError::Capability(CapabilityError {
                status: CapabilityStatus::Unsupported { .. },
                ..
            })
        ),
        "expected LowerError::Capability(Unsupported), got {err:?}"
    );
}
