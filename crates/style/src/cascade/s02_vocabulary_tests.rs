use std::sync::Arc;

use super::Resolve;
use super::capability::{CapabilityMatrix, CapabilityStatus};
use super::computed::{
    AlignVal, AspectRatioVal, ClearVal, ComputedStyle, ContainerTypeVal, DisplayVal, FloatVal,
    GridLinePlacement, GridTrackEntry, Inherited, OverflowVal, PositionVal, VisibilityVal,
};
use super::facts::{Environment, Facts, NodeFacts, ResolveError};
use super::sheet::{CompiledSheet, StyleLayers};
use super::types::{
    CascadeDirection, FixedPx, LengthPercentage, LengthPercentageOrAuto, SizeValue,
};

fn resolve_css(css: &str, env: &Environment) -> Result<ComputedStyle, ResolveError> {
    let sheet = CompiledSheet::parse_css(css, env.capability).expect("css should parse");
    let facts = Facts::standalone(NodeFacts::new("view").with_class("box"));
    let inherited = Inherited::root(env);
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers(&layers, &facts, &inherited, None, env)
}

#[test]
fn s02_intrinsic_sizes_content_flex_basis_and_min_max_explicit_rejection() {
    let env = Environment::new();

    // `width` / `height` / `inline-size` / `block-size` / `flex-basis` accept intrinsic sizing keywords,
    // and `flex-basis: content` stays distinct from `auto`.
    let out = resolve_css(
        ".box { width: min-content; height: max-content; flex-basis: content; }",
        &env,
    )
    .expect("intrinsic sizes on width/height/flex-basis");
    assert_eq!(out.layout.width, SizeValue::MinContent);
    assert_eq!(out.layout.height, SizeValue::MaxContent);
    assert_eq!(out.layout.flex_basis, SizeValue::Content);

    let out_fit = resolve_css(
        ".box { inline-size: fit-content; block-size: stretch; }",
        &env,
    )
    .expect("logical fit-content and stretch");
    assert_eq!(out_fit.layout.width, SizeValue::FitContent);
    assert_eq!(out_fit.layout.height, SizeValue::Stretch);

    // `min-*` / `max-*` reject intrinsic sizing keywords explicitly at parse time in CURRENT
    // (Taffy `min_size`/`max_size` are `LengthPercentageAuto`; zero silent collapse to `auto`).
    for bad in [
        ".box { min-width: min-content; }",
        ".box { min-height: max-content; }",
        ".box { max-width: fit-content; }",
        ".box { max-height: stretch; }",
        ".box { min-inline-size: min-content; }",
        ".box { max-block-size: fit-content; }",
    ] {
        let err = CompiledSheet::parse_css(bad, CapabilityMatrix::CURRENT)
            .expect_err(&format!("must reject `{bad}`"));
        assert!(
            matches!(
                err,
                super::sheet::SheetParseError::Capability(ref ce)
                    if matches!(ce.status, CapabilityStatus::Unsupported { .. })
            ),
            "expected Unsupported for `{bad}`, got {err:?}"
        );
    }

    // Dynamic `var()` substitution into `min-width: min-content` is rejected by
    // `check_substituted_property_value` and triggers CSS IACVT (never passes `MinContent` through).
    let var_sheet = CompiledSheet::parse_css(
        ".box { --sz: min-content; min-width: var(--sz); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("var() declaration parses");
    let facts = Facts::standalone(NodeFacts::new("view").with_class("box"));
    let inherited = Inherited::root(&env);
    let trace = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&var_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &inherited,
        None,
        &env,
    )
    .expect("var() IACVT resolves cleanly");
    assert!(
        trace
            .properties
            .get("min-width")
            .is_some_and(|t| t.invalid_at_computed_value_time),
        "var() resolving to min-content on min-width must trigger IACVT under CURRENT"
    );
    assert_eq!(trace.style.layout.min_width, SizeValue::Auto);
}

#[test]
fn s02_display_values_inline_hints_and_revert_layer_parity() {
    let env = Environment::new();

    for (css, expected) in [
        (".box { display: block; }", DisplayVal::Block),
        (".box { display: flow; }", DisplayVal::Block),
        (".box { display: flow-root; }", DisplayVal::FlowRoot),
        (".box { display: flex; }", DisplayVal::Flex),
        (".box { display: grid; }", DisplayVal::Grid),
        (".box { display: none; }", DisplayVal::None),
    ] {
        let out = resolve_css(css, &env).expect(css);
        assert_eq!(out.layout.display, expected, "css={css}");
    }

    // `display: inline*` fails at parse time with actionable `flex w-fit` / `grid w-fit` suggestions.
    for (bad, hint_substr) in [
        (".box { display: inline; }", "flex w-fit"),
        (".box { display: inline-block; }", "flex w-fit"),
        (".box { display: inline-flex; }", "flex w-fit"),
        (".box { display: inline-grid; }", "grid w-fit"),
    ] {
        let err = CompiledSheet::parse_css(bad, CapabilityMatrix::CURRENT)
            .expect_err(&format!("must reject `{bad}`"));
        match err {
            super::sheet::SheetParseError::Capability(ce) => match ce.status {
                CapabilityStatus::Unsupported { suggestion, .. } => {
                    assert!(
                        suggestion.contains(hint_substr),
                        "expected suggestion `{hint_substr}` for `{bad}`, got `{suggestion}`"
                    );
                }
                other => panic!("expected Unsupported for `{bad}`, got {other:?}"),
            },
            other => panic!("expected Capability error for `{bad}`, got {other:?}"),
        }
    }

    // `display: revert` escapes `Origin::Base` to CSS initial `inline` and is rejected statically.
    assert!(
        CompiledSheet::parse_css(".box { display: revert; }", CapabilityMatrix::CURRENT).is_err()
    );

    // `display: revert-layer` succeeds when rolling back to an `Origin::Base` `block` rule,
    // and fails explicitly if no lower layer provides a supported display value.
    let base = CompiledSheet::parse_css("* { display: block; }", CapabilityMatrix::CURRENT)
        .expect("base sheet");
    let util =
        CompiledSheet::parse_css(".box { display: revert-layer; }", CapabilityMatrix::CURRENT)
            .expect("revert-layer sheet");
    let facts = Facts::standalone(NodeFacts::new("view").with_class("box"));
    let inherited = Inherited::root(&env);
    let ok = Resolve::resolve_layers(
        &StyleLayers {
            base: &[&base],
            utilities: &[&util],
            ..StyleLayers::EMPTY
        },
        &facts,
        &inherited,
        None,
        &env,
    )
    .expect("revert-layer to base display: block succeeds");
    assert_eq!(ok.layout.display, DisplayVal::Block);

    let err = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&util],
            ..StyleLayers::EMPTY
        },
        &facts,
        &inherited,
        None,
        &env,
    )
    .expect_err("revert-layer with no lower layer falls back to initial inline and must fail");
    assert!(matches!(err, ResolveError::Capability(_)));
}

