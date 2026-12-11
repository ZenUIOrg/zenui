use std::sync::Arc;

use zenui_style::cascade::{
    CapabilityMatrix, ColorRgba, Compose, ComposeInput, Environment, Facts, FixedPx, Inherited,
    InlineDecl, LengthPercentage, NodeFacts, PseudoStateFlags, Resolve, ResolveInput, Sheet,
    StyleLayers, StyleSet, ThemeGeneration, ThemeVars,
};

use super::{ClassConflictWarning, LowerError, css_escape_ident};
use crate::utility::DesignSystem;

#[test]
fn css_escape_ident_matches_w3c_cssom_and_tailwind() {
    assert_eq!(css_escape_ident("p-4"), "p-4");
    assert_eq!(css_escape_ident("2xl:p-4"), r"\32 xl\:p-4");
    assert_eq!(css_escape_ident("-m-4"), "-m-4");
    assert_eq!(css_escape_ident("-1"), r"-\31 ");
    assert_eq!(css_escape_ident("-"), r"\-");
    assert_eq!(css_escape_ident("**:p-4"), r"\*\*\:p-4");
    assert_eq!(
        css_escape_ident("[&::before]:content-['x']"),
        r"\[\&\:\:before\]\:content-\[\'x\'\]"
    );
    assert_eq!(css_escape_ident("@md/sidebar:p-4"), r"\@md\/sidebar\:p-4");
}

#[test]
fn lowers_and_resolves_variants_important_and_hover_before() {
    let mut ds = DesignSystem::new();
    let lowered = ds
        .lower_candidates(&[
            "p-4",
            "hover:p-6",
            "not-hover:p-2",
            "dark:p-8",
            "unknown-hook",
        ])
        .expect("lowering should succeed");
    assert_eq!(lowered.unknown, vec!["unknown-hook".to_owned()]);
    assert!(lowered.sheet.rule_count() >= 5);

    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    let base_env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let util_sheets = [&lowered.sheet];
    let layers = StyleLayers {
        utilities: &util_sheets,
        ..StyleLayers::EMPTY
    };

    // 非 hover 态：`not-hover:p-2` (0,2,0) 胜过 `p-4` (0,1,0)。
    let mut probe = NodeFacts::new("div").with_classes(["p-4", "hover:p-6", "not-hover:p-2"]);
    let trace = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(probe.clone()),
        &Inherited::root(&base_env),
        None,
        &base_env,
    )
    .expect("resolve should succeed");
    assert_eq!(
        trace.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(8))
    );
    assert_eq!(
        trace
            .properties
            .get("padding-top")
            .and_then(|p| p.winner.as_deref()),
        Some("not-hover:p-2")
    );

    // hover 态：`hover:p-6` 胜出。
    probe.states = PseudoStateFlags::HOVER;
    let hover_trace = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(probe),
        &Inherited::root(&base_env),
        None,
        &base_env,
    )
    .expect("resolve should succeed");
    assert_eq!(
        hover_trace.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(24))
    );
    assert_eq!(
        hover_trace
            .properties
            .get("padding-top")
            .and_then(|p| p.winner.as_deref()),
        Some("hover:p-6")
    );
}

#[test]
fn hoists_only_emitted_at_root_properties() {
    let mut ds = DesignSystem::new();
    let plain = ds.lower_candidates(&["p-4"]).expect("lower p-4");
    assert_eq!(plain.sheet.property_count(), 0);

    // `ring-offset-2` 在 Tailwind 4.3.5 中不发射任何 `AtRoot` `@property`，因此
    // 未注册的 `--tw-ring-offset-color` 会触发 IACVT；绝不可全局注入全部 127 个 `@property`。
    let ring = ds
        .lower_candidates(&["ring-offset-2"])
        .expect("lower ring-offset-2");
    assert_eq!(ring.sheet.property_count(), 0);

    // `shadow-md` 仅提升自身 `AtRoot` 声明的阴影/描边环 `@property`（约十余项，远小于全表 127 项）。
    let shadow = ds
        .lower_candidates(&["shadow-md"])
        .expect("lower shadow-md");
    assert!(shadow.sheet.property_count() > 0);
    assert!(shadow.sheet.property_count() < 20);
}

#[test]
fn checked_lowering_enforces_current_capability_matrix_and_prunes_dead_supports() {
    let mut ds = DesignSystem::new();
    let ok = ds
        .lower_candidates_checked(
            &["flex", "p-4", "hover:opacity-50", "card"],
            CapabilityMatrix::CURRENT,
        )
        .expect("supported S01 classes should pass CURRENT");
    assert_eq!(ok.unknown, vec!["card".to_owned()]);
    assert!(ok.sheet.rule_count() >= 3);

    let pruned = ds
        .lower_candidates_checked(
            &["supports-[backdrop-filter:blur(4px)]:p-4"],
            CapabilityMatrix::CURRENT,
        )
        .expect("dead @supports branch should be pruned cleanly");
    assert!(pruned.unknown.is_empty());
    assert_eq!(pruned.sheet.rule_count(), 0);

    let err = ds
        .lower_candidates_checked(&["before:block"], CapabilityMatrix::CURRENT)
        .expect_err("before: must be rejected under CURRENT");
    assert!(matches!(err, LowerError::Capability(_)));
}

