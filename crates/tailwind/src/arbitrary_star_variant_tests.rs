use std::sync::Arc;

use zenui_style::cascade::{
    CapabilityMatrix, CapabilityStatus, ElementTree, Environment, Facts, Inherited, NodeFacts,
    Resolve, StyleLayers,
};

use crate::utility::DesignSystem;

#[test]
fn current_capability_accepts_star_prefixed_compound_and_direct_arbitrary_variants() {
    let mut ds = DesignSystem::new();

    for token in [
        "has-[*view]:flex",
        "not-[*view]:flex",
        "in-[*view]:flex",
        "has-[**]:flex",
        "has-[>*view]:flex",
        "has-[*]:flex",
        "group-has-[*view]:flex",
        "peer-has-[*view]:flex",
        "[*view]:flex",
        "[&>*view]:flex",
        "group-[*view]:flex",
        "peer-[*view]:flex",
    ] {
        let lowered = ds
            .lower_candidates_checked(&[token], CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("`{token}` should pass CapabilityMatrix::CURRENT: {e}"));
        assert!(
            lowered.sheet.rule_count() > 0,
            "`{token}` should lower to at least one rule"
        );
    }

    // Namespace arbitrary variants must stay rejected in CURRENT and work end-to-end in FULL_CASCADE.
    for ns_token in [
        "has-[*|div]:flex",
        "has-[&|div]:z-10",
        "[*|view]:flex",
        "[&[*|data-x]]:flex",
        "[&[|data-x]]:flex",
    ] {
        let err = ds
            .lower_candidates_checked(&[ns_token], CapabilityMatrix::CURRENT)
            .expect_err(&format!("`{ns_token}` must be rejected under CURRENT"));
        assert!(
            matches!(
                err,
                crate::lower::LowerError::Capability(ref ce)
                    if matches!(ce.status, CapabilityStatus::Unsupported { .. })
            ),
            "`{ns_token}` should fail with Unsupported capability error, got {err:?}"
        );
    }

    // Stars/ampersands inside non-selector functional pseudo-classes must NOT be stripped:
    // CURRENT must reject them and FULL_CASCADE `has-[...]` must never match a valid child.
    for invalid_paren_token in [
        "has-[:dir(*ltr)]:flex",
        "has-[:dir(&ltr)]:flex",
        "has-[:nth-child(*2n)]:flex",
        "has-[:nth-child(&2n)]:flex",
        "not-[:dir(*ltr)]:flex",
        "has-[:lang(*en)]:flex",
        "has-[:nth-child(2n_OF_*view)]:flex",
    ] {
        assert!(
            ds.lower_candidates_checked(&[invalid_paren_token], CapabilityMatrix::CURRENT)
                .is_err(),
            "`{invalid_paren_token}` must be rejected under CURRENT"
        );
        if invalid_paren_token.starts_with("has-") {
            let lowered_full = ds
                .lower_candidates(&[invalid_paren_token])
                .expect("lower invalid paren token in full cascade");
            let mut probe_tree = ElementTree::new();
            let p = probe_tree
                .add_node(None, NodeFacts::new("view").with_class(invalid_paren_token))
                .expect("add parent");
            let _c1 = probe_tree
                .add_node(Some(p), NodeFacts::new("view"))
                .expect("add child 1");
            let _c2 = probe_tree
                .add_node(
                    Some(p),
                    NodeFacts::new("view")
                        .with_attr("dir", "ltr")
                        .with_attr("lang", "en"),
                )
                .expect("add child 2");
            let env = Environment::full_cascade();
            let layers = StyleLayers {
                utilities: &[&lowered_full.sheet],
                ..StyleLayers::EMPTY
            };
            let tr = Resolve::resolve_layers_with_trace(
                &layers,
                &Facts::in_tree(Arc::new(probe_tree), p),
                &Inherited::default(),
                None,
                &env,
            )
            .expect("resolve");
            assert_ne!(
                tr.computed_value("display"),
                "flex",
                "`{invalid_paren_token}` must not match in FULL_CASCADE"
            );
        }
    }

    let full = ds
        .lower_candidates(&["has-[&|div]:z-10"])
        .expect("lower in full cascade");
    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(None, NodeFacts::new("div").with_class("has-[&|div]:z-10"))
        .expect("add parent");
    let _child = tree
        .add_node(Some(parent), NodeFacts::new("div"))
        .expect("add child");
    let env = Environment::full_cascade();
    let layers = StyleLayers {
        utilities: &[&full.sheet],
        ..StyleLayers::EMPTY
    };
    let trace = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::new(tree), parent),
        &Inherited::default(),
        None,
        &env,
    )
    .expect("resolve");
    assert_eq!(trace.computed_value("z-index"), "10");
}

#[test]
fn tailwind_3d_transform_and_box_decoration_utilities_lower_and_resolve_full_cascade() {
    let mut ds = DesignSystem::new();
    let tokens = [
        "transform-3d",
        "backface-hidden",
        "transform-border",
        "perspective-[500px]",
        "perspective-origin-top",
        "box-decoration-clone",
    ];
    let lowered = ds
        .lower_candidates(&tokens)
        .expect("lower 3d + box-decoration utilities");
    let node = NodeFacts::new("div").with_classes(tokens);
    let env = Environment::full_cascade();
    let layers = StyleLayers {
        utilities: &[&lowered.sheet],
        ..StyleLayers::EMPTY
    };
    let trace = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(node),
        &Inherited::default(),
        None,
        &env,
    )
    .expect("resolve");
    assert_eq!(trace.computed_value("transform-style"), "preserve-3d");
    assert_eq!(trace.computed_value("backface-visibility"), "hidden");
    assert_eq!(trace.computed_value("transform-box"), "border-box");
    assert_eq!(trace.computed_value("perspective"), "500px");
    assert_eq!(trace.computed_value("perspective-origin"), "50% 0%");
    assert_eq!(trace.computed_value("box-decoration-break"), "clone");
    assert_eq!(
        trace.computed_value("-webkit-box-decoration-break"),
        "clone"
    );

    // `-webkit-box-decoration-break` must alias to `box-decoration-break` in conflict detection.
    let c1 = ds
        .lower_candidates(&[
            "[box-decoration-break:clone]",
            "[-webkit-box-decoration-break:slice]",
        ])
        .expect("c1")
        .conflicts;
    assert_eq!(c1.len(), 1);
    assert_eq!(c1[0].property, "box-decoration-break");
    assert!(c1[0].completely_shadowed);

    let c2 = ds
        .lower_candidates(&["box-decoration-clone", "[box-decoration-break:slice]"])
        .expect("c2")
        .conflicts;
    assert_eq!(c2.len(), 1);
    assert_eq!(c2[0].property, "box-decoration-break");
    assert!(c2[0].completely_shadowed);

    let c3 = ds
        .lower_candidates(&["box-decoration-clone", "box-decoration-slice"])
        .expect("c3")
        .conflicts;
    assert_eq!(c3.len(), 1);
    assert_eq!(c3[0].property, "box-decoration-break");
    assert!(c3[0].completely_shadowed);
}

