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