#[test]
fn detects_real_conflicts_and_suppresses_compositional_and_different_variants() {
    let mut ds = DesignSystem::new();

    // 1. 直接冲突：`p-4` 被 `p-6` 完全覆盖。
    let dup_pad = ds.lower_candidates(&["p-4", "p-6"]).expect("lower");
    assert_eq!(
        dup_pad.conflicts,
        vec![ClassConflictWarning {
            property: "padding".to_owned(),
            winner: "p-6".to_owned(),
            overridden: "p-4".to_owned(),
            variants: Vec::new(),
            completely_shadowed: true,
        }]
    );

    // 2. 同变体不同书写顺序（`hover:dark:` vs `dark:hover:`）规范化后检出冲突。
    let reordered_var = ds
        .lower_candidates(&["hover:dark:p-4", "dark:hover:p-6"])
        .expect("lower");
    assert_eq!(reordered_var.conflicts.len(), 1);
    assert_eq!(reordered_var.conflicts[0].variants, vec!["dark", "hover"]);

    // 3. `!important` 反转胜者：`p-4!` 覆盖 `p-6`。
    let imp = ds.lower_candidates(&["p-4!", "p-6"]).expect("lower");
    assert_eq!(imp.conflicts.len(), 1);
    assert_eq!(imp.conflicts[0].winner, "p-4!");
    assert_eq!(imp.conflicts[0].overridden, "p-6");

    // 4. 部分覆盖：`text-sm` (`font-size` + `line-height`) 与 `leading-tight` (`--tw-leading` + `line-height`)。
    let partial = ds
        .lower_candidates(&["text-sm", "leading-tight"])
        .expect("lower");
    assert_eq!(partial.conflicts.len(), 1);
    assert_eq!(partial.conflicts[0].property, "line-height");
    assert!(!partial.conflicts[0].completely_shadowed);

    // 5. 不同变体集合不告警。
    let diff_var = ds.lower_candidates(&["p-4", "hover:p-6"]).expect("lower");
    assert!(diff_var.conflicts.is_empty());

    // 6. `--tw-*` 组合模板（`blur-sm brightness-50`、`shadow-md inset-shadow-sm`、`before:block before:w-4`）不误报。
    let filter_chain = ds
        .lower_candidates(&["blur-sm", "brightness-50"])
        .expect("lower");
    assert!(filter_chain.conflicts.is_empty());

    let shadow_chain = ds
        .lower_candidates(&["shadow-md", "inset-shadow-sm"])
        .expect("lower");
    assert!(shadow_chain.conflicts.is_empty());

    let before_pair = ds
        .lower_candidates(&["before:block", "before:w-4"])
        .expect("lower");
    assert!(before_pair.conflicts.is_empty());

    // 7. 自回退（`bg-red-500/50`）与方向相关逻辑/物理对（`ps-2 pl-4`）不误报。
    let self_fallback = ds
        .lower_candidates(&["bg-red-500/50", "ps-2", "pl-4"])
        .expect("lower");
    assert!(self_fallback.conflicts.is_empty());
}

#[test]
fn integrates_with_compose_style_set_and_resolve_stage() {
    let mut ds = DesignSystem::new();
    let lowered = ds
        .lower_candidates_checked(&["p-4", "bg-red-500"], CapabilityMatrix::CURRENT)
        .expect("checked lower");
    let sheet_ref = Sheet::try_intern_compiled(lowered.sheet).expect("intern compiled sheet");
    let inline_decls = InlineDecl::parse_css("padding-left: 6px;", CapabilityMatrix::CURRENT)
        .expect("parse inline decl");
    let set: StyleSet = Compose::run(
        ComposeInput::new()
            .with_caller(sheet_ref)
            .with_inline_decls(inline_decls),
    )
    .expect("compose style set");

    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    theme
        .insert("--color-red-500", "oklch(0.637 0.237 25.331)")
        .unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::default()
    };
    let node = NodeFacts::new("view").with_classes(["p-4", "bg-red-500"]);
    let facts = Facts::standalone(node);
    let inherited = Inherited::root(&env);

    let style = Resolve::run(ResolveInput::new(
        set,
        &facts,
        &inherited,
        &env,
        ThemeGeneration::new(1),
    ))
    .expect("resolve stage");

    assert_eq!(
        style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    assert_eq!(
        style.layout.padding.left,
        LengthPercentage::Px(FixedPx::from_px_i32(6))
    );
    assert_ne!(style.paint.background_color, ColorRgba::TRANSPARENT);
}

