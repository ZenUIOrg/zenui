//! `DesignSystem::zenui`、`lower_candidates_with_defaults` 与内置标记类的 Phase 1 测试。

use std::sync::Arc;

use zenui_style::cascade::{
    BuiltinAnimationVal, CapabilityMatrix, ColorRgba, Environment, Facts, FixedPx, Inherited,
    LengthPercentage, NodeFacts, PropertyId, Resolve, StyleLayers, TransitionPropertyMask,
};
use zenui_style::theme::{Theme, ZENUI_COLOR_TOKENS};
use zenui_style::token::{ColorToken, TokenId, TokenValue};

use crate::utility::DesignSystem;
use crate::{default_theme_vars, is_builtin_marker_class};

#[test]
fn zenui_design_system_lowers_all_semantic_color_tokens_and_opacity_modifiers() {
    let mut ds = DesignSystem::zenui();
    for &(token, var_name) in ZENUI_COLOR_TOKENS {
        let slug = var_name
            .strip_prefix("--color-")
            .expect("semantic color var starts with --color-");
        let bg_class = format!("bg-{slug}");
        let lowered = ds
            .lower_candidates_with_defaults(&[&bg_class], CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("failed to lower `{bg_class}` for {token:?}: {e}"));
        assert!(
            lowered.unknown.is_empty(),
            "`{bg_class}` must be recognized as a Tailwind color utility"
        );
        assert!(
            lowered.sheet.rule_count() >= 1,
            "`{bg_class}` must emit at least one rule"
        );
    }

    // 透明度修饰符 + 实时 Theme 切换（Light -> Dark -> Custom）。
    let lowered = ds
        .lower_candidates_with_defaults(
            &["bg-primary/50", "text-card-foreground", "border-border"],
            CapabilityMatrix::CURRENT,
        )
        .expect("lower semantic utilities with opacity");
    assert!(lowered.unknown.is_empty());

    let facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("bg-primary/50")
            .with_class("text-card-foreground")
            .with_class("border-border"),
    );
    let layers = StyleLayers {
        base: &[],
        components: &[],
        utilities: &[&lowered.sheet],
        inline: &[],
    };

    let custom_primary = [200, 40, 80, 255];
    let mut custom_theme = Theme::light();
    custom_theme
        .set(
            TokenId::Color(ColorToken::Primary),
            TokenValue::Color(custom_primary),
        )
        .expect("set primary");
    let mut env = Environment::new();
    env.theme_vars = Arc::new(custom_theme.to_cascade_theme_vars());
    let style = Resolve::resolve_layers(&layers, &facts, &Inherited::default(), None, &env)
        .expect("resolve custom theme");
    // alpha 50% 应产生半透明主色（非完全不透明也非透明）。
    let bg = style.paint.background_color.0;
    assert!(
        bg[3] > 100 && bg[3] < 160,
        "expected ~50% alpha for bg-primary/50, got {bg:?}"
    );
    assert!(
        bg[0] > 170,
        "expected red channel from custom primary, got {bg:?}"
    );

    // 切换到暗色主题后 text-card-foreground 实时变化。
    let mut dark_env = Environment::new();
    dark_env.theme_vars = Arc::new(Theme::dark().to_cascade_theme_vars());
    let dark_style =
        Resolve::resolve_layers(&layers, &facts, &Inherited::default(), None, &dark_env)
            .expect("resolve dark theme");
    let dark_fg = Theme::dark()
        .color(ColorToken::CardForeground)
        .expect("dark card foreground");
    assert_eq!(dark_style.text.color, ColorRgba(dark_fg));
}

#[test]
fn lower_candidates_with_defaults_resolves_palette_spacing_and_animation_standalone() {
    let mut ds = DesignSystem::zenui();
    let lowered = ds
        .lower_candidates_with_defaults(
            &[
                "p-4",
                "bg-red-500",
                "rounded-lg",
                "text-sm",
                "animate-spin",
                "transition-colors",
            ],
            CapabilityMatrix::CURRENT,
        )
        .expect("lower standard tailwind utilities");
    assert!(lowered.unknown.is_empty());
    assert!(!lowered.sheet.theme_defaults().is_empty());

    let facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("p-4")
            .with_class("bg-red-500")
            .with_class("rounded-lg")
            .with_class("text-sm")
            .with_class("animate-spin")
            .with_class("transition-colors"),
    );
    let layers = StyleLayers {
        base: &[],
        components: &[],
        utilities: &[&lowered.sheet],
        inline: &[],
    };
    let style = Resolve::resolve_layers(
        &layers,
        &facts,
        &Inherited::default(),
        None,
        &Environment::new(),
    )
    .expect("resolve standalone");

    assert_eq!(
        style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    assert_ne!(style.paint.background_color, ColorRgba::TRANSPARENT);
    assert!(style.paint.background_color.0[0] > 200);
    assert_eq!(
        style.paint.border_radius.top_left,
        LengthPercentage::Px(FixedPx::from_px_i32(10))
    );
    assert_eq!(style.text.font_size, FixedPx::from_px_i32(14));
    let fx = style.effects.as_ref().expect("effects");
    assert_eq!(fx.builtin_animation, BuiltinAnimationVal::Spin);
    assert!(
        fx.transition_property_mask
            .contains(TransitionPropertyMask::BACKGROUND_COLOR)
    );
    assert!(
        style.custom.is_none(),
        "theme_defaults must not allocate ComputedStyle::custom"
    );

    // 验证 default_theme_vars 导出包含基础 --spacing 与 --color-red-500。
    let all_defaults = default_theme_vars();
    let PropertyId::Custom(spacing_id) =
        PropertyId::try_from_css_name("--spacing").expect("intern --spacing")
    else {
        panic!("expected custom prop");
    };
    let PropertyId::Custom(red_id) =
        PropertyId::try_from_css_name("--color-red-500").expect("intern --color-red-500")
    else {
        panic!("expected custom prop");
    };
    assert!(all_defaults.get(spacing_id).is_some());
    assert!(all_defaults.get(red_id).is_some());
}

