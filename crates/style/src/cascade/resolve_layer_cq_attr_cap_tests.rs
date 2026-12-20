use std::sync::Arc;

use super::{
    CapabilityMatrix, CapabilityStatus, CascadePseudoElement, CompiledSheet, ContainerTypeFact,
    ElementTree, Environment, Facts, FixedPx, Inherited, NodeFacts, PropertyId, Resolve,
    ResolveTrace, StandardProperty, StyleLayers,
};

fn resolve_full_standalone(
    css: &str,
    node: NodeFacts,
    inherited: &Inherited,
    parent: Option<&super::ComputedStyle>,
    env: &Environment,
) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect("parse css");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(&layers, &Facts::standalone(node), inherited, parent, env)
        .expect("resolve")
}

#[test]
fn multihop_layer_inherit_preserves_truncated_fill_layer_length_without_period_collapse() {
    let env = Environment::full_cascade();
    let css = r#"
        /* Case A: N=4, M=2 -> N=3 -> N=4 (exact divisor M|N still retains seed length 2) */
        #a-p {
            background-image: url(a), url(b), url(c), url(d);
            background-repeat: no-repeat, repeat;
            background-size: 10px, 20px;
            background-blend-mode: multiply, screen;
            mask-image: url(a), url(b), url(c), url(d);
            mask-repeat: no-repeat, repeat;
            mask-composite: add, subtract;
        }
        #a-c {
            background-image: url(a), url(b), url(c);
            background-repeat: inherit;
            background-size: inherit;
            background-blend-mode: inherit;
            mask-image: url(a), url(b), url(c);
            mask-repeat: inherit;
            mask-composite: inherit;
        }
        #a-gc {
            background-image: url(a), url(b), url(c), url(d);
            background-repeat: inherit;
            background-size: inherit;
            background-blend-mode: inherit;
            mask-image: url(a), url(b), url(c), url(d);
            mask-repeat: inherit;
            mask-composite: inherit;
        }

        /* Case B: N=5, M=4 periodic -> N=3 -> N=4 (retains M=4, NOT collapsed to p=2) */
        #b-p {
            background-image: url(a), url(b), url(c), url(d), url(e);
            background-repeat: no-repeat, repeat, no-repeat, repeat;
        }
        #b-c {
            background-image: url(a), url(b), url(c);
            background-repeat: inherit;
        }
        #b-gc {
            background-image: url(a), url(b), url(c), url(d);
            background-repeat: inherit;
        }

        /* Case C: N=2, M=4 -> N=4 (parent truncates to K=min(4,2)=2) */
        #c-p {
            background-image: url(a), url(b);
            background-repeat: no-repeat, repeat, space, round;
        }
        #c-c {
            background-image: url(a), url(b), url(c), url(d);
            background-repeat: inherit;
        }

        /* Case D: all-identical list stays Eq-canonical with single-item parent */
        #d-1 {
            background-image: url(a), url(b), url(c);
            background-repeat: no-repeat;
        }
        #d-2 {
            background-image: url(a), url(b), url(c);
            background-repeat: no-repeat, no-repeat;
        }

        /* Case E: N=4, M=2 vs N=4, M=4 have distinct FillLayer inheritance state */
        #e1-p {
            background-image: url(a), url(b), url(c), url(d);
            background-repeat: no-repeat, repeat;
        }
        #e2-p {
            background-image: url(a), url(b), url(c), url(d);
            background-repeat: no-repeat, repeat, no-repeat, repeat;
        }

        /* Case F: N=5, M=3 -> N=2 -> N=4 (child truncates seed to 2, grandchild cycles 2) */
        #f-p {
            background-image: url(a), url(b), url(c), url(d), url(e);
            background-repeat: no-repeat, repeat, space;
        }
        #f-c {
            background-image: url(a), url(b);
            background-repeat: inherit;
        }
        #f-gc {
            background-image: url(a), url(b), url(c), url(d);
            background-repeat: inherit;
        }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let run = |id: &str, parent: Option<&super::ComputedStyle>| -> ResolveTrace {
        let inherited = parent.map_or_else(|| Inherited::root(&env), Inherited::from_parent);
        Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_id(id)),
            &inherited,
            parent,
            &env,
        )
        .unwrap()
    };

    // Case A
    let ap = run("a-p", None);
    let ac = run("a-c", Some(&ap.style));
    let agc = run("a-gc", Some(&ac.style));
    assert_eq!(
        ap.computed_value("background-repeat"),
        "no-repeat, repeat, no-repeat, repeat"
    );
    assert_eq!(
        ac.computed_value("background-repeat"),
        "no-repeat, repeat, no-repeat"
    );
    assert_eq!(
        agc.computed_value("background-repeat"),
        "no-repeat, repeat, no-repeat, repeat"
    );
    assert_eq!(
        agc.computed_value("background-size"),
        "10px auto, 20px auto, 10px auto, 20px auto"
    );
    assert_eq!(
        agc.computed_value("background-blend-mode"),
        "multiply, screen, multiply, screen"
    );
    assert_eq!(
        agc.computed_value("mask-repeat"),
        "no-repeat, repeat, no-repeat, repeat"
    );
    assert_eq!(
        agc.computed_value("mask-composite"),
        "add, subtract, add, subtract"
    );

    // Case B
    let bp = run("b-p", None);
    let bc = run("b-c", Some(&bp.style));
    let bgc = run("b-gc", Some(&bc.style));
    assert_eq!(
        bp.computed_value("background-repeat"),
        "no-repeat, repeat, no-repeat, repeat, no-repeat"
    );
    assert_eq!(
        bc.computed_value("background-repeat"),
        "no-repeat, repeat, no-repeat"
    );
    assert_eq!(
        bgc.computed_value("background-repeat"),
        "no-repeat, repeat, no-repeat, no-repeat"
    );

    // Case C
    let cp = run("c-p", None);
    let cc = run("c-c", Some(&cp.style));
    assert_eq!(cp.computed_value("background-repeat"), "no-repeat, repeat");
    assert_eq!(
        cc.computed_value("background-repeat"),
        "no-repeat, repeat, no-repeat, repeat"
    );

    // Case D
    let d1 = run("d-1", None);
    let d2 = run("d-2", None);
    assert_eq!(d1.style, d2.style);

    // Case E
    let e1p = run("e1-p", None);
    let e2p = run("e2-p", None);
    assert_ne!(e1p.style, e2p.style);
    let e1c = run("a-c", Some(&e1p.style));
    let e2c = run("a-c", Some(&e2p.style));
    let e1gc = run("a-gc", Some(&e1c.style));
    let e2gc = run("a-gc", Some(&e2c.style));
    assert_eq!(
        e1gc.computed_value("background-repeat"),
        "no-repeat, repeat, no-repeat, repeat"
    );
    assert_eq!(
        e2gc.computed_value("background-repeat"),
        "no-repeat, repeat, no-repeat, no-repeat"
    );

    // Case F
    let fp = run("f-p", None);
    let fc = run("f-c", Some(&fp.style));
    let fgc = run("f-gc", Some(&fc.style));
    assert_eq!(fc.computed_value("background-repeat"), "no-repeat, repeat");
    assert_eq!(
        fgc.computed_value("background-repeat"),
        "no-repeat, repeat, no-repeat, repeat"
    );
}

