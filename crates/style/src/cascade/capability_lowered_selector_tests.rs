//! 针对 `SelectorCheckMode::Lowered` 与 `Strict` 的边界回归测试：
//! 验证 `:has()`/`:not()` 内禁止任意组合符 `:is()`/`:where()`（仅放行 3 个封闭继承状态原语），
//! 顶层正向 `:is()`/`:where()` 仅允许经受检下沉通道进入 `CURRENT`，而原始与未审核样式表仍走 `Strict`。

use std::sync::Arc;

use super::{
    CapabilityError, CapabilityMatrix, CapabilityStatus, CompiledSheet, ElementTree, Environment,
    Facts, Inherited, NodeFacts, Resolve, ResolveError, SheetBuilder, SheetParseError, StyleLayers,
};

#[test]
fn lowered_selector_gate_rejects_combinator_is_where_inside_has_and_not() {
    let blocked = [
        ".a:has(:is(.b > .c))",
        "view:has(:is(.a ~ .b))",
        "view:has(:where(.a .b))",
        "view:has(> :is(.a > .b))",
        "view:has(+ :is(.a > .b))",
        ".a:not(:is(.b > .c))",
        "view:not(:is(.a ~ .b))",
        "view:not(:where(.a .b))",
        ".a:not(:is(:where(.group):hover *))",
        ".a:has(:is(:where(.group):hover *))",
        ".a:has(:is(:is(.b > .c)))",
        ".a:not(:is(:is(.b > .c)))",
        ".a:is(.b > .c:has(:is(.d > .e)))",
        ".a:is(.b > .c:not(:is(.d > .e)))",
        ".ok, .a:has(:is(.b > .c))",
        ".ok, .a:not(:is(.b > .c))",
        // 封闭继承状态原语的各类变体/夹带攻击均须拒绝。
        ".a:has(:is([inert], [inert] *, .b > .c))",
        ".a:has(:is([inert] *))",
        ".a:has(:is([inert], [inert] > *))",
        ".a:has(:is([inert], [inert] .x))",
        ".a:has(:is([inert], [inert] * .x))",
        ".a:has(:is([inert=\"1\"], [inert] *))",
        ".a:has(:where([inert], [inert] *))",
        ".a:has(:where(:dir(ltr), [dir=\"ltr\"], [dir=\"rtl\"] *))",
        ".a:has(:where(:dir(ltr), [dir=\"ltr\" i], [dir=\"ltr\"] *))",
        ".a:has(:is(:dir(ltr), [dir=\"ltr\"], [dir=\"ltr\"] *))",
        ".a:not(:is([inert], [inert] *, .b > .c))",
        ".a:not(:where(:dir(rtl), [dir=\"rtl\"], [dir=\"ltr\"] *))",
    ];

    for sel in blocked {
        let err = CapabilityMatrix::CURRENT
            .check_lowered_selector_css(sel)
            .expect_err("CURRENT lowered selector check must reject complex nested :is/:where");
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "check_lowered_selector_css(`{sel}`) expected Unsupported, got {err:?}"
        );

        let mut builder = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
        let push_err = builder
            .push_lowered_rule(
                0,
                sel,
                &[],
                &[("display".to_owned(), "flex".to_owned(), false)],
                None,
            )
            .expect_err("SheetBuilder CURRENT lowered rule must reject complex nested :is/:where");
        assert!(
            matches!(
                push_err,
                SheetParseError::Capability(CapabilityError {
                    status: CapabilityStatus::Unsupported { .. },
                    ..
                })
            ),
            "push_lowered_rule(`{sel}`) expected Capability(Unsupported), got {push_err:?}"
        );

        let raw_css = format!("{sel} {{ display: flex; }}");
        assert!(
            CompiledSheet::parse_css(&raw_css, CapabilityMatrix::CURRENT).is_err(),
            "Strict parse_css(`{sel}`) must reject"
        );
    }

    // 嵌套 `:has(:is(.b:has(.c)))` 在解析阶段即被 unforgiving 选择器解析器拒绝。
    let nested_has = ".a:has(:is(.b:has(.c)))";
    assert!(matches!(
        CapabilityMatrix::CURRENT
            .check_lowered_selector_css(nested_has)
            .expect_err("nested :has inside :is must fail")
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    let mut nested_builder = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    assert!(matches!(
        nested_builder
            .push_lowered_rule(
                0,
                nested_has,
                &[],
                &[("display".to_owned(), "flex".to_owned(), false)],
                None,
            )
            .expect_err("nested :has inside :is must fail in push_lowered_rule"),
        SheetParseError::Parse(_)
    ));
}

#[test]
fn lowered_selector_gate_accepts_positive_top_level_and_closed_primitives_while_strict_rejects() {
    let allowed_lowered = [
        ":is(.a > *)",
        ":is(.a *)",
        ":is(:where(.group):hover .a)",
        ":is(:where(.peer):checked ~ .a)",
        ":is(:where(.peer):focus ~ :is(:where(.group):hover .a))",
        ".a:is(.b > .c)",
        ".a:is([inert], [inert] *)",
        ".a:where(:dir(ltr), [dir=\"ltr\"], [dir=\"ltr\"] *)",
        ".a:not(:is([inert], [inert] *))",
        ".a:has(:is([inert], [inert] *))",
        ".a:not(:where(:dir(ltr), [dir=\"ltr\"], [dir=\"ltr\"] *))",
        ".a:has(:where(:dir(rtl), [dir=\"rtl\"], [dir=\"rtl\"] *))",
        ".a:not(:has(> text))",
    ];

    for sel in allowed_lowered {
        CapabilityMatrix::CURRENT
            .check_lowered_selector_css(sel)
            .unwrap_or_else(|e| panic!("valid lowered selector `{sel}` failed CURRENT: {e:?}"));

        let mut builder = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
        let surviving = builder
            .push_lowered_rule(
                0,
                sel,
                &[],
                &[("display".to_owned(), "flex".to_owned(), false)],
                None,
            )
            .unwrap_or_else(|e| panic!("push_lowered_rule(`{sel}`) failed CURRENT: {e:?}"));
        assert_eq!(surviving, vec![0]);
    }

    // 顶层正向 `.a:is(.b > .c)` 在受检下沉通道可解析命中，但在原始 Strict 与未审核 FULL_CASCADE 下均须拒绝。
    let mut lowered_builder =
        SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    lowered_builder
        .push_lowered_rule(
            0,
            ".a:is(.b > .c)",
            &[],
            &[("display".to_owned(), "flex".to_owned(), false)],
            None,
        )
        .expect("lowered positive top-level :is");
    let lowered_sheet = lowered_builder.build();

    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(None, NodeFacts::new("view").with_class("b"))
        .unwrap();
    let child = tree
        .add_node(
            Some(parent),
            NodeFacts::new("view").with_class("a").with_class("c"),
        )
        .unwrap();
    let facts = Facts::in_tree(Arc::new(tree), child);
    let cur_env = Environment::new();
    let tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&lowered_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect("checked lowered positive :is resolves under CURRENT");
    assert_eq!(tr.computed_value("display"), "flex");

    assert!(
        CompiledSheet::parse_css(
            ".a:is(.b > .c) { display: flex; }",
            CapabilityMatrix::CURRENT
        )
        .is_err(),
        "raw CURRENT CSS must still reject combinators inside :is()"
    );
    let unchecked = CompiledSheet::parse_css(
        ".a:is(.b > .c) { display: flex; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("FULL_CASCADE parse");
    let err = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            components: &[&unchecked],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .expect_err("unchecked FULL_CASCADE sheet with combinator :is() must fail Strict CURRENT");
    assert!(matches!(
        err,
        ResolveError::Capability(CapabilityError {
            status: CapabilityStatus::Unsupported { .. },
            ..
        })
    ));
}

#[test]
fn deterministic_intern_limits_stay_consistent_across_capability_checks_and_parse_apis() {
    use super::InlineDecl;

    let long_name = format!("--{}", "a".repeat(1_100));
    let exact_name = format!("--{}", "a".repeat(1_022));
    let huge_val = "x".repeat(66_000);
    let encoded_overflow_val = "1 ".repeat(15_000);
    let huge_var_val = format!("var(--x, {})", "y".repeat(66_000));

    // 1. Exact boundary 1,024-byte custom property name passes across all entry points.
    assert_eq!(exact_name.len(), 1_024);
    assert!(
        CapabilityMatrix::CURRENT
            .property_name_status(&exact_name)
            .is_supported()
    );
    CapabilityMatrix::CURRENT
        .check_declaration_css(&exact_name, "1px")
        .expect("1024-byte custom name passes check_declaration_css");
    CompiledSheet::parse_css(
        &format!("view {{ {exact_name}: 1px; }}"),
        CapabilityMatrix::CURRENT,
    )
    .expect("1024-byte custom name passes parse_css");

    // 2. Oversized custom property name (> 1,024 bytes) fails consistently across all entry points.
    assert!(matches!(
        CapabilityMatrix::CURRENT.property_name_status(&long_name),
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(
        CapabilityMatrix::CURRENT
            .check_declaration_css(&long_name, "1px")
            .is_err()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_declaration_css(&long_name, "1px")
            .is_err()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_inline_style_css(&format!("{long_name}: 1px"))
            .is_err()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_stylesheet_css(&format!("view {{ {long_name}: 1px; }}"))
            .is_err()
    );
    assert!(
        CompiledSheet::parse_css(
            &format!("view {{ {long_name}: 1px; }}"),
            CapabilityMatrix::CURRENT,
        )
        .is_err()
    );
    assert!(
        InlineDecl::parse_css(&format!("{long_name}: 1px"), CapabilityMatrix::CURRENT).is_err()
    );
    assert!(
        !CapabilityMatrix::CURRENT
            .evaluate_supports_css(&format!("({long_name}: 1px)"))
            .expect("valid supports syntax")
    );

    // 3. Oversized custom/standard/encoded-key values fail consistently across all entry points.
    for (prop, val) in [
        ("--ok", huge_val.as_str()),
        ("--ok", encoded_overflow_val.as_str()),
        ("width", huge_var_val.as_str()),
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css(prop, val)
                .is_err(),
            "check_declaration_css(`{prop}`, len={}) must reject",
            val.len()
        );
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .check_declaration_css(prop, val)
                .is_err(),
            "FULL_CASCADE check_declaration_css(`{prop}`, len={}) must reject",
            val.len()
        );
        let inline = format!("{prop}: {val}");
        assert!(
            CapabilityMatrix::CURRENT
                .check_inline_style_css(&inline)
                .is_err()
        );
        assert!(InlineDecl::parse_css(&inline, CapabilityMatrix::CURRENT).is_err());
        let sheet_css = format!("view {{ {prop}: {val}; }}");
        assert!(
            CapabilityMatrix::CURRENT
                .check_stylesheet_css(&sheet_css)
                .is_err()
        );
        assert!(CompiledSheet::parse_css(&sheet_css, CapabilityMatrix::CURRENT).is_err());
        assert!(
            !CapabilityMatrix::CURRENT
                .evaluate_supports_css(&format!("({prop}: {val})"))
                .expect("valid supports syntax")
        );
    }

    // 4. `@property` oversized name and oversized initial-value fail consistently.
    let prop_long_name_css =
        format!("@property {long_name} {{ syntax: \"*\"; inherits: false; initial-value: 1px; }}");
    let prop_huge_init_css = format!(
        "@property --huge-init {{ syntax: \"*\"; inherits: false; initial-value: {huge_val}; }}"
    );
    for css in [&prop_long_name_css, &prop_huge_init_css] {
        assert!(
            CapabilityMatrix::CURRENT.check_stylesheet_css(css).is_err(),
            "check_stylesheet_css must reject oversized @property"
        );
        assert!(
            CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).is_err(),
            "parse_css(CURRENT) must reject oversized @property"
        );
    }
    let mut b1 = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    assert!(
        b1.push_lowered_property(
            &long_name,
            &[
                ("syntax".to_owned(), "\"*\"".to_owned()),
                ("inherits".to_owned(), "false".to_owned()),
                ("initial-value".to_owned(), "1px".to_owned()),
            ],
        )
        .is_err()
    );
    let mut b2 = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    assert!(
        b2.push_lowered_property(
            "--huge-init",
            &[
                ("syntax".to_owned(), "\"*\"".to_owned()),
                ("inherits".to_owned(), "false".to_owned()),
                ("initial-value".to_owned(), huge_val),
            ],
        )
        .is_err()
    );
}

#[test]
fn transactional_batch_interning_prevents_global_leaks_on_error() {
    use super::property::CustomPropId;
    use super::value::{Decl, value_pool_contains_decl};
    use super::{InlineDecl, ThemeVars};

    let huge = "x".repeat(66_000);
    let long_prop = format!("--{}", "a".repeat(1_100));

    assert!(
        InlineDecl::parse_css(
            "--tx-leak-inline-cur: uniq-tx-val-1; backdrop-filter: blur(8px);",
            CapabilityMatrix::CURRENT,
        )
        .is_err()
    );
    assert!(CustomPropId::lookup_existing("--tx-leak-inline-cur").is_none());
    assert!(!value_pool_contains_decl(
        "--tx-leak-inline-cur",
        "uniq-tx-val-1"
    ));

    assert!(
        InlineDecl::parse_css(
            &format!("--tx-leak-inline-full: uniq-tx-val-2; --bad: {huge};"),
            CapabilityMatrix::FULL_CASCADE,
        )
        .is_err()
    );
    assert!(CustomPropId::lookup_existing("--tx-leak-inline-full").is_none());
    assert!(!value_pool_contains_decl(
        "--tx-leak-inline-full",
        "uniq-tx-val-2"
    ));

    assert!(Decl::parse_inline("--tx-leak-decl-parse: uniq-tx-val-3; unknown-prop: 1px;").is_err());
    assert!(CustomPropId::lookup_existing("--tx-leak-decl-parse").is_none());
    assert!(!value_pool_contains_decl(
        "--tx-leak-decl-parse",
        "uniq-tx-val-3"
    ));

    let failing_sheet = format!(
        ".a {{ --tx-leak-sheet-rule: uniq-tx-val-4; }} \
         @property --tx-leak-sheet-prop {{ syntax: \"*\"; inherits: false; }} \
         .b {{ --bad: {huge}; }}"
    );
    assert!(CompiledSheet::parse_css(&failing_sheet, CapabilityMatrix::FULL_CASCADE).is_err());
    assert!(CustomPropId::lookup_existing("--tx-leak-sheet-rule").is_none());
    assert!(CustomPropId::lookup_existing("--tx-leak-sheet-prop").is_none());
    assert!(!value_pool_contains_decl(
        "--tx-leak-sheet-rule",
        "uniq-tx-val-4"
    ));

    let mut builder = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    assert!(
        builder
            .push_lowered_rule(
                0,
                ".a",
                &[],
                &[
                    (
                        "--tx-leak-lowered-rule".to_owned(),
                        "uniq-tx-val-5".to_owned(),
                        false
                    ),
                    ("--bad".to_owned(), huge.clone(), false),
                ],
                None,
            )
            .is_err()
    );
    assert!(CustomPropId::lookup_existing("--tx-leak-lowered-rule").is_none());
    assert!(!value_pool_contains_decl(
        "--tx-leak-lowered-rule",
        "uniq-tx-val-5"
    ));
    assert_eq!(builder.build().rule_count(), 0);

    assert!(
        ThemeVars::parse_theme_css(&format!(
            ":root {{ --tx-leak-theme: uniq-tx-val-6; {long_prop}: 2px; }}"
        ))
        .is_err()
    );
    assert!(CustomPropId::lookup_existing("--tx-leak-theme").is_none());
    assert!(!value_pool_contains_decl(
        "--tx-leak-theme",
        "uniq-tx-val-6"
    ));

    // Legacy `InlineDecl` batch fails before interning any earlier legacy values.
    let env = Environment::full_cascade();
    let legacy_bad = [
        InlineDecl::new(
            crate::Property::GridColumn,
            crate::StyleValue::GridSpan(crate::GridSpan::Tracks(9_876)),
        ),
        InlineDecl::new(
            crate::Property::Width,
            crate::StyleValue::Display(crate::Display::Flex),
        ),
    ];
    assert!(
        Resolve::resolve_layers(
            &StyleLayers {
                inline: &legacy_bad,
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(NodeFacts::new("view")),
            &Inherited::root(&env),
            None,
            &env,
        )
        .is_err()
    );
    assert!(!value_pool_contains_decl(
        "grid-column",
        "span 9876 / span 9876"
    ));

    // Positive controls verify the sentinel probes detect real interning (non-tautological).
    InlineDecl::parse_css(
        "--tx-leak-pos-ctrl: uniq-tx-val-pos;",
        CapabilityMatrix::CURRENT,
    )
    .expect("positive control must succeed");
    assert!(CustomPropId::lookup_existing("--tx-leak-pos-ctrl").is_some());
    assert!(value_pool_contains_decl(
        "--tx-leak-pos-ctrl",
        "uniq-tx-val-pos"
    ));
    let legacy_ok = [InlineDecl::new(
        crate::Property::GridColumn,
        crate::StyleValue::GridSpan(crate::GridSpan::Tracks(9_877)),
    )];
    Resolve::resolve_layers(
        &StyleLayers {
            inline: &legacy_ok,
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("legacy positive control must succeed");
    assert!(value_pool_contains_decl(
        "grid-column",
        "span 9877 / span 9877"
    ));
}

#[test]
fn composite_custom_value_key_cap_enforced_across_all_entry_points() {
    use super::InlineDecl;
    use super::property::CustomPropId;
    use super::value::{Decl, value_pool_contains_key_substring};

    // Individual pieces (`canonical_raw ≈ 27KB`, `author_raw ≈ 27KB`, `css_key ≈ 243KB`) each fit
    // their local caps, while the assembled composite key (`≈ 297KB`) exceeds `MAX_ENCODED_KEY_BYTES` (`262_144`).
    let overflow = format!("tx-comp-over-sentinel {}", "1 ".repeat(13_500));
    let inline = format!("--comp-over: {overflow}");
    let sheet_css = format!("view {{ --comp-over: {overflow}; }}");
    let sup = format!("(--comp-over: {overflow})");

    for matrix in [CapabilityMatrix::CURRENT, CapabilityMatrix::FULL_CASCADE] {
        assert!(
            matrix
                .check_declaration_css("--comp-over", &overflow)
                .is_err()
        );
        assert!(matrix.check_inline_style_css(&inline).is_err());
        assert!(matrix.check_stylesheet_css(&sheet_css).is_err());
        assert!(CompiledSheet::parse_css(&sheet_css, matrix).is_err());
        assert!(InlineDecl::parse_css(&inline, matrix).is_err());
        assert!(
            !matrix
                .evaluate_supports_css(&sup)
                .expect("valid supports syntax")
        );
    }
    assert!(Decl::parse_inline(&inline).is_err());
    assert!(CustomPropId::lookup_existing("--comp-over").is_none());
    assert!(!value_pool_contains_key_substring("tx-comp-over-sentinel"));

    // Within composite cap (`≈ 242KB <= 262_144`) passes all entry points and populates the pool.
    let within = format!("tx-comp-ok-sentinel {}", "1 ".repeat(11_000));
    let ok_inline = format!("--comp-ok: {within}");
    let ok_sheet = format!("view {{ --comp-ok: {within}; }}");
    let ok_sup = format!("(--comp-ok: {within})");
    for matrix in [CapabilityMatrix::CURRENT, CapabilityMatrix::FULL_CASCADE] {
        assert!(matrix.check_declaration_css("--comp-ok", &within).is_ok());
        assert!(matrix.check_inline_style_css(&ok_inline).is_ok());
        assert!(matrix.check_stylesheet_css(&ok_sheet).is_ok());
        assert!(CompiledSheet::parse_css(&ok_sheet, matrix).is_ok());
        assert!(InlineDecl::parse_css(&ok_inline, matrix).is_ok());
        assert!(
            matrix
                .evaluate_supports_css(&ok_sup)
                .expect("valid supports syntax")
        );
    }
    assert!(Decl::parse_inline(&ok_inline).is_ok());
    assert!(value_pool_contains_key_substring("tx-comp-ok-sentinel"));
}

#[test]
fn push_lowered_rule_rolls_back_anon_batch_seq_and_uses_batch_independent_layer_budget() {
    let huge = "x".repeat(66_000);

    // Failed `push_lowered_rule` calls must not advance `anon_batch_seq` or mutate builder state.
    let mut clean = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    clean
        .push_lowered_rule(
            0,
            ".ok",
            &[("@layer".to_owned(), String::new())],
            &[("color".to_owned(), "red".to_owned(), false)],
            None,
        )
        .unwrap();
    let clean_debug = format!("{:?}", clean.build());

    let mut after_err = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    for _ in 0..12 {
        assert!(
            after_err
                .push_lowered_rule(
                    0,
                    ".bad",
                    &[("@layer".to_owned(), String::new())],
                    &[
                        ("--ok".to_owned(), "1px".to_owned(), false),
                        ("--bad".to_owned(), huge.clone(), false),
                    ],
                    None,
                )
                .is_err()
        );
    }
    after_err
        .push_lowered_rule(
            0,
            ".ok",
            &[("@layer".to_owned(), String::new())],
            &[("color".to_owned(), "red".to_owned(), false)],
            None,
        )
        .unwrap();
    let after_err_debug = format!("{:?}", after_err.build());
    assert_eq!(clean_debug, after_err_debug);

    // Pruned rule that commits an anonymous `@layer` MUST advance `anon_batch_seq` so subsequent
    // anonymous layers keep distinct cascade identities.
    let mut distinct = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    distinct
        .push_lowered_rule(
            0,
            ".pruned",
            &[
                ("@layer".to_owned(), String::new()),
                ("@media".to_owned(), "not only screen".to_owned()),
            ],
            &[("color".to_owned(), "blue".to_owned(), false)],
            None,
        )
        .unwrap();
    distinct
        .push_lowered_rule(
            1,
            ".a",
            &[("@layer".to_owned(), String::new())],
            &[("color".to_owned(), "rgb(10, 20, 30)".to_owned(), false)],
            None,
        )
        .unwrap();
    distinct
        .push_lowered_rule(
            2,
            ".a",
            &[("@layer".to_owned(), String::new())],
            &[("color".to_owned(), "rgb(40, 50, 60)".to_owned(), false)],
            None,
        )
        .unwrap();
    let distinct_sheet = distinct.build();
    let dbg = format!("{distinct_sheet:?}");
    assert!(dbg.contains("(anonymous#b0_1)"));
    assert!(dbg.contains("(anonymous#b1_1)"));
    assert!(dbg.contains("(anonymous#b2_1)"));

    // Batch-position-independent `@layer` budget: `1012 + 1 + 11 ("(anonymous)") = 1024` succeeds
    // regardless of preceding anonymous layers; `1013 + 1 + 11 = 1025` fails everywhere.
    let parent_ok = "a".repeat(1_012);
    let parent_over = "a".repeat(1_013);
    for preceding in [0usize, 15] {
        let mut b = SheetBuilder::for_lowered_rules();
        for i in 0..preceding {
            b.push_lowered_rule(
                i as u32,
                &format!(".p{i}"),
                &[("@layer".to_owned(), String::new())],
                &[("color".to_owned(), "red".to_owned(), false)],
                None,
            )
            .unwrap();
        }
        assert!(
            b.push_lowered_rule(
                preceding as u32,
                ".ok",
                &[
                    ("@layer".to_owned(), parent_ok.clone()),
                    ("@layer".to_owned(), String::new()),
                ],
                &[("color".to_owned(), "green".to_owned(), false)],
                None,
            )
            .is_ok(),
            "1012-byte parent + anonymous layer must succeed at batch_id={preceding}"
        );
        assert!(
            b.push_lowered_rule(
                (preceding + 1) as u32,
                ".over",
                &[
                    ("@layer".to_owned(), parent_over.clone()),
                    ("@layer".to_owned(), String::new()),
                ],
                &[("color".to_owned(), "green".to_owned(), false)],
                None,
            )
            .is_err(),
            "1013-byte parent + anonymous layer must fail at batch_id={preceding}"
        );
    }

    // Raw stylesheet parser enforces the exact same batch-independent budget at sequence 1 and 1001.
    let prefix_1000 = "@layer { .p { color: red; } }\n".repeat(1_000);
    for prefix in ["", prefix_1000.as_str()] {
        let ok_css = format!("{prefix}@layer {parent_ok} {{ @layer {{ .a {{ color: red; }} }} }}");
        let over_css =
            format!("{prefix}@layer {parent_over} {{ @layer {{ .a {{ color: red; }} }} }}");
        assert!(CompiledSheet::parse_css(&ok_css, CapabilityMatrix::FULL_CASCADE).is_ok());
        assert!(CompiledSheet::parse_css(&over_css, CapabilityMatrix::FULL_CASCADE).is_err());
    }
}

#[test]
fn property_duplicate_syntax_and_lowered_container_profile_parity() {
    let dup_css = "@property --p { syntax: \"<bogus>\"; syntax: \"*\"; inherits: false; }";
    assert!(
        CapabilityMatrix::CURRENT
            .check_stylesheet_css(dup_css)
            .is_err()
    );
    assert!(CompiledSheet::parse_css(dup_css, CapabilityMatrix::CURRENT).is_err());
    let mut b_sheet = SheetBuilder::new(CapabilityMatrix::CURRENT);
    assert!(b_sheet.push_stylesheet(dup_css).is_err());
    let mut b_prop = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    assert!(
        b_prop
            .push_lowered_property(
                "--p",
                &[
                    ("syntax".to_owned(), "\"<bogus>\"".to_owned()),
                    ("syntax".to_owned(), "\"*\"".to_owned()),
                    ("inherits".to_owned(), "false".to_owned()),
                ],
            )
            .is_err()
    );

    // Under inactive `@supports (display: block)` in `CURRENT`, `SheetBuilder::push_lowered_rule`
    // must parse `@container` with `SelectorProfile::Restricted` and fail closed just like `parse_css`.
    let bad_cqs = [
        "style(--a: 1)",
        "((bogus))",
        "sidebar",
        "(width >= 1px), (width >= 2px)",
    ];
    for bad_cq in bad_cqs {
        let css = format!(
            "@supports (display: block) {{ @container {bad_cq} {{ .a {{ display: flex; }} }} }}"
        );
        assert!(
            CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT).is_err(),
            "parse_css(CURRENT) must reject {bad_cq}"
        );
        for mut builder in [
            SheetBuilder::new(CapabilityMatrix::CURRENT),
            SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT),
        ] {
            assert!(
                builder
                    .push_lowered_rule(
                        0,
                        ".a",
                        &[
                            ("@supports".to_owned(), "(display: block)".to_owned()),
                            ("@container".to_owned(), bad_cq.to_owned()),
                        ],
                        &[("display".to_owned(), "flex".to_owned(), false)],
                        None,
                    )
                    .is_err(),
                "SheetBuilder::push_lowered_rule(CURRENT) must reject {bad_cq}"
            );
        }
    }
}

#[test]
fn supports_padded_values_and_full_cascade_stylesheet_resource_budget_parity() {
    let spaces = " ".repeat(66_000);
    let comment = format!("/*{}*/", "a".repeat(66_000));
    let huge = "x".repeat(66_000);
    let long_name = format!("--{}", "a".repeat(1_100));
    let composite_overflow = "1 ".repeat(13_500);

    let blocked_supports = [
        format!("(transition-timing-function: cubic-bezier(0.1, 0.2, 0.3, 0.4{spaces}))"),
        format!("(width: var(--x,{spaces}1px))"),
        format!("(width: var(--x, {comment} 1px))"),
        format!("(--x: 1px{spaces}2px)"),
        format!("(--x: 1px {comment} 2px)"),
        format!("(--ok: {huge})"),
        format!("({long_name}: 1px)"),
        format!("(--ok: {composite_overflow})"),
    ];
    let env_full = Environment::full_cascade();
    for cond in &blocked_supports {
        assert!(
            !CapabilityMatrix::CURRENT
                .evaluate_supports_css(cond)
                .expect("CURRENT supports syntax"),
            "CURRENT evaluate_supports_css must return false for over-budget {cond:?}"
        );
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(cond)
                .expect("FULL_CASCADE supports syntax"),
            "FULL_CASCADE evaluate_supports_css must return false for over-budget {cond:?}"
        );
        let sheet = CompiledSheet::parse_css(
            &format!("@supports {cond} {{ view {{ color: rgb(1, 2, 3); }} }}"),
            CapabilityMatrix::FULL_CASCADE,
        )
        .expect("parse @supports sheet");
        let tr = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(NodeFacts::new("view")),
            &Inherited::root(&env_full),
            None,
            &env_full,
        )
        .expect("resolve");
        assert_ne!(
            tr.computed_value("color"),
            "rgb(1, 2, 3)",
            "runtime @supports must not activate over-budget branch"
        );
    }

    // Leading spaces before a short value and non-raw-preserved standard list values stay supported.
    for ok_cond in [
        format!("(--x:{spaces}1px)"),
        format!("(padding: 1px{spaces}2px)"),
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .evaluate_supports_css(&ok_cond)
                .unwrap()
        );
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(&ok_cond)
                .unwrap()
        );
    }

    // `FULL_CASCADE.check_stylesheet_css` enforces the same deterministic resource budgets as `parse_css`.
    let over_budget_sheets = [
        format!("view {{ {long_name}: 1px; }}"),
        format!("view {{ --ok: {huge}; }}"),
        format!("view {{ --ok: {composite_overflow}; }}"),
        format!("view {{ width: var(--x, {huge}); }}"),
        format!("view {{ & > .c {{ --ok: {huge}; }} }}"),
        format!("@keyframes k {{ from {{ --ok: {huge}; }} }}"),
        format!("@property {long_name} {{ syntax: \"*\"; inherits: false; initial-value: 1px; }}"),
        format!("@property --ok {{ syntax: \"*\"; inherits: false; initial-value: {huge}; }}"),
    ];
    for css in &over_budget_sheets {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .check_stylesheet_css(css)
                .is_err(),
            "FULL_CASCADE.check_stylesheet_css must reject over-budget sheet"
        );
        assert!(
            CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).is_err(),
            "parse_css(FULL_CASCADE) must reject over-budget sheet"
        );
    }

    // Ordinary tolerant CSS (unknown props, invalid static values) remains `Ok(())` in `FULL_CASCADE`.
    let tolerant_css = format!(
        "view {{ -webkit-hyphens: none; view-transition-name: {huge}; display: {huge}; color: red; }}"
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_stylesheet_css(&tolerant_css)
            .is_ok()
    );
    assert!(CompiledSheet::parse_css(&tolerant_css, CapabilityMatrix::FULL_CASCADE).is_ok());
}