#[test]
fn s02_grid_template_areas_named_lines_and_repeat_line_names_typed() {
    let env = Environment::new();
    let out = resolve_css(
        r#"
        .box {
            display: grid;
            grid-template-columns: [edge] 120px [main-start] repeat(2, [col] 1fr [col-end]) [edge-end];
            grid-template-rows: [top] 48px [body] 1fr [bottom];
            grid-template-areas:
                "header header header"
                "sidebar main main";
        }
        "#,
        &env,
    )
    .expect("grid template with named lines and areas");
    let grid = out.grid.as_deref().expect("grid tracks allocated");

    let col_entries = grid.template_columns_typed.as_deref().expect("cols");
    assert_eq!(col_entries.len(), 2);
    let col_names = grid
        .template_column_names_typed
        .as_deref()
        .expect("col line names");
    // Taffy invariant: line_names length is strictly `entries.len() + 1`.
    assert_eq!(col_names.len(), col_entries.len() + 1);
    assert_eq!(col_names[0].as_ref(), &[Arc::<str>::from("edge")]);
    assert_eq!(col_names[1].as_ref(), &[Arc::<str>::from("main-start")]);
    assert_eq!(col_names[2].as_ref(), &[Arc::<str>::from("edge-end")]);
    match &col_entries[1] {
        GridTrackEntry::Repeat {
            tracks, line_names, ..
        } => {
            assert_eq!(tracks.len(), 1);
            assert_eq!(line_names.len(), tracks.len() + 1);
            assert_eq!(line_names[0].as_ref(), &[Arc::<str>::from("col")]);
            assert_eq!(line_names[1].as_ref(), &[Arc::<str>::from("col-end")]);
        }
        other => panic!("expected Repeat entry, got {other:?}"),
    }

    let areas = grid
        .template_areas_typed
        .as_deref()
        .expect("parsed grid-template-areas");
    assert_eq!(areas.areas.len(), 3);
    let by_name = |n: &str| areas.areas.iter().find(|a| a.name.as_ref() == n).unwrap();
    let header = by_name("header");
    assert_eq!((header.row_start, header.row_end), (1, 2));
    assert_eq!((header.column_start, header.column_end), (1, 4));
    let sidebar = by_name("sidebar");
    assert_eq!((sidebar.row_start, sidebar.row_end), (2, 3));
    assert_eq!((sidebar.column_start, sidebar.column_end), (1, 2));
    let main = by_name("main");
    assert_eq!((main.row_start, main.row_end), (2, 3));
    assert_eq!((main.column_start, main.column_end), (2, 4));

    // Named grid placement lines and spans.
    let placed = resolve_css(
        ".box { grid-column: main-start / span 2 col-end; grid-row: body 2 / -1 top; }",
        &env,
    )
    .expect("named grid placements");
    let pg = placed.grid.as_deref().expect("grid placement");
    assert_eq!(
        pg.column_start_typed,
        GridLinePlacement::NamedLine(Arc::from("main-start"), 0)
    );
    assert_eq!(
        pg.column_end_typed,
        GridLinePlacement::NamedSpan(Arc::from("col-end"), 2)
    );
    assert_eq!(
        pg.row_start_typed,
        GridLinePlacement::NamedLine(Arc::from("body"), 2)
    );
    assert_eq!(
        pg.row_end_typed,
        GridLinePlacement::NamedLine(Arc::from("top"), -1)
    );

    // `grid-area: main` expands to `main / main / main / main`.
    let area_item = resolve_css(".box { grid-area: main; }", &env).expect("grid-area");
    let ag = area_item.grid.as_deref().expect("grid area");
    let expected_main = GridLinePlacement::NamedLine(Arc::from("main"), 0);
    assert_eq!(ag.row_start_typed, expected_main);
    assert_eq!(ag.column_start_typed, expected_main);
    assert_eq!(ag.row_end_typed, expected_main);
    assert_eq!(ag.column_end_typed, expected_main);
}

#[test]
fn s02_layout_vocabulary_logical_sides_visibility_fixed_float_order_alignment() {
    let env = Environment::new();
    let out = resolve_css(
        r#"
        .box {
            direction: rtl;
            box-sizing: content-box;
            position: fixed;
            float: inline-start;
            clear: inline-end;
            order: -3;
            margin-inline-start: -8px;
            margin-inline-end: auto;
            overflow-inline: clip;
            overflow-block: scroll;
            aspect-ratio: auto 16 / 9;
            place-content: space-between center;
            place-items: end start;
            place-self: stretch center;
            container-type: normal;
            visibility: hidden;
            color-scheme: dark;
        }
        "#,
        &env,
    )
    .expect("s02 layout vocabulary resolves cleanly");

    assert_eq!(out.props.direction, CascadeDirection::Rtl);
    assert_eq!(out.layout.position, PositionVal::Fixed);
    assert_eq!(out.layout.float, FloatVal::InlineStart);
    assert_eq!(out.layout.clear, ClearVal::InlineEnd);
    assert_eq!(out.layout.order, -3);
    // In RTL, `margin-inline-start` maps to physical right and `margin-inline-end` to physical left.
    assert_eq!(
        out.layout.margin.right,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(-8)))
    );
    assert_eq!(out.layout.margin.left, LengthPercentageOrAuto::Auto);
    assert_eq!(out.layout.overflow_x, OverflowVal::Clip);
    assert_eq!(out.layout.overflow_y, OverflowVal::Scroll);
    assert!(matches!(
        out.layout.aspect_ratio,
        AspectRatioVal::AutoRatio(_, _)
    ));
    assert_eq!(out.layout.align_content, AlignVal::SpaceBetween);
    assert_eq!(out.layout.justify_content, AlignVal::Center);
    assert_eq!(out.layout.align_items, AlignVal::End);
    assert_eq!(out.layout.justify_items, AlignVal::Start);
    assert_eq!(out.layout.align_self, AlignVal::Stretch);
    assert_eq!(out.layout.justify_self, AlignVal::Center);
    assert_eq!(out.props.container_type, ContainerTypeVal::Normal);
    assert_eq!(out.layout.visibility, VisibilityVal::Hidden);

    // Inheritance: child inherits `visibility: hidden` and `direction: rtl`, and can override `visibility: visible`.
    let child_inherited = Inherited::from_parent(&out);
    let child_facts = Facts::standalone(NodeFacts::new("view").with_class("child"));
    let child_sheet =
        CompiledSheet::parse_css(".child { visibility: visible; }", CapabilityMatrix::CURRENT)
            .expect("child sheet");
    let child_out = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&child_sheet],
            ..StyleLayers::EMPTY
        },
        &child_facts,
        &child_inherited,
        None,
        &env,
    )
    .expect("child resolve");
    assert_eq!(child_out.props.direction, CascadeDirection::Rtl);
    assert_eq!(child_out.layout.visibility, VisibilityVal::Visible);
}