#[test]
fn css_color_4_scientific_notation_includes_explicit_plus_exponent_matching_chrome() {
    let env = Environment::full_cascade();
    let cases = [
        ("color(srgb 1e6 0 0)", "color(srgb 1.00000e+6 0 0)"),
        ("color(srgb 1.5e6 0 0)", "color(srgb 1.50000e+6 0 0)"),
        ("color(srgb 1.234567e6 0 0)", "color(srgb 1.23457e+6 0 0)"),
        ("color(srgb 1e10 0 0)", "color(srgb 1.00000e+10 0 0)"),
        ("color(srgb 1e20 0 0)", "color(srgb 1.00000e+20 0 0)"),
        ("color(srgb 999999 0 0)", "color(srgb 999999 0 0)"),
        ("color(srgb 999999.9 0 0)", "color(srgb 1.00000e+6 0 0)"),
        ("color(srgb -1e6 0 0)", "color(srgb -1.00000e+6 0 0)"),
        ("color(srgb 1e-6 0 0)", "color(srgb 0.000001 0 0)"),
        ("color(srgb 1e-7 0 0)", "color(srgb 1.00000e-7 0 0)"),
        ("color(srgb -1e-7 0 0)", "color(srgb -1.00000e-7 0 0)"),
        ("color(srgb 3.40282e38 0 0)", "color(srgb 3.40282e+38 0 0)"),
        ("oklab(0.5 1e6 1e-7)", "oklab(0.5 1.00000e+6 1.00000e-7)"),
        ("lab(50 1e6 -1e-7)", "lab(50 1.00000e+6 -1.00000e-7)"),
        (
            "color(display-p3 1e6 1e-6 0)",
            "color(display-p3 1.00000e+6 0.000001 0)",
        ),
        (
            "color(xyz-d65 1e10 0 1e-7)",
            "color(xyz-d65 1.00000e+10 0 1.00000e-7)",
        ),
    ];
    for (input, expected) in cases {
        let css = format!("#c {{ color: {input}; }}");
        let tr = resolve_full_standalone(
            &css,
            NodeFacts::new("div").with_id("c"),
            &Inherited::root(&env),
            None,
            &env,
        );
        assert_eq!(tr.computed_value("color"), expected, "color `{input}`");
    }
}