#[test]
fn lowered_sheet_checker_and_staged_builder_match_sheet_builder_and_keep_global_pools_pure() {
    use super::property::CustomPropId;
    use super::sheet::{LoweredSheetBuilder, LoweredSheetChecker};
    use super::value::value_pool_contains_key_substring;

    // 1. Nested named `@layer` under anonymous `@layer` consumes 2 layer slots per rule:
    //    32,768 succeeds (65,536 slots) and 32,769 fails identically across all three builders.
    let nested_anon_layers = vec![
        ("@layer".to_owned(), String::new()),
        ("@layer".to_owned(), "child".to_owned()),
    ];
    let decls = vec![("color".to_owned(), "red".to_owned(), false)];
    let mut checker = LoweredSheetChecker::new(CapabilityMatrix::FULL_CASCADE);
    let mut staged = LoweredSheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    for i in 0..32_768u32 {
        checker
            .check_lowered_rule(".a", &nested_anon_layers, &decls)
            .expect("checker allows 32,768 nested anonymous+named layer pairs");
        staged
            .push_lowered_rule(i, ".a", &nested_anon_layers, &decls, None)
            .expect("staged allows 32,768 nested anonymous+named layer pairs");
    }
    assert!(
        checker
            .check_lowered_rule(".a", &nested_anon_layers, &decls)
            .is_err(),
        "checker must reject 32,769th nested anonymous+named layer pair"
    );
    assert!(
        staged
            .push_lowered_rule(32_768, ".a", &nested_anon_layers, &decls, None)
            .is_err(),
        "staged must reject 32,769th nested anonymous+named layer pair"
    );
    let built = staged.finish().expect("failed push leaves staged valid");
    assert_eq!(built.rule_count(), 32_768);

    // 2. Conditional `@layer` ordering & zero ABA pointer collision across >65,536 dropped `Arc`s:
    //    unconditional first deduplicates 65,536 conditional rules; conditional first rejects on 65,537th.
    let uncond = vec![("@layer".to_owned(), "shared".to_owned())];
    let cond = vec![
        ("@media".to_owned(), "(width >= 1px)".to_owned()),
        ("@layer".to_owned(), "shared".to_owned()),
    ];
    let mut uncond_first_checker = LoweredSheetChecker::new(CapabilityMatrix::FULL_CASCADE);
    uncond_first_checker
        .check_lowered_rule(".a", &uncond, &[])
        .expect("unconditional layer");
    for _ in 0..65_536 {
        uncond_first_checker
            .check_lowered_rule(".a", &cond, &[])
            .expect("conditional layer after unconditional must deduplicate");
    }
    let mut cond_first_checker = LoweredSheetChecker::new(CapabilityMatrix::FULL_CASCADE);
    for _ in 0..65_536 {
        cond_first_checker
            .check_lowered_rule(".a", &cond, &[])
            .expect("65,536 conditional layers fit");
    }
    assert!(
        cond_first_checker
            .check_lowered_rule(".a", &uncond, &[])
            .is_err(),
        "65,537th layer after 65,536 conditional layers must fail without ABA dedup"
    );

    // 3. Invalid `@property` rules consume zero slots; duplicate valid `@property` reuses slot;
    //    distinct valid `@property` enforces the 65,536 cap.
    let invalid_desc = vec![
        ("syntax".to_owned(), "\"<length>\"".to_owned()),
        ("inherits".to_owned(), "false".to_owned()),
        ("initial-value".to_owned(), "not-a-length".to_owned()),
    ];
    let valid_desc = vec![
        ("syntax".to_owned(), "\"<length>\"".to_owned()),
        ("inherits".to_owned(), "false".to_owned()),
        ("initial-value".to_owned(), "0px".to_owned()),
    ];
    let mut prop_checker = LoweredSheetChecker::new(CapabilityMatrix::FULL_CASCADE);
    let mut prop_staged = LoweredSheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    for i in 0..65_537 {
        let name = format!("--lowered-invalid-prop-{i}");
        prop_checker
            .check_lowered_property(&name, &invalid_desc)
            .expect("checker ignores invalid @property");
        prop_staged
            .push_lowered_property(&name, &invalid_desc)
            .expect("staged ignores invalid @property");
    }
    assert_eq!(prop_staged.finish().unwrap().property_count(), 0);

    let mut dup_checker = LoweredSheetChecker::new(CapabilityMatrix::FULL_CASCADE);
    let mut dup_staged = LoweredSheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    for _ in 0..65_537 {
        dup_checker
            .check_lowered_property("--lowered-dup-valid-prop", &valid_desc)
            .expect("checker deduplicates valid @property");
        dup_staged
            .push_lowered_property("--lowered-dup-valid-prop", &valid_desc)
            .expect("staged deduplicates valid @property");
    }
    assert_eq!(dup_staged.finish().unwrap().property_count(), 1);

    // 4. `desugar_top_level_selector` node budget (`2,048`) on literal `&` inside `:IS()`/`:host()`/`::slotted()`.
    for sel in [
        format!(":IS({})", vec!["&"; 700].join(",")),
        format!(":host({})", "&".repeat(1_200)),
        format!("::slotted({})", "&".repeat(1_200)),
    ] {
        let mut c = LoweredSheetChecker::new(CapabilityMatrix::FULL_CASCADE);
        let mut b = LoweredSheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
        let mut s = SheetBuilder::for_lowered_rules();
        assert!(c.check_lowered_rule(&sel, &[], &decls).is_err());
        assert!(b.push_lowered_rule(0, &sel, &[], &decls, None).is_err());
        assert!(s.push_lowered_rule(0, &sel, &[], &decls, None).is_err());
    }

    // 5. Global pool purity (parallel-safe sentinel probes + positive control):
    //    `LoweredSheetChecker` never interns, and `LoweredSheetBuilder` never leaks on multi-rule `Err`.
    let dry_prop = "--zenui-dry-run-purity-sentinel-prop";
    let dry_reg = "--zenui-dry-run-purity-sentinel-reg";
    let dry_val = "zenui-dry-run-purity-sentinel-val";
    assert!(CustomPropId::lookup_existing(dry_prop).is_none());
    assert!(CustomPropId::lookup_existing(dry_reg).is_none());
    assert!(!value_pool_contains_key_substring(dry_val));
    let mut dry = LoweredSheetChecker::new(CapabilityMatrix::FULL_CASCADE);
    dry.check_lowered_property(dry_reg, &valid_desc)
        .expect("dry property");
    dry.check_lowered_rule(
        ".dry",
        &[],
        &[(dry_prop.to_owned(), dry_val.to_owned(), false)],
    )
    .expect("dry rule");
    assert!(
        CustomPropId::lookup_existing(dry_prop).is_none(),
        "LoweredSheetChecker must never intern custom property names"
    );
    assert!(
        CustomPropId::lookup_existing(dry_reg).is_none(),
        "LoweredSheetChecker must never intern @property names"
    );
    assert!(
        !value_pool_contains_key_substring(dry_val),
        "LoweredSheetChecker must never intern values into VALUE_POOL"
    );

    let err_prop = "--zenui-staged-err-purity-sentinel-prop";
    let err_reg = "--zenui-staged-err-purity-sentinel-reg";
    let err_val = "zenui-staged-err-purity-sentinel-val";
    assert!(CustomPropId::lookup_existing(err_prop).is_none());
    assert!(CustomPropId::lookup_existing(err_reg).is_none());
    assert!(!value_pool_contains_key_substring(err_val));
    let mut failing_staged = LoweredSheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    failing_staged
        .push_lowered_property(err_reg, &valid_desc)
        .expect("staged prop");
    failing_staged
        .push_lowered_rule(
            0,
            ".first",
            &[],
            &[(err_prop.to_owned(), err_val.to_owned(), false)],
            None,
        )
        .expect("first rule stages without global interning");
    let over_sel = format!(":IS({})", vec!["&"; 700].join(","));
    assert!(
        failing_staged
            .push_lowered_rule(1, &over_sel, &[], &decls, None)
            .is_err(),
        "second rule fails desugar node budget"
    );
    drop(failing_staged);
    assert!(
        CustomPropId::lookup_existing(err_prop).is_none(),
        "aborted LoweredSheetBuilder must not leak rule custom prop into PROP_INTERNER"
    );
    assert!(
        CustomPropId::lookup_existing(err_reg).is_none(),
        "aborted LoweredSheetBuilder must not leak @property name into PROP_INTERNER"
    );
    assert!(
        !value_pool_contains_key_substring(err_val),
        "aborted LoweredSheetBuilder must not leak rule value into VALUE_POOL"
    );

    // Positive control: `finish()` commits both custom property and value into the global pools.
    let ok_prop = "--zenui-staged-ok-purity-sentinel-prop";
    let ok_reg = "--zenui-staged-ok-purity-sentinel-reg";
    let ok_val = "zenui-staged-ok-purity-sentinel-val";
    let mut ok_staged = LoweredSheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    ok_staged
        .push_lowered_property(ok_reg, &valid_desc)
        .expect("ok staged prop");
    ok_staged
        .push_lowered_rule(
            0,
            ".ok",
            &[],
            &[(ok_prop.to_owned(), ok_val.to_owned(), false)],
            None,
        )
        .expect("ok staged rule");
    let ok_sheet = ok_staged.finish().expect("finish commits atomically");
    assert_eq!((ok_sheet.rule_count(), ok_sheet.property_count()), (1, 1));
    assert!(CustomPropId::lookup_existing(ok_prop).is_some());
    assert!(CustomPropId::lookup_existing(ok_reg).is_some());
    assert!(value_pool_contains_key_substring(ok_val));
}