#[test]
fn builtin_marker_classes_and_lowered_unknown_classification() {
    assert!(is_builtin_marker_class("group"));
    assert!(is_builtin_marker_class("peer"));
    assert!(is_builtin_marker_class("group/card"));
    assert!(is_builtin_marker_class("peer/input"));
    assert!(!is_builtin_marker_class("group/"));
    assert!(!is_builtin_marker_class("peer/"));
    assert!(!is_builtin_marker_class("card"));
    assert!(!is_builtin_marker_class("group-hover:bg-primary"));

    let mut ds = DesignSystem::zenui();
    let lowered = ds
        .lower_candidates_with_defaults(&["group", "p-2", "custom-hook"], CapabilityMatrix::CURRENT)
        .expect("lower");
    assert!(lowered.unknown.iter().any(|u| u == "group"));
    assert!(lowered.unknown.iter().any(|u| u == "custom-hook"));
}

#[test]
fn static_spec_validated_rejects_unknown_before_global_pool_commit() {
    let mut ds = DesignSystem::zenui();
    // 使用任意自定义属性哨兵：若未在入池前拦截未知 token，该自定义属性会被驻留进全局属性池。
    let rejected = ds
        .lower_candidates_static_spec_validated(
            &["[--z-pr3-d4-sentinel-7731:12px]", "not-a-real-class-7731"],
            CapabilityMatrix::CURRENT,
            is_builtin_marker_class,
        )
        .expect("should not fail capability/parse");
    assert_eq!(
        rejected.err().as_deref(),
        Some(&["not-a-real-class-7731".to_owned()][..])
    );
    assert!(
        zenui_style::cascade::CustomPropId::lookup_existing("--z-pr3-d4-sentinel-7731").is_none(),
        "rejected mixed static class must not intern custom properties into global pool"
    );
}

#[test]
fn zenui_semantic_colors_are_omitted_from_sheet_theme_defaults_and_report_missing() {
    let mut ds = DesignSystem::zenui();
    let lowered = ds
        .lower_candidates_with_defaults(
            &["bg-success", "bg-primary/50", "bg-red-500", "p-4"],
            CapabilityMatrix::CURRENT,
        )
        .expect("lower mixed zenui + tailwind utilities");

    // ZenUI 语义色不得烘焙进 sheet_theme_defaults，必须完全由实时 Theme 或作者声明提供。
    let default_names: Vec<&str> = lowered
        .sheet
        .theme_defaults()
        .iter()
        .map(|(id, _)| id.as_str())
        .collect();
    assert!(
        !default_names.contains(&"--color-success"),
        "sheet defaults must omit --color-success, got {default_names:?}"
    );
    assert!(
        !default_names.contains(&"--color-primary"),
        "sheet defaults must omit --color-primary, got {default_names:?}"
    );
    assert!(
        default_names.contains(&"--color-red-500") && default_names.contains(&"--spacing"),
        "standard Tailwind palette/spacing defaults must remain present: {default_names:?}"
    );

    // 不完整自定义 Theme 缺少 ColorToken::Success 时，Resolve 显式报 MissingThemeToken。
    let mut incomplete = Theme::empty();
    for descriptor in ColorToken::tokens() {
        if descriptor.id() != TokenId::Color(ColorToken::Success) {
            incomplete
                .set(descriptor.id(), TokenValue::Color([1, 2, 3, 255]))
                .expect("set color");
        }
    }
    let mut env = Environment::new();
    env.theme_vars = Arc::new(incomplete.to_cascade_theme_vars());
    let facts = Facts::standalone(NodeFacts::new("div").with_class("bg-success"));
    let layers = StyleLayers {
        base: &[],
        components: &[],
        utilities: &[&lowered.sheet],
        inline: &[],
    };
    let err = Resolve::resolve_layers(&layers, &facts, &Inherited::default(), None, &env)
        .expect_err("incomplete custom theme must fail on bg-success");
    assert!(
        matches!(
            err,
            zenui_style::cascade::ResolveError::MissingThemeToken { ref name }
                if name == "--color-success"
        ),
        "expected MissingThemeToken(--color-success), got {err:?}"
    );
}