#[test]
fn s02_grid_repeat_only_named_lines_and_group_target_descendants_precision() {
    let env = Environment::new();
    let out = resolve_css(
        r#"
        .box {
            display: grid;
            grid-template-columns: repeat(2, [col] 100px);
            grid-template-rows: repeat(2, [row] 30px);
        }
        "#,
        &env,
    )
    .expect("repeat-only named lines");
    let grid = out.grid.as_ref().expect("grid block");
    let col_names = grid
        .template_column_names_typed
        .as_ref()
        .expect("repeat-only column named lines must populate template_column_names_typed");
    assert_eq!(col_names.len(), 2, "1 repeat entry => 2 outer line slots");
    let row_names = grid
        .template_row_names_typed
        .as_ref()
        .expect("repeat-only row named lines must populate template_row_names_typed");
    assert_eq!(row_names.len(), 2, "1 repeat entry => 2 outer line slots");

    // `targets_descendants` must be false when subject carries own label (e.g. Tailwind `group-hover:p-4`),
    // and true for actual descendant/child utilities (`space-x-4`, `*:p-4`).
    let mut b = super::SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    b.push_lowered_rule(
        0,
        r#".group-hover\:p-4:is(:where(.group):hover *)"#,
        &[],
        &[("padding".to_owned(), "16px".to_owned(), false)],
        Some("group-hover:p-4"),
    )
    .expect("push group rule");
    let labeled_group = b.build();
    assert!(
        !labeled_group.targets_descendants(),
        "group-hover utility targeting own label must not propagate to descendants"
    );

    let mut b_space = super::SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    b_space
        .push_lowered_rule(
            0,
            ":where(.space-x-4 > :not(:last-child))",
            &[],
            &[("margin-inline-end".to_owned(), "16px".to_owned(), false)],
            Some("space-x-4"),
        )
        .expect("push space-x");
    let space_sheet = b_space.build();
    assert!(
        space_sheet.targets_descendants(),
        "space-x-4 must propagate to descendants"
    );
    assert!(
        !space_sheet.has_descendant_container_queries(),
        "unconditional space-x-4 must not report descendant container queries"
    );

    // Combined sheet with unconditional descendant utility + self-only `@container` utility:
    // must set `targets_descendants()` and `has_container_queries()`, but NOT `has_descendant_container_queries()`.
    let mut b_mixed = super::SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    b_mixed
        .push_lowered_rule(
            0,
            ":where(.space-y-4 > :not(:last-child))",
            &[],
            &[("margin-block-end".to_owned(), "16px".to_owned(), false)],
            Some("space-y-4"),
        )
        .expect("push space-y-4");
    b_mixed
        .push_lowered_rule(
            1,
            r#".\@md\:flex-row"#,
            &[("@container".to_owned(), "(width >= 28rem)".to_owned())],
            &[("flex-direction".to_owned(), "row".to_owned(), false)],
            Some("@md:flex-row"),
        )
        .expect("push @md:flex-row");
    let mixed = b_mixed.build();
    assert!(mixed.targets_descendants());
    assert!(mixed.has_container_queries());
    assert!(
        !mixed.has_descendant_container_queries(),
        "disjoint descendant rule and self-only @container rule must not conflate"
    );

    // Own-label wrapped in `:is(...)` alongside `:where(..., [dir="rtl"] *)` / `[inert] *` / ancestor combinator
    // must NOT be classified as targeting descendants.
    let self_only_cases = [
        (
            "@md:group-hover:rtl:w-10",
            r#":is(:where(.group):hover .\@md\:group-hover\:rtl\:w-10):where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)"#,
        ),
        (
            "@md:peer-checked:rtl:w-10",
            r#":is(:where(.peer):checked ~ .\@md\:peer-checked\:rtl\:w-10):where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)"#,
        ),
        (
            "@md:group-hover:inert:w-10",
            r#":is(:where(.group):hover .\@md\:group-hover\:inert\:w-10):where([inert], [inert] *)"#,
        ),
        (
            "@md:group-hover:in-[.card]:w-10",
            r#":where(.card) :is(:where(.group):hover .\@md\:group-hover\:in-\[\.card\]\:w-10)"#,
        ),
        (
            "[&~view]:rtl:w-10",
            r#".\[\&\~view\]\:rtl\:w-10 ~ view:where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)"#,
        ),
        (
            "[&+view>text]:w-10",
            r#".\[\&\+view\>text\]\:w-10 + view > text"#,
        ),
    ];
    for (label, sel) in self_only_cases {
        let mut b_case =
            super::SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
        b_case
            .push_lowered_rule(
                0,
                sel,
                &[("@container".to_owned(), "(width >= 28rem)".to_owned())],
                &[("width".to_owned(), "40px".to_owned(), false)],
                Some(label),
            )
            .unwrap_or_else(|e| panic!("push {label}: {e:?}"));
        let sheet = b_case.build();
        assert!(
            !sheet.targets_descendants(),
            "{label} ({sel}) must NOT target descendants"
        );
        assert!(
            !sheet.has_descendant_container_queries(),
            "{label} must NOT report descendant container queries"
        );
    }

    // Genuine descendant-targeting combinations (including `:is(.cls .a) > .b` and `group-hover:space-x-4`) MUST return true.
    let desc_cases = [
        (
            "group-hover:space-x-4",
            r#":where(:is(:where(.group):hover .group-hover\:space-x-4) > :not(:last-child))"#,
        ),
        (
            "[&_.a]:[&_>_.b]:w-10",
            r#":is(.\[\&_\.a\]\:\[\&_\>_\.b\]\:w-10 .a) > .b"#,
        ),
        (
            "*:[&+view]:w-10",
            r#":is(.\*\:\[\&\+view\]\:w-10 > *) + view"#,
        ),
        (
            "**:[&~view]:w-10",
            r#":is(.\*\*\:\[\&\~view\]\:w-10 *) ~ view"#,
        ),
        (
            "nested-sibling-desc",
            r#":is(:is(.nested-sibling-desc > *) + .a) > .b"#,
        ),
        (
            "self-child-sibling",
            r#":is(.self-child-sibling > .self-child-sibling) + view"#,
        ),
    ];
    for (label, sel) in desc_cases {
        let mut b_case =
            super::SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
        b_case
            .push_lowered_rule(
                0,
                sel,
                &[("@container".to_owned(), "(width >= 28rem)".to_owned())],
                &[("width".to_owned(), "40px".to_owned(), false)],
                Some(label),
            )
            .unwrap_or_else(|e| panic!("push {label}: {e:?}"));
        let sheet = b_case.build();
        assert!(
            sheet.targets_descendants(),
            "{label} ({sel}) MUST target descendants"
        );
        assert!(
            sheet.has_descendant_container_queries(),
            "{label} MUST report descendant container queries"
        );
    }
}