#[test]
fn id_and_class_selectors_honor_explicit_attrs_in_standalone_and_tree() {
    let env = Environment::full_cascade();
    let css = r#"
        #foo { z-index: 1; }
        #old { z-index: 2; }
        #new { z-index: 3; }
        #\  { z-index: 4; }
        [id=""] { order: 7; }
        .a.b.c.d.e { padding-top: 12px; }
        .a { padding-right: 4px; }
        .b { padding-bottom: 5px; }
        .c420 { padding-left: 24px; }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let check_both = |node: NodeFacts| -> (ResolveTrace, ResolveTrace) {
        let st = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(node.clone()),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        let mut tree = ElementTree::new();
        let id = tree.add_node(None, node).unwrap();
        let tt = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(Arc::new(tree), id),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        (st, tt)
    };

    // `attrs["id"]` matches `#foo` and overrides `NodeFacts.id` (including empty-string shadowing).
    let (s1, t1) = check_both(NodeFacts::new("div").with_attr("id", "foo"));
    assert_eq!(s1.computed_value("z-index"), "1");
    assert_eq!(t1.computed_value("z-index"), "1");

    let (s2, t2) = check_both(NodeFacts::new("div").with_id("old").with_attr("id", "new"));
    assert_eq!(s2.computed_value("z-index"), "3");
    assert_eq!(t2.computed_value("z-index"), "3");

    let (s3, t3) = check_both(NodeFacts::new("div").with_id("old").with_attr("id", ""));
    assert_eq!(s3.computed_value("z-index"), "auto");
    assert_eq!(s3.computed_value("order"), "7");
    assert_eq!(t3.computed_value("z-index"), "auto");
    assert_eq!(t3.computed_value("order"), "7");

    let (s4, t4) = check_both(NodeFacts::new("div").with_attr("id", " "));
    assert_eq!(s4.computed_value("z-index"), "4");
    assert_eq!(t4.computed_value("z-index"), "4");

    // `attrs["class"]` splits on exact HTML/CSS ASCII whitespace, NOT VT (`\x0b`) or NBSP.
    let ws_node = NodeFacts::new("div").with_attr("class", "a\tb\nc\x0cd\re");
    assert!(ws_node.has_class("a"));
    assert!(ws_node.has_class("e"));
    assert!(!ws_node.has_class(""));
    let (s5, t5) = check_both(ws_node);
    assert_eq!(s5.computed_value("padding-top"), "12px");
    assert_eq!(t5.computed_value("padding-top"), "12px");

    let non_ws_node = NodeFacts::new("div").with_attr("class", "a\x0bb a\u{00A0}b");
    assert!(!non_ws_node.has_class("a"));
    assert!(!non_ws_node.has_class("b"));
    let (s6, t6) = check_both(non_ws_node);
    assert_eq!(s6.computed_value("padding-right"), "0px");
    assert_eq!(s6.computed_value("padding-bottom"), "0px");
    assert_eq!(t6.computed_value("padding-right"), "0px");
    assert_eq!(t6.computed_value("padding-bottom"), "0px");

    // Empty `attrs["class"]` shadows `NodeFacts.classes`.
    let shadowed_cls = NodeFacts::new("div")
        .with_classes(["a"])
        .with_attr("class", "");
    assert!(!shadowed_cls.has_class("a"));
    let (s7, t7) = check_both(shadowed_cls);
    assert_eq!(s7.computed_value("padding-right"), "0px");
    assert_eq!(t7.computed_value("padding-right"), "0px");

    // Large `attrs["class"]` exercises `ClassIndex::AttrSpans` O(log K) binary search.
    let big_classes = (0..500)
        .map(|i| format!("c{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let big_node = NodeFacts::new("div").with_attr("class", big_classes);
    assert!(big_node.has_class("c420"));
    assert!(!big_node.has_class("c999"));
    let (s8, t8) = check_both(big_node);
    assert_eq!(s8.computed_value("padding-left"), "24px");
    assert_eq!(t8.computed_value("padding-left"), "24px");
}

#[test]
fn css_container_resets_promotions_and_pseudos_override_host_facts_end_to_end() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --len { syntax: "<length>"; inherits: true; initial-value: 0px; }
        #gp { --len: 30px; }
        #p-reset-type { container-type: normal; --theme: dark; --len: 30px; }
        #p-reset-name { container-name: none; --theme: dark; --len: 20px; }
        #p-reset-both { container: none / normal; --theme: dark; --len: 30px; }
        #p-reset-all { all: unset; --theme: dark; }
        #p-reset-var { --r: none / normal; container: var(--r); --theme: dark; }
        #p-promote { container-type: inline-size; container-name: card; }
        #p-downgrade { container-type: inline-size; }
        #gp-reset { container-type: normal; }
        #p-outer-cq { --len: 30px; }

        #c { width: 10cqw; height: 10cqh; }
        #p-reset-both::before { content: ""; width: 10cqw; }

        @container (width > 250px) { #c, #p-reset-both::before { z-index: 10; } }
        @container (width > 100px) and (width < 250px) { #c { order: 20; } }
        @container outer (width > 250px) { #c { padding-top: 11px; } }
        @container box (width > 100px) { #c { padding-right: 12px; } }
        @container box { #c, #p-reset-both::before { padding-bottom: 13px; } }
        @container style(--theme: dark) { #c { padding-left: 14px; } }
        @container box style(--theme: dark) { #c { margin-top: 15px; } }
        @container card (width > 150px) { #c { margin-right: 16px; } }
        @container style(--len: 10cqw) { #c { margin-bottom: 17px; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let make_tree = |gp_id: &str,
                     gp_type: ContainerTypeFact,
                     p_id: &str,
                     p_type: ContainerTypeFact,
                     p_names: &[&str]| {
        let mut tree = ElementTree::new();
        let gp = tree
            .add_node(
                None,
                NodeFacts::new("div").with_id(gp_id).with_container(
                    gp_type,
                    vec!["outer".to_owned()],
                    Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(400))),
                ),
            )
            .unwrap();
        let p_node = NodeFacts::new("div").with_id(p_id).with_container(
            p_type,
            p_names.iter().map(|s| (*s).to_owned()).collect(),
            Some((FixedPx::from_px_i32(200), FixedPx::from_px_i32(200))),
        );
        let p = tree.add_node(Some(gp), p_node).unwrap();
        let c = tree
            .add_node(Some(p), NodeFacts::new("div").with_id("c"))
            .unwrap();
        (Arc::new(tree), gp, p, c)
    };

    let resolve_chain = |tree: &Arc<ElementTree>, gp, p, c, resolve_gp: bool| -> ResolveTrace {
        let parent_inherited_for_p = if resolve_gp {
            let gp_style = Resolve::resolve_layers(
                &layers,
                &Facts::in_tree(Arc::clone(tree), gp),
                &Inherited::root(&env),
                None,
                &env,
            )
            .unwrap();
            Inherited::from_parent(&gp_style)
        } else {
            Inherited::root(&env)
        };
        let p_style = Resolve::resolve_layers(
            &layers,
            &Facts::in_tree(Arc::clone(tree), p),
            &parent_inherited_for_p,
            None,
            &env,
        )
        .unwrap();
        let c_inherited = Inherited::from_parent(&p_style);
        Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(Arc::clone(tree), c),
            &c_inherited,
            Some(&p_style),
            &env,
        )
        .unwrap()
    };

    // 1. `container-type: normal` (name `box` kept): size queries & `cqw` fall through to `gp` (300px).
    for resolve_gp in [true, false] {
        let (tree, gp, p, c) = make_tree(
            "gp",
            ContainerTypeFact::InlineSize,
            "p-reset-type",
            ContainerTypeFact::InlineSize,
            &["box"],
        );
        let tr = resolve_chain(&tree, gp, p, c, resolve_gp);
        assert_eq!(tr.computed_value("z-index"), "10");
        assert_eq!(tr.computed_value("order"), "0");
        assert_eq!(tr.computed_value("padding-top"), "11px");
        assert_eq!(tr.computed_value("padding-right"), "0px");
        assert_eq!(tr.computed_value("padding-bottom"), "13px");
        assert_eq!(tr.computed_value("padding-left"), "14px");
        assert_eq!(tr.computed_value("margin-top"), "15px");
        assert_eq!(tr.computed_value("margin-bottom"), "17px");
        assert_eq!(tr.computed_value("width"), "30px");
    }

    // 2. `container-name: none` (type `inline-size` kept): `box` blocked, unnamed size hits `p` (200px).
    let (tree, gp, p, c) = make_tree(
        "gp",
        ContainerTypeFact::InlineSize,
        "p-reset-name",
        ContainerTypeFact::InlineSize,
        &["box"],
    );
    let tr = resolve_chain(&tree, gp, p, c, true);
    assert_eq!(tr.computed_value("z-index"), "auto");
    assert_eq!(tr.computed_value("order"), "20");
    assert_eq!(tr.computed_value("padding-top"), "11px");
    assert_eq!(tr.computed_value("padding-right"), "0px");
    assert_eq!(tr.computed_value("padding-bottom"), "0px");
    assert_eq!(tr.computed_value("padding-left"), "14px");
    assert_eq!(tr.computed_value("margin-top"), "0px");
    assert_eq!(tr.computed_value("width"), "20px");

    // 3. `container: none / normal`, `all: unset`, `container: var(--r)` all reset both type and name.
    for p_id in ["p-reset-both", "p-reset-all", "p-reset-var"] {
        let (tree, gp, p, c) = make_tree(
            "gp",
            ContainerTypeFact::InlineSize,
            p_id,
            ContainerTypeFact::InlineSize,
            &["box"],
        );
        let tr = resolve_chain(&tree, gp, p, c, true);
        assert_eq!(tr.computed_value("z-index"), "10", "{p_id}");
        assert_eq!(tr.computed_value("padding-top"), "11px", "{p_id}");
        assert_eq!(tr.computed_value("padding-right"), "0px", "{p_id}");
        assert_eq!(tr.computed_value("padding-bottom"), "0px", "{p_id}");
        assert_eq!(tr.computed_value("padding-left"), "14px", "{p_id}");
        assert_eq!(tr.computed_value("margin-top"), "0px", "{p_id}");
        assert_eq!(tr.computed_value("width"), "30px", "{p_id}");
    }

    // 4. Unnamed `@container style(--len: 10cqw)` skips CSS-reset grandparent (`#gp-reset`).
    let (tree, gp, p, c) = make_tree(
        "gp-reset",
        ContainerTypeFact::InlineSize,
        "p-outer-cq",
        ContainerTypeFact::Normal,
        &[],
    );
    let tr_outer = resolve_chain(&tree, gp, p, c, true);
    // Viewport width is 1024px (10cqw = 102.4px != 30px), so resetting `#gp-reset` prevents false match.
    assert_eq!(tr_outer.computed_value("margin-bottom"), "0px");

    // 5. CSS promotion (`Normal` -> `InlineSize` + `card`) and downgrade (`Size` -> `InlineSize`).
    let (tree_pro, gp, p, c) = make_tree(
        "gp",
        ContainerTypeFact::Size,
        "p-promote",
        ContainerTypeFact::Normal,
        &[],
    );
    let tr_pro = resolve_chain(&tree_pro, gp, p, c, true);
    assert_eq!(tr_pro.computed_value("margin-right"), "16px");
    assert_eq!(tr_pro.computed_value("width"), "20px");
    assert_eq!(tr_pro.computed_value("height"), "40px");

    let (tree_down, gp, p, c) = make_tree(
        "gp",
        ContainerTypeFact::Size,
        "p-downgrade",
        ContainerTypeFact::Size,
        &[],
    );
    let tr_down = resolve_chain(&tree_down, gp, p, c, true);
    assert_eq!(tr_down.computed_value("width"), "20px");
    assert_eq!(tr_down.computed_value("height"), "40px");

    // 6. Pseudo-element `#p-reset-both::before` respects host CSS reset in both InTree and Standalone.
    let (tree_pe, gp, p, _) = make_tree(
        "gp",
        ContainerTypeFact::InlineSize,
        "p-reset-both",
        ContainerTypeFact::InlineSize,
        &["box"],
    );
    let gp_style = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_pe), gp),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let p_style = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_pe), p),
        &Inherited::from_parent(&gp_style),
        Some(&gp_style),
        &env,
    )
    .unwrap();
    let pe_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_pe), p)
            .with_pseudo_element(Some(CascadePseudoElement::Before)),
        &Inherited::from_parent(&p_style),
        Some(&p_style),
        &env,
    )
    .unwrap();
    assert_eq!(pe_tr.computed_value("z-index"), "10");
    assert_eq!(pe_tr.computed_value("padding-bottom"), "0px");
    assert_eq!(pe_tr.computed_value("width"), "30px");

    let standalone_host = NodeFacts::new("div")
        .with_id("p-reset-both")
        .with_container(
            ContainerTypeFact::InlineSize,
            vec!["box".to_owned()],
            Some((FixedPx::from_px_i32(200), FixedPx::from_px_i32(200))),
        );
    let standalone_host_style = Resolve::resolve_layers(
        &layers,
        &Facts::standalone(standalone_host.clone()),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let standalone_pe_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(standalone_host).with_pseudo_element(Some(CascadePseudoElement::Before)),
        &Inherited::from_parent(&standalone_host_style),
        Some(&standalone_host_style),
        &env,
    )
    .unwrap();
    assert_eq!(standalone_pe_tr.computed_value("padding-bottom"), "0px");
    assert_eq!(standalone_pe_tr.computed_value("width"), "102.4px");

    // 7. Unresolved `Inherited::root` on `ElementTree` retains backward-compatible `TreeIndex` fallback.
    let (tree_unres, _, _, c_unres) = make_tree(
        "gp",
        ContainerTypeFact::InlineSize,
        "p-reset-both",
        ContainerTypeFact::InlineSize,
        &["box"],
    );
    let tr_unres = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree_unres, c_unres),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_unres.computed_value("order"), "20");
    assert_eq!(tr_unres.computed_value("width"), "20px");

    // 8. `ComputedStyle::Eq` remains transparent to explicit-initial container propagation carriers,
    //    and `Inherited::Eq` remains equal across identical-attribute sibling nodes in `ElementTree`
    //    while remaining sensitive to effective container differences.
    let eq_css = r#"
        div:nth-child(1) {}
        div:nth-child(2) { container-type: normal; }
        div:nth-child(3) { container-name: none; }
    "#;
    let eq_sheet = CompiledSheet::parse_css(eq_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let eq_layers = StyleLayers {
        utilities: &[&eq_sheet],
        ..StyleLayers::EMPTY
    };
    let mut eq_tree = ElementTree::new();
    let eq_root = eq_tree.add_node(None, NodeFacts::new("section")).unwrap();
    let n_a = eq_tree
        .add_node(Some(eq_root), NodeFacts::new("div"))
        .unwrap();
    let n_b = eq_tree
        .add_node(Some(eq_root), NodeFacts::new("div"))
        .unwrap();
    let n_c = eq_tree
        .add_node(Some(eq_root), NodeFacts::new("div"))
        .unwrap();
    let n_d = eq_tree
        .add_node(
            Some(eq_root),
            NodeFacts::new("div").with_container(
                ContainerTypeFact::InlineSize,
                vec!["box".to_owned()],
                Some((FixedPx::from_px_i32(200), FixedPx::from_px_i32(200))),
            ),
        )
        .unwrap();
    let eq_tree = Arc::new(eq_tree);
    let resolve_eq = |node_id| {
        Resolve::resolve_layers(
            &eq_layers,
            &Facts::in_tree(Arc::clone(&eq_tree), node_id),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap()
    };
    let sa = resolve_eq(n_a);
    let sb = resolve_eq(n_b);
    let sc = resolve_eq(n_c);
    let sd = resolve_eq(n_d);
    assert_eq!(sa, sb);
    assert_eq!(sa, sc);
    assert_eq!(sa, sd);
    assert_eq!(Inherited::from_parent(&sa), Inherited::from_parent(&sb));
    assert_eq!(Inherited::from_parent(&sa), Inherited::from_parent(&sc));
    assert_ne!(Inherited::from_parent(&sa), Inherited::from_parent(&sd));
}

#[test]
fn full_cascade_capability_status_and_checks_match_supports_and_stay_tolerant_for_stylesheets() {
    let fc = CapabilityMatrix::FULL_CASCADE;

    // Rejected legacy vendor properties match `@supports` (all rejected/false).
    for (prop_enum, prop_name, val) in [
        (StandardProperty::WebkitHyphens, "-webkit-hyphens", "none"),
        (
            StandardProperty::WebkitBackdropFilter,
            "-webkit-backdrop-filter",
            "blur(4px)",
        ),
        (
            StandardProperty::MozOsxFontSmoothing,
            "-moz-osx-font-smoothing",
            "grayscale",
        ),
    ] {
        assert!(matches!(
            fc.property_status(PropertyId::Standard(prop_enum)),
            CapabilityStatus::Unsupported { .. }
        ));
        assert!(matches!(
            fc.property_name_status(prop_name),
            CapabilityStatus::Unsupported { .. }
        ));
        assert!(matches!(
            fc.property_name_status(&prop_name.to_ascii_uppercase()),
            CapabilityStatus::Unsupported { .. }
        ));
        assert!(fc.check_declaration_css(prop_name, val).is_err());
        assert!(
            fc.check_inline_style_css(&format!("{prop_name}: {val}"))
                .is_err()
        );
        assert!(
            !fc.evaluate_supports_css(&format!("({prop_name}: {val})"))
                .unwrap()
        );
    }

    // Unknown properties (including uppercase/escaped) are rejected everywhere.
    for (prop_name, val) in [
        ("view-transition-name", "hero"),
        ("VIEW-TRANSITION-NAME", "hero"),
        ("definitely-unknown-property", "1"),
        (r"\76 iew-transition-name", "hero"),
    ] {
        assert!(matches!(
            fc.property_name_status(prop_name),
            CapabilityStatus::Unsupported { .. }
        ));
        assert!(fc.check_declaration_css(prop_name, val).is_err());
        assert!(
            fc.check_inline_style_css(&format!("{prop_name}: {val}"))
                .is_err()
        );
        assert!(
            !fc.evaluate_supports_css(&format!("({prop_name}: {val})"))
                .unwrap()
        );
    }

    // Invalid declaration values & malformed `var()` fail both single-decl and inline checks.
    for (prop_name, val) in [
        ("display", "bogus"),
        ("all", "red"),
        ("--x", "var()"),
        ("color", "var(foo)"),
    ] {
        assert!(fc.check_declaration_css(prop_name, val).is_err());
        assert!(
            fc.check_inline_style_css(&format!("{prop_name}: {val}"))
                .is_err()
        );
        assert!(
            fc.check_inline_style_css(&format!("color: red; {prop_name}: {val}"))
                .is_err()
        );
        assert!(
            !fc.evaluate_supports_css(&format!("({prop_name}: {val})"))
                .unwrap()
        );
    }

    // Supported properties & valid declarations pass everywhere.
    for (prop_name, val) in [
        ("-webkit-user-select", "none"),
        ("backdrop-filter", "blur(8px)"),
        ("--custom", "1px"),
        ("all", "unset"),
        ("width", "calc(round(10px, 2px))"),
    ] {
        assert_eq!(
            fc.property_name_status(prop_name),
            CapabilityStatus::Supported
        );
        assert!(fc.check_declaration_css(prop_name, val).is_ok());
        assert!(
            fc.check_inline_style_css(&format!("{prop_name}: {val}"))
                .is_ok()
        );
        assert!(
            fc.evaluate_supports_css(&format!("({prop_name}: {val})"))
                .unwrap()
        );
    }
    assert_eq!(
        fc.property_status(PropertyId::Standard(StandardProperty::WebkitUserSelect)),
        CapabilityStatus::Supported
    );
    assert_eq!(
        fc.property_status(PropertyId::Standard(StandardProperty::BackdropFilter)),
        CapabilityStatus::Supported
    );

    // Negative guard: stylesheet parsing & `check_stylesheet_css` stay CSS Syntax 3 tolerant in FULL_CASCADE.
    let tolerant_css =
        ".x { -webkit-hyphens: none; view-transition-name: hero; display: bogus; color: red; }";
    assert!(fc.check_stylesheet_css(tolerant_css).is_ok());
    let sheet = CompiledSheet::parse_css(tolerant_css, fc).expect("tolerant stylesheet parse");
    let tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_class("x")),
        &Inherited::root(&Environment::full_cascade()),
        None,
        &Environment::full_cascade(),
    )
    .unwrap();
    assert_eq!(tr.computed_value("color"), "rgb(255, 0, 0)");
    assert_eq!(tr.computed_value("display"), "inline");
}