#[test]
fn s02_tailwind_layout_vocabulary_and_space_utilities_lower_and_resolve() {
    use zenui_style::cascade::{
        CapabilityStatus, ElementTree, FixedPx, LengthPercentage, LengthPercentageOrAuto,
    };

    let mut ds = DesignSystem::zenui();
    let s02_utils = [
        "block",
        "flow-root",
        "fixed",
        "invisible",
        "collapse",
        "visible",
        "order-2",
        "-order-1",
        "-m-4",
        "mx-auto",
        "ms-2",
        "me-3",
        "w-fit",
        "w-min",
        "w-max",
        "w-1/2",
        "basis-auto",
        "basis-1/3",
        "flex-auto",
        "box-content",
        "box-border",
        "overflow-clip",
        "overflow-x-scroll",
        "float-start",
        "clear-end",
        "place-items-center",
        "place-content-between",
        "justify-items-end",
        "justify-self-start",
        "content-center",
        "@container-normal",
        "space-x-4",
        "space-y-2",
        "space-x-reverse",
        "font-sans",
        "scheme-dark",
    ];
    let lowered = ds
        .lower_candidates_with_defaults(&s02_utils, CapabilityMatrix::CURRENT)
        .expect("all S02 Tailwind utilities must pass CURRENT lowering");
    assert!(lowered.sheet.rule_count() >= s02_utils.len());

    // Rejected utilities fail explicitly with `CapabilityStatus::Unsupported`.
    for bad in [
        "inline",
        "inline-block",
        "inline-flex",
        "inline-grid",
        "min-w-fit",
        "max-w-min",
    ] {
        let err = ds
            .lower_candidates_checked(&[bad], CapabilityMatrix::CURRENT)
            .expect_err(&format!("must reject `{bad}` in CURRENT"));
        assert!(
            matches!(
                err,
                crate::lower::LowerError::Capability(ref ce)
                    if matches!(ce.status, CapabilityStatus::Unsupported { .. })
            ),
            "expected Unsupported for `{bad}`, got {err:?}"
        );
    }

    // Verify `space-x-4` and `space-x-reverse` apply margins to non-last children via `:where(& > :not(:last-child))`.
    let env = Environment::new();
    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(
            None,
            NodeFacts::new("view").with_classes(["flex", "space-x-4"]),
        )
        .unwrap();
    let c1 = tree.add_node(Some(parent), NodeFacts::new("view")).unwrap();
    let c2 = tree.add_node(Some(parent), NodeFacts::new("view")).unwrap();
    let tree = Arc::new(tree);

    let space_sheet = ds
        .lower_candidates_with_defaults(
            &["space-x-4", "space-x-reverse"],
            CapabilityMatrix::CURRENT,
        )
        .expect("space-x lowering")
        .sheet;
    let layers = StyleLayers {
        utilities: &[&space_sheet],
        ..StyleLayers::EMPTY
    };
    let inherited = Inherited::root(&env);

    let out_c1 = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), c1),
        &inherited,
        None,
        &env,
    )
    .expect("resolve c1");
    let out_c2 = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), c2),
        &inherited,
        None,
        &env,
    )
    .expect("resolve c2");
    assert_eq!(
        out_c1.layout.margin.right,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(16)))
    );
    assert_eq!(
        out_c1.layout.margin.left,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::ZERO))
    );
    assert_eq!(
        out_c2.layout.margin.right,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::ZERO))
    );

    // Adding `space-x-reverse` flips the margin to the inline-start (left in LTR) side.
    let mut tree_rev = ElementTree::new();
    let p_rev = tree_rev
        .add_node(
            None,
            NodeFacts::new("view").with_classes(["flex", "space-x-4", "space-x-reverse"]),
        )
        .unwrap();
    let r1 = tree_rev
        .add_node(Some(p_rev), NodeFacts::new("view"))
        .unwrap();
    let _r2 = tree_rev
        .add_node(Some(p_rev), NodeFacts::new("view"))
        .unwrap();
    let tree_rev = Arc::new(tree_rev);
    let out_r1 = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(tree_rev, r1),
        &inherited,
        None,
        &env,
    )
    .expect("resolve r1");
    assert_eq!(
        out_r1.layout.margin.left,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(16)))
    );
    assert_eq!(
        out_r1.layout.margin.right,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::ZERO))
    );
}

#[test]
fn builtin_tailwind_animate_utilities_attach_official_keyframes_on_demand() {
    let mut ds = DesignSystem::zenui();
    let spec_none = ds
        .lower_candidates_static_spec(&["flex", "p-4"], CapabilityMatrix::CURRENT)
        .expect("lower plain utilities");
    assert!(spec_none.keyframes.is_empty());

    let spec_current = ds
        .lower_candidates_static_spec(
            &["animate-spin", "animate-pulse"],
            CapabilityMatrix::CURRENT,
        )
        .expect("lower animate-spin and animate-pulse");
    let names_current: Vec<&str> = spec_current
        .keyframes
        .iter()
        .map(|k| k.name.as_str())
        .collect();
    assert_eq!(names_current, vec!["spin", "pulse"]);

    let lowered_all = ds
        .lower_candidates_with_defaults(
            &[
                "animate-spin",
                "animate-ping",
                "animate-pulse",
                "animate-bounce",
            ],
            CapabilityMatrix::FULL_CASCADE,
        )
        .expect("lower all 4 built-in tailwind animations");
    let kf_names: Vec<&str> = lowered_all
        .sheet
        .keyframes()
        .iter()
        .map(|k| k.name.as_str())
        .collect();
    assert_eq!(kf_names, vec!["spin", "ping", "pulse", "bounce"]);
    // `bounce` 包含两个停点（0%/100% 与 50%）并保留段级缓动函数声明。
    let bounce = &lowered_all.sheet.keyframes()[3];
    assert_eq!(bounce.stops.len(), 2);
    assert_eq!(bounce.stops[0].offsets_bp, vec![0, 1_000_000]);
    assert_eq!(bounce.stops[1].offsets_bp, vec![500_000]);
}

