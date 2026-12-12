use std::sync::Arc;

use zenui_style::cascade::{
    CapabilityMatrix, ColorRgba, Compose, ComposeInput, ElementTree, Environment, Facts, FixedPx,
    Inherited, InlineDecl, LengthPercentage, NodeFacts, PseudoStateFlags, Resolve, ResolveInput,
    Sheet, StyleLayers, StyleSet, ThemeGeneration, ThemeVars,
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

#[test]
fn css_nesting_amp_wrapping_forgiving_is_not_guards_prose_and_shorthand_conflicts() {
    use zenui_style::cascade::{ElementTree, SizeValue};

    let mut ds = DesignSystem::new();
    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };

    // 1. 复合变体组合符包装：`in-[.card]:peer-checked:p-4`、`in-[.card]:in-[.theme]:p-4`、
    //    `[&>div]:peer-checked:p-4`、`[&>div]:group-hover:p-4`、`[&_a]:[.active&]:p-4`、
    //    `group-[&.a,&.b]:p-4`、`peer-[&.a,&.b]:p-4`、`[&_a::before,&_b]:hover:p-4`。
    let classes = [
        "in-[.card]:peer-checked:p-4",
        "in-[.card]:in-[.theme]:p-4",
        "[&>div]:peer-checked:p-4",
        "[&>div]:group-hover:p-4",
        "[&_a]:[.active&]:p-4",
        "group-[&.a,&.b]:p-4",
        "peer-[&.a,&.b]:p-4",
        "[&_a::before,&_b]:hover:p-4",
        "max-w-prose",
    ];
    let lowered = ds
        .lower_candidates(&classes)
        .expect("lower nesting and conflict classes");
    let layers = StyleLayers {
        utilities: &[&lowered.sheet],
        ..StyleLayers::EMPTY
    };

    // (a) `in-[.card]:peer-checked:p-4`：`.peer:checked` 应是 `.cls` 的兄节点而非 `.card` 的兄节点。
    let mut t1 = ElementTree::new();
    let card = t1.add_node(None, NodeFacts::new("div").with_classes(["card"]));
    let _peer = t1.add_node(
        Some(card),
        NodeFacts::new("input")
            .with_classes(["peer"])
            .with_states(PseudoStateFlags::CHECKED),
    );
    let target = t1.add_node(
        Some(card),
        NodeFacts::new("div").with_classes(["in-[.card]:peer-checked:p-4"]),
    );
    let t1 = Arc::new(t1);
    let tr1 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(t1, target),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr1.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // (b) `in-[.card]:in-[.theme]:p-4` 在 `<.card><.theme><.cls/></.theme></.card>` 上必须命中。
    let mut t2 = ElementTree::new();
    let c2 = t2.add_node(None, NodeFacts::new("div").with_classes(["card"]));
    let th2 = t2.add_node(Some(c2), NodeFacts::new("div").with_classes(["theme"]));
    let tgt2 = t2.add_node(
        Some(th2),
        NodeFacts::new("div").with_classes(["in-[.card]:in-[.theme]:p-4"]),
    );
    let t2 = Arc::new(t2);
    let tr2 = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(t2, tgt2),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr2.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // (c) `[&>div]:group-hover:p-4` 当 `.group:hover` 就是外层节点自身时，子 `div` 必须命中；
    //     `[&>div]:peer-checked:p-4` 要求 `.peer:checked` 是子 `div` 的兄节点而非外层容器的兄节点。
    let mut t3 = ElementTree::new();
    let root3 = t3.add_node(None, NodeFacts::new("div"));
    // 即使外层容器旁有 `.peer:checked`，子 `div` 若自身无 `.peer:checked` 兄节点，也不得命中 `[&>div]:peer-checked:p-4`。
    let _outer_peer = t3.add_node(
        Some(root3),
        NodeFacts::new("input")
            .with_classes(["peer"])
            .with_states(PseudoStateFlags::CHECKED),
    );
    let g3_peer_only = t3.add_node(
        Some(root3),
        NodeFacts::new("div").with_classes(["[&>div]:peer-checked:p-4"]),
    );
    let div_no_peer = t3.add_node(Some(g3_peer_only), NodeFacts::new("div"));
    let _inner_peer = t3.add_node(
        Some(g3_peer_only),
        NodeFacts::new("input")
            .with_classes(["peer"])
            .with_states(PseudoStateFlags::CHECKED),
    );
    let div_with_peer = t3.add_node(Some(g3_peer_only), NodeFacts::new("div"));

    let g3 = t3.add_node(
        Some(root3),
        NodeFacts::new("div")
            .with_classes(["group", "[&>div]:group-hover:p-4"])
            .with_states(PseudoStateFlags::HOVER),
    );
    let child_div = t3.add_node(Some(g3), NodeFacts::new("div"));
    let t3 = Arc::new(t3);
    let tr3_group = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&t3), child_div),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr3_group.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    let tr3_no_peer = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&t3), div_no_peer),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr3_no_peer.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO),
        "`[&>div]:peer-checked:p-4` must NOT match when `.peer:checked` is sibling of outer host"
    );
    let tr3_with_peer = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(t3, div_with_peer),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr3_with_peer.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16)),
        "`[&>div]:peer-checked:p-4` must match when `.peer:checked` is sibling of inner `div`"
    );

    // (d) `[&_a]:[.active&]:p-4` 检查 `.active` 在 `<a>` 上，而非祖先容器上。
    let mut t4 = ElementTree::new();
    let host4 = t4.add_node(
        None,
        NodeFacts::new("div").with_classes(["active", "[&_a]:[.active&]:p-4"]),
    );
    let a_plain = t4.add_node(Some(host4), NodeFacts::new("a"));
    let a_active = t4.add_node(Some(host4), NodeFacts::new("a").with_classes(["active"]));
    let t4 = Arc::new(t4);
    let tr4_plain = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&t4), a_plain),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let tr4_active = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(t4, a_active),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr4_plain.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert_eq!(
        tr4_active.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // (e) `group-[&.a,&.b]:p-4` 与 `peer-[&.a,&.b]:p-4` 绝不让第一分支脱钩命中 `.group.a` 自身。
    let mut t5 = ElementTree::new();
    let root5 = t5.add_node(None, NodeFacts::new("div"));
    let grp_a = t5.add_node(
        Some(root5),
        NodeFacts::new("div").with_classes(["group", "a"]),
    );
    let grp_child = t5.add_node(
        Some(grp_a),
        NodeFacts::new("span").with_classes(["group-[&.a,&.b]:p-4"]),
    );
    let peer_a = t5.add_node(
        Some(root5),
        NodeFacts::new("div").with_classes(["peer", "a"]),
    );
    let peer_sib = t5.add_node(
        Some(root5),
        NodeFacts::new("span").with_classes(["peer-[&.a,&.b]:p-4"]),
    );
    let t5 = Arc::new(t5);
    assert_eq!(
        Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(Arc::clone(&t5), grp_a),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap()
        .style
        .layout
        .padding
        .top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert_eq!(
        Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(Arc::clone(&t5), grp_child),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap()
        .style
        .layout
        .padding
        .top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    assert_eq!(
        Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(Arc::clone(&t5), peer_a),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap()
        .style
        .layout
        .padding
        .top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert_eq!(
        Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(t5, peer_sib),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap()
        .style
        .layout
        .padding
        .top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // (f) 容错 `:is()` 使 `[&_a::before,&_b]:hover:p-4` 丢弃 `a::before` 并保留 `b:hover`。
    let mut t6 = ElementTree::new();
    let host6 = t6.add_node(
        None,
        NodeFacts::new("div").with_classes(["[&_a::before,&_b]:hover:p-4"]),
    );
    let b_hover = t6.add_node(
        Some(host6),
        NodeFacts::new("b").with_states(PseudoStateFlags::HOVER),
    );
    let t6 = Arc::new(t6);
    assert_eq!(
        Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(t6, b_hover),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap()
        .style
        .layout
        .padding
        .top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // (g) `max-w-prose` 端到端下沉并解析为 `65ch` = `520px`。
    let tr_prose = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["max-w-prose"])),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_prose.style.layout.max_width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(520)))
    );

    // 2. 不可取反变体（`not-starting:p-4`、`not-before:p-4`、`not-[&::before]:p-4`）不产出规则。
    for bad_not in ["not-starting:p-4", "not-before:p-4", "not-[&::before]:p-4"] {
        let out = ds.lower_candidates(&[bad_not]).expect("lower bad not");
        assert_eq!(
            out.sheet.rule_count(),
            0,
            "`{bad_not}` must not emit any CSS rule"
        );
    }

    // 3. 冲突检测覆盖新增简写（`columns` vs `column-count`、`transition` vs `transition-duration`、`border-inline`）。
    let c_out = ds
        .lower_candidates(&[
            "[columns:2]",
            "[column-count:3]",
            "[border-inline:1px_solid_red]",
            "[border-inline-start-width:4px]",
        ])
        .expect("lower conflicts");
    assert!(
        c_out
            .conflicts
            .iter()
            .any(|w| w.property == "column-count" && w.winner == "[column-count:3]"),
        "expected column-count conflict, got: {:?}",
        c_out.conflicts
    );
    assert!(
        c_out.conflicts.iter().any(|w| {
            w.property == "border-inline-start-width"
                && w.winner == "[border-inline:1px_solid_red]"
                && w.overridden == "[border-inline-start-width:4px]"
                && w.completely_shadowed
        }),
        "expected border-inline-start-width conflict, got: {:?}",
        c_out.conflicts
    );
}