#[test]
fn s02_font_family_interner_separates_generic_and_quoted_named_keywords() {
    use super::{FontFamilyItem, GenericFontFamily};

    let env = Environment::new();
    // Resolve unquoted generic `-apple-system` then quoted named `"-apple-system"`, and verify both retain distinct IDs & kinds.
    let generic_out = resolve_css(".box { font-family: -apple-system; }", &env).expect("generic");
    let named_out = resolve_css(".box { font-family: \"-apple-system\"; }", &env).expect("named");
    assert_ne!(
        generic_out.text.font_family, named_out.text.font_family,
        "generic -apple-system and quoted \"-apple-system\" must not collide in FontFamilyTable"
    );
    assert_eq!(
        generic_out.text.font_family.families(),
        &[FontFamilyItem::Generic(GenericFontFamily::SystemUi)]
    );
    assert_eq!(
        named_out.text.font_family.families(),
        &[FontFamilyItem::Named("-apple-system")]
    );

    // Reverse order with `BlinkMacSystemFont`: quoted Named first, then unquoted Generic.
    let blink_named =
        resolve_css(".box { font-family: \"BlinkMacSystemFont\"; }", &env).expect("blink named");
    let blink_generic =
        resolve_css(".box { font-family: BlinkMacSystemFont; }", &env).expect("blink generic");
    assert_ne!(blink_named.text.font_family, blink_generic.text.font_family);
    assert_eq!(
        blink_named.text.font_family.families(),
        &[FontFamilyItem::Named("BlinkMacSystemFont")]
    );
    assert_eq!(
        blink_generic.text.font_family.families(),
        &[FontFamilyItem::Generic(GenericFontFamily::SystemUi)]
    );
}