#[test]
fn explicit_keyframes_in_same_sheet_beat_builtin_and_check_rejects_unsupported_keyframe_decls() {
    use crate::lower_at_rules::{FlattenedCssRule, LowerSink};
    use crate::{OwnedLoweredKeyframeStop, OwnedLoweredKeyframes};
    use zenui_style::cascade::{
        LoweredSheetBuilder, LoweredSheetChecker, PropertyId, StandardProperty,
    };

    let custom_spin = OwnedLoweredKeyframes {
        name: "spin".to_owned(),
        stops: vec![
            OwnedLoweredKeyframeStop {
                offsets_bp: vec![0],
                decls: vec![("opacity".to_owned(), "0.2".to_owned())],
            },
            OwnedLoweredKeyframeStop {
                offsets_bp: vec![1_000_000],
                decls: vec![("opacity".to_owned(), "0.8".to_owned())],
            },
        ],
    };
    let spin_rule = FlattenedCssRule {
        selector: ".animate-spin".to_owned(),
        selector_pattern: "&".to_owned(),
        at_rules: Vec::new(),
        decls: vec![(
            "animation".to_owned(),
            "var(--animate-spin)".to_owned(),
            false,
        )],
    };

    // 1. 同一份下沉样式表中先出现显式 `@keyframes spin` 且后续使用 `var(--animate-spin)` 时，
    //    `emit_builtin_keyframes` 不得覆盖或重复追加内置 `spin`。
    let mut build_sink = LowerSink::Build {
        builder: Box::new(LoweredSheetBuilder::new(CapabilityMatrix::CURRENT)),
        conflict_rules: Vec::new(),
        next_rule_order: 0,
        recorded: None,
        builtin_keyframes_mask: 0,
        explicit_keyframes_mask: 0,
    };
    build_sink
        .push_keyframes(custom_spin)
        .expect("push explicit spin");
    build_sink
        .push_rule(0, "animate-spin", false, spin_rule)
        .expect("push animate-spin rule");
    build_sink
        .emit_builtin_keyframes()
        .expect("emit remaining builtins");
    let sheet = match build_sink {
        LowerSink::Build { builder, .. } => builder.finish().expect("finish"),
        LowerSink::Check { .. } => unreachable!(),
    };
    let spins: Vec<_> = sheet
        .keyframes()
        .iter()
        .filter(|k| k.name == "spin")
        .collect();
    assert_eq!(
        spins.len(),
        1,
        "builtin `spin` must not duplicate or overwrite explicit `@keyframes spin`"
    );
    assert!(
        spins[0].stops[0]
            .decls
            .iter()
            .any(|d| d.property == PropertyId::Standard(StandardProperty::Opacity)),
        "preserved `@keyframes spin` must be the explicit opacity definition"
    );

    // 2. `LowerSink::Check` 与 `LowerSink::Build` 在 `CURRENT` 下对 `@keyframes` 内未支持属性对称拒绝。
    let bad_kf = OwnedLoweredKeyframes {
        name: "bad-kf".to_owned(),
        stops: vec![OwnedLoweredKeyframeStop {
            offsets_bp: vec![0],
            decls: vec![("perspective".to_owned(), "400px".to_owned())],
        }],
    };
    let mut check_sink = LowerSink::Check {
        checker: LoweredSheetChecker::new(CapabilityMatrix::CURRENT),
        builtin_keyframes_mask: 0,
        explicit_keyframes_mask: 0,
    };
    assert!(
        check_sink.push_keyframes(bad_kf.clone()).is_err(),
        "LowerSink::Check must reject unsupported `perspective` inside @keyframes under CURRENT"
    );
    let mut bad_build = LowerSink::Build {
        builder: Box::new(LoweredSheetBuilder::new(CapabilityMatrix::CURRENT)),
        conflict_rules: Vec::new(),
        next_rule_order: 0,
        recorded: None,
        builtin_keyframes_mask: 0,
        explicit_keyframes_mask: 0,
    };
    assert!(
        bad_build.push_keyframes(bad_kf).is_err(),
        "LowerSink::Build must reject unsupported `perspective` inside @keyframes under CURRENT"
    );
}