#[test]
fn not_compound_hover_emits_de_morgan_branches_and_matches_under_hover_none() {
    use zenui_style::cascade::{ElementTree, HoverPref};

    let mut ds = DesignSystem::new();
    let classes = [
        "not-group-hover:p-4",
        "not-peer-hover:p-4",
        "not-in-hover:p-4",
        "not-has-hover:p-4",
        "not-group-hover/card:p-4",
    ];
    let lowered = ds
        .lower_candidates(&classes)
        .expect("all not-*-hover variants should lower cleanly");
    // 每个 `not-*-hover:` 均产出 De Morgan 双分支（共 10 条规则）。
    assert_eq!(lowered.sheet.rule_count(), 10);

    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    let hover_none_env = Environment {
        theme_vars: Arc::new(theme.clone()),
        hover: HoverPref::None,
        ..Environment::full_cascade()
    };
    let hover_yes_env = Environment {
        theme_vars: Arc::new(theme),
        hover: HoverPref::Hover,
        ..Environment::full_cascade()
    };

    // 即使 `.group` 处于 `:hover`，在 `@media not (hover: hover)` 触屏环境下第二分支仍命中！
    let mut tree = ElementTree::new();
    let mut grp = NodeFacts::new("div").with_classes(["group"]);
    grp.states = PseudoStateFlags::HOVER;
    let g_id = tree.add_node(None, grp);
    let c_id = tree.add_node(
        Some(g_id),
        NodeFacts::new("div").with_classes(["not-group-hover:p-4"]),
    );
    let tree = Arc::new(tree);
    let util = [&lowered.sheet];
    let layers = StyleLayers {
        utilities: &util,
        ..StyleLayers::EMPTY
    };

    let tr_none = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), c_id),
        &Inherited::root(&hover_none_env),
        None,
        &hover_none_env,
    )
    .unwrap();
    assert_eq!(
        tr_none.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // 而在 `(hover: hover)` 桌面环境下且 `.group:hover` 为真时，两分支均不命中。
    let tr_yes = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), c_id),
        &Inherited::root(&hover_yes_env),
        None,
        &hover_yes_env,
    )
    .unwrap();
    assert_eq!(
        tr_yes.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
}

#[test]
fn marker_emits_all_four_rules_and_relative_has_in_substitutes_universal() {
    use zenui_style::cascade::ElementTree;

    let mut ds = DesignSystem::new();
    let marker = ds
        .lower_candidates(&["marker:text-red-500"])
        .expect("marker should lower");
    assert_eq!(marker.sheet.rule_count(), 4);

    // `has-[>div>&]:p-4` 将相对选择器中的 `&` 替换为 `*`，而不是候选类名自身。
    let rel = ds
        .lower_candidates(&["has-[>div>&]:p-4", "in-[>&]:p-4"])
        .expect("relative arbitrary has/in should lower cleanly");
    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };

    let mut tree = ElementTree::new();
    let host = tree.add_node(
        None,
        NodeFacts::new("section").with_classes(["has-[>div>&]:p-4"]),
    );
    let child_div = tree.add_node(Some(host), NodeFacts::new("div"));
    let _grandchild = tree.add_node(Some(child_div), NodeFacts::new("span"));
    let tree = Arc::new(tree);
    let util = [&rel.sheet];
    let tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &util,
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(tree, host),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
}

#[test]
fn pseudo_element_outer_variants_preserve_content_level_and_recover_invalid_branches() {
    use zenui_style::cascade::CascadePseudoElement;

    let mut ds = DesignSystem::new();
    let lowered = ds
        .lower_candidates(&[
            "before:md:p-4",
            "before:hover:p-4",
            "before:group-hover:p-4",
            "before:not-hover:p-4",
            "selection:hover:bg-red-500",
            "marker:hover:text-red-500",
        ])
        .expect("pseudo-element-outer variant chains must not abort lower_candidates");

    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    // 移动端宽度（< 48rem = 768px）：`before:md:p-4` 的 `content: var(--tw-content)` 在 `@media` 外生效，
    // 而 `padding` 仅在 >= 768px 时生效。
    let mobile_env = Environment {
        viewport_width: FixedPx::from_px_i32(375),
        theme_vars: Arc::new(theme.clone()),
        ..Environment::full_cascade()
    };
    let desktop_env = Environment {
        viewport_width: FixedPx::from_px_i32(1024),
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let util = [&lowered.sheet];
    let layers = StyleLayers {
        utilities: &util,
        ..StyleLayers::EMPTY
    };
    let node = NodeFacts::new("div").with_classes(["before:md:p-4"]);
    let pe_facts = Facts::standalone(node).with_pseudo_element(Some(CascadePseudoElement::Before));

    let mobile_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &pe_facts,
        &Inherited::root(&mobile_env),
        None,
        &mobile_env,
    )
    .unwrap();
    assert_eq!(mobile_tr.computed_value("content"), "\"\"");
    assert_eq!(
        mobile_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );

    let desktop_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &pe_facts,
        &Inherited::root(&desktop_env),
        None,
        &desktop_env,
    )
    .unwrap();
    assert_eq!(desktop_tr.computed_value("content"), "\"\"");
    assert_eq!(
        desktop_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
}

