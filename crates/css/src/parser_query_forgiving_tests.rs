//! `@container style()` 注释保真、`@media`/`@container` `<general-enclosed>`、
//! 逗号分隔 `@container` 列表与容错 `:is()`/`:where()` 坏记号恢复单元测试。

use crate::at_rule::{
    ContainerCondition, ContainerFeature, MediaCondition, StyleCondition, StyleFeature,
    parse_container_query, parse_container_query_list, parse_media_query_list,
    parse_media_query_list_full_cascade,
};
use crate::parser::{ParsedRule, RuleCondition, parse_stylesheet};
use crate::selector::{SelectorProfile, parse_selector_list};

#[test]
fn style_query_preserves_internal_comments_whitespace_and_strips_outer_comments() {
    let cases = [
        ("style(--x: a/*c*/b)", "a/*c*/b"),
        ("style(--x: 1 /* c */ 2)", "1 /* c */ 2"),
        ("style(--x: (1)/*c*/(2))", "(1)/*c*/(2)"),
        ("style(--x: /*a*/ 1 /*b*/)", "1"),
        ("style(--x: /*only*/)", ""),
        ("style(--x: a/*c*/b !important)", "a/*c*/b"),
        ("style(--x: 1/*tail*/ !/*c*/important)", "1"),
    ];
    for (input, expected) in cases {
        let cq = parse_container_query(input, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("`{input}` should parse: {e}"));
        let Some(ContainerCondition::Feature(ContainerFeature::Style(StyleCondition::Feature(
            StyleFeature::CustomProp {
                value: Some(raw), ..
            },
        )))) = &cq.condition
        else {
            panic!("expected CustomProp style feature for `{input}`");
        };
        assert_eq!(raw, expected, "verbatim raw mismatch for `{input}`");
    }
}

#[test]
fn full_cascade_media_general_enclosed_and_strict_rejections() {
    for valid_ge in [
        "(unknown-fn(1)) or (min-width: 1px)",
        "unknown-fn(1) or (min-width: 1px)",
        "unknown-fn() or (min-width: 1px)",
        "(unknown-feat >= 1px) or (min-width: 1px)",
        "(resolution >= 1dppx) or (min-width: 1px)",
        "(foo bar) or (min-width: 1px)",
        "(1px + 2px) or (min-width: 1px)",
        "(hover: 123px) or (min-width: 1px)",
        "(min-width: ) or (min-width: 1px)",
        "() or (min-width: 1px)",
        "(and) or (min-width: 1px)",
        "(invalid $$$) or (min-width: 1px)",
        "(a; b) or (min-width: 1px)",
        "(a { b }) or (min-width: 1px)",
        "((min-width: 1px) and (max-width: 2px) or (width: 1px)) or (min-width: 1px)",
        "not ((unknown-fn(1)) and (max-width: 1px))",
        "not unknown-fn(1)",
        "not ()",
        "screen and unknown-fn(1)",
        "not print and unknown-fn(1)",
        "(invalid $$$)",
    ] {
        let mq = parse_media_query_list_full_cascade(valid_ge)
            .unwrap_or_else(|e| panic!("`@media {valid_ge}` hard error: {e}"))
            .unwrap_or_else(|| panic!("`@media {valid_ge}` should not degrade to dead `None`"));
        assert_eq!(mq.queries.len(), 1, "`{valid_ge}`");
        assert!(
            mq.queries[0].condition.is_some(),
            "`{valid_ge}` must produce a MediaCondition"
        );
    }

    // 单独 `(invalid $$$)` 产出 `MediaCondition::GeneralEnclosed`。
    let ge_only = parse_media_query_list_full_cascade("(invalid $$$)")
        .unwrap()
        .unwrap();
    assert_eq!(
        ge_only.queries[0].condition,
        Some(MediaCondition::GeneralEnclosed)
    );

    // 含 `<bad-url>` / `<bad-string>`、无括号 `url(...)`、顶层混用 `and`/`or`、顶层 `;`/`{`/`}` 或未闭合括号均退化为 `None`。
    for invalid_mq in [
        "(bad-url: url(a b)) or (min-width: 1px)",
        "unknown-fn(url(a b)) or (min-width: 1px)",
        "(\"bad\n) or (min-width: 1px)",
        "url(foo) or (min-width: 1px)",
        "(min-width: 1px) and (max-width: 2px) or (min-width: 3px)",
        "screen and (a: 1) or (min-width: 1px)",
        "only (min-width: 1px)",
        "(min-width: 1px) foo",
        "invalid $$$",
        "(min-width: 1px); .leak",
        "(min-width: 1px) { .leak }",
        "(min-width: 1px), (",
    ] {
        assert!(
            parse_media_query_list_full_cascade(invalid_mq)
                .unwrap()
                .is_none(),
            "`@media {invalid_mq}` must degrade to None"
        );
    }

    // 逗号列表含 `<bad-url>` 分支时同行合法分支仍存活；严格 `parse_media_query_list` 仍拒绝 `<general-enclosed>`。
    let mixed = parse_media_query_list_full_cascade("(min-width: 1px), url(a(b))")
        .unwrap()
        .expect("mixed bad-url branch must keep valid query");
    assert_eq!(mixed.queries.len(), 2);
    assert!(parse_media_query_list("(and)", SelectorProfile::FullCascade).is_err());
    assert!(parse_media_query_list("()", SelectorProfile::Restricted).is_err());

    // `<general-enclosed>` 嵌套深度超限仍返回硬错。
    let deep = format!("{}{}", "(".repeat(40), ")".repeat(40));
    assert!(parse_media_query_list_full_cascade(&deep).is_err());
}