#[test]
fn lowered_keyframes_ast_blocks_smuggling_enforces_parity_and_budget() {
    use std::collections::HashMap;
    use zenui_css::at_rule::MAX_PARSED_RULES_PER_SHEET;
    use zenui_style::cascade::{
        CapabilityMatrix, LoweredSheetBuilder, LoweredSheetChecker, PropertyId, StandardProperty,
    };

    use crate::compile_util::ThemeLookup;
    use crate::lower::check_ordered_emissions;
    use crate::lower_at_rules::{
        FlattenedCssRule, LowerSink, OwnedLoweredKeyframeStop, OwnedLoweredKeyframes,
        check_at_keyframes_ast_node, collect_hoisted_at_root_with_keyframes,
    };
    use crate::order::{AstNode, PropertySort, RuleSortKey, VariantMask, VariantRegistry};
    use crate::utility::OrderedEmission;

    let kf_rule =
        |params: &str, selector: &str, prop: &str, val: &str, important: bool| AstNode::AtRule {
            name: "@keyframes".to_owned(),
            params: params.to_owned(),
            nodes: vec![AstNode::Rule {
                selector: selector.to_owned(),
                nodes: vec![AstNode::Declaration {
                    property: prop.to_owned(),
                    value: Some(val.to_owned()),
                    important,
                }],
            }],
        };

    // 1. Token 隔离拒绝所有 CSS 字符串走私与未加引号保留关键字名称。
    let smuggling_cases = [
        (
            "a { from { opacity: 0 } } .evil { color: red } /*",
            "from",
            "opacity",
            "0",
        ),
        (
            "ok",
            "from { opacity: 0 } } @keyframes evil { to",
            "opacity",
            "0",
        ),
        ("ok", "from", "opacity: 0; } } .evil { color", "red"),
        ("ok", "from", "opacity", "0; color: red"),
        ("none", "from", "opacity", "0"),
    ];
    for (params, sel, prop, val) in smuggling_cases {
        let node = kf_rule(params, sel, prop, val, false);
        let AstNode::AtRule { ref nodes, .. } = node else {
            unreachable!()
        };
        assert!(
            check_at_keyframes_ast_node("@keyframes", params, nodes, CapabilityMatrix::CURRENT)
                .is_err(),
            "check_at_keyframes_ast_node must reject smuggling/reserved payload: {params:?} / {sel:?} / {prop:?} / {val:?}"
        );
        let at_root = AstNode::AtRoot { nodes: vec![node] };
        let mut strict_props = Vec::new();
        let mut strict_kfs = Vec::new();
        let strict_res = collect_hoisted_at_root_with_keyframes(
            &at_root,
            &mut strict_props,
            &mut strict_kfs,
            0,
            true,
        )
        .and_then(|()| {
            let mut sink = LowerSink::Check {
                checker: LoweredSheetChecker::new(CapabilityMatrix::CURRENT),
                builtin_keyframes_mask: 0,
                explicit_keyframes_mask: 0,
            };
            for kf in strict_kfs {
                sink.push_keyframes(kf)?;
            }
            Ok(())
        });
        assert!(
            strict_res.is_err(),
            "strict hoisted @keyframes pipeline must surface Err for malformed/smuggled AST: {params:?} / {sel:?} / {prop:?} / {val:?}"
        );
        // `FULL_CASCADE` 容错下绝不能因字符串拼接走私出额外样式规则。
        let mut full_props = Vec::new();
        let mut full_kfs = Vec::new();
        let _ = collect_hoisted_at_root_with_keyframes(
            &at_root,
            &mut full_props,
            &mut full_kfs,
            0,
            false,
        );
        let mut full_builder = LoweredSheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
        for kf in &full_kfs {
            let stops: Vec<_> = kf
                .stops
                .iter()
                .map(|s| zenui_style::cascade::LoweredKeyframeStop {
                    offsets_bp: &s.offsets_bp,
                    decls: &s.decls,
                })
                .collect();
            let _ = full_builder.push_lowered_keyframes(&kf.name, &stops);
        }
        let built = full_builder.finish().expect("finish full");
        assert_eq!(
            built.rule_count(),
            0,
            "smuggled @keyframes AST must never emit style rules under FULL_CASCADE"
        );
    }

    // 跨声明注释走私（`0 /*` + `*/ 1`）不得合并逃逸。
    let comment_smuggle = vec![AstNode::Rule {
        selector: "from".to_owned(),
        nodes: vec![
            AstNode::Declaration {
                property: "opacity".to_owned(),
                value: Some("0 /*".to_owned()),
                important: false,
            },
            AstNode::Declaration {
                property: "color".to_owned(),
                value: Some("*/ red".to_owned()),
                important: false,
            },
        ],
    }];
    assert!(
        check_at_keyframes_ast_node(
            "@keyframes",
            "ok",
            &comment_smuggle,
            CapabilityMatrix::CURRENT
        )
        .is_err(),
        "unterminated comment smuggling across AST declarations must be rejected"
    );

    // 加引号的 `"none"` 按 W3C CSS Animations 1 合法解析为名称 `none`。
    let quoted_none = vec![AstNode::Rule {
        selector: "from".to_owned(),
        nodes: vec![AstNode::Declaration {
            property: "opacity".to_owned(),
            value: Some("0".to_owned()),
            important: false,
        }],
    }];
    assert!(
        check_at_keyframes_ast_node(
            "@keyframes",
            "\"none\"",
            &quoted_none,
            CapabilityMatrix::CURRENT
        )
        .is_ok(),
        "quoted `\"none\"` is a valid W3C @keyframes string name"
    );

    // 2. `FULL_CASCADE` 下单条 `!important` 声明仅丢弃该声明，保留同规则其余合法声明（不误删整条 `@keyframes`）。
    let mixed_imp = AstNode::AtRoot {
        nodes: vec![AstNode::AtRule {
            name: "@keyframes".to_owned(),
            params: "mixed".to_owned(),
            nodes: vec![AstNode::Rule {
                selector: "from".to_owned(),
                nodes: vec![
                    AstNode::Declaration {
                        property: "opacity".to_owned(),
                        value: Some("0".to_owned()),
                        important: true,
                    },
                    AstNode::Declaration {
                        property: "transform".to_owned(),
                        value: Some("scale(2)".to_owned()),
                        important: false,
                    },
                ],
            }],
        }],
    };
    let mut props = Vec::new();
    let mut kfs = Vec::new();
    collect_hoisted_at_root_with_keyframes(&mixed_imp, &mut props, &mut kfs, 0, false)
        .expect("tolerant hoisted @keyframes succeeds");
    assert_eq!(kfs.len(), 1);
    assert_eq!(kfs[0].stops[0].decls.len(), 1);
    assert_eq!(kfs[0].stops[0].decls[0].0, "transform");

    // 3. `LowerSink::Check` 与 `LowerSink::Build` 在 `FULL_CASCADE` 仅对存活声明扫描内置 `var(--animate-*)` 掩码，
    //    并在达到 `MAX_PARSED_RULES_PER_SHEET` `@keyframes` 预算上限时由 `emit_builtin_keyframes` 对称报错。
    let dropped_spin_rule = FlattenedCssRule {
        selector: ".bad-spin".to_owned(),
        selector_pattern: "&".to_owned(),
        at_rules: Vec::new(),
        decls: vec![(
            "animation".to_owned(),
            "var(--animate-spin) /* unterminated".to_owned(),
            false,
        )],
    };
    let mut check_dropped = LowerSink::Check {
        checker: LoweredSheetChecker::new(CapabilityMatrix::FULL_CASCADE),
        builtin_keyframes_mask: 0,
        explicit_keyframes_mask: 0,
    };
    check_dropped
        .push_rule(0, "bad-spin", false, dropped_spin_rule.clone())
        .expect("tolerant check drops malformed decl");
    assert!(
        !check_dropped.has_pending_builtin_keyframes(),
        "LowerSink::Check must only scan surviving decls for builtin animate mask"
    );
    let mut build_dropped = LowerSink::Build {
        builder: Box::new(LoweredSheetBuilder::new(CapabilityMatrix::FULL_CASCADE)),
        conflict_rules: Vec::new(),
        next_rule_order: 0,
        recorded: None,
        builtin_keyframes_mask: 0,
        explicit_keyframes_mask: 0,
    };
    build_dropped
        .push_rule(0, "bad-spin", false, dropped_spin_rule)
        .expect("tolerant build drops malformed decl");
    assert!(
        !build_dropped.has_pending_builtin_keyframes(),
        "LowerSink::Build must match LowerSink::Check surviving-decl mask"
    );

    // 预算边界：`MAX_PARSED_RULES_PER_SHEET` 条显式 `@keyframes` 后再追加 `animate-spin`，`check_ordered_emissions` 必须失败。
    let mut emissions = Vec::with_capacity(MAX_PARSED_RULES_PER_SHEET + 1);
    for i in 0..MAX_PARSED_RULES_PER_SHEET {
        let raw = format!("kf-{i}");
        emissions.push(OrderedEmission {
            raw: raw.clone(),
            variants: Vec::new(),
            important: false,
            root: raw.clone(),
            sort_key: RuleSortKey {
                variant_mask: VariantMask::default(),
                properties: PropertySort::default(),
                candidate: raw,
            },
            nodes: vec![AstNode::AtRoot {
                nodes: vec![kf_rule(&format!("k{i}"), "from", "opacity", "0", false)],
            }],
        });
    }
    emissions.push(OrderedEmission {
        raw: "animate-spin".to_owned(),
        variants: Vec::new(),
        important: false,
        root: "animate".to_owned(),
        sort_key: RuleSortKey {
            variant_mask: VariantMask::default(),
            properties: PropertySort::default(),
            candidate: "animate-spin".to_owned(),
        },
        nodes: vec![AstNode::Rule {
            selector: "&".to_owned(),
            nodes: vec![AstNode::Declaration {
                property: "animation".to_owned(),
                value: Some("var(--animate-spin)".to_owned()),
                important: false,
            }],
        }],
    });
    let injected = vec![false; emissions.len()];
    let thresholds = HashMap::new();
    let registry = VariantRegistry::new();
    let theme = ThemeLookup::from_default_theme();
    let err = check_ordered_emissions(
        &emissions,
        &injected,
        &thresholds,
        &registry,
        &theme,
        CapabilityMatrix::CURRENT,
    )
    .expect_err("check_ordered_emissions must enforce emit_builtin_keyframes budget cap");
    assert_eq!(err.0, "animate-spin");
    let _ = (
        OwnedLoweredKeyframes {
            name: String::new(),
            stops: vec![OwnedLoweredKeyframeStop {
                offsets_bp: vec![0],
                decls: Vec::new(),
            }],
        },
        PropertyId::Standard(StandardProperty::Opacity),
    );
}