#[test]
fn current_blocks_compound_arbitrary_selector_bypasses_while_keeping_valid_variants() {
    use std::sync::Arc;
    use zenui_style::cascade::{
        CapabilityError, CapabilityStatus, ElementTree, Environment, Facts, Inherited, NodeFacts,
        Resolve, ResolveError, StyleLayers,
    };

    // 1. Compound arbitrary variants injecting combinators or nested `:has()` into `:has(...)`/`:not(...)`
    //    must fail BOTH `compile_checked` and `lower_candidates_checked` under CURRENT.
    for bypass in [
        "[&_>_view]:[view:has(&)]:flex",
        "[&_~_view]:[view:has(&)]:flex",
        "[&_>_view]:[view:not(&)]:flex",
        "[&_>_view]:[view:has(>&)]:flex",
        "[&_>_view]:[view:has(&,_text)]:flex",
        "[&_view]:[view:has(&)]:flex",
        "[&_+_view]:[view:has(&)]:flex",
        "in-[.a]:[:has(&)]:flex",
        "group-hover:[view:has(&)]:flex",
        "has-[view]:[view:has(&)]:flex",
    ] {
        let mut ds = DesignSystem::new();
        let comp_err = ds
            .compile_checked(bypass, CapabilityMatrix::CURRENT)
            .expect_err("compile_checked must reject compound arbitrary bypass");
        assert!(
            matches!(comp_err.status, CapabilityStatus::Unsupported { .. }),
            "compile_checked(`{bypass}`) expected Unsupported, got {comp_err:?}"
        );
        let lower_err = ds
            .lower_candidates_checked(&[bypass], CapabilityMatrix::CURRENT)
            .expect_err("lower_candidates_checked must reject compound arbitrary bypass");
        assert!(
            matches!(
                lower_err,
                crate::lower::LowerError::Capability(CapabilityError {
                    status: CapabilityStatus::Unsupported { .. },
                    ..
                })
            ),
            "lower_candidates_checked(`{bypass}`) expected LowerError::Capability(Unsupported), got {lower_err:?}"
        );
        // Same candidates continue to lower cleanly under FULL_CASCADE.
        assert!(
            ds.lower_candidates(&[bypass]).is_ok(),
            "`{bypass}` must still lower in FULL_CASCADE"
        );
    }

    // 2. Legitimate CURRENT Tailwind variants pass `compile_checked`, `lower_candidates_checked`, and resolve.
    let valid_variants = [
        "*:flex",
        "**:flex",
        "group-hover:flex",
        "peer-checked:flex",
        "in-[.card]:flex",
        "ltr:flex",
        "rtl:flex",
        "inert:flex",
        "not-ltr:flex",
        "not-rtl:flex",
        "not-inert:flex",
        "has-ltr:flex",
        "has-rtl:flex",
        "has-inert:flex",
        "has-[>text]:flex",
        "has-[+text]:flex",
        "not-has-[>text]:flex",
        "[&_>_view]:[&:has(text)]:flex",
        "[view:has(&)]:[&_>_view]:flex",
        "hover:[view:has(&)]:flex",
        "has-[view]:[&:has(text)]:flex",
    ];
    let mut ds = DesignSystem::new();
    for cand in valid_variants {
        assert!(
            ds.compile_checked(cand, CapabilityMatrix::CURRENT)
                .expect("valid CURRENT candidate must compile")
                .is_some(),
            "`{cand}` must remain compiled in CURRENT"
        );
    }
    let lowered = ds
        .lower_candidates_checked(&valid_variants, CapabilityMatrix::CURRENT)
        .expect("all valid CURRENT Tailwind variants must lower cleanly");

    let cur_env = Environment::new();
    let mut tree = ElementTree::new();
    let root = tree
        .add_node(None, NodeFacts::new("view").with_class("card"))
        .unwrap();
    let target = tree
        .add_node(
            Some(root),
            NodeFacts::new("view")
                .with_class("in-[.card]:flex")
                .with_class("has-[>text]:flex"),
        )
        .unwrap();
    let _child_text = tree.add_node(Some(target), NodeFacts::new("text")).unwrap();
    let facts = Facts::in_tree(Arc::new(tree), target);
    let tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&lowered.sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect("CURRENT-checked lowered sheet must resolve under Environment::new()");
    assert_eq!(tr.computed_value("display"), "flex");

    // 3. Unchecked `lower_candidates` (FULL_CASCADE) sheet carrying `:is()` combinators fails Strict check
    //    when resolved under `Environment::new()`, proving `checked_current` is required.
    let unchecked = ds
        .lower_candidates(&["group-hover:flex"])
        .expect("FULL_CASCADE lower");
    let err = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&unchecked.sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect_err("unchecked FULL_CASCADE lowered sheet must fail Strict CURRENT resolve");
    assert!(matches!(
        err,
        ResolveError::Capability(CapabilityError {
            status: CapabilityStatus::Unsupported { .. },
            ..
        })
    ));
}