#[test]
fn s02_r3_ancestor_utility_rule_isolation_and_non_container_condition_gate() {
    use std::sync::Arc;

    use super::{
        Compose, ComposeInput, ElementTree, Facts, FixedPx, Inherited, LengthPercentage,
        LengthPercentageOrAuto, NodeFacts, PseudoStateFlags, Resolve, ResolveInput, Sheet,
        SizeValue, ThemeGeneration,
    };

    // 1. Unlabeled (`label = None`) sibling-of-descendant `:is(.a > .b) + view` targets descendants
    //    (in FULL_CASCADE and lowered rules), whereas plain sibling `.a + view` and empty `:is()` do not.
    let sib_desc = CompiledSheet::parse_css(
        ":is(.a > .b) + view { width: 40px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("sib_desc");
    assert!(sib_desc.targets_descendants());
    let mut b_unlabeled =
        super::SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    b_unlabeled
        .push_lowered_rule(
            0,
            ":is(.a > .b) + view",
            &[],
            &[("width".to_owned(), "40px".to_owned(), false)],
            None,
        )
        .expect("push unlabeled sib_desc");
    assert!(b_unlabeled.build().targets_descendants());
    let plain_sib =
        CompiledSheet::parse_css(".a + view { width: 40px; }", CapabilityMatrix::CURRENT)
            .expect("plain_sib");
    assert!(!plain_sib.targets_descendants());
    let empty_is = zenui_css::selector::SelectorList {
        selectors: vec![zenui_css::selector::ComplexSelector {
            head: zenui_css::selector::CompoundSelector {
                element: None,
                simples: vec![zenui_css::selector::SimpleSelector::PseudoClass(
                    zenui_css::selector::PseudoClass::Is(Vec::new()),
                )],
                pseudo_element: None,
            },
            tail: Vec::new(),
        }],
    };
    assert!(!super::sheet::selector_list_targets_descendants(
        &empty_is,
        Some("cls")
    ));
    assert!(!super::sheet::selector_list_targets_descendants(
        &empty_is, None
    ));

    // 2. Mixed sheet with descendant rule + self-only rule + self-only `@container` rule:
    //    when passed via `ancestor_utilities`, ONLY the descendant rule may fire in `Resolve`
    //    and register deps in `try_effective_deps_for_tree_node_with_ancestors`.
    let mixed_compiled = CompiledSheet::parse_css(
        ".host > view { margin-top: 8px; } \
         view { width: 50px; } \
         @container (width >= 200px) { view:hover { opacity: 0.5; } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("mixed sheet");
    assert!(mixed_compiled.targets_descendants());
    assert!(mixed_compiled.has_container_queries());
    assert!(!mixed_compiled.has_descendant_container_queries());

    let mixed_sheet = Sheet::try_intern_compiled(mixed_compiled).expect("intern mixed");
    let host_set = Compose::run(ComposeInput::new().with_caller(mixed_sheet)).expect("compose");
    let ancestor_utils = host_set.descendant_utility_sheets();
    assert_eq!(ancestor_utils.len(), 1);

    let mut tree = ElementTree::new();
    let container = tree
        .add_node(
            None,
            NodeFacts::new("view").with_container(
                super::ContainerTypeFact::InlineSize,
                Vec::new(),
                Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200))),
            ),
        )
        .expect("container");
    let host = tree
        .add_node(Some(container), NodeFacts::new("view").with_class("host"))
        .expect("host");
    let child = tree
        .add_node(
            Some(host),
            NodeFacts::new("view").with_states(PseudoStateFlags::HOVER),
        )
        .expect("child");
    let tree = Arc::new(tree);

    let env = Environment::new();
    let child_deps = super::StyleSet::EMPTY
        .try_effective_deps_for_tree_node_with_ancestors(&ancestor_utils, &tree, child)
        .expect("child deps");
    assert!(
        !child_deps.has_container_queries,
        "ancestor_utilities must not subscribe descendant to non-descendant @container rules"
    );
    assert!(
        !child_deps.self_states.contains(PseudoStateFlags::HOVER),
        "ancestor_utilities must not subscribe descendant to non-descendant :hover rules"
    );

    let child_facts = Facts::in_tree(Arc::clone(&tree), child);
    let child_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &child_facts,
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&ancestor_utils),
    )
    .expect("resolve child");
    assert_eq!(
        child_out.style.layout.margin.top,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(8))),
        "descendant rule `.host > view` must still apply via ancestor_utilities"
    );
    assert_eq!(
        child_out.style.layout.width,
        SizeValue::Auto,
        "non-descendant `view` width rule must NOT leak onto descendants via ancestor_utilities"
    );
    assert!(
        (child_out.style.paint.opacity.to_f32() - 1.0).abs() < 1e-4,
        "non-descendant `@container` `:hover` opacity rule must NOT leak via ancestor_utilities"
    );

    // Host itself (owning `mixed_sheet` in its own utilities) still applies `view { width: 50px }`.
    let host_facts = Facts::in_tree(Arc::clone(&tree), host);
    let host_out = Resolve::run_with_written(ResolveInput::new(
        host_set,
        &host_facts,
        &Inherited::root(&env),
        &env,
        ThemeGeneration::INITIAL,
    ))
    .expect("resolve host");
    assert_eq!(
        host_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(50)))
    );

    // 3. `matches_descendant_container_query` must gate on outer non-container conditions (`@media`).
    let gated = CompiledSheet::parse_css(
        "@media (width >= 640px) { @container (width >= 200px) { .host > view { width: 40px; } } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("gated sheet");
    assert!(gated.has_descendant_container_queries());
    let mut narrow_env = Environment::new();
    narrow_env.viewport_width = FixedPx::from_px_i32(400);
    narrow_env.viewport_height = FixedPx::from_px_i32(300);
    let mut wide_env = Environment::new();
    wide_env.viewport_width = FixedPx::from_px_i32(800);
    wide_env.viewport_height = FixedPx::from_px_i32(300);
    assert!(
        !gated.matches_descendant_container_query(&child_facts, &narrow_env),
        "inactive @media must suppress matches_descendant_container_query"
    );
    assert!(
        gated.matches_descendant_container_query(&child_facts, &wide_env),
        "active @media + matching descendant selector must trigger matches_descendant_container_query"
    );

    // 4. Comma-separated mixed selector list (`view:hover, .host > text`):
    //    under `ancestor_utilities`, ONLY the descendant branch `.host > text` may match,
    //    trigger `matches_descendant_container_query`, or register `RelationDeps`.
    let mixed_list = CompiledSheet::parse_css(
        "@container (width >= 200px) { view:hover, .host > text { width: 50px; } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("mixed comma list");
    assert!(mixed_list.targets_descendants());
    assert!(mixed_list.has_descendant_container_queries());

    let mut tree2 = ElementTree::new();
    let c2 = tree2
        .add_node(
            None,
            NodeFacts::new("view").with_container(
                super::ContainerTypeFact::InlineSize,
                Vec::new(),
                Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200))),
            ),
        )
        .expect("c2");
    let host2 = tree2
        .add_node(
            Some(c2),
            NodeFacts::new("view")
                .with_class("host")
                .with_states(PseudoStateFlags::HOVER),
        )
        .expect("host2");
    let child_view = tree2
        .add_node(
            Some(host2),
            NodeFacts::new("view").with_states(PseudoStateFlags::HOVER),
        )
        .expect("child_view");
    let child_text = tree2
        .add_node(Some(host2), NodeFacts::new("text"))
        .expect("child_text");
    let tree2 = Arc::new(tree2);

    let child_view_facts = Facts::in_tree(Arc::clone(&tree2), child_view);
    let child_text_facts = Facts::in_tree(Arc::clone(&tree2), child_text);
    assert!(
        !mixed_list.matches_descendant_container_query(&child_view_facts, &env),
        "non-descendant `view:hover` branch must not trigger matches_descendant_container_query"
    );
    assert!(
        mixed_list.matches_descendant_container_query(&child_text_facts, &env),
        "descendant `.host > text` branch must trigger matches_descendant_container_query on text"
    );

    let mixed_list_sheet = Sheet::try_intern_compiled(mixed_list).expect("intern mixed list");
    let host2_set =
        Compose::run(ComposeInput::new().with_caller(mixed_list_sheet)).expect("compose host2");
    let host2_ancestors = host2_set.descendant_utility_sheets();
    assert_eq!(host2_ancestors.len(), 1);

    // Descendant `<view>` gets neither `HOVER`, `has_container_queries`, nor `width: 50px`.
    let view_deps = super::StyleSet::EMPTY
        .try_effective_deps_for_tree_node_with_ancestors(&host2_ancestors, &tree2, child_view)
        .expect("view deps");
    assert!(!view_deps.has_container_queries);
    assert!(!view_deps.self_states.contains(PseudoStateFlags::HOVER));
    let view_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &child_view_facts,
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&host2_ancestors),
    )
    .expect("resolve child_view");
    assert_eq!(view_out.style.layout.width, SizeValue::Auto);

    // Descendant `<text>` gets `.host > text` (`has_container_queries` + `width: 50px`), without `:hover`.
    let text_deps = super::StyleSet::EMPTY
        .try_effective_deps_for_tree_node_with_ancestors(&host2_ancestors, &tree2, child_text)
        .expect("text deps");
    assert!(text_deps.has_container_queries);
    assert!(!text_deps.self_states.contains(PseudoStateFlags::HOVER));
    let text_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &child_text_facts,
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&host2_ancestors),
    )
    .expect("resolve child_text");
    assert_eq!(
        text_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(50)))
    );

    // Host itself (owning the sheet) still matches its own `view:hover` branch (`width: 50px`).
    let host2_facts = Facts::in_tree(Arc::clone(&tree2), host2);
    let host2_out = Resolve::run_with_written(ResolveInput::new(
        host2_set,
        &host2_facts,
        &Inherited::root(&env),
        &env,
        ThemeGeneration::INITIAL,
    ))
    .expect("resolve host2");
    assert_eq!(
        host2_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(50)))
    );

    // 5. Unlabeled `:host-context(.a)` (FULL_CASCADE) must not be classified as targeting descendants.
    let host_ctx = CompiledSheet::parse_css(
        ":host-context(.a) { width: 20px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("host_ctx");
    assert!(!host_ctx.targets_descendants());
}