#[test]
fn conflict_detection_distinguishes_variant_order_and_expands_same_axis_shorthands() {
    let mut ds = DesignSystem::new();

    // 非交换变体顺序：`*:hover:p-4` 与 `hover:*:p-2` 选择器语义不同，绝不误报冲突。
    let non_comm = ds
        .lower_candidates(&["*:hover:p-4", "hover:*:p-2"])
        .expect("lower");
    assert!(non_comm.conflicts.is_empty());

    // 同轴简写与长手：`p-4` 与 `pt-2` 冲突于 `padding-top`（部分覆盖）。
    let pad_overlap = ds.lower_candidates(&["p-4", "pt-2"]).expect("lower");
    assert_eq!(
        pad_overlap.conflicts,
        vec![ClassConflictWarning {
            property: "padding-top".to_owned(),
            winner: "pt-2".to_owned(),
            overridden: "p-4".to_owned(),
            variants: Vec::new(),
            completely_shadowed: false,
        }]
    );

    // 逻辑简写与逻辑长手：`px-4` (`padding-inline`) 与 `ps-2` (`padding-inline-start`) 冲突于 `padding-inline-start`。
    let logical_overlap = ds.lower_candidates(&["px-4", "ps-2"]).expect("lower");
    assert_eq!(
        logical_overlap.conflicts,
        vec![ClassConflictWarning {
            property: "padding-inline-start".to_owned(),
            winner: "ps-2".to_owned(),
            overridden: "px-4".to_owned(),
            variants: Vec::new(),
            completely_shadowed: false,
        }]
    );
}

#[test]
fn comma_arbitrary_variant_wraps_parent_in_is_and_before_hover_keeps_base_content() {
    use zenui_style::cascade::{
        CascadePseudoElement, ElementTree, Environment, Facts, Inherited, LengthPercentage,
        NodeFacts, PseudoStateFlags, Resolve, StyleLayers, ThemeVars,
    };

    let mut ds = DesignSystem::new();
    let lowered = ds
        .lower_candidates(&[
            "[&_a,&_b]:hover:p-4",
            "[&_a,&_b]:before:p-4",
            "before:hover:p-4",
        ])
        .expect("lower");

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

    // 构建包含未悬停/已悬停 `<a>` 与 `<b>` 的元素树，验证顶层逗号列表经 `:is(...)` 包裹后
    // 未悬停的 `<a>` 绝不误命中 `[&_a,&_b]:hover:p-4`，也不误命中 `[&_a,&_b]:before:p-4`。
    let mut tree = ElementTree::new();
    let parent = tree.add_node(
        None,
        NodeFacts::new("div").with_classes([
            "[&_a,&_b]:hover:p-4",
            "[&_a,&_b]:before:p-4",
            "before:hover:p-4",
        ]),
    );
    let a_idle = tree.add_node(Some(parent), NodeFacts::new("a"));
    let a_hover = tree.add_node(
        Some(parent),
        NodeFacts::new("a").with_states(PseudoStateFlags::HOVER),
    );
    let b_idle = tree.add_node(Some(parent), NodeFacts::new("b"));
    let b_hover = tree.add_node(
        Some(parent),
        NodeFacts::new("b").with_states(PseudoStateFlags::HOVER),
    );
    let tree = Arc::new(tree);

    let tr_a_idle = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), a_idle),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_a_idle.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO),
        "unhovered <a> must not match [&_a,&_b]:hover:p-4 or [&_a,&_b]:before:p-4"
    );

    let tr_a_hover = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), a_hover),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_a_hover.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    let tr_b_idle = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), b_idle),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_b_idle.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );

    let tr_b_hover = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), b_hover),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_b_hover.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    let tr_a_before = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), a_idle)
            .with_pseudo_element(Some(CascadePseudoElement::Before)),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_a_before.computed_value("content"), "\"\"");
    assert_eq!(
        tr_a_before.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // `before:hover:p-4` 外层 `::before` 声明的 `content: var(--tw-content)` 必须独立保留，
    // 即使内层 `::before:hover` 无效被裁减也不丢失。
    let tr_before_hover = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, parent).with_pseudo_element(Some(CascadePseudoElement::Before)),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_before_hover.computed_value("content"), "\"\"");
}