#[test]
fn current_single_source_lowering_enforces_three_way_parity_and_zero_silent_drops() {
    use std::sync::Arc;
    use zenui_style::cascade::{
        CapabilityError, CapabilityStatus, ElementTree, Environment, Facts, Inherited, NodeFacts,
        Resolve, StyleLayers,
    };

    let blocked_candidates = [
        // `:is()`/`:where()` 含组合符注入 `:has()`/`:not()`。
        "[&_~_view]:[*view:has(:is(&))]:flex",
        "[&_~_view]:[*view:not(:is(&))]:flex",
        "[&~*view]:[view:has(:is(&))]:flex",
        "[&_>_view]:[view:has(:is(&))]:flex",
        "[&_>_view]:[view:not(:is(&))]:flex",
        // 冗余前导 `*` 跨变体绕过与静默丢弃。
        "group-hover:[*view:has(&)]:flex",
        "*:[*view:has(&)]:flex",
        "**:[*view:not(&)]:flex",
        "peer-checked:[*view:has(&)]:flex",
        "group-[.a]:[*view:has(&)]:flex",
        "peer-[.a]:[*view:not(&)]:flex",
        "[&_>_view]:[*view:has(&)]:flex",
        "[&_>_view]:[*view:not(&)]:flex",
        "[&>*view]:[view:has(&)]:flex",
        "[&>*view]:[view:not(&)]:flex",
        "[&>*view]:[view:has(>_&)]:flex",
        "in-[.a]:[*view:has(&)]:flex",
        "has-[view]:[*view:has(&)]:flex",
        "has-[>text]:[*view:has(&)]:flex",
        "has-ltr:[*view:has(&)]:flex",
        "[*view:has(text)]:[view:has(&)]:flex",
        "[&:has(view)]:[*view:has(&)]:flex",
        // `not-*` 复合变体嵌套 `:has()` 与 De Morgan 单分支静默丢弃。
        "not-has-[view]:[view:has(&)]:flex",
        "not-has-[>text]:[view:has(&)]:flex",
        "not-has-checked:[view:has(&)]:flex",
        "not-has-ltr:[view:has(&)]:flex",
        "not-[:has(view)]:[view:has(&)]:flex",
        "not-[&:has(view)]:[view:has(&)]:flex",
        "not-not-has-[view]:[view:has(&)]:flex",
        "not-has-hover:[view:has(&)]:flex",
        // 标签前缀 `&` 拼接与混合逗号分支。
        "[view&]:[view&]:flex",
        "[text&]:[view&]:flex",
        "[view&]:[:hover&]:flex",
        "[view&]:[[data-x]&]:flex",
        "[&_>_view,&.b]:[view:has(&)]:flex",
        "[&_>_view,&.b]:[view:not(&)]:flex",
        "[.a,&]:[view:has(&)]:flex",
    ];

    for cand in blocked_candidates {
        let mut ds = DesignSystem::new();
        let compiled = ds
            .compile_candidate(cand)
            .unwrap_or_else(|| panic!("`{cand}` should compile in FULL_CASCADE"));
        let standalone_err = compiled
            .check_capability(CapabilityMatrix::CURRENT)
            .expect_err("standalone check_capability must reject");
        assert!(
            matches!(standalone_err.status, CapabilityStatus::Unsupported { .. }),
            "check_capability(`{cand}`) expected Unsupported, got {standalone_err:?}"
        );
        let compile_err = ds
            .compile_checked(cand, CapabilityMatrix::CURRENT)
            .expect_err("compile_checked must reject");
        assert!(
            matches!(compile_err.status, CapabilityStatus::Unsupported { .. }),
            "compile_checked(`{cand}`) expected Unsupported, got {compile_err:?}"
        );
        let lower_err = ds
            .lower_candidates_checked(&[cand], CapabilityMatrix::CURRENT)
            .expect_err("lower_candidates_checked must reject without silent drop");
        assert!(
            matches!(
                lower_err,
                crate::lower::LowerError::Capability(CapabilityError {
                    status: CapabilityStatus::Unsupported { .. },
                    ..
                })
            ),
            "lower_candidates_checked(`{cand}`) expected LowerError::Capability(Unsupported), got {lower_err:?}"
        );
    }

    // 自定义工具含嵌套 `AstNode::Rule("view:has(&)")` 与外层变体交互保持三路一致。
    let mut custom_ds = DesignSystem::new();
    custom_ds.register_static_utility(
        "custom-has-wrap",
        vec![crate::order::AstNode::rule(
            "view:has(&)",
            vec![crate::order::AstNode::decl("display", "flex")],
        )],
    );
    for bad in [
        "group-hover:custom-has-wrap",
        "has-[text]:custom-has-wrap",
        "[&_>_text]:custom-has-wrap",
    ] {
        assert!(
            custom_ds
                .compile_checked(bad, CapabilityMatrix::CURRENT)
                .is_err(),
            "compile_checked(`{bad}`) must reject"
        );
        assert!(
            custom_ds
                .lower_candidates_checked(&[bad], CapabilityMatrix::CURRENT)
                .is_err(),
            "lower_candidates_checked(`{bad}`) must reject"
        );
    }
    assert!(
        custom_ds
            .compile_checked("hover:custom-has-wrap", CapabilityMatrix::CURRENT)
            .expect("valid custom rule")
            .is_some()
    );
    let custom_lowered = custom_ds
        .lower_candidates_checked(&["hover:custom-has-wrap"], CapabilityMatrix::CURRENT)
        .expect("valid custom rule lowers");
    assert_eq!(custom_lowered.sheet.rule_count(), 1);

    // 死 `@supports` 变体静态裁剪，活动 `@supports` 变体严格拒绝非法变体组合。
    let mut sup_ds = DesignSystem::new();
    let dead = sup_ds
        .compile_checked(
            "supports-[display:inline-flex]:[view&]:[:hover&]:flex",
            CapabilityMatrix::CURRENT,
        )
        .expect("dead @supports prunes cleanly")
        .expect("known candidate");
    assert!(dead.is_empty());
    let dead_lowered = sup_ds
        .lower_candidates_checked(
            &["supports-[display:inline-flex]:[view&]:[:hover&]:flex"],
            CapabilityMatrix::CURRENT,
        )
        .expect("dead @supports lowers to zero rules");
    assert_eq!(dead_lowered.sheet.rule_count(), 0);
    assert!(
        sup_ds
            .compile_checked(
                "supports-[display:flex]:[view&]:[:hover&]:flex",
                CapabilityMatrix::CURRENT,
            )
            .is_err()
    );
    assert!(
        sup_ds
            .lower_candidates_checked(
                &["supports-[display:flex]:[view&]:[:hover&]:flex"],
                CapabilityMatrix::CURRENT,
            )
            .is_err()
    );

    // CSS 转义/注释 `@supports` 在 `CURRENT` 下沉中保持活动规则且不再静默裁剪。
    for active_sup in [
        r"[@sup\70_orts(display:flex)]:p-[16px]",
        "[@supports/*x*/(display:flex)]:p-[16px]",
    ] {
        let mut esc_ds = DesignSystem::new();
        let lowered = esc_ds
            .lower_candidates_checked(&[active_sup], CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("`{active_sup}` must lower in CURRENT: {e:?}"));
        assert_eq!(lowered.sheet.rule_count(), 1);
        let env = Environment::new();
        let tr = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&lowered.sheet],
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(NodeFacts::new("view").with_class(active_sup)),
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect("escaped/commented @supports resolves under CURRENT");
        assert_eq!(tr.computed_value("padding-top"), "16px");
    }

    // 合法堆叠变体在三路入口均通过，下沉后不丢规则并可在 `Environment::new()` 下正常求解。
    let valid_stacked = [
        "[.b_>_&]:[.a&]:flex",
        "[&.a,&.b]:[view:has(&)]:flex",
        "not-has-hover:flex",
        "not-has-hover:[view:not(&)]:flex",
        "group-hover:peer-focus:flex",
        "in-group-hover:flex",
        "[view&]:hover:flex",
        "hover:[view&]:flex",
        "has-[*view]:flex",
        "[*view:has(&)]:flex",
    ];
    let mut ok_ds = DesignSystem::new();
    for cand in valid_stacked {
        let raw_c = ok_ds
            .compile_candidate(cand)
            .unwrap_or_else(|| panic!("`{cand}` must compile"));
        raw_c
            .check_capability(CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("check_capability(`{cand}`) failed: {e:?}"));
        assert!(
            ok_ds
                .compile_checked(cand, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("compile_checked(`{cand}`) failed: {e:?}"))
                .is_some()
        );
        let lowered = ok_ds
            .lower_candidates_checked(&[cand], CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("lower_candidates_checked(`{cand}`) failed: {e:?}"));
        assert!(
            lowered.sheet.rule_count() >= 1,
            "`{cand}` must emit at least one rule in CURRENT"
        );
    }

    // 实测 `[.b_>_&]:[.a&]:flex` 在 `Environment::new()` 下真实命中并求解 `display: flex`。
    let stacked_cand = "[.b_>_&]:[.a&]:flex";
    let stacked_lowered = ok_ds
        .lower_candidates_checked(&[stacked_cand], CapabilityMatrix::CURRENT)
        .expect("stacked arbitrary variants lower");
    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(None, NodeFacts::new("view").with_class("b"))
        .unwrap();
    let child = tree
        .add_node(
            Some(parent),
            NodeFacts::new("view")
                .with_class("a")
                .with_class(stacked_cand),
        )
        .unwrap();
    let cur_env = Environment::new();
    let tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&stacked_lowered.sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(Arc::new(tree), child),
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect("stacked arbitrary variants resolve under CURRENT");
    assert_eq!(tr.computed_value("display"), "flex");

    // 变体分支/字节预算越界在 `compile_checked` 闭默认拒绝，在 `lower_candidates_checked` 保持 `LowerError::Parse`。
    let mut cap_ds = DesignSystem::new();
    let not_hover12 = format!("{}p-4", "not-hover:".repeat(12));
    let quad_amp14 = format!("{}p-4", "[&&&&]:".repeat(14));
    for capped in [&not_hover12, &quad_amp14] {
        let comp_err = cap_ds
            .compile_checked(capped, CapabilityMatrix::CURRENT)
            .expect_err("compile_checked must reject over-budget candidate");
        assert!(matches!(
            comp_err.status,
            CapabilityStatus::Unsupported { .. }
        ));
        let low_err = cap_ds
            .lower_candidates_checked(&[capped.as_str()], CapabilityMatrix::CURRENT)
            .expect_err("lower_candidates_checked must preserve LowerError::Parse");
        assert!(matches!(low_err, crate::lower::LowerError::Parse(_)));
    }
}

