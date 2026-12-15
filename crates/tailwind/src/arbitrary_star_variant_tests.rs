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
            "supports-[display:block]:[view&]:[:hover&]:flex",
            CapabilityMatrix::CURRENT,
        )
        .expect("dead @supports prunes cleanly")
        .expect("known candidate");
    assert!(dead.is_empty());
    let dead_lowered = sup_ds
        .lower_candidates_checked(
            &["supports-[display:block]:[view&]:[:hover&]:flex"],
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
