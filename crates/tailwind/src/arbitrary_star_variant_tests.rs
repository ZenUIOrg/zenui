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
}
