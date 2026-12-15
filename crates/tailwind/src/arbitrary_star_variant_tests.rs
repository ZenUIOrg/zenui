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