#[test]
fn s02_nb_inner_is_where_nth_descendant_pruning_specificity_and_own_cq_gate() {
    use std::sync::Arc;

    use super::{
        Compose, ComposeInput, ElementTree, Facts, FixedPx, Inherited, LengthPercentage, NodeFacts,
        PseudoStateFlags, Resolve, ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };

    let full_env = Environment {
        capability: CapabilityMatrix::FULL_CASCADE,
        ..Environment::new()
    };

    // 1. FULL_CASCADE single-branch mixed `:is(#hero, .host > text):hover` (and CSS nesting
    //    `#hero, .host > text { &:hover { width: 50px; } }`) under `ancestor_utilities`:
    //    - must NOT leak onto descendant `<view id="hero">:hover`;
    //    - MUST match descendant `<text>:hover` under `.host` AND preserve `:is(#hero, ...)` specificity (1,1,0)
    //      so it beats a competing `.host > text:hover { width: 12px; }` (0,2,1) rule!
    let nested_mixed = CompiledSheet::parse_css(
        "@container (width >= 200px) { \
             #hero, .host > text { &:hover { width: 50px; } } \
             .host > text:hover { width: 12px; } \
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse nested mixed");
    assert!(nested_mixed.targets_descendants());
    assert!(nested_mixed.has_descendant_container_queries());

    let mut tree = ElementTree::new();
    let container = tree
        .add_node(
            None,
            NodeFacts::new("view").with_container(
                super::ContainerTypeFact::InlineSize,
                Vec::new(),
                Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200))),
            ),
        )
        .expect("container");
    let host = tree
        .add_node(
            Some(container),
            NodeFacts::new("view")
                .with_class("host")
                .with_id("hero")
                .with_states(PseudoStateFlags::HOVER),
        )
        .expect("host");
    let child_hero_view = tree
        .add_node(
            Some(host),
            NodeFacts::new("view")
                .with_id("hero")
                .with_states(PseudoStateFlags::HOVER),
        )
        .expect("child_hero_view");
    let child_text = tree
        .add_node(
            Some(host),
            NodeFacts::new("text").with_states(PseudoStateFlags::HOVER),
        )
        .expect("child_text");
    let tree = Arc::new(tree);

    let hero_view_facts = Facts::in_tree(Arc::clone(&tree), child_hero_view);
    let text_facts = Facts::in_tree(Arc::clone(&tree), child_text);
    assert!(
        !nested_mixed.matches_descendant_container_query(&hero_view_facts, &full_env),
        "inner non-descendant `#hero` branch inside `:is(#hero, .host > text):hover` must not match descendant view"
    );
    assert!(
        nested_mixed.matches_descendant_container_query(&text_facts, &full_env),
        "inner descendant `.host > text` branch must match descendant text"
    );

    let nested_sheet = Sheet::try_intern_compiled(nested_mixed).expect("intern nested");
    let host_set = Compose::run(ComposeInput::new().with_caller(nested_sheet)).expect("compose");
    let ancestor_utils = host_set.descendant_utility_sheets();
    assert_eq!(ancestor_utils.len(), 1);

    let view_deps = super::StyleSet::EMPTY
        .try_effective_deps_for_tree_node_with_ancestors(&ancestor_utils, &tree, child_hero_view)
        .expect("hero view deps");
    assert!(!view_deps.has_container_queries);
    assert!(!view_deps.self_states.contains(PseudoStateFlags::HOVER));

    let view_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &hero_view_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&ancestor_utils),
    )
    .expect("resolve hero view");
    assert_eq!(
        view_out.style.layout.width,
        SizeValue::Auto,
        "non-descendant `#hero` inner branch must not leak width onto descendant view"
    );

    let text_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &text_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&ancestor_utils),
    )
    .expect("resolve text");
    assert_eq!(
        text_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(50))),
        "pruned `:is(#hero, .host > text):hover` must keep original (1,1,0) specificity and beat `.host > text:hover` (0,2,1)"
    );

    // 2. `:nth-child(2n of view, .host > text)` must preserve 2n sibling counting across BOTH `view`
    //    and `.host > text` siblings while refusing to leak onto `view` via `ancestor_utilities`.
    let nth_sheet_compiled = CompiledSheet::parse_css(
        ":nth-child(2n of view, .host > text) { width: 64px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse nth-child of");
    assert!(nth_sheet_compiled.targets_descendants());
    let nth_sheet = Sheet::try_intern_compiled(nth_sheet_compiled).expect("intern nth");
    let nth_host_set = Compose::run(ComposeInput::new().with_caller(nth_sheet)).expect("compose");
    let nth_ancestors = nth_host_set.descendant_utility_sheets();

    let mut tree_nth = ElementTree::new();
    let h_nth = tree_nth
        .add_node(None, NodeFacts::new("view").with_class("host"))
        .expect("h_nth");
    // Child 1 is `<view>` (1st matching `view, .host > text`), Child 2 is `<text>` (2nd -> 2n!).
    // Child 3 is `<view>` (3rd), Child 4 is `<view>` (4th -> 2n, but NOT descendant branch!).
    let _c1_view = tree_nth
        .add_node(Some(h_nth), NodeFacts::new("view"))
        .expect("c1");
    let c2_text = tree_nth
        .add_node(Some(h_nth), NodeFacts::new("text"))
        .expect("c2");
    let _c3_view = tree_nth
        .add_node(Some(h_nth), NodeFacts::new("view"))
        .expect("c3");
    let c4_view = tree_nth
        .add_node(Some(h_nth), NodeFacts::new("view"))
        .expect("c4");
    let tree_nth = Arc::new(tree_nth);

    let c2_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_nth), c2_text),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&nth_ancestors),
    )
    .expect("resolve c2");
    assert_eq!(
        c2_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(64))),
        "2nd matching sibling `<text>` (after 1st `<view>`) must still count as 2n"
    );
    let c4_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_nth), c4_view),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&nth_ancestors),
    )
    .expect("resolve c4");
    assert_eq!(
        c4_out.style.layout.width,
        SizeValue::Auto,
        "4th sibling `<view>` must NOT match via ancestor_utilities even though it is 2n"
    );

    // 3. Labeled `:is(.a, .cls) > view` prunes `.a` and falls back to structural deps cleanly.
    let mut b_lbl = super::SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    b_lbl
        .push_lowered_rule(
            0,
            ":is(.a, .cls) > view",
            &[],
            &[("width".to_owned(), "30px".to_owned(), false)],
            Some("cls"),
        )
        .expect("push labeled mixed");
    let lbl_compiled = b_lbl.build();
    assert!(lbl_compiled.targets_descendants());
    let lbl_sheet = Sheet::try_intern_compiled(lbl_compiled).expect("intern lbl");
    let lbl_set = Compose::run(ComposeInput::new().with_caller(lbl_sheet)).expect("compose lbl");
    let lbl_ancestors = lbl_set.descendant_utility_sheets();

    let mut tree_lbl = ElementTree::new();
    let parent_a = tree_lbl
        .add_node(None, NodeFacts::new("view").with_class("a"))
        .expect("parent_a");
    let child_under_a = tree_lbl
        .add_node(Some(parent_a), NodeFacts::new("view"))
        .expect("child_under_a");
    let parent_cls = tree_lbl
        .add_node(None, NodeFacts::new("view").with_class("cls"))
        .expect("parent_cls");
    let child_under_cls = tree_lbl
        .add_node(Some(parent_cls), NodeFacts::new("view"))
        .expect("child_under_cls");
    let tree_lbl = Arc::new(tree_lbl);

    let deps_lbl = super::StyleSet::EMPTY
        .try_effective_deps_for_tree_node_with_ancestors(&lbl_ancestors, &tree_lbl, child_under_cls)
        .expect("lbl deps");
    assert!(
        deps_lbl.has_structural_selectors,
        "pruned compound missing from original lookup must fall back to structural deps"
    );
    let env_cur = Environment::new();
    let out_a = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_lbl), child_under_a),
            &Inherited::root(&env_cur),
            &env_cur,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&lbl_ancestors),
    )
    .expect("resolve under a");
    assert_eq!(out_a.style.layout.width, SizeValue::Auto);
    let mut rec = super::MatchDepRecorder::new();
    let out_cls = Resolve::run_with_coexistence_and_deps(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_lbl), child_under_cls),
            &Inherited::root(&env_cur),
            &env_cur,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&lbl_ancestors),
        super::LegacyCoexistence::EMPTY,
        &[],
        Some(&mut rec),
    )
    .expect("resolve under cls");
    assert_eq!(
        out_cls.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(30)))
    );
    assert!(
        rec.raw_consulted().contains(&parent_cls),
        "pruned labeled selector fallback must record parent_cls in MatchDepRecorder for incremental invalidation"
    );

    // 4. Own-sheet `CompiledSheet::matches_container_query` & `StyleSet::{try_,}matches_container_query`
    //    gate on outer `@media` and real selector match, and fail-closed on broken lazy `scope_css`.
    let own_cq_compiled = CompiledSheet::parse_css(
        "@media (width >= 640px) { @container (width >= 200px) { .card { width: 50px; } } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("own cq");
    let mut tree_own = ElementTree::new();
    let plain_node = tree_own
        .add_node(None, NodeFacts::new("view"))
        .expect("plain");
    let card_node = tree_own
        .add_node(None, NodeFacts::new("view").with_class("card"))
        .expect("card");
    let tree_own = Arc::new(tree_own);
    let plain_facts = Facts::in_tree(Arc::clone(&tree_own), plain_node);
    let card_facts = Facts::in_tree(Arc::clone(&tree_own), card_node);

    let mut narrow_env = Environment::new();
    narrow_env.viewport_width = FixedPx::from_px_i32(400);
    let mut wide_env = Environment::new();
    wide_env.viewport_width = FixedPx::from_px_i32(800);

    // Direct `CompiledSheet::matches_container_query` assertions before interning.
    assert!(!own_cq_compiled.matches_container_query(&card_facts, &narrow_env));
    assert!(!own_cq_compiled.matches_container_query(&plain_facts, &wide_env));
    assert!(own_cq_compiled.matches_container_query(&card_facts, &wide_env));

    let own_cq_sheet = Sheet::try_intern_compiled(own_cq_compiled).expect("intern own cq");
    let own_cq_set =
        Compose::run(ComposeInput::new().with_caller(own_cq_sheet)).expect("compose own cq");

    assert!(
        !own_cq_set
            .try_matches_container_query(&card_facts, &narrow_env)
            .unwrap()
    );
    assert!(
        !own_cq_set
            .try_matches_container_query(&plain_facts, &wide_env)
            .unwrap()
    );
    assert!(
        own_cq_set
            .try_matches_container_query(&card_facts, &wide_env)
            .unwrap()
    );
    assert!(!own_cq_set.matches_container_query(&card_facts, &narrow_env));
    assert!(!own_cq_set.matches_container_query(&plain_facts, &wide_env));
    assert!(own_cq_set.matches_container_query(&card_facts, &wide_env));

    // Broken lazy `scope_css`: `try_matches_container_query` returns Err, `matches_container_query` fails closed (`true`).
    static BROKEN_CQ_CACHE: std::sync::OnceLock<CompiledSheet> = std::sync::OnceLock::new();
    static BROKEN_CQ_SCOPE: Sheet = Sheet::scope_css(
        &["broken"],
        ".broken { backdrop-filter: blur(4px); }",
        &BROKEN_CQ_CACHE,
    );
    let mut broken_input = ComposeInput::new();
    broken_input.push_scope(super::SheetRef::new(&BROKEN_CQ_SCOPE));
    let broken_set = Compose::run(broken_input).expect("compose broken scope");
    assert!(
        broken_set
            .try_matches_container_query(&plain_facts, &wide_env)
            .is_err(),
        "broken lazy scope_css must surface SheetParseError from try_matches_container_query"
    );
    assert!(
        broken_set.matches_container_query(&plain_facts, &wide_env),
        "broken lazy scope_css must fail closed (true) in matches_container_query"
    );

    // 5. Direct mixed `:where(view, .host > text)` pruning (preserves zero specificity & blocks `view` leak).
    let where_mixed = CompiledSheet::parse_css(
        ":where(view, .host > text) { width: 42px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("where mixed");
    assert!(where_mixed.targets_descendants());
    let where_sheet = Sheet::try_intern_compiled(where_mixed).expect("intern where");
    let where_set = Compose::run(ComposeInput::new().with_caller(where_sheet)).expect("compose");
    let where_ancestors = where_set.descendant_utility_sheets();
    let where_view_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &hero_view_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&where_ancestors),
    )
    .expect("resolve where view");
    assert_eq!(where_view_out.style.layout.width, SizeValue::Auto);
    let where_text_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &text_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&where_ancestors),
    )
    .expect("resolve where text");
    assert_eq!(
        where_text_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(42)))
    );

    // 6. High-branch-count mixed selectors & fan-out budget exhaustion must NEVER fail open to `.self`:
    //    (a) 32 copies of `:is(.a > .b, .c) + .d` alongside `.self` (1:1 pruning -> zero fan-out budget spent).
    let repeated_32 = std::iter::repeat_n(":is(.a > .b, .c) + .d", 32)
        .chain(std::iter::once(".self"))
        .collect::<Vec<_>>()
        .join(", ");
    let sheet_32_css = format!(":is({repeated_32}) {{ width: 40px; }}");
    let compiled_32 =
        CompiledSheet::parse_css(&sheet_32_css, CapabilityMatrix::FULL_CASCADE).expect("32x");
    assert!(compiled_32.targets_descendants());
    let sheet_32 = Sheet::try_intern_compiled(compiled_32).expect("intern 32x");
    let set_32 = Compose::run(ComposeInput::new().with_caller(sheet_32)).expect("compose 32x");
    let ancestors_32 = set_32.descendant_utility_sheets();

    let mut tree_32 = ElementTree::new();
    let root_a = tree_32
        .add_node(None, NodeFacts::new("view").with_class("a"))
        .expect("root_a");
    let _child_b = tree_32
        .add_node(Some(root_a), NodeFacts::new("view").with_class("b"))
        .expect("child_b");
    let child_d = tree_32
        .add_node(Some(root_a), NodeFacts::new("view").with_class("d"))
        .expect("child_d");
    let child_self = tree_32
        .add_node(Some(root_a), NodeFacts::new("view").with_class("self"))
        .expect("child_self");
    let tree_32 = Arc::new(tree_32);

    let self_32_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_32), child_self),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&ancestors_32),
    )
    .expect("resolve 32x self");
    assert_eq!(
        self_32_out.style.layout.width,
        SizeValue::Auto,
        "32x nested mixed selector must NEVER fail open and leak `.self`"
    );
    let d_32_out = Resolve::run_with_written(
        ResolveInput::new(
            super::StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_32), child_d),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&ancestors_32),
    )
    .expect("resolve 32x d");
    assert_eq!(
        d_32_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(40))),
        "32x nested mixed selector must still match `.a > .b + .d` via ancestor_utilities"
    );

    //    (b) 65 descendant branches + `.self` under `@container` (labeled `Some("cls")`): `.self` never leaks.
    let branches_65 = (0..65)
        .map(|i| format!(".cls > .d{i}"))
        .chain(std::iter::once(".self".to_owned()))
        .collect::<Vec<_>>()
        .join(", ");
    let mut b_65 =
        super::SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::FULL_CASCADE);
    b_65.push_lowered_rule(
        0,
        &format!(":is({branches_65})"),
        &[("@container".to_owned(), "(width >= 200px)".to_owned())],
        &[("width".to_owned(), "44px".to_owned(), false)],
        Some("cls"),
    )
    .expect("push 65 branches");
    let compiled_65 = b_65.build();
    assert!(compiled_65.has_descendant_container_queries());
    let mut tree_65 = ElementTree::new();
    let cls_root = tree_65
        .add_node(None, NodeFacts::new("view").with_class("cls"))
        .expect("cls_root");
    let child_self_65 = tree_65
        .add_node(Some(cls_root), NodeFacts::new("view").with_class("self"))
        .expect("child_self_65");
    let child_d64 = tree_65
        .add_node(Some(cls_root), NodeFacts::new("view").with_class("d64"))
        .expect("child_d64");
    let tree_65 = Arc::new(tree_65);
    assert!(
        !compiled_65.matches_descendant_container_query(
            &Facts::in_tree(Arc::clone(&tree_65), child_self_65),
            &full_env,
        ),
        "65-branch `:is(.cls > .d0..d64, .self)` must never leak `.self` in matches_descendant_container_query"
    );
    assert!(
        compiled_65.matches_descendant_container_query(
            &Facts::in_tree(Arc::clone(&tree_65), child_d64),
            &full_env,
        ),
        "65-branch `:is(.cls > .d0..d64, .self)` must still match `.cls > .d64`"
    );

    //    (c) True fan-out budget exhaustion (> 64 fan-out splits across a single rule) + `.self`:
    //        bounded instantaneously and NEVER fails open to `.self`.
    let fanout_sel = (0..80)
        .map(|i| format!(":is(.s{i}, .a > .b{i}):is(.t{i}, .a > .c{i})"))
        .chain(std::iter::once(".self".to_owned()))
        .collect::<Vec<_>>()
        .join(", ");
    let fanout_compiled = CompiledSheet::parse_css(
        &format!("@container (width >= 200px) {{ :is({fanout_sel}) {{ width: 48px; }} }}"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("fanout compiled");
    assert!(fanout_compiled.targets_descendants());
    assert!(
        !fanout_compiled.matches_descendant_container_query(
            &Facts::in_tree(Arc::clone(&tree_32), child_self),
            &full_env,
        ),
        "fan-out budget exhaustion must fail closed and never leak `.self`"
    );
}
