use std::sync::Arc;

use zenui_style::cascade::{
    CascadePseudoElement, ColorSchemePref, ElementTree, Environment, Facts, FixedPx, HoverPref,
    Inherited, LengthPercentage, NodeFacts, PseudoStateFlags, Resolve, StyleLayers, ThemeVars,
};

use crate::order::AstNode;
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