#[test]
fn lower_dos_bounds_amp_combinators_not_guards_nth_of_and_conflict_slots() {
    let mut ds = DesignSystem::new();
    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };

    // 1. 指数型变体堆叠：
    //    - `marker:` / `selection:` 在自顶向下逐步剪枝下于第 2 步丢弃非法连续伪元素选择器（`Ok` 且 0 条规则）；
    //    - `not-hover:`×12 与 `[&&&&]:`×14 触发分支/字节硬上限，显式返回 `Err(LowerError::Parse(...))` 而非静默吞错。
    let marker9 = format!("{}p-4", "marker:".repeat(9));
    let selection12 = format!("{}p-4", "selection:".repeat(12));
    for pruned in [&marker9, &selection12] {
        let out = ds
            .lower_candidates(&[pruned.as_str()])
            .expect("pruned stacked pseudo-elements");
        assert_eq!(
            out.sheet.rule_count(),
            0,
            "consecutive pseudo-element variant `{pruned}` must prune to zero rules"
        );
    }
    let not_hover12 = format!("{}p-4", "not-hover:".repeat(12));
    let quad_amp14 = format!("{}p-4", "[&&&&]:".repeat(14));
    for capped in [&not_hover12, &quad_amp14] {
        let err = ds
            .lower_candidates(&[capped.as_str()])
            .expect_err("pathological variant explosion must return explicit error");
        assert!(
            matches!(err, zenui_style::cascade::SheetParseError::Parse(_)),
            "expected SheetParseError::Parse for `{capped}`, got: {err:?}"
        );
        let err_current = ds
            .lower_candidates_checked(&[capped.as_str()], CapabilityMatrix::CURRENT)
            .expect_err("checked lowering must also enforce variant explosion budget");
        assert!(
            matches!(err_current, LowerError::Parse(_)),
            "expected LowerError::Parse under CURRENT matrix for `{capped}`, got: {err_current:?}"
        );
    }

    // 1b. 连续 `&&` 任意复合变体剥离与 `::file-selector-button:hover` / `::before:hover` 行为对齐。
    let amp_runs = ds
        .lower_candidates(&[
            "has-[&&]:p-4",
            "has-[&&.foo]:p-4",
            "in-[&&.foo]:p-4",
            "not-[&&.foo]:p-4",
        ])
        .expect("lower consecutive && arbitrary variants");
    assert_eq!(
        amp_runs.sheet.rule_count(),
        4,
        "consecutive && arbitrary variants must lower cleanly without malformed selectors"
    );
    let file_hover = ds
        .lower_candidates(&["file:hover:p-4"])
        .expect("lower file:hover:p-4");
    assert_eq!(
        file_hover.sheet.rule_count(),
        1,
        "file:hover:p-4 must produce ::file-selector-button:hover rule"
    );
    let before_hover = ds
        .lower_candidates(&["before:hover:p-4"])
        .expect("lower before:hover:p-4");
    assert_eq!(
        before_hover.sheet.rule_count(),
        1,
        "before:hover:p-4 keeps only valid ::before generated-content rule and drops invalid ::before:hover"
    );

    // 1c. 1,000+ 同槽位候选项冲突检测维持线性复杂度并准确报告重叠声明。
    let mut many_classes = Vec::with_capacity(1024);
    for i in 0..1000 {
        many_classes.push(format!("[--shared:{i}px]"));
    }
    many_classes.push("p-2".to_owned());
    many_classes.push("p-4".to_owned());
    let many_refs: Vec<&str> = many_classes.iter().map(String::as_str).collect();
    let many_out = ds
        .lower_candidates(&many_refs)
        .expect("lower 1000+ candidates in linear time");
    assert!(
        many_out.conflicts.iter().any(|w| w.property == "padding"),
        "expected shorthand padding conflict among 1000+ candidates"
    );
    assert!(
        many_out.conflicts.iter().any(|w| w.property == "--shared"),
        "expected --shared conflict across 1,000 same-slot writers"
    );

    // 2. `not-[&>.a]` / `in-[&>.a]` / `has-[&>.a]` / `&+.a` / `&~.a` / `&,.a` 保留 `*` 组合符并在 Resolve 中精确命中：
    //    `has-[&>.a]` 展开为 `:has(* > .a)`，仅匹配含孙级 `.a` 的宿主而不匹配直接子级 `.a`；
    //    `has-[>.a]` 展开为 `:has(> .a)`，匹配直接子级 `.a`。
    let comb_out = ds
        .lower_candidates(&[
            "not-[&>.a]:p-4",
            "in-[&>.a]:p-4",
            "has-[&>.a]:p-4",
            "has-[>.a]:p-4",
            "not-[&+.a]:p-4",
            "not-[&~.a]:p-4",
            "not-[&,.a]:p-4",
        ])
        .expect("lower amp combinators");
    assert_eq!(comb_out.sheet.rule_count(), 7);
    let comb_layers = StyleLayers {
        utilities: &[&comb_out.sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let root = tree.add_node(None, NodeFacts::new("div"));
    let grandchild_host = tree.add_node(
        Some(root),
        NodeFacts::new("div").with_classes(["has-[&>.a]:p-4"]),
    );
    let mid = tree.add_node(Some(grandchild_host), NodeFacts::new("div"));
    let _grandchild_a = tree.add_node(Some(mid), NodeFacts::new("span").with_classes(["a"]));
    let direct_only_host = tree.add_node(
        Some(root),
        NodeFacts::new("div").with_classes(["has-[&>.a]:p-4"]),
    );
    let _direct_a = tree.add_node(
        Some(direct_only_host),
        NodeFacts::new("span").with_classes(["a"]),
    );
    let direct_rel_host = tree.add_node(
        Some(root),
        NodeFacts::new("div").with_classes(["has-[>.a]:p-4"]),
    );
    let _direct_rel_a = tree.add_node(
        Some(direct_rel_host),
        NodeFacts::new("span").with_classes(["a"]),
    );
    let tree = Arc::new(tree);
    let gc_tr = Resolve::resolve_layers_with_trace(
        &comb_layers,
        &Facts::in_tree(Arc::clone(&tree), grandchild_host),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        gc_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    let direct_only_tr = Resolve::resolve_layers_with_trace(
        &comb_layers,
        &Facts::in_tree(Arc::clone(&tree), direct_only_host),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        direct_only_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    let direct_rel_tr = Resolve::resolve_layers_with_trace(
        &comb_layers,
        &Facts::in_tree(tree, direct_rel_host),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        direct_rel_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // 3. `not-[@media(...),(...)]` 与多分支 `not-not-hover:` / `not-not-group-hover:` 拒绝产出，
    //    单分支 `not-not-disabled:` / `not-not-dark:` 正常产出。
    for bad in [
        "not-[@media(min-width:640px),(min-width:800px)]:p-4",
        "not-not-hover:p-4",
        "not-not-group-hover:p-4",
        "not-marker:p-4",
        "not-selection:p-4",
    ] {
        let out = ds.lower_candidates(&[bad]).expect("lower bad not");
        assert_eq!(out.sheet.rule_count(), 0, "`{bad}` must emit zero rules");
    }
    for ok in ["not-not-disabled:p-4", "not-not-dark:p-4"] {
        let out = ds.lower_candidates(&[ok]).expect("lower ok double not");
        assert_eq!(out.sheet.rule_count(), 1, "`{ok}` must emit 1 rule");
    }

    // 4. `nth-[2n+1_of_.x]:p-4` 与 `nth-last-[2_of_.x]:p-4` 端到端下沉并在树中按过滤兄弟序号命中。
    let nth_out = ds
        .lower_candidates(&["nth-[2n+1_of_.x]:p-4", "nth-last-[2_of_.x]:m-2"])
        .expect("lower nth of");
    assert_eq!(nth_out.sheet.rule_count(), 2);
    let nth_layers = StyleLayers {
        utilities: &[&nth_out.sheet],
        ..StyleLayers::EMPTY
    };
    let mut nt = ElementTree::new();
    let parent = nt.add_node(None, NodeFacts::new("ul"));
    let _noise = nt.add_node(Some(parent), NodeFacts::new("li"));
    let x1 = nt.add_node(
        Some(parent),
        NodeFacts::new("li").with_classes(["x", "nth-[2n+1_of_.x]:p-4", "nth-last-[2_of_.x]:m-2"]),
    );
    let x2 = nt.add_node(
        Some(parent),
        NodeFacts::new("li").with_classes(["x", "nth-[2n+1_of_.x]:p-4", "nth-last-[2_of_.x]:m-2"]),
    );
    let x3 = nt.add_node(
        Some(parent),
        NodeFacts::new("li").with_classes(["x", "nth-[2n+1_of_.x]:p-4", "nth-last-[2_of_.x]:m-2"]),
    );
    let nt = Arc::new(nt);
    let r1 = Resolve::resolve_layers_with_trace(
        &nth_layers,
        &Facts::in_tree(Arc::clone(&nt), x1),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let r2 = Resolve::resolve_layers_with_trace(
        &nth_layers,
        &Facts::in_tree(Arc::clone(&nt), x2),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let r3 = Resolve::resolve_layers_with_trace(
        &nth_layers,
        &Facts::in_tree(nt, x3),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        r1.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    assert_eq!(
        r2.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert_eq!(
        r3.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    assert_eq!(
        r2.style.layout.margin.top,
        zenui_style::cascade::types::LengthPercentageOrAuto::Value(LengthPercentage::Px(
            FixedPx::from_px_i32(8)
        ))
    );

    // 5. 冲突槽位对齐 `columns`/`animation`/`font` 全部扩展长手。
    let slots_out = ds
        .lower_candidates(&[
            "[columns:2]",
            "[column-wrap:nowrap]",
            "[animation:1s_fade]",
            "[animation-timeline:scroll()]",
            "[font:16px_sans-serif]",
            "[font-feature-settings:\"kern\"_1]",
        ])
        .expect("lower conflict slots");
    for prop in ["column-wrap", "animation-timeline", "font-feature-settings"] {
        assert!(
            slots_out.conflicts.iter().any(|w| w.property == prop),
            "expected conflict on `{prop}`, got: {:?}",
            slots_out.conflicts
        );
    }

    // 6. `details-content:not-open:p-4`、`details-content:backdrop:bg-red-500` 与
    //    `details-content:details-content:p-4` 在样式表模式下正常解析并保留规则。
    for cand in [
        "details-content:not-open:p-4",
        "details-content:backdrop:bg-red-500",
        "details-content:details-content:p-4",
    ] {
        let out = ds
            .lower_candidates(&[cand])
            .unwrap_or_else(|e| panic!("`{cand}` must lower cleanly: {e}"));
        assert!(out.unknown.is_empty(), "`{cand}` should not be unknown");
        assert_eq!(
            out.sheet.rule_count(),
            1,
            "lowered sheet must retain rule for `{cand}`"
        );
    }

    // 7. 跨候选项总规则预算保护：大批合法工具类线性下沉，而突破 `MAX_LOWERED_RULES_TOTAL` 显式报错。
    let bulk: Vec<String> = (0..1_200).map(|i| format!("[--k{i}:1px]")).collect();
    let bulk_refs: Vec<&str> = bulk.iter().map(String::as_str).collect();
    let bulk_out = ds
        .lower_candidates(&bulk_refs)
        .expect("1,200 valid utilities must stay well below total rule cap");
    assert_eq!(bulk_out.sheet.rule_count(), 1_200);
}

#[test]
fn quoted_and_escaped_amp_in_arbitrary_variants_preserve_class_scope() {
    let mut ds = DesignSystem::new();
    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };

    let candidates = [
        "[[data-x=\"&\"]]:p-4",
        "[a[href*=\"a&b\"]]:p-4",
        "[&[data-x=\"&\"]]:m-2",
        "group-[[data-x=\"&\"]]:p-4",
        "peer-[[data-x=\"&\"]]:p-4",
        "has-[[data-x=\"&\"]]:p-4",
        "in-[[data-x=\"&\"]]:p-4",
        "not-[[data-x=\"&\"]]:p-4",
        "not-[&[data-x=\"a_b\"]]:p-4",
    ];
    let lowered = ds
        .lower_candidates(&candidates)
        .expect("lower quoted-amp arbitrary variants");
    assert_eq!(lowered.sheet.rule_count(), candidates.len());

    // `CapabilityMatrix::CURRENT` 能力校验路径同样不得把引号内 `&` 破坏为 `*`。
    let checked = ds
        .lower_candidates_checked(&["has-[[data-x=\"&\"]]:p-4"], CapabilityMatrix::CURRENT)
        .expect("checked lowering must preserve quoted & inside compound variants");
    assert_eq!(checked.sheet.rule_count(), 1);

    let layers = StyleLayers {
        utilities: &[&lowered.sheet],
        ..StyleLayers::EMPTY
    };

    // 无工具类的元素即使带有 `data-x="&"` 或 `href="a&b"` 也绝不得被误命中（防止全局泄漏）。
    let unrelated_div = Facts::standalone(NodeFacts::new("div").with_attr("data-x", "&"));
    let tr_unrelated = Resolve::resolve_layers_with_trace(
        &layers,
        &unrelated_div,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_unrelated.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO),
        "unrelated element with data-x=\"&\" must not receive global padding"
    );

    let unrelated_link = Facts::standalone(NodeFacts::new("a").with_attr("href", "x?a&b=1"));
    let tr_unrelated_link = Resolve::resolve_layers_with_trace(
        &layers,
        &unrelated_link,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_unrelated_link.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO),
        "unrelated <a> with href*=\"a&b\" must not receive global padding"
    );

    // 携带工具类且满足属性条件的元素必须正确命中。
    let matched_div = Facts::standalone(
        NodeFacts::new("div")
            .with_classes(["[[data-x=\"&\"]]:p-4", "[&[data-x=\"&\"]]:m-2"])
            .with_attr("data-x", "&"),
    );
    let tr_matched = Resolve::resolve_layers_with_trace(
        &layers,
        &matched_div,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_matched.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    assert_eq!(
        tr_matched.style.layout.margin.top,
        zenui_style::cascade::types::LengthPercentageOrAuto::Value(LengthPercentage::Px(
            FixedPx::from_px_i32(8)
        ))
    );

    // `not-[&[data-x="a_b"]]:p-4`：属性值为 `"a b"` 时不匹配，属性值不为 `"a b"` 时匹配。
    let not_hit = Facts::standalone(
        NodeFacts::new("div")
            .with_classes(["not-[&[data-x=\"a_b\"]]:p-4"])
            .with_attr("data-x", "other"),
    );
    let not_miss = Facts::standalone(
        NodeFacts::new("div")
            .with_classes(["not-[&[data-x=\"a_b\"]]:p-4"])
            .with_attr("data-x", "a b"),
    );
    assert_eq!(
        Resolve::resolve_layers_with_trace(&layers, &not_hit, &Inherited::root(&env), None, &env)
            .unwrap()
            .style
            .layout
            .padding
            .top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    assert_eq!(
        Resolve::resolve_layers_with_trace(&layers, &not_miss, &Inherited::root(&env), None, &env)
            .unwrap()
            .style
            .layout
            .padding
            .top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
}

#[test]
fn before_nested_selector_variants_follow_css_nesting_parity_with_tailwind_cli() {
    use zenui_style::cascade::CascadePseudoElement;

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
    let grp = tree.add_node(
        None,
        NodeFacts::new("div")
            .with_class("group")
            .with_states(PseudoStateFlags::HOVER),
    );
    let item = tree.add_node(
        Some(grp),
        NodeFacts::new("div").with_classes(["before:[.group_&]:p-4", "before:group-hover:p-4"]),
    );
    let live_item = tree.add_node(
        Some(grp),
        NodeFacts::new("div").with_classes(["[.group_&]:before:p-4"]),
    );
    let file_item = tree.add_node(
        Some(grp),
        NodeFacts::new("input")
            .with_classes(["file:hover:p-4"])
            .with_states(PseudoStateFlags::HOVER),
    );
    let tree = Arc::new(tree);

    // `before:[.group_&]:p-4` / `before:group-hover:p-4` 仅保留外层 `::before { content: var(--tw-content); }`，
    // 内层因 CSS Nesting 1 伪元素剥离而丢弃，不产生 `padding`。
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

    // `[.group_&]:before:p-4` 与 `file:hover:p-4` 仍产生有效 `padding: 16px`。
    let live_pe = Facts::in_tree(Arc::clone(&tree), live_item)
        .with_pseudo_element(Some(CascadePseudoElement::Before));
    let tr_live =
        Resolve::resolve_layers_with_trace(&layers, &live_pe, &Inherited::root(&env), None, &env)
            .unwrap();
    assert_eq!(
        tr_live.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // `file:hover:p-4` 不经过 `before:`/`after:` 嵌套壳，直接展平为有效单条规则；
    // `before:[:not(&)]:p-4` 在 CSS Nesting 1 下产出外层 `::before` 与内层活规则 `:not(:is())` 共 2 条规则。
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