#[test]
fn zenui_tw_animate_and_shadcn_extensions_lower_under_current() {
    let mut ds = DesignSystem::zenui();
    let tokens = [
        "animate-in",
        "animate-out",
        "fade-in",
        "fade-in-0",
        "fade-out-0",
        "zoom-in-95",
        "zoom-out-95",
        "slide-in-from-top-2",
        "slide-in-from-bottom-2",
        "slide-in-from-left-2",
        "slide-in-from-right-2",
        "slide-in-from-start-2",
        "slide-in-from-end-2",
        "slide-out-to-top-2",
        "slide-out-to-right-52",
        "fill-mode-forwards",
        "animate-accordion-down",
        "animate-accordion-up",
        "animate-caret-blink",
        "no-scrollbar",
        "shimmer",
        "shimmer-none",
        "scroll-fade-y",
        "scroll-fade-x",
        "scroll-fade-b",
        "cursor-e-resize",
        "cursor-w-resize",
        "cursor-ew-resize",
        "cursor-auto",
        "min-h-lh",
        "min-h-[1lh]",
        "min-w-[14ch]",
    ];
    let lowered = ds
        .lower_candidates_with_defaults(&tokens, CapabilityMatrix::CURRENT)
        .expect("all shadcn / tw-animate-css / cursor / lh / ch tokens must pass CURRENT");
    assert!(
        lowered.unknown.is_empty(),
        "expected zero unknown tokens, got {:?}",
        lowered.unknown
    );
    let kf_names: Vec<&str> = lowered
        .sheet
        .keyframes()
        .iter()
        .map(|k| k.name.as_str())
        .collect();
    for expected in [
        "enter",
        "exit",
        "accordion-down",
        "accordion-up",
        "caret-blink",
        "tw-shimmer",
    ] {
        assert!(
            kf_names.contains(&expected),
            "expected builtin keyframe `{expected}`, got {kf_names:?}"
        );
    }

    // Pure upstream DesignSystem::new() must NOT expose ZenUI extensions.
    let mut pure = DesignSystem::new();
    let pure_lowered = pure
        .lower_candidates_with_defaults(&["animate-in", "no-scrollbar"], CapabilityMatrix::CURRENT)
        .expect("pure lower");
    assert_eq!(
        pure_lowered.unknown,
        vec!["animate-in".to_owned(), "no-scrollbar".to_owned()]
    );
}