#[test]
fn forgiving_is_where_recovers_bad_url_and_bad_string_while_unforgiving_rejects() {
    let css = r#"
        :is([a=url(a b)], #l1) { z-index: 1; }
        :where([a=url(a b)], #l2) { z-index: 2; }
        :is([a="bad
], #l3) { z-index: 3; }
        :is(:is([a=url(a b)], #l4)) { z-index: 4; }
        :is((url(a b)), #l5) { z-index: 5; }
        .parent { &:is([a=url(a b)], #l6) { z-index: 6; } }
        :not([a=url(a b)], #bad1) { z-index: 99; }
        :has([a=url(a b)], #bad2) { z-index: 99; }
        :nth-child(1 of [a=url(a b)], #bad3) { z-index: 99; }
        [a=url(a b)], #bad4 { z-index: 99; }
        :is([a=url(a b), #bad5) { z-index: 99; }
    "#;
    let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).expect("stylesheet recovers");
    assert_eq!(sheet.rules.len(), 6);

    // 独立 `parse_selector_list` 在 `FullCascade` 下同样容错，在 `Restricted` 下严格拒绝。
    let parsed = parse_selector_list(":is([a=url(a b)], #ok)", SelectorProfile::FullCascade)
        .expect("standalone FullCascade selector list recovers :is bad-url");
    assert_eq!(parsed.selectors.len(), 1);
    assert!(parse_selector_list(":is([a=url(a b)], #ok)", SelectorProfile::Restricted).is_err());
    assert!(parse_selector_list(":is([a=\"unterminated", SelectorProfile::FullCascade).is_err());
}

#[test]
fn container_query_lists_and_general_enclosed_match_conditional_5_semantics() {
    let list = parse_container_query_list(
        "a (min-width: 500px), b (min-width: 200px), (unknown-fn(1)), (width: 123foo)",
        SelectorProfile::FullCascade,
    )
    .expect("comma-separated container query list");
    assert_eq!(list.queries.len(), 4);
    assert_eq!(list.queries[0].name.as_deref(), Some("a"));
    assert_eq!(list.queries[1].name.as_deref(), Some("b"));
    assert!(matches!(
        list.queries[2].features.as_slice(),
        [ContainerFeature::Other(_)]
    ));
    assert!(matches!(
        list.queries[3].features.as_slice(),
        [ContainerFeature::Other(_)]
    ));

    // CSS Conditional 5 容器查询列表是非容错的：空分支、保留名、非法名或未闭合括号丢弃整条规则。
    for bad in [
        "(min-width: 10px),",
        ",(min-width: 10px)",
        "(min-width: 10px), bad-name! (min-width: 10px)",
        "(min-width: 10px), none (min-width: 10px)",
        "(min-width: 10px), (url(a b))",
        "(min-width: 10px), )",
    ] {
        assert!(
            parse_container_query_list(bad, SelectorProfile::FullCascade).is_err(),
            "`@container {bad}` must fail"
        );
    }

    // Restricted 档位拒绝逗号分隔容器列表与 `<general-enclosed>`。
    assert!(
        parse_container_query_list(
            "(min-width: 10px), (min-height: 10px)",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(parse_container_query("(unknown-fn(1))", SelectorProfile::Restricted).is_err());

    // 样式表集成：RuleCondition::Container 存储完整列表。
    let sheet = parse_stylesheet(
        "@container a (min-width: 500px), b (min-width: 200px) { .x { color: green; } }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert_eq!(sheet.rules.len(), 1);
    let ParsedRule::Style { conditions, .. } = &sheet.rules[0] else {
        panic!("expected style rule");
    };
    assert!(matches!(
        conditions[0].as_ref(),
        RuleCondition::Container(cq_list) if cq_list.queries.len() == 2
    ));
}

#[test]
fn container_style_query_general_enclosed_fallback_and_validation() {
    use crate::at_rule::parse_supports_condition;

    // 1. 畸形 `style(...)` 或内嵌 `(...)` 在合法边界下按 `<general-enclosed>` 降级，不丢弃同行合法逗号分支。
    for ok_query in [
        "style(), (width > 100px)",
        "style(not foo), (width > 100px)",
        "(width > 100px), style(not foo)",
        "style(not), (width > 100px)",
        "style((--x: 1) or ()), (width > 100px)",
        "style((--x: 1) or (not foo)), (width > 100px)",
        "style((--x: 1) or foo()), (width > 100px)",
        "style((--x: 1) and), (width > 100px)",
        "style((--x: 1) or), (width > 100px)",
        "style(((--x: 1) and (--y: 2) or (--z: 3))), (width > 100px)",
    ] {
        let parsed = parse_container_query_list(ok_query, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("expected `@container {ok_query}` to parse: {e}"));
        assert_eq!(parsed.queries.len(), 2, "`{ok_query}`");
    }

    // 2. 坏记号、错配定界符、顶层尾随记号与超深嵌套在 `@container style(...)` 与 `@supports` 中严格拒绝。
    for bad_query in [
        "style(foo(url(a b))), (width > 100px)",
        "style(--x: url(a b)), (width > 100px)",
        "style(--x: [1)), (width > 100px)",
        "style(foo(1]2)), (width > 100px)",
        "style((--x: 1) and (--y: 2) or (--z: 3)), (width > 100px)",
        "style(not (--x: 2) extra), (width > 100px)",
        "style((--x: 1) foo), (width > 100px)",
        "style((--x: 1) (--y: 2)), (width > 100px)",
    ] {
        assert!(
            parse_container_query_list(bad_query, SelectorProfile::FullCascade).is_err(),
            "expected `@container {bad_query}` to be rejected"
        );
    }

    let deep_parens = format!("foo({}{})", "(".repeat(40), ")".repeat(40));
    assert!(
        parse_container_query_list(
            &format!("style({deep_parens}), (width > 100px)"),
            SelectorProfile::FullCascade
        )
        .is_err()
    );
    assert!(parse_supports_condition(&deep_parens, SelectorProfile::FullCascade).is_err());
}

#[test]
fn forgiving_is_where_simple_block_recovery_and_nested_unforgiving() {
    use crate::lexer::has_top_level_semicolon_or_unclosed;
    use crate::selector::{PseudoClass, SimpleSelector, parse_selector_list_unforgiving};

    // 1. 容错 `:is()`/`:where()` 恢复悬空 `]`/`}`、嵌套错配定界符以及内嵌到 `:not()`/`:has()`/`:nth-child(of)` 的场景。
    for (sel, expected_id_or_class) in [
        (":is(], #s1)", Some("#s1")),
        (":where(], #w1)", Some("#w1")),
        (":is(}, #s3)", Some("#s3")),
        (":is((a], #i1), #i2)", Some("#i2")),
        (":is((}, #i3), #i4)", Some("#i4")),
        (":is(:unknown(foo], .a1, bar), .b1)", Some(".b1")),
        (":is([a)], .b1)", Some(".b1")),
        (":is({a)}, .b1)", Some(".b1")),
        (":is((), .b1)", Some(".b1")),
    ] {
        let parsed = parse_selector_list(sel, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("forgiving `{sel}` must parse: {e}"));
        assert_eq!(parsed.selectors.len(), 1);
        let SimpleSelector::PseudoClass(PseudoClass::Is(inner) | PseudoClass::Where(inner)) =
            &parsed.selectors[0].head.simples[0]
        else {
            panic!("expected :is/:where for `{sel}`");
        };
        assert_eq!(
            inner.len(),
            1,
            "`{sel}` must keep exactly 1 live branch (must not leak inner comma branch)"
        );
        if let Some(exp) = expected_id_or_class {
            if let Some(id) = exp.strip_prefix('#') {
                assert_eq!(
                    inner[0].head.simples,
                    vec![SimpleSelector::Id(id.to_owned())]
                );
            } else if let Some(cls) = exp.strip_prefix('.') {
                assert_eq!(
                    inner[0].head.simples,
                    vec![SimpleSelector::Class(cls.to_owned())]
                );
            }
        }
    }

    // 2. 嵌套在非容错伪类内的容错 `:is()` 同样恢复，直接出现在非容错伪类中的悬空 `]`/`}` 严格拒绝。
    for nested_ok in [
        ":not(:is(], .a))",
        ":has(:is(], .a))",
        ":nth-child(1 of :is(], .b1))",
    ] {
        assert!(
            parse_selector_list(nested_ok, SelectorProfile::FullCascade).is_ok(),
            "`{nested_ok}` must parse in FullCascade"
        );
    }
    for direct_bad in [
        ":not(], #s6)",
        ":has(], .b1)",
        ":nth-child(1 of ], .b1)",
        "::cue(], .a)",
    ] {
        assert!(
            parse_selector_list(direct_bad, SelectorProfile::FullCascade).is_err(),
            "unforgiving `{direct_bad}` must fail"
        );
    }
    assert!(
        parse_selector_list_unforgiving(":is(.a, foo])", SelectorProfile::FullCascade).is_err()
    );

    // 3. 类型化定界符栈下 `:is(}, #s1)` 中的 `}` 不属于顶层花括号。
    assert!(!has_top_level_semicolon_or_unclosed(":is(}, #s1)"));
    assert!(has_top_level_semicolon_or_unclosed(".a } .b"));
}

#[test]
fn property_syntax_string_and_attr_type_tokens_escape_and_comment_parity() {
    use crate::lexer::tokenize;
    use crate::property_syntax::{
        CssSyntaxDef, SyntaxComponent, SyntaxDataType, SyntaxMultiplier, parse_syntax_string,
        parse_syntax_tokens,
    };

    // 1. `@property` 语法串与 `attr(type(...))` 记号流均正确解码 CSS 转义字面标识符与紧邻乘数。
    for (raw, expected_ident, expected_mult) in [
        (r"foo\|bar", "foo|bar", SyntaxMultiplier::Single),
        (r"foo\+", "foo+", SyntaxMultiplier::Single),
        (r"foo\#", "foo#", SyntaxMultiplier::Single),
        (r"foo\|bar+", "foo|bar", SyntaxMultiplier::Plus),
        (r"foo\++", "foo+", SyntaxMultiplier::Plus),
        (r"foo\##", "foo#", SyntaxMultiplier::Hash),
        (r"\<length\>", "<length>", SyntaxMultiplier::Single),
        (r"\*", "*", SyntaxMultiplier::Single),
        (r"foo\61 ", "fooa", SyntaxMultiplier::Single),
        (r"foo\ bar", "foo bar", SyntaxMultiplier::Single),
    ] {
        let want = CssSyntaxDef::Components(vec![SyntaxComponent {
            data_type: SyntaxDataType::LiteralIdent(expected_ident.to_owned()),
            multiplier: expected_mult,
        }]);
        assert_eq!(
            parse_syntax_string(raw, true),
            Some(want.clone()),
            "string `{raw}`"
        );
        let toks = tokenize(raw).expect("tokenize syntax");
        assert_eq!(
            parse_syntax_tokens(&toks, false),
            Some(want),
            "tokens `{raw}`"
        );
    }

    // 2. 注释差异：`@property` 语法串按规范拒绝 `/*c*/`，而 `attr(type(/*c*/ ...))` 词法化后接受注释。
    for commented in [
        "/*c*/ <length> /*c*/",
        "<length>/*c*/+",
        "/*c*/ *",
        "<length> | /*c*/ <color>",
    ] {
        assert_eq!(
            parse_syntax_string(commented, true),
            None,
            "@property syntax string must reject comments `{commented}`"
        );
        let toks = tokenize(commented).expect("tokenize commented attr type");
        assert!(
            parse_syntax_tokens(&toks, false).is_some(),
            "attr(type(...)) tokens must accept comments `{commented}`"
        );
    }

    // 3. 两者均拒绝乘数前空白、大小写错误数据类型、`transform-list+` 与 `* | <length>`。
    for bad in [
        "<length> +",
        "<LENGTH>",
        "< length >",
        "<transform-list>+",
        "* | <length>",
        "initial",
    ] {
        assert_eq!(parse_syntax_string(bad, true), None, "string `{bad}`");
        let toks = tokenize(bad).expect("tokenize bad syntax");
        assert_eq!(parse_syntax_tokens(&toks, false), None, "tokens `{bad}`");
    }
}
