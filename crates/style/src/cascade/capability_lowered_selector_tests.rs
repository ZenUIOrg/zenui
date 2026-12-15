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
    use super::value::{Decl, value_pool_len};
    use super::{InlineDecl, ThemeVars};

    let huge = "x".repeat(66_000);
    let long_prop = format!("--{}", "a".repeat(1_100));

    let pool_before = value_pool_len();
    assert!(
        InlineDecl::parse_css(
            "--tx-leak-inline-cur: uniq-tx-val-1; backdrop-filter: blur(8px);",
            CapabilityMatrix::CURRENT,
        )
        .is_err()
    );
    assert!(CustomPropId::lookup_existing("--tx-leak-inline-cur").is_none());
    assert_eq!(value_pool_len(), pool_before);

    assert!(
        InlineDecl::parse_css(
            &format!("--tx-leak-inline-full: uniq-tx-val-2; --bad: {huge};"),
            CapabilityMatrix::FULL_CASCADE,
        )
        .is_err()
    );
    assert!(CustomPropId::lookup_existing("--tx-leak-inline-full").is_none());
    assert_eq!(value_pool_len(), pool_before);

    assert!(Decl::parse_inline("--tx-leak-decl-parse: uniq-tx-val-3; unknown-prop: 1px;").is_err());
    assert!(CustomPropId::lookup_existing("--tx-leak-decl-parse").is_none());
    assert_eq!(value_pool_len(), pool_before);

    let failing_sheet = format!(
        ".a {{ --tx-leak-sheet-rule: uniq-tx-val-4; }} \
         @property --tx-leak-sheet-prop {{ syntax: \"*\"; inherits: false; }} \
         .b {{ --bad: {huge}; }}"
    );
    assert!(CompiledSheet::parse_css(&failing_sheet, CapabilityMatrix::FULL_CASCADE).is_err());
    assert!(CustomPropId::lookup_existing("--tx-leak-sheet-rule").is_none());
    assert!(CustomPropId::lookup_existing("--tx-leak-sheet-prop").is_none());
    assert_eq!(value_pool_len(), pool_before);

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
    assert_eq!(value_pool_len(), pool_before);
    assert_eq!(builder.build().rule_count(), 0);

    assert!(
        ThemeVars::parse_theme_css(&format!(
            ":root {{ --tx-leak-theme: 1px; {long_prop}: 2px; }}"
        ))
        .is_err()
    );
    assert!(CustomPropId::lookup_existing("--tx-leak-theme").is_none());
    assert_eq!(value_pool_len(), pool_before);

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
    assert_eq!(value_pool_len(), pool_before);
}

#[test]
fn composite_custom_value_key_cap_enforced_across_all_entry_points() {
    use super::InlineDecl;
    use super::value::{Decl, value_pool_len};

    // Individual pieces (`canonical_raw ≈ 27KB`, `author_raw ≈ 27KB`, `css_key ≈ 243KB`) each fit
    // their local caps, while the assembled composite key (`≈ 297KB`) exceeds `MAX_ENCODED_KEY_BYTES` (`262_144`).
    let overflow = "1 ".repeat(13_500);
    let inline = format!("--comp-over: {overflow}");
    let sheet_css = format!("view {{ --comp-over: {overflow}; }}");
    let sup = format!("(--comp-over: {overflow})");
    let pool_before = value_pool_len();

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
    assert_eq!(value_pool_len(), pool_before);

    // Within composite cap (`≈ 242KB <= 262_144`) passes all entry points.
    let within = "1 ".repeat(11_000);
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