#[test]
fn shimmer_consumes_custom_var_knobs_and_logical_scroll_fade_flips_in_rtl() {
    use zenui_style::cascade::{
        BackgroundImageLayer, CascadeDirection, Environment, Facts, GradientStopItem,
        GradientStopPos, Inherited, LengthPercentage, LinearGradientDirection, NodeFacts, Resolve,
        StyleLayers,
    };

    let mut ds = DesignSystem::zenui();
    let shimmer_lowered = ds
        .lower_candidates_with_defaults(
            &[
                "shimmer",
                "shimmer-angle-45",
                "shimmer-color-red-500",
                "shimmer-spread-[15%]",
            ],
            CapabilityMatrix::CURRENT,
        )
        .expect("shimmer with custom knobs must pass CURRENT");
    assert!(shimmer_lowered.unknown.is_empty());

    let node = NodeFacts::new("view")
        .with_class("shimmer")
        .with_class("shimmer-angle-45")
        .with_class("shimmer-color-red-500")
        .with_class("shimmer-spread-[15%]");
    let facts = Facts::standalone(node);
    let env = Environment::new();
    let layers = StyleLayers {
        base: &[],
        components: &[],
        utilities: &[&shimmer_lowered.sheet],
        inline: &[],
    };
    let style = Resolve::resolve_layers(&layers, &facts, &Inherited::root(&env), None, &env)
        .expect("resolve shimmer");
    let bg = style.paint.background_layers().expect("background layers");
    let Some(BackgroundImageLayer::LinearGradient {
        direction, stops, ..
    }) = bg.images.as_deref().and_then(|imgs| imgs.first())
    else {
        panic!("expected linear-gradient for shimmer, got {:?}", bg.images);
    };
    assert_eq!(
        *direction,
        LinearGradientDirection::Angle(zenui_style::cascade::FixedDeg::from_f64_deg(45.0)),
        "shimmer-angle-45 must drive shimmer gradient angle"
    );
    assert_eq!(stops.len(), 3);
    assert!(
        matches!(
            stops[0],
            GradientStopItem::ColorStop {
                position: Some(GradientStopPos::Length(LengthPercentage::Percent(p))),
                ..
            } if (p.to_f64_percent() - 35.0).abs() < 0.01
        ),
        "shimmer-spread-[15%] must shift leading stop to 35%, got {:?}",
        stops[0]
    );
    assert!(
        matches!(
            stops[2],
            GradientStopItem::ColorStop {
                position: Some(GradientStopPos::Length(LengthPercentage::Percent(p))),
                ..
            } if (p.to_f64_percent() - 65.0).abs() < 0.01
        ),
        "shimmer-spread-[15%] must shift trailing stop to 65%, got {:?}",
        stops[2]
    );
    // Middle stop color must reflect `shimmer-color-red-500` (non-transparent red channel dominant).
    let GradientStopItem::ColorStop {
        color: mid_color, ..
    } = stops[1]
    else {
        panic!("expected middle ColorStop, got {:?}", stops[1]);
    };
    let rgba = mid_color.to_rgba8();
    assert!(
        rgba.0[0] > 200 && rgba.0[3] == 255,
        "shimmer-color-red-500 must apply to middle shimmer stop, got {rgba:?}"
    );

    // Logical scroll-fade-s / scroll-fade-e must flip gradient direction in RTL while physical -l/-r stay fixed.
    let fade_lowered = ds
        .lower_candidates_with_defaults(
            &["scroll-fade-s", "scroll-fade-e", "scroll-fade-l"],
            CapabilityMatrix::CURRENT,
        )
        .expect("scroll-fade variants must pass CURRENT");
    assert!(fade_lowered.unknown.is_empty());
    let fade_layers = StyleLayers {
        base: &[],
        components: &[],
        utilities: &[&fade_lowered.sheet],
        inline: &[],
    };
    let resolve_mask_dir = |class: &str, dir: CascadeDirection| {
        let mut e = Environment::new();
        e.direction = dir;
        let f = Facts::standalone(NodeFacts::new("view").with_class(class));
        let st = Resolve::resolve_layers(&fade_layers, &f, &Inherited::root(&e), None, &e)
            .expect("resolve scroll-fade");
        match st
            .mask_layers()
            .and_then(|m| m.images.as_deref())
            .and_then(|imgs| imgs.first())
        {
            Some(BackgroundImageLayer::LinearGradient { direction, .. }) => *direction,
            other => panic!("expected linear-gradient mask for {class}, got {other:?}"),
        }
    };
    assert_eq!(
        resolve_mask_dir("scroll-fade-s", CascadeDirection::Ltr),
        LinearGradientDirection::ToRight
    );
    assert_eq!(
        resolve_mask_dir("scroll-fade-s", CascadeDirection::Rtl),
        LinearGradientDirection::ToLeft
    );
    assert_eq!(
        resolve_mask_dir("scroll-fade-e", CascadeDirection::Ltr),
        LinearGradientDirection::ToRight
    );
    assert_eq!(
        resolve_mask_dir("scroll-fade-e", CascadeDirection::Rtl),
        LinearGradientDirection::ToLeft
    );
    assert_eq!(
        resolve_mask_dir("scroll-fade-l", CascadeDirection::Rtl),
        LinearGradientDirection::ToRight
    );
}