#[test]
fn sheet_builder_push_lowered_rule_advances_next_auto_order_for_subsequent_stylesheets() {
    for matrix in [CapabilityMatrix::FULL_CASCADE, CapabilityMatrix::CURRENT] {
        let mut builder = SheetBuilder::for_lowered_rules_with_matrix(matrix);
        builder
            .push_lowered_rule(
                5,
                ".a",
                &[],
                &[("color".to_owned(), "red".to_owned(), false)],
                Some("a"),
            )
            .expect("push lowered rule");
        builder
            .push_stylesheet(".a { color: blue; }")
            .expect("append stylesheet after explicit lowered order");
        let sheet = builder.build();
        let env = if matrix.profile() == super::CapabilityProfile::FullCascade {
            Environment::full_cascade()
        } else {
            Environment::new()
        };
        let trace = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(NodeFacts::new("view").with_class("a")),
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect("resolve mixed sheet");
        assert_eq!(
            trace.computed_value("color"),
            "rgb(0, 0, 255)",
            "subsequent push_stylesheet must sort after prior explicit push_lowered_rule order"
        );
    }
}

#[test]
fn lowered_keyframes_builder_and_checker_share_single_capability_gate() {
    use super::{LoweredKeyframeStop, LoweredSheetBuilder, LoweredSheetChecker};

    let unsupported_cases: [(&str, &str); 3] = [
        ("backdrop-filter", "blur(4px)"),
        ("perspective", "400px"),
        ("scroll-snap-type", "x mandatory"),
    ];
    for (prop, val) in unsupported_cases {
        let decls = [(prop.to_owned(), val.to_owned())];
        let stops = [LoweredKeyframeStop {
            offsets_bp: &[0],
            decls: &decls,
        }];
        let mut builder = LoweredSheetBuilder::new(CapabilityMatrix::CURRENT);
        assert!(
            builder.push_lowered_keyframes("bad-kf", &stops).is_err(),
            "LoweredSheetBuilder(CURRENT) must reject `{prop}: {val}` inside @keyframes"
        );
        let mut checker = LoweredSheetChecker::new(CapabilityMatrix::CURRENT);
        assert!(
            checker.check_lowered_keyframes("bad-kf", &stops).is_err(),
            "LoweredSheetChecker(CURRENT) must reject `{prop}: {val}` inside @keyframes"
        );
    }

    // 越界 offset 与空名称同样必须同时被 Builder 与 Checker 拒绝。
    let bad_decls = [("opacity".to_owned(), "1".to_owned())];
    let bad_offset = [LoweredKeyframeStop {
        offsets_bp: &[1_000_001],
        decls: &bad_decls,
    }];
    assert!(
        LoweredSheetBuilder::new(CapabilityMatrix::CURRENT)
            .push_lowered_keyframes("bad-off", &bad_offset)
            .is_err()
    );
    assert!(
        LoweredSheetChecker::new(CapabilityMatrix::CURRENT)
            .check_lowered_keyframes("bad-off", &bad_offset)
            .is_err()
    );
    let ok_d0 = [("opacity".to_owned(), "0".to_owned())];
    let ok_d1 = [("opacity".to_owned(), "1".to_owned())];
    let ok_stops = [
        LoweredKeyframeStop {
            offsets_bp: &[0],
            decls: &ok_d0,
        },
        LoweredKeyframeStop {
            offsets_bp: &[1_000_000],
            decls: &ok_d1,
        },
    ];
    assert!(
        LoweredSheetBuilder::new(CapabilityMatrix::CURRENT)
            .push_lowered_keyframes("", &ok_stops)
            .is_err()
    );
    assert!(
        LoweredSheetChecker::new(CapabilityMatrix::CURRENT)
            .check_lowered_keyframes("", &ok_stops)
            .is_err()
    );

    // 合法 S06 `@keyframes` 在 Builder 与 Checker 两侧对称通过。
    let mut ok_builder = LoweredSheetBuilder::new(CapabilityMatrix::CURRENT);
    ok_builder
        .push_lowered_keyframes("ok-fade", &ok_stops)
        .expect("builder accepts valid S06 @keyframes");
    let sheet = ok_builder.finish().expect("finish");
    assert_eq!(sheet.keyframes().len(), 1);
    let mut ok_checker = LoweredSheetChecker::new(CapabilityMatrix::CURRENT);
    ok_checker
        .check_lowered_keyframes("ok-fade", &ok_stops)
        .expect("checker accepts valid S06 @keyframes");

    // `@keyframes` 内 `!important`：`CURRENT` 下严格拒绝，`FULL_CASCADE` 下按 W3C 忽略单条声明并保留其余合法声明。
    let imp_decls = [
        ("opacity".to_owned(), "0 !important".to_owned()),
        ("transform".to_owned(), "scale(2)".to_owned()),
    ];
    let imp_stops = [LoweredKeyframeStop {
        offsets_bp: &[0],
        decls: &imp_decls,
    }];
    assert!(
        LoweredSheetBuilder::new(CapabilityMatrix::CURRENT)
            .push_lowered_keyframes("imp-kf", &imp_stops)
            .is_err(),
        "LoweredSheetBuilder(CURRENT) must reject `!important` inside @keyframes"
    );
    assert!(
        LoweredSheetChecker::new(CapabilityMatrix::CURRENT)
            .check_lowered_keyframes("imp-kf", &imp_stops)
            .is_err(),
        "LoweredSheetChecker(CURRENT) must reject `!important` inside @keyframes"
    );

    let mut full_builder = LoweredSheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    full_builder
        .push_lowered_keyframes("imp-kf", &imp_stops)
        .expect("FULL_CASCADE builder ignores !important decl inside @keyframes");
    let full_sheet = full_builder.finish().expect("finish full");
    assert_eq!(full_sheet.keyframes().len(), 1);
    let stop_decls = &full_sheet.keyframes()[0].stops[0].decls;
    assert_eq!(
        stop_decls.len(),
        1,
        "FULL_CASCADE must drop `!important` decl and keep valid sibling decl"
    );
    assert_eq!(
        stop_decls[0].property,
        super::PropertyId::Standard(super::StandardProperty::Transform)
    );
    let mut full_checker = LoweredSheetChecker::new(CapabilityMatrix::FULL_CASCADE);
    full_checker
        .check_lowered_keyframes("imp-kf", &imp_stops)
        .expect("FULL_CASCADE checker accepts and ignores !important decl");
}
