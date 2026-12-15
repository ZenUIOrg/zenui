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