#[test]
fn current_resolve_fail_closes_unchecked_sheets_var_attr_and_legacy_line_clamp() {
    use super::{CapabilityError, PseudoStateFlags, ResolveError};
    let env = Environment::new();
    let base = CompiledSheet::parse_css(
        "view { display: flex; flex: 1; color: rgb(0, 128, 0); border-color: rgb(255, 0, 0); border-radius: 8px; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("base sheet");
    let facts = Facts::standalone(
        NodeFacts::new("view")
            .with_attr("data-w", "120")
            .with_attr("lang", "en")
            .with_states(PseudoStateFlags::HOVER.union(PseudoStateFlags::STARTING_STYLE)),
    );

    // 1. Deferred/Unsupported `var()` and `attr()` declarations never short-circuit under CURRENT.
    for (decl_css, expected_step) in [
        ("all: var(--a, unset)", Some("S07")),
        ("font: var(--f, 12px sans-serif)", Some("S08")),
        ("text-indent: var(--i, 10px)", Some("S08")),
        ("backdrop-filter: var(--fl, blur(4px))", Some("S09")),
        ("scroll-margin-top: var(--sm, 8px)", Some("S06")),
        ("width: attr(data-w type(<length>), 20px)", None),
        ("width: attr(data-w px)", None),
    ] {
        // Via `Decl::parse_inline` -> `InlineDecl::from_decl`
        let inline: Vec<super::InlineDecl> = super::Decl::parse_inline(decl_css)
            .expect("parse inline")
            .into_iter()
            .map(super::InlineDecl::from_decl)
            .collect();
        let inline_err = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                base: &[&base],
                inline: &inline,
                ..StyleLayers::EMPTY
            },
            &facts,
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect_err("unchecked inline decl must fail CURRENT resolve");
        match expected_step {
            None => assert!(
                matches!(
                    inline_err,
                    ResolveError::Capability(CapabilityError {
                        status: CapabilityStatus::Unsupported { .. },
                        ..
                    })
                ),
                "inline `{decl_css}` expected Unsupported, got {inline_err:?}"
            ),
            Some(step) => assert!(
                matches!(
                    inline_err,
                    ResolveError::Capability(CapabilityError {
                        status: CapabilityStatus::Deferred { step: got, .. },
                        ..
                    }) if got == step
                ),
                "inline `{decl_css}` expected Deferred({step}), got {inline_err:?}"
            ),
        }

        // Via `FULL_CASCADE` sheet resolved under `Environment::new()`
        let full_sheet = CompiledSheet::parse_css(
            &format!("view {{ {decl_css}; }}"),
            CapabilityMatrix::FULL_CASCADE,
        )
        .expect("parse FULL_CASCADE sheet");
        let sheet_err = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                base: &[&base],
                utilities: &[&full_sheet],
                ..StyleLayers::EMPTY
            },
            &facts,
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect_err("unchecked FULL_CASCADE sheet decl must fail CURRENT resolve");
        match expected_step {
            None => assert!(
                matches!(
                    sheet_err,
                    ResolveError::Capability(CapabilityError {
                        status: CapabilityStatus::Unsupported { .. },
                        ..
                    })
                ),
                "sheet `{decl_css}` expected Unsupported, got {sheet_err:?}"
            ),
            Some(step) => assert!(
                matches!(
                    sheet_err,
                    ResolveError::Capability(CapabilityError {
                        status: CapabilityStatus::Deferred { step: got, .. },
                        ..
                    }) if got == step
                ),
                "sheet `{decl_css}` expected Deferred({step}), got {sheet_err:?}"
            ),
        }
    }

    // 2. Sheet-level FULL_CASCADE constructs (layers, conditions, selectors, invalid @keyframes, @property) fail closed.
    for (css, expected_step) in [
        ("@layer a { view { color: red; } }", None),
        ("@media print { view { color: red; } }", None),
        (
            "@media (display-mode: browser) { view { color: red; } }",
            None,
        ),
        ("@media (monochrome: 0) { view { color: red; } }", None),
        (
            "@supports font-tech(color-colrv1) { view { color: red; } }",
            None,
        ),
        ("view::first-line { color: red; }", None),
        ("view::marker { color: red; }", None),
        ("view:visited { color: red; }", None),
        ("div { color: red; }", None),
        ("*|view:lang(en) { color: red; }", None),
        ("view:hover { container-type: inline-size; }", None),
        (
            "@keyframes bad_s09 { from { backdrop-filter: blur(4px); } to { backdrop-filter: none; } }",
            Some("S09"),
        ),
        (
            "@property --t { syntax: \"<transform-function>\"; inherits: false; initial-value: rotateX(45deg); }",
            None,
        ),
        (
            "@layer a { @property --p { syntax: \"*\"; inherits: false; } }",
            None,
        ),
        ("@container style(--x: 1) { view { color: red; } }", None),
    ] {
        let full = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE)
            .expect("FULL_CASCADE parse");
        let err = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&full],
                ..StyleLayers::EMPTY
            },
            &facts,
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect_err("FULL_CASCADE construct must fail CURRENT resolve");
        match expected_step {
            None => assert!(
                matches!(
                    err,
                    ResolveError::Capability(CapabilityError {
                        status: CapabilityStatus::Unsupported { .. },
                        ..
                    })
                ),
                "`{css}` expected Unsupported, got {err:?}"
            ),
            Some(step) => assert!(
                matches!(
                    err,
                    ResolveError::Capability(CapabilityError {
                        status: CapabilityStatus::Deferred { step: got, .. },
                        ..
                    }) if got == step
                ),
                "`{css}` expected Deferred({step}), got {err:?}"
            ),
        }
    }

    // 3. Valid dead `@supports` branch in a FULL_CASCADE sheet behaves identically to `parse_css(..., CURRENT)`.
    let dead_supports = CompiledSheet::parse_css(
        "@supports (display: inline-flex) { view::before { color: red; } } view { color: rgb(1, 2, 3); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("dead supports sheet");
    let dead_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&dead_supports],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("valid dead @supports branch must be skipped cleanly");
    assert_eq!(dead_tr.computed_value("color"), "rgb(1, 2, 3)");

    // 4. Legacy typed `Property::LineClamp` resolves under both CURRENT (S03) and FULL_CASCADE,
    //    and `Property::Animation(Spin)` continues to pass under CURRENT.
    let clamp_inline = [super::InlineDecl::new(
        crate::Property::LineClamp,
        crate::StyleValue::LineClamp(3),
    )];
    let clamp_cur = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            inline: &clamp_inline,
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("legacy Property::LineClamp resolves under CURRENT in S03");
    assert_eq!(clamp_cur.style.text.line_clamp, 3);
    let full_env = Environment::full_cascade();
    let clamp_full = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            inline: &clamp_inline,
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&full_env),
        None,
        &full_env,
    )
    .expect("legacy Property::LineClamp resolves under FULL_CASCADE");
    assert_eq!(clamp_full.style.text.line_clamp, 3);

    let spin_inline = [super::InlineDecl::new(
        crate::Property::Animation,
        crate::StyleValue::Animation(crate::LoopAnimation::Spin),
    )];
    let spin_cur = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            inline: &spin_inline,
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("legacy Property::Animation(Spin) must continue to pass CURRENT");
    assert_eq!(spin_cur.computed_value("animation-name"), "spin");
}

