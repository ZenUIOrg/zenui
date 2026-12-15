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