#[test]
fn current_enforces_at_root_empty_branch_and_per_candidate_resource_budget_parity() {
    use zenui_style::cascade::{
        CapabilityError, CapabilityStatus, Environment, Facts, Inherited, NodeFacts, Resolve,
        StyleLayers,
    };

    use crate::order::AstNode;

    let assert_all_four_unsupported = |ds: &mut DesignSystem, cand: &str| {
        let compiled = ds
            .compile_candidate(cand)
            .unwrap_or_else(|| panic!("`{cand}` should compile in FULL_CASCADE"));
        assert!(
            matches!(
                compiled
                    .check_capability(CapabilityMatrix::CURRENT)
                    .expect_err("check_capability must reject")
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "check_capability(`{cand}`) must return Unsupported"
        );
        assert!(
            matches!(
                ds.compile_checked(cand, CapabilityMatrix::CURRENT)
                    .expect_err("compile_checked must reject")
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "compile_checked(`{cand}`) must return Unsupported"
        );
        assert!(
            matches!(
                ds.compile_candidates_checked(&[cand], CapabilityMatrix::CURRENT)
                    .expect_err("compile_candidates_checked must reject")
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "compile_candidates_checked(`{cand}`) must return Unsupported"
        );
        assert!(
            matches!(
                ds.lower_candidates_checked(&[cand], CapabilityMatrix::CURRENT)
                    .expect_err("lower_candidates_checked must reject"),
                crate::lower::LowerError::Capability(CapabilityError {
                    status: CapabilityStatus::Unsupported { .. },
                    ..
                })
            ),
            "lower_candidates_checked(`{cand}`) must return Capability(Unsupported)"
        );
    };

    // 1. `AstNode::AtRoot` rejects non-`@property` / empty children while preserving `@keyframes` S06
    //    and allowing nested `AtRoot([AtRoot([@property])])`.
    let mut ds = DesignSystem::new();
    let prop_ok = AstNode::at_rule(
        "@property",
        "--ok-root-color",
        vec![
            AstNode::decl("syntax", "\"<color>\""),
            AstNode::decl("inherits", "false"),
            AstNode::decl("initial-value", "#ff0000"),
        ],
    );
    ds.register_static_utility(
        "atroot-rule",
        vec![AstNode::at_root(vec![AstNode::rule(
            "view",
            vec![AstNode::decl("display", "flex")],
        )])],
    );
    ds.register_static_utility(
        "atroot-decl",
        vec![AstNode::at_root(vec![AstNode::decl("display", "flex")])],
    );
    ds.register_static_utility(
        "atroot-media",
        vec![AstNode::at_root(vec![AstNode::at_rule(
            "@media",
            "(width >= 1px)",
            vec![AstNode::rule(
                ".foo",
                vec![AstNode::decl("display", "flex")],
            )],
        )])],
    );
    ds.register_static_utility(
        "atroot-supports",
        vec![AstNode::at_root(vec![AstNode::at_rule(
            "@supports",
            "(display: flex)",
            vec![AstNode::decl("display", "flex")],
        )])],
    );
    ds.register_static_utility("atroot-empty", vec![AstNode::at_root(vec![])]);
    ds.register_static_utility(
        "atroot-nested-empty",
        vec![AstNode::at_root(vec![AstNode::at_root(vec![])])],
    );
    ds.register_static_utility(
        "atroot-mixed-prop-media",
        vec![AstNode::at_root(vec![
            prop_ok.clone(),
            AstNode::at_rule(
                "@media",
                "(width >= 1px)",
                vec![AstNode::rule(
                    ".foo",
                    vec![AstNode::decl("display", "flex")],
                )],
            ),
        ])],
    );
    ds.register_static_utility(
        "atroot-keyframes",
        vec![AstNode::at_root(vec![AstNode::at_rule(
            "@keyframes",
            "spin2",
            vec![],
        )])],
    );
    ds.register_static_utility(
        "atroot-nested-prop",
        vec![AstNode::at_root(vec![AstNode::at_root(vec![
            prop_ok.clone(),
        ])])],
    );
    for bad in [
        "atroot-rule",
        "atroot-decl",
        "atroot-media",
        "atroot-supports",
        "atroot-empty",
        "atroot-nested-empty",
        "atroot-mixed-prop-media",
    ] {
        assert_all_four_unsupported(&mut ds, bad);
    }
    let kf_err = ds
        .compile_checked("atroot-keyframes", CapabilityMatrix::CURRENT)
        .expect_err("@keyframes in AtRoot must remain Deferred S06");
    assert!(matches!(
        kf_err.status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    let kf_low = ds
        .lower_candidates_checked(&["atroot-keyframes"], CapabilityMatrix::CURRENT)
        .expect_err("@keyframes in AtRoot must fail lower_candidates_checked");
    assert!(matches!(
        kf_low,
        crate::lower::LowerError::Capability(CapabilityError {
            status: CapabilityStatus::Deferred { step: "S06", .. },
            ..
        })
    ));
    assert!(
        ds.compile_checked("atroot-nested-prop", CapabilityMatrix::CURRENT)
            .expect("nested AtRoot @property passes")
            .is_some()
    );
    let nested_prop_lowered = ds
        .lower_candidates_checked(&["atroot-nested-prop"], CapabilityMatrix::CURRENT)
        .expect("nested AtRoot @property lowers");
    assert_eq!(nested_prop_lowered.sheet.property_count(), 1);

    // 2. `Declaration { value: None }`, `--tw-sort`-only rules, and oversized `--tw-*` internal slot values.
    ds.register_static_utility("u-empty-decl", vec![AstNode::empty_decl("color")]);
    ds.register_static_utility(
        "u-empty-decl-deferred",
        vec![AstNode::empty_decl("backdrop-filter")],
    );
    ds.register_static_utility(
        "u-rule-empty-decl",
        vec![AstNode::rule(
            "view:has(&)",
            vec![AstNode::empty_decl("color")],
        )],
    );
    ds.register_static_utility("u-only-sort", vec![AstNode::decl("--tw-sort", "0")]);
    ds.register_static_utility(
        "u-rule-only-sort",
        vec![AstNode::rule(
            "view:has(&)",
            vec![AstNode::decl("--tw-sort", "0")],
        )],
    );
    ds.register_static_utility(
        "u-huge-tw-ease",
        vec![AstNode::decl(
            "--tw-ease",
            format!("cubic-bezier(0.1, 0.2, 0.3, 0.4{})", " ".repeat(66_000)),
        )],
    );
    for bad in [
        "u-empty-decl",
        "u-empty-decl-deferred",
        "u-rule-empty-decl",
        "[&_>_text]:u-rule-only-sort",
        "u-huge-tw-ease",
    ] {
        assert_all_four_unsupported(&mut ds, bad);
    }
    assert!(
        !ds.compile_candidates(&["u-empty-decl"]).is_empty(),
        "FULL_CASCADE compile_candidates keeps property-sort empty_decl fixture support"
    );

    // 3. Declaration-less `Rule`/`AtRule` custom utilities validate outer selectors/at-rules before
    //    committing hoisted `@property`, and dead `@supports` containers prune cleanly.
    let prop_root = AstNode::at_root(vec![prop_ok]);
    ds.register_static_utility(
        "u-rule-prop",
        vec![AstNode::rule("&", vec![prop_root.clone()])],
    );
    ds.register_static_utility(
        "u-has-rule-prop",
        vec![AstNode::rule("view:has(&)", vec![prop_root.clone()])],
    );
    ds.register_static_utility(
        "u-media-prop",
        vec![AstNode::at_rule(
            "@media",
            "(width >= 10px)",
            vec![prop_root],
        )],
    );
    ds.register_static_utility("u-empty-rule", vec![AstNode::rule("&", vec![])]);
    ds.register_static_utility(
        "u-empty-rule-dead-supports",
        vec![AstNode::rule(
            "view:has(&)",
            vec![AstNode::at_rule(
                "@supports",
                "(display: inline-flex)",
                vec![AstNode::decl("display", "flex")],
            )],
        )],
    );
    ds.register_static_utility(
        "u-media-empty-rule-dead-supports",
        vec![AstNode::at_rule(
            "@media",
            "(width >= 10px)",
            vec![AstNode::rule(
                "view:has(&)",
                vec![AstNode::at_rule(
                    "@supports",
                    "(display: inline-flex)",
                    vec![AstNode::decl("display", "flex")],
                )],
            )],
        )],
    );
    for bad in [
        "[&_>_view]:[view:has(:is(&))]:u-rule-prop",
        "[&_>_view]:[view:not(:is(&))]:u-rule-prop",
        "group-hover:[*view:has(&)]:u-rule-prop",
        "[view&]:[view&]:u-rule-prop",
        "[&_>_view,&.b]:[view:has(&)]:u-rule-prop",
        "[&_>_text]:u-has-rule-prop",
        "[&_>_text]:u-empty-rule-dead-supports",
    ] {
        assert_all_four_unsupported(&mut ds, bad);
    }
    for ok_prop_cand in [
        "hover:u-rule-prop",
        "hover:u-has-rule-prop",
        "hover:u-media-prop",
    ] {
        assert!(
            ds.compile_checked(ok_prop_cand, CapabilityMatrix::CURRENT)
                .expect("valid variant + hoisted @property passes")
                .is_some()
        );
        let lowered = ds
            .lower_candidates_checked(&[ok_prop_cand], CapabilityMatrix::CURRENT)
            .expect("valid variant + hoisted @property lowers");
        assert_eq!(lowered.sheet.rule_count(), 0);
        assert_eq!(lowered.sheet.property_count(), 1);
    }
    for dead_container in [
        "u-empty-rule-dead-supports",
        "u-media-empty-rule-dead-supports",
    ] {
        let compiled = ds
            .compile_checked(dead_container, CapabilityMatrix::CURRENT)
            .expect("dead @supports container passes")
            .expect("known utility");
        assert!(
            compiled.is_empty(),
            "`{dead_container}` must prune empty containers after removing inactive @supports"
        );
        assert!(
            ds.compile_candidates_checked(&[dead_container], CapabilityMatrix::CURRENT)
                .expect("batch checked")
                .is_empty()
        );
        let lowered = ds
            .lower_candidates_checked(&[dead_container], CapabilityMatrix::CURRENT)
            .expect("lowered dead container");
        assert_eq!(
            (lowered.sheet.rule_count(), lowered.sheet.property_count()),
            (0, 0)
        );
    }
    let fc_prop = ds
        .lower_candidates(&["[&_>_text]:u-has-rule-prop"])
        .expect("FULL_CASCADE continues hoisting @property");
    assert_eq!(fc_prop.sheet.property_count(), 1);

    // 4. Per-candidate resource-budget parity (`MAX_BLOCK_DEPTH = 32`, interner byte caps,
    //    `MAX_LOWERED_SELECTOR_BYTES`, and over-budget custom utility ASTs).
    let mut deep_media = vec![AstNode::decl("display", "flex")];
    for _ in 0..33 {
        deep_media = vec![AstNode::at_rule("@media", "(width >= 1px)", deep_media)];
    }
    ds.register_static_utility("u-media-33", deep_media);
    let sm33_flex = format!("{}flex", "sm:".repeat(33));
    let sm32_container = format!("{}container", "sm:".repeat(32));
    let hover33_flex = format!("{}flex", "hover:".repeat(33));
    let sm32_media_prop = format!("{}u-media-prop", "sm:".repeat(32));
    let sm33_empty_rule = format!("{}u-empty-rule", "sm:".repeat(33));
    let sm33_only_sort = format!("{}u-only-sort", "sm:".repeat(33));
    let long_tw_sort = format!("[--tw-sort:{}]", "a".repeat(17_000));
    for over_budget in [
        sm33_flex.as_str(),
        sm32_container.as_str(),
        hover33_flex.as_str(),
        "u-media-33",
        sm32_media_prop.as_str(),
        sm33_empty_rule.as_str(),
        sm33_only_sort.as_str(),
        long_tw_sort.as_str(),
    ] {
        let compiled = ds
            .compile_candidate(over_budget)
            .unwrap_or_else(|| panic!("`{over_budget}` should compile"));
        assert!(matches!(
            compiled
                .check_capability(CapabilityMatrix::CURRENT)
                .expect_err("check_capability must reject over-budget candidate")
                .status,
            CapabilityStatus::Unsupported { .. }
        ));
        assert!(matches!(
            ds.compile_checked(over_budget, CapabilityMatrix::CURRENT)
                .expect_err("compile_checked must reject over-budget candidate")
                .status,
            CapabilityStatus::Unsupported { .. }
        ));
        assert!(matches!(
            ds.compile_candidates_checked(&[over_budget], CapabilityMatrix::CURRENT)
                .expect_err("compile_candidates_checked must reject over-budget candidate")
                .status,
            CapabilityStatus::Unsupported { .. }
        ));
        assert!(matches!(
            ds.lower_candidates_checked(&[over_budget], CapabilityMatrix::CURRENT)
                .expect_err("lower_candidates_checked must preserve LowerError::Parse"),
            crate::lower::LowerError::Parse(_)
        ));
    }

    // Exact boundary `sm:`×32 + `flex` passes all 4 entry points and resolves under `Environment::new()`.
    let sm32_flex = format!("{}flex", "sm:".repeat(32));
    assert!(
        ds.compile_checked(&sm32_flex, CapabilityMatrix::CURRENT)
            .expect("32 nested @media meets MAX_BLOCK_DEPTH")
            .is_some()
    );
    let sm32_lowered = ds
        .lower_candidates_checked(&[sm32_flex.as_str()], CapabilityMatrix::CURRENT)
        .expect("32 nested @media lowers");
    assert_eq!(sm32_lowered.sheet.rule_count(), 1);
    let env = Environment::new();
    let tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sm32_lowered.sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class(&sm32_flex)),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("32 nested @media resolves under CURRENT");
    assert_eq!(tr.computed_value("display"), "flex");

    // Interner name/value/encoded-key byte limits fail consistently across all 4 Tailwind entry points.
    let long_custom_cand = format!("[--{}:1px]", "a".repeat(1_100));
    let huge_var_cand = format!("w-[var(--x,{})]", "y".repeat(66_000));
    ds.register_static_utility(
        "u-huge-custom-val",
        vec![AstNode::decl("--x", "z".repeat(66_000))],
    );
    ds.register_static_utility(
        "u-encoded-overflow",
        vec![AstNode::decl("--x", "1 ".repeat(15_000))],
    );
    ds.register_static_utility(
        "u-at-prop-long-name",
        vec![AstNode::at_root(vec![AstNode::at_rule(
            "@property",
            format!("--{}", "a".repeat(1_100)),
            vec![
                AstNode::decl("syntax", "\"*\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", "1px"),
            ],
        )])],
    );
    ds.register_static_utility(
        "u-at-prop-huge-init",
        vec![AstNode::at_root(vec![AstNode::at_rule(
            "@property",
            "--huge-init",
            vec![
                AstNode::decl("syntax", "\"*\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", "x".repeat(66_000)),
            ],
        )])],
    );
    for bad in [
        long_custom_cand.as_str(),
        huge_var_cand.as_str(),
        "u-huge-custom-val",
        "u-encoded-overflow",
        "u-at-prop-long-name",
        "u-at-prop-huge-init",
    ] {
        assert_all_four_unsupported(&mut ds, bad);
    }

    // Over-budget custom utility AST fails closed in `compile_checked` / `compile_candidates_checked`
    // while preserving `LowerError::Parse` in `lower_candidates_checked`.
    let mut deep_ast = vec![AstNode::decl("display", "flex")];
    for _ in 0..65 {
        deep_ast = vec![AstNode::rule("&", deep_ast)];
    }
    ds.register_static_utility("u-ast-depth-65", deep_ast);
    assert!(ds.compile_candidate("u-ast-depth-65").is_none());
    assert!(matches!(
        ds.compile_checked("u-ast-depth-65", CapabilityMatrix::CURRENT)
            .expect_err("compile_checked must reject over-budget custom utility AST")
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        ds.compile_candidates_checked(&["u-ast-depth-65"], CapabilityMatrix::CURRENT)
            .expect_err("compile_candidates_checked must reject over-budget custom utility AST")
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        ds.lower_candidates_checked(&["u-ast-depth-65"], CapabilityMatrix::CURRENT)
            .expect_err("lower_candidates_checked must preserve LowerError::Parse"),
        crate::lower::LowerError::Parse(_)
    ));
}

#[test]
fn property_descriptor_parity_and_non_at_root_property_scoping() {
    use crate::order::AstNode;

    let assert_all_four_unsupported = |ds: &mut DesignSystem, cand: &str| {
        let compiled = ds
            .compile_candidate(cand)
            .unwrap_or_else(|| panic!("expected `{cand}` to compile"));
        assert!(
            matches!(
                compiled
                    .check_capability(CapabilityMatrix::CURRENT)
                    .expect_err("check_capability must reject")
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "check_capability failed to reject `{cand}`"
        );
        assert!(
            ds.compile_checked(cand, CapabilityMatrix::CURRENT).is_err(),
            "compile_checked failed to reject `{cand}`"
        );
        assert!(
            ds.compile_candidates_checked(&[cand], CapabilityMatrix::CURRENT)
                .is_err(),
            "compile_candidates_checked failed to reject `{cand}`"
        );
        assert!(
            ds.lower_candidates_checked(&[cand], CapabilityMatrix::CURRENT)
                .is_err(),
            "lower_candidates_checked failed to reject `{cand}`"
        );
    };

    let mut ds = DesignSystem::new();
    // 1. Duplicate invalid-then-valid `@property` `syntax` fails all 4 `CURRENT` entry points.
    ds.register_static_utility(
        "u-dup-bad-prop",
        vec![AstNode::at_root(vec![AstNode::at_rule(
            "@property",
            "--dup-bad",
            vec![
                AstNode::decl("syntax", "\"<bogus>\""),
                AstNode::decl("syntax", "\"*\""),
                AstNode::decl("inherits", "false"),
            ],
        )])],
    );
    assert_all_four_unsupported(&mut ds, "u-dup-bad-prop");

    // 2. Bare (non-`AtRoot`) `@property` definitions.
    let prop_node = || {
        AstNode::at_rule(
            "@property",
            "--scoped-prop",
            vec![
                AstNode::decl("syntax", "\"<color>\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", "rgb(1, 2, 3)"),
            ],
        )
    };
    ds.register_static_utility("u-bare-top-prop", vec![prop_node()]);
    ds.register_static_utility(
        "u-bare-media-prop",
        vec![AstNode::at_rule(
            "@media",
            "(width >= 10000px)",
            vec![prop_node()],
        )],
    );
    ds.register_static_utility(
        "u-bare-active-sup-prop",
        vec![AstNode::at_rule(
            "@supports",
            "(display: flex)",
            vec![prop_node()],
        )],
    );
    ds.register_static_utility(
        "u-bare-dead-sup-prop",
        vec![AstNode::at_rule(
            "@supports",
            "(display: inline-flex)",
            vec![prop_node()],
        )],
    );
    ds.register_static_utility(
        "u-bare-container-prop",
        vec![AstNode::at_rule(
            "@container",
            "(width >= 1px)",
            vec![prop_node()],
        )],
    );
    ds.register_static_utility(
        "u-bare-rule-prop",
        vec![AstNode::rule("&:hover", vec![prop_node()])],
    );
    ds.register_static_utility("u-atroot-prop", vec![AstNode::at_root(vec![prop_node()])]);

    // Nested or variant-wrapped bare `@property` must be rejected in `CURRENT` and never hoisted in `FULL_CASCADE`.
    let forbidden_bare = [
        "u-bare-media-prop",
        "u-bare-active-sup-prop",
        "u-bare-container-prop",
        "u-bare-rule-prop",
        "dark:u-bare-top-prop",
        "hover:u-bare-top-prop",
        "md:u-bare-top-prop",
        "supports-[display:flex]:u-bare-top-prop",
        "@md:u-bare-top-prop",
    ];
    let env_full = Environment::full_cascade();
    for cand in forbidden_bare {
        assert_all_four_unsupported(&mut ds, cand);
        let lowered_full = ds
            .lower_candidates(&[cand])
            .expect("FULL_CASCADE lower_candidates must not fail on dropped nested @property");
        assert_eq!(
            lowered_full.sheet.property_count(),
            0,
            "FULL_CASCADE must not unconditionally hoist nested/variant bare `@property` for `{cand}`"
        );
        let lowered_checked = ds
            .lower_candidates_checked(&[cand], CapabilityMatrix::FULL_CASCADE)
            .expect("FULL_CASCADE lower_candidates_checked");
        assert_eq!(lowered_checked.sheet.property_count(), 0);
        // Verify computed style does not observe a silently hoisted initial value.
        let use_sheet = zenui_style::cascade::CompiledSheet::parse_css(
            "view { color: var(--scoped-prop, rgb(9, 8, 7)); }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .unwrap();
        let tr = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&lowered_full.sheet, &use_sheet],
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(NodeFacts::new("view").with_class(cand)),
            &Inherited::root(&env_full),
            None,
            &env_full,
        )
        .unwrap();
        assert_eq!(tr.computed_value("color"), "rgb(9, 8, 7)");
    }

    // Positive controls: unnested bare `@property` (no variants) and `AtRoot` (even under variants) still hoist.
    for ok_cand in [
        "u-bare-top-prop",
        "dark:u-atroot-prop",
        "hover:u-atroot-prop",
        "dark:border",
    ] {
        assert!(
            ds.compile_checked(ok_cand, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_cand}` must remain allowed under CURRENT"
        );
        let lowered = ds
            .lower_candidates_checked(&[ok_cand], CapabilityMatrix::CURRENT)
            .unwrap();
        assert!(
            lowered.sheet.property_count() >= 1,
            "`{ok_cand}` must hoist its `@property`"
        );
    }
    let dark_shadow = ds
        .lower_candidates_checked(&["dark:shadow-md"], CapabilityMatrix::FULL_CASCADE)
        .unwrap();
    assert!(dark_shadow.sheet.property_count() >= 1);

    // Dead `@supports` wrapping bare `@property` prunes cleanly to `(0, 0)` under `CURRENT`.
    for dead_cand in [
        "u-bare-dead-sup-prop",
        "supports-[display:inline-flex]:u-bare-top-prop",
    ] {
        assert!(
            ds.compile_checked(dead_cand, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some()
        );
        let lowered = ds
            .lower_candidates_checked(&[dead_cand], CapabilityMatrix::CURRENT)
            .unwrap();
        assert_eq!(lowered.sheet.rule_count(), 0);
        assert_eq!(lowered.sheet.property_count(), 0);
    }

    // Confirm `CapabilityStatus::Unsupported` diagnostic specifically for nested bare `@property`.
    assert!(matches!(
        ds.compile_checked("dark:u-bare-top-prop", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
}

#[test]
fn full_cascade_tailwind_resource_budget_parity_across_all_five_entry_points() {
    use crate::order::AstNode;

    let mut ds = DesignSystem::new();
    let mut deep_ast = vec![AstNode::decl("display", "flex")];
    for _ in 0..65 {
        deep_ast = vec![AstNode::rule("&", deep_ast)];
    }
    ds.register_static_utility("u-ast-depth-65", deep_ast);

    let mut media_33 = vec![AstNode::decl("display", "flex")];
    for _ in 0..33 {
        media_33 = vec![AstNode::at_rule("@media", "(width >= 1px)", media_33)];
    }
    ds.register_static_utility("u-media-33", media_33);
    ds.register_static_utility("u-empty-rule", vec![AstNode::rule("&", vec![])]);
    ds.register_static_utility(
        "u-media-prop",
        vec![AstNode::at_rule(
            "@media",
            "(width >= 1px)",
            vec![AstNode::at_root(vec![AstNode::at_rule(
                "@property",
                "--p-ok",
                vec![
                    AstNode::decl("syntax", "\"*\""),
                    AstNode::decl("inherits", "false"),
                ],
            )])],
        )],
    );
    ds.register_static_utility(
        "u-huge-custom-val",
        vec![AstNode::decl("--x", "z".repeat(66_000))],
    );
    ds.register_static_utility(
        "u-encoded-overflow",
        vec![AstNode::decl("--x", "1 ".repeat(13_500))],
    );
    ds.register_static_utility(
        "u-huge-tw-ease",
        vec![AstNode::decl(
            "transition-timing-function",
            format!("cubic-bezier(0.1, 0.2, 0.3, 0.4{})", " ".repeat(66_000)),
        )],
    );
    ds.register_static_utility(
        "u-at-prop-long-name",
        vec![AstNode::at_root(vec![AstNode::at_rule(
            "@property",
            format!("--{}", "a".repeat(1_100)),
            vec![
                AstNode::decl("syntax", "\"*\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", "1px"),
            ],
        )])],
    );
    ds.register_static_utility(
        "u-at-prop-huge-init",
        vec![AstNode::at_root(vec![AstNode::at_rule(
            "@property",
            "--huge-init",
            vec![
                AstNode::decl("syntax", "\"*\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", "x".repeat(66_000)),
            ],
        )])],
    );
    ds.register_static_utility(
        "u-empty-decl",
        vec![AstNode::Declaration {
            property: "display".to_owned(),
            value: None,
            important: false,
        }],
    );

    let sm33_flex = format!("{}flex", "sm:".repeat(33));
    let hover33_flex = format!("{}flex", "hover:".repeat(33));
    let sm33_empty = format!("{}u-empty-rule", "sm:".repeat(33));
    let sm32_media_prop = format!("{}u-media-prop", "sm:".repeat(32));
    let huge_sel = format!("group-[{}]:z-10", "&".repeat(5_000));
    let long_custom = format!("[--{}:1px]", "a".repeat(1_100));
    let huge_var = format!("w-[var(--x,{})]", "y".repeat(66_000));

    // Over-budget AST candidate fails compile_checked / compile_candidates_checked / lower_candidates* in FULL_CASCADE.
    assert!(matches!(
        ds.compile_checked("u-ast-depth-65", CapabilityMatrix::FULL_CASCADE)
            .expect_err("compile_checked(FULL_CASCADE) must reject over-budget AST")
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(
        ds.compile_candidates_checked(&["u-ast-depth-65"], CapabilityMatrix::FULL_CASCADE)
            .is_err()
    );
    assert!(matches!(
        ds.lower_candidates_checked(&["u-ast-depth-65"], CapabilityMatrix::FULL_CASCADE)
            .expect_err("lower_candidates_checked(FULL_CASCADE) must preserve LowerError::Parse"),
        crate::lower::LowerError::Parse(_)
    ));
    assert!(ds.lower_candidates(&["u-ast-depth-65"]).is_err());

    let over_budget_compilable = [
        sm33_flex.as_str(),
        hover33_flex.as_str(),
        "u-media-33",
        sm33_empty.as_str(),
        sm32_media_prop.as_str(),
        huge_sel.as_str(),
        long_custom.as_str(),
        huge_var.as_str(),
        "u-huge-custom-val",
        "u-encoded-overflow",
        "u-huge-tw-ease",
        "u-at-prop-long-name",
        "u-at-prop-huge-init",
    ];
    for cand in over_budget_compilable {
        let compiled = ds
            .compile_candidate(cand)
            .unwrap_or_else(|| panic!("expected `{cand}` to compile"));
        assert!(
            matches!(
                compiled
                    .check_capability(CapabilityMatrix::FULL_CASCADE)
                    .expect_err("check_capability(FULL_CASCADE) must reject over-budget candidate")
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "check_capability(FULL_CASCADE) failed to reject `{cand}`"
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
            matches!(
                ds.lower_candidates_checked(&[cand], CapabilityMatrix::FULL_CASCADE)
                    .expect_err("lower_candidates_checked(FULL_CASCADE) must reject"),
                crate::lower::LowerError::Parse(_)
            ),
            "lower_candidates_checked(FULL_CASCADE) must preserve LowerError::Parse for `{cand}`"
        );
        assert!(
            ds.lower_candidates(&[cand]).is_err(),
            "lower_candidates must reject `{cand}`"
        );
    }

    // Positive controls: within-budget and tolerant FULL_CASCADE candidates pass all 5 entry points.
    let sm32_flex = format!("{}flex", "sm:".repeat(32));
    for ok_cand in [sm32_flex.as_str(), "in-[>p]:p-4", "u-empty-decl"] {
        let compiled = ds.compile_candidate(ok_cand).expect("compiles");
        assert!(
            compiled
                .check_capability(CapabilityMatrix::FULL_CASCADE)
                .is_ok(),
            "check_capability(FULL_CASCADE) must accept `{ok_cand}`"
        );
        assert!(
            ds.compile_checked(ok_cand, CapabilityMatrix::FULL_CASCADE)
                .expect("compile_checked")
                .is_some()
        );
        assert!(
            ds.compile_candidates_checked(&[ok_cand], CapabilityMatrix::FULL_CASCADE)
                .is_ok()
        );
        assert!(
            ds.lower_candidates_checked(&[ok_cand], CapabilityMatrix::FULL_CASCADE)
                .is_ok()
        );
        assert!(ds.lower_candidates(&[ok_cand]).is_ok());
    }
}