#[test]
fn compact_value_preserves_non_integer_lexemes_across_current_and_full_cascade() {
    use super::{CapabilityError, ResolveError};
    let cur_env = Environment::new();
    let full_env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("view"));
    let base = CompiledSheet::parse_css(
        "view { z-index: 7; grid-template-columns: repeat(3, 1fr); grid-column: 1 / 4; transition-timing-function: ease-in; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("base sheet");

    for bad_decl in [
        "z-index: 2.0",
        "z-index: 1e2",
        "grid-template-columns: repeat(2.0, 1fr)",
        "grid-column: 1.0 / 2",
        "grid-column: span 2.0",
        "transition-timing-function: steps(2.0)",
    ] {
        let inline: Vec<super::InlineDecl> = super::Decl::parse_inline(bad_decl)
            .expect("parse bad integer lexeme")
            .into_iter()
            .map(super::InlineDecl::from_decl)
            .collect();
        let cur_err = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                base: &[&base],
                inline: &inline,
                ..StyleLayers::EMPTY
            },
            &facts,
            &Inherited::root(&cur_env),
            None,
            &cur_env,
        )
        .expect_err("non-integer float lexeme must fail CURRENT");
        assert!(
            matches!(
                cur_err,
                ResolveError::Capability(CapabilityError {
                    status: CapabilityStatus::Unsupported { .. },
                    ..
                })
            ),
            "`{bad_decl}` expected Unsupported under CURRENT, got {cur_err:?}"
        );

        // In FULL_CASCADE, invalid `<integer>` lexeme is dropped pre-cascade so base survives.
        let full_tr = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                base: &[&base],
                inline: &inline,
                ..StyleLayers::EMPTY
            },
            &facts,
            &Inherited::root(&full_env),
            None,
            &full_env,
        )
        .expect("resolve under FULL_CASCADE");
        assert_eq!(full_tr.computed_value("z-index"), "7", "`{bad_decl}`");
        assert_eq!(
            full_tr.computed_value("grid-template-columns"),
            "repeat(3, 1fr)",
            "`{bad_decl}`"
        );
        assert_eq!(
            full_tr.computed_value("grid-column-start"),
            "1",
            "`{bad_decl}`"
        );
        assert_eq!(
            full_tr.computed_value("grid-column-end"),
            "4",
            "`{bad_decl}`"
        );
        assert_eq!(
            full_tr.computed_value("transition-timing-function"),
            "ease-in",
            "`{bad_decl}`"
        );
    }

    // Valid integer tokens & `calc(2.0)` continue to succeed cleanly in both profiles.
    let valid_inline: Vec<super::InlineDecl> = super::Decl::parse_inline(
        "z-index: 2; grid-template-columns: repeat(2, 1fr); grid-column: 1 / -1;",
    )
    .expect("valid integer inline")
    .into_iter()
    .map(super::InlineDecl::from_decl)
    .collect();
    let ok_cur = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            inline: &valid_inline,
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect("valid integers pass CURRENT");
    assert_eq!(ok_cur.computed_value("z-index"), "2");
    assert_eq!(
        ok_cur.computed_value("grid-template-columns"),
        "repeat(2, 1fr)"
    );
    let calc_int: Vec<super::InlineDecl> = super::Decl::parse_inline("z-index: calc(2.0)")
        .expect("calc(2.0)")
        .into_iter()
        .map(super::InlineDecl::from_decl)
        .collect();
    let ok_calc = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            inline: &calc_int,
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect("z-index: calc(2.0) passes CURRENT");
    assert_eq!(ok_calc.computed_value("z-index"), "2");
}