#[test]
fn variable_driven_theme_knobs_and_ring_3_purity_resolve_cleanly() {
    use zenui_style::cascade::CompiledSheet;
    use zenui_style::token::{RadiusToken, RadiusValue, SpacingUnit};

    let mut ds = DesignSystem::zenui();
    let lowered = ds
        .lower_candidates_with_defaults(
            &[
                "rounded-sm",
                "rounded-md",
                "rounded-lg",
                "rounded-xl",
                "rounded-2xl",
                "rounded-3xl",
                "rounded-4xl",
                "rounded-control",
                "ring-focus",
                "ring-3",
                "ring-ring/50",
                "p-4",
            ],
            CapabilityMatrix::CURRENT,
        )
        .expect("lower variable-driven utilities");
    assert!(
        lowered.unknown.is_empty(),
        "unexpected unknown tokens: {:?}",
        lowered.unknown
    );

    let layers = StyleLayers {
        base: &[],
        components: &[],
        utilities: &[&lowered.sheet],
        inline: &[],
    };
    let resolve_class = |class: &str, theme: &Theme| {
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        let facts = Facts::standalone(NodeFacts::new("div").with_class(class));
        Resolve::resolve_layers(&layers, &facts, &Inherited::root(&env), None, &env)
            .unwrap_or_else(|e| panic!("resolve `{class}` failed: {e}"))
    };
    let rad_px = |st: &zenui_style::cascade::ComputedStyle| match st.paint.border_radius.top_left {
        LengthPercentage::Px(px) => px.to_f32_px(),
        other => panic!("expected px radius, got {other:?}"),
    };

    // 1. Default Nova resolves exact 6/8/10/14/18/22/26px tiers and control == 10px.
    let nova = Theme::nova();
    for (cls, expected) in [
        ("rounded-sm", 6.0),
        ("rounded-md", 8.0),
        ("rounded-lg", 10.0),
        ("rounded-xl", 14.0),
        ("rounded-2xl", 18.0),
        ("rounded-3xl", 22.0),
        ("rounded-4xl", 26.0),
        ("rounded-control", 10.0),
    ] {
        let got = rad_px(&resolve_class(cls, &nova));
        assert!(
            (got - expected).abs() < 0.05,
            "Nova {cls}: got {got}, expected {expected}"
        );
    }

    // 2. Single-knob Rust Theme::with_radius(0) drives every non-overridden tier to 0px,
    //    while explicit Theme::set(RadiusToken::Medium, 20) pins only rounded-md.
    let mut sharp_with_pin = Theme::light().with_radius(RadiusValue::Points(0));
    sharp_with_pin
        .set(
            TokenId::Radius(RadiusToken::Medium),
            TokenValue::Radius(RadiusValue::Points(20)),
        )
        .expect("pin radius-md");
    assert_eq!(rad_px(&resolve_class("rounded-sm", &sharp_with_pin)), 0.0);
    assert_eq!(rad_px(&resolve_class("rounded-md", &sharp_with_pin)), 20.0);
    assert_eq!(rad_px(&resolve_class("rounded-xl", &sharp_with_pin)), 0.0);
    assert_eq!(
        rad_px(&resolve_class("rounded-control", &sharp_with_pin)),
        0.0
    );

    // 3. CSS `:root { --radius: 0px }` also propagates across all 7 derived tiers on `:root` and descendants.
    let css_override =
        CompiledSheet::parse_css(":root { --radius: 0px; }", CapabilityMatrix::CURRENT)
            .expect("parse :root override");
    let css_layers = StyleLayers {
        base: &[&css_override],
        components: &[],
        utilities: &[&lowered.sheet],
        inline: &[],
    };
    let mut env = Environment::new();
    env.theme_vars = Arc::new(nova.to_cascade_theme_vars());
    let mut tree = zenui_style::cascade::ElementTree::new();
    let root_id = tree.add_node(None, NodeFacts::new("view")).expect("root");
    let mut child_ids = Vec::new();
    for cls in [
        "rounded-sm",
        "rounded-md",
        "rounded-lg",
        "rounded-xl",
        "rounded-control",
    ] {
        let cid = tree
            .add_node(Some(root_id), NodeFacts::new("div").with_class(cls))
            .expect("child");
        child_ids.push((cls, cid));
    }
    let tree = Arc::new(tree);
    let root_facts = Facts::in_tree(Arc::clone(&tree), root_id);
    let root_style =
        Resolve::resolve_layers(&css_layers, &root_facts, &Inherited::root(&env), None, &env)
            .expect("resolve :root");
    let child_inherited = Inherited::from_parent(&root_style);
    for (cls, cid) in child_ids {
        let facts = Facts::in_tree(Arc::clone(&tree), cid);
        let st = Resolve::resolve_layers(&css_layers, &facts, &child_inherited, None, &env)
            .expect("resolve child under :root override");
        assert_eq!(rad_px(&st), 0.0, "CSS :root --radius:0px must zero `{cls}`");
    }

    // 4. Maia decouples control radius (pill) from card/surface rounded-xl (12 * 1.4 = 16.8px).
    let maia = Theme::maia();
    assert!(rad_px(&resolve_class("rounded-control", &maia)) > 1000.0);
    assert!((rad_px(&resolve_class("rounded-xl", &maia)) - 16.8).abs() < 0.05);

    // 5. SpacingUnit scales Tailwind `p-4` (`calc(var(--spacing) * 4)`) across Mira/Nova/Vega.
    let pad_top = |theme: &Theme| match resolve_class("p-4", theme).layout.padding.top {
        LengthPercentage::Px(px) => px.to_f32_px(),
        other => panic!("expected px padding, got {other:?}"),
    };
    assert!((pad_top(&Theme::mira()) - 14.0).abs() < 0.05);
    assert!((pad_top(&Theme::nova()) - 16.0).abs() < 0.05);
    assert!((pad_top(&Theme::vega()) - 18.0).abs() < 0.05);
    assert!(
        (pad_top(&Theme::light().with_spacing_unit(SpacingUnit::px_q64(320))) - 20.0).abs() < 0.05
    );

    // 6. `ring-focus` tracks `--focus-ring-width` (1px Lyra / 2px Mira / 3px Nova),
    //    while standard Tailwind `ring-3` remains pure 3px regardless of preset.
    let ring_spread = |ring_cls: &str, theme: &Theme| {
        let mut e = Environment::new();
        e.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        let facts = Facts::standalone(
            NodeFacts::new("div")
                .with_class(ring_cls)
                .with_class("ring-ring/50"),
        );
        let st = Resolve::resolve_layers(&layers, &facts, &Inherited::root(&e), None, &e)
            .expect("resolve ring");
        // Tailwind v4 `box-shadow` emits 5 layers: inset-shadow, inset-ring, ring-offset, ring (index 3), drop-shadow.
        let shadows = st
            .paint
            .box_shadow
            .as_deref()
            .expect("expected ring box-shadow layers");
        assert!(
            shadows.len() >= 4,
            "expected >=4 tailwind shadow layers, got {shadows:?}"
        );
        shadows[3].spread_radius.to_f32_px()
    };
    assert!((ring_spread("ring-focus", &Theme::lyra()) - 1.0).abs() < 0.05);
    assert!((ring_spread("ring-focus", &Theme::mira()) - 2.0).abs() < 0.05);
    assert!((ring_spread("ring-focus", &Theme::nova()) - 3.0).abs() < 0.05);
    assert!(
        (ring_spread("ring-3", &Theme::lyra()) - 3.0).abs() < 0.05,
        "standard Tailwind `ring-3` must stay pure 3px even under Lyra"
    );
}