#[test]
fn current_enforces_restricted_selector_structure_and_dead_supports_keyframes() {
    use super::{CapabilityError, ElementTree, ResolveError, SheetBuilder, SheetParseError};
    use std::sync::Arc;

    let cur_env = Environment::new();
    let mut tree = ElementTree::new();
    let root = tree.add_node(None, NodeFacts::new("view")).unwrap();
    let host = tree
        .add_node(
            Some(root),
            NodeFacts::new("view")
                .with_class("host")
                .with_class("a")
                .with_attr("lang", "en-US")
                .with_attr("data-x", "EN"),
        )
        .unwrap();
    let child = tree
        .add_node(Some(host), NodeFacts::new("text").with_class("child"))
        .unwrap();
    let _grandchild = tree
        .add_node(Some(child), NodeFacts::new("view").with_class("b"))
        .unwrap();
    let _adj = tree
        .add_node(Some(root), NodeFacts::new("text").with_class("adj"))
        .unwrap();
    let _later = tree
        .add_node(Some(root), NodeFacts::new("view").with_class("later"))
        .unwrap();
    let facts = Facts::in_tree(Arc::new(tree), host);

    // 1. Every `SelectorProfile::Restricted` structural exclusion fails closed on unchecked FULL_CASCADE sheets.
    for css in [
        r#"view.host[lang|="en"] { color: rgb(255, 0, 0); }"#,
        "view.host:has(~ .later) { color: rgb(255, 0, 0); }",
        "view.host:has(text > .b) { color: rgb(255, 0, 0); }",
        "view.host:has(.child .b) { color: rgb(255, 0, 0); }",
        "view.host:not(view > text) { color: rgb(255, 0, 0); }",
        "view.host:is(view > text) { color: rgb(255, 0, 0); }",
        "view.host:where(view > text) { color: rgb(255, 0, 0); }",
        "view.host:not(:is()) { color: rgb(255, 0, 0); }",
        "view.host:not(:is(:bogus)) { color: rgb(255, 0, 0); }",
        "view.host:is(.a, :where()) { color: rgb(255, 0, 0); }",
        "view::before { view:not(&) { color: rgb(255, 0, 0); } }",
        "view > text { .child { color: rgb(255, 0, 0); } }",
    ] {
        let full = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE)
            .expect("parse FULL_CASCADE sheet");
        let err = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&full],
                ..StyleLayers::EMPTY
            },
            &facts,
            &Inherited::root(&cur_env),
            None,
            &cur_env,
        )
        .expect_err("restricted selector exclusion must fail CURRENT resolve");
        assert!(
            matches!(
                err,
                ResolveError::Capability(CapabilityError {
                    status: CapabilityStatus::Unsupported { .. },
                    ..
                })
            ),
            "`{css}` expected Unsupported CapabilityError, got {err:?}"
        );
    }

    // Positive controls: bounded `CURRENT` selectors still match and compute values cleanly.
    let ok_sheet = CompiledSheet::parse_css(
        r#"
            view.host:has(> text) { opacity: 0.5; }
            view.host:has(+ text) { z-index: 9; }
            view.host:has(text) { width: 40px; }
            view.host:not(.disabled) { display: flex; }
            view.host:is(.a, .missing) { color: rgb(10, 20, 30); }
            view.host:where(.a, .missing) { cursor: pointer; }
            view.host[data-x="en" i] { height: 24px; }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .expect("valid CURRENT selectors");
    let ok_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&ok_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect("resolve valid CURRENT selectors");
    assert_eq!(ok_tr.computed_value("opacity"), "0.5");
    assert_eq!(ok_tr.computed_value("z-index"), "9");
    assert_eq!(ok_tr.computed_value("width"), "40px");
    assert_eq!(ok_tr.computed_value("display"), "flex");
    assert_eq!(ok_tr.computed_value("color"), "rgb(10, 20, 30)");
    assert_eq!(ok_tr.computed_value("cursor"), "pointer");
    assert_eq!(ok_tr.computed_value("height"), "24px");

    // 2. `check_lowered_selector_css` & `SheetBuilder::for_lowered_rules_with_matrix(CURRENT)` reject
    //    unresolved `&`, `|=`, unbounded `:has()`, and complex `:not()` (without silently desugaring `&`).
    for bad_lowered in [
        "&",
        "&:hover",
        ".a &",
        r#"view[lang|="en"]"#,
        "view:has(~ view)",
        "view:has(view > text)",
        "view:not(view > text)",
        "view:is(:where())",
    ] {
        assert!(
            matches!(
                CapabilityMatrix::CURRENT
                    .check_lowered_selector_css(bad_lowered)
                    .expect_err("bad lowered selector must fail")
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "check_lowered_selector_css(`{bad_lowered}`) expected Unsupported"
        );
        let mut sb = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
        let err = sb
            .push_lowered_rule(
                0,
                bad_lowered,
                &[],
                &[("display".to_owned(), "flex".to_owned(), false)],
                None,
            )
            .expect_err("push_lowered_rule under CURRENT must reject bad lowered selector");
        assert!(
            matches!(
                err,
                SheetParseError::Capability(CapabilityError {
                    status: CapabilityStatus::Unsupported { .. },
                    ..
                }) | SheetParseError::Parse(_)
            ),
            "push_lowered_rule(`{bad_lowered}`) expected Capability/Parse error, got {err:?}"
        );
    }

    // Valid lowered structural wrappers inside `:is()` / `:where()` continue to pass and resolve.
    for ok_lowered in [
        ":is(.a > *)",
        ":is(:where(.group):hover .a)",
        ":is(:where(.peer):hover ~ .a)",
        r#".a:where(:dir(ltr), [dir="ltr"], [dir="ltr"] *)"#,
        ".a:is([inert], [inert] *)",
        ".a:not(:is([inert], [inert] *))",
        ".a:has(:is([inert], [inert] *))",
        ".a:has(> text)",
        ".a:has(+ text)",
    ] {
        CapabilityMatrix::CURRENT
            .check_lowered_selector_css(ok_lowered)
            .expect("valid lowered selector must pass");
        let mut sb = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
        let surviving = sb
            .push_lowered_rule(
                0,
                ok_lowered,
                &[],
                &[("display".to_owned(), "flex".to_owned(), false)],
                None,
            )
            .expect("push_lowered_rule must accept valid lowered wrapper");
        assert_eq!(surviving, vec![0]);
        let sheet = sb.build();
        Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            },
            &facts,
            &Inherited::root(&cur_env),
            None,
            &cur_env,
        )
        .expect("resolved lowered CURRENT sheet must succeed");
    }

    // 3. `@keyframes` dead/live/invalid `@supports` & `@media` parity on unchecked FULL_CASCADE sheets.
    let dead_kf = CompiledSheet::parse_css(
        r#"
            @supports (display: inline-flex) {
                @keyframes dead { from { opacity: 0; } to { opacity: 1; } }
            }
            view { color: rgb(1, 2, 3); }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("dead kf sheet");
    let dead_kf_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&dead_kf],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect("dead @supports @keyframes must be skipped in CURRENT resolve");
    assert_eq!(dead_kf_tr.computed_value("color"), "rgb(1, 2, 3)");

    // S06 已在 CURRENT 下放行合法 `@keyframes`，同时对 `@keyframes` 内嵌的未落地/不支持属性闭默认拦截。
    let valid_live_kf = CompiledSheet::parse_css(
        r#"
            @supports (display: inline-flex) { @keyframes dead { from { backdrop-filter: blur(4px); } } }
            @keyframes live { from { opacity: 0; } to { opacity: 1; } }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("dead then valid live kf");
    Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&valid_live_kf],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect("valid live @keyframes after dead @supports must pass CURRENT in S06");

    let dead_then_deferred_kf = CompiledSheet::parse_css(
        r#"
            @supports (display: inline-flex) { @keyframes dead { from { backdrop-filter: blur(4px); } } }
            @keyframes live_s09 { from { backdrop-filter: blur(4px); } to { backdrop-filter: none; } }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("dead then deferred kf");
    let live_err = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&dead_then_deferred_kf],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect_err("live @keyframes with S09 property after dead @supports must still fail");
    assert!(matches!(
        live_err,
        ResolveError::Capability(CapabilityError {
            status: CapabilityStatus::Deferred { step: "S09", .. },
            ..
        })
    ));

    for bad_kf_cond in [
        "@supports font-tech(color-colrv1) { @keyframes k { from { opacity: 0; } } }",
        "@supports (display: block) { @supports font-tech(color-colrv1) { @keyframes k { from { opacity: 0; } } } }",
        "@supports (display: flex) { @media print { @keyframes k { from { opacity: 0; } } } }",
        "@supports (display: block) { @layer a; } view { color: red; }",
    ] {
        let sheet = CompiledSheet::parse_css(bad_kf_cond, CapabilityMatrix::FULL_CASCADE)
            .expect("parse cond kf/layer sheet");
        let err = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            },
            &facts,
            &Inherited::root(&cur_env),
            None,
            &cur_env,
        )
        .expect_err("disallowed condition/layer must fail CURRENT resolve");
        assert!(
            matches!(
                err,
                ResolveError::Capability(CapabilityError {
                    status: CapabilityStatus::Unsupported { .. },
                    ..
                })
            ),
            "`{bad_kf_cond}` expected Unsupported, got {err:?}"
        );
    }
}
