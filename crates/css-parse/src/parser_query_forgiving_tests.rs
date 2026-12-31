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

#[test]
fn empty_and_comment_only_custom_declarations_normalize_to_empty() {
    use crate::parser::{
        parse_inline_style, parse_single_lowered_declaration,
        parse_single_lowered_declaration_strict,
    };
    use crate::value::CssValue;

    for snippet in [
        "--e: ;",
        "--s:   ;",
        "--c1:/*only*/;",
        "--c2: /*only*/;",
        "--empty:;",
        "--imp: !important;",
    ] {
        let inline = parse_inline_style(snippet).expect("inline parse");
        assert_eq!(inline.len(), 1, "inline `{snippet}`");
        assert_eq!(inline[0].raw_value, "", "inline raw `{snippet}`");
        assert_eq!(inline[0].value, CssValue::Empty, "inline val `{snippet}`");

        let sheet = parse_stylesheet(&format!(".t {{ {snippet} }}"), SelectorProfile::FullCascade)
            .expect("sheet parse");
        let ParsedRule::Style { declarations, .. } = &sheet.rules[0] else {
            panic!("expected style rule");
        };
        assert_eq!(declarations[0].raw_value, "", "sheet raw `{snippet}`");
        assert_eq!(
            declarations[0].value,
            CssValue::Empty,
            "sheet val `{snippet}`"
        );
    }

    for raw in ["", " ", "   ", "/*only*/", " /*only*/ ", " !important"] {
        let lowered = parse_single_lowered_declaration("--e", raw, false)
            .expect("lowered ok")
            .expect("lowered some");
        assert_eq!(lowered.raw_value, "", "lowered `{raw}`");
        assert_eq!(lowered.value, CssValue::Empty, "lowered val `{raw}`");

        let strict = parse_single_lowered_declaration_strict("--e", raw, false).expect("strict ok");
        assert_eq!(strict.raw_value, "", "strict `{raw}`");
        assert_eq!(strict.value, CssValue::Empty, "strict val `{raw}`");
    }
}

#[test]
fn syntax_string_eof_escapes_dash_rules_and_lexer_eof_escapes() {
    use crate::lexer::{CssToken, tokenize, tokenize_tolerant};
    use crate::property_syntax::{
        CssSyntaxDef, SyntaxComponent, SyntaxDataType, SyntaxMultiplier, parse_syntax_string,
        parse_syntax_tokens,
    };

    // `@property` 语法字符串支持 EOF 反斜杠转义（消费为 U+FFFD），并接受转义后的前导 `-`/`--` 与数字。
    assert_eq!(
        parse_syntax_string(r"a | foo\", true),
        Some(CssSyntaxDef::Components(vec![
            SyntaxComponent {
                data_type: SyntaxDataType::LiteralIdent("a".to_owned()),
                multiplier: SyntaxMultiplier::Single,
            },
            SyntaxComponent {
                data_type: SyntaxDataType::LiteralIdent("foo\u{FFFD}".to_owned()),
                multiplier: SyntaxMultiplier::Single,
            },
        ]))
    );
    assert_eq!(
        parse_syntax_string(r"a | \", true),
        Some(CssSyntaxDef::Components(vec![
            SyntaxComponent {
                data_type: SyntaxDataType::LiteralIdent("a".to_owned()),
                multiplier: SyntaxMultiplier::Single,
            },
            SyntaxComponent {
                data_type: SyntaxDataType::LiteralIdent("\u{FFFD}".to_owned()),
                multiplier: SyntaxMultiplier::Single,
            },
        ]))
    );
    for (raw, want) in [
        (r"foo\0", "foo\u{FFFD}"),
        (r"foo\110000", "foo\u{FFFD}"),
        (r"foo\d800", "foo\u{FFFD}"),
        (r"\-x", "-x"),
        (r"\--x", "--x"),
        (r"\31 a", "1a"),
    ] {
        assert_eq!(
            parse_syntax_string(raw, true),
            Some(CssSyntaxDef::Components(vec![SyntaxComponent {
                data_type: SyntaxDataType::LiteralIdent(want.to_owned()),
                multiplier: SyntaxMultiplier::Single,
            }])),
            "syntax string `{raw}`"
        );
    }

    // CSS Properties & Values Level 1 语法字符串拒绝未转义前导 `-`、换行转义、畸形 `<length\>` 与保留关键字。
    for bad in [
        "-x",
        "--x",
        "--",
        r"a | -\",
        r"a | --\",
        "a | foo\\\n",
        r"<length\>",
        "initial",
        "inherit",
        "unset",
        "revert",
        "revert-layer",
        "default",
        "DEFAULT",
        r"\64 efault",
    ] {
        assert_eq!(
            parse_syntax_string(bad, true),
            None,
            "@property syntax string must reject `{bad}`"
        );
    }

    // `attr(type(...))` 记号流接受未转义 `-x`/`--x`/`--` 与 `\31 a`，但仍拒绝保留关键字。
    for (raw, want) in [("-x", "-x"), ("--x", "--x"), ("--", "--"), (r"\31 a", "1a")] {
        let toks = tokenize(raw).expect("tokenize attr type");
        assert_eq!(
            parse_syntax_tokens(&toks, false),
            Some(CssSyntaxDef::Components(vec![SyntaxComponent {
                data_type: SyntaxDataType::LiteralIdent(want.to_owned()),
                multiplier: SyntaxMultiplier::Single,
            }])),
            "attr(type(...)) `{raw}`"
        );
    }
    for bad in [
        "initial",
        "inherit",
        "unset",
        "revert",
        "revert-layer",
        "default",
        r"\64 efault",
    ] {
        let toks = tokenize(bad).expect("tokenize forbidden attr ident");
        assert_eq!(
            parse_syntax_tokens(&toks, false),
            None,
            "attr(type(...)) must reject `{bad}`"
        );
    }

    // 词法器同源修复：EOF 反斜杠按 CSS Syntax Level 3 消费为 `U+FFFD`。
    for (src, want) in [
        (r"foo\", "foo\u{FFFD}"),
        (r"\", "\u{FFFD}"),
        (r"-\", "-\u{FFFD}"),
        (r"--\", "--\u{FFFD}"),
    ] {
        let toks = tokenize(src).expect("tokenize eof escape");
        assert_eq!(toks.len(), 1, "src `{src}`");
        assert_eq!(toks[0].token, CssToken::Ident(want.to_owned()), "`{src}`");
    }
    let url_toks = tokenize_tolerant(r"url(foo\");
    assert_eq!(url_toks.len(), 1);
    assert_eq!(url_toks[0].token, CssToken::Url("foo\u{FFFD}".to_owned()));
}

#[test]
fn token_comment_separator_matches_css_syntax_3_table() {
    use crate::lexer::{CssToken, needs_token_comment_separator};

    let id = CssToken::Ident("foo".to_owned());
    let dd = CssToken::Ident("--".to_owned());
    let atkw = CssToken::AtKeyword("foo".to_owned());
    let hash = CssToken::Hash {
        value: "abc".to_owned(),
        is_id: true,
    };
    let func = CssToken::Function("fn".to_owned());
    let num = CssToken::Number {
        raw: "1".to_owned(),
        value: 1.0,
        is_int: true,
    };
    let pct = CssToken::Percentage {
        raw: "50%".to_owned(),
        value: 50.0,
    };
    let dim = CssToken::Dimension {
        raw: "1px".to_owned(),
        value: 1.0,
        unit: "px".to_owned(),
    };
    let url = CssToken::Url("x".to_owned());
    let bad_url = CssToken::BadUrl;
    let cdc = CssToken::Cdc;
    let lparen = CssToken::LeftParen;
    let minus = CssToken::Delim('-');
    let plus = CssToken::Delim('+');
    let dot = CssToken::Delim('.');
    let pct_delim = CssToken::Delim('%');
    let hash_delim = CssToken::Delim('#');
    let at_delim = CssToken::Delim('@');
    let slash = CssToken::Delim('/');
    let star = CssToken::Delim('*');
    let lt = CssToken::Delim('<');
    let gt = CssToken::Delim('>');
    let bang = CssToken::Delim('!');
    let pipe = CssToken::Delim('|');
    let eq = CssToken::Delim('=');

    // 必须插入 `/**/` 的代表性正例（覆盖规范 10 行）。
    for (l, r) in [
        (&id, &id),
        (&id, &lparen),
        (&id, &bad_url),
        (&id, &minus),
        (&atkw, &id),
        (&atkw, &num),
        (&hash, &dim),
        (&dim, &minus),
        (&dim, &dim),
        (&hash_delim, &func),
        (&minus, &num),
        (&num, &id),
        (&num, &pct_delim),
        (&num, &cdc),
        (&num, &bad_url),
        (&at_delim, &url),
        (&at_delim, &minus),
        (&dot, &num),
        (&plus, &dim),
        (&slash, &star),
    ] {
        assert!(
            needs_token_comment_separator(l, r),
            "expected separator between {l:?} and {r:?}"
        );
    }

    // 严禁过度插入 `/**/` 的代表性反例（与 Chrome 158 逐对核验）。
    for (l, r) in [
        (&atkw, &lparen),
        (&hash, &lparen),
        (&dim, &lparen),
        (&num, &lparen),
        (&id, &plus),
        (&id, &dot),
        (&id, &pct_delim),
        (&dd, &gt),
        (&dim, &plus),
        (&dim, &dot),
        (&dim, &pct_delim),
        (&num, &minus),
        (&num, &plus),
        (&num, &dot),
        (&at_delim, &num),
        (&at_delim, &pct),
        (&at_delim, &dim),
        (&minus, &dot),
        (&plus, &dot),
        (&dot, &dot),
        (&lt, &bang),
        (&bang, &id),
        (&pipe, &pipe),
        (&pipe, &eq),
        (&CssToken::Whitespace, &id),
        (&id, &CssToken::Whitespace),
    ] {
        assert!(
            !needs_token_comment_separator(l, r),
            "unexpected separator between {l:?} and {r:?}"
        );
    }
}

#[test]
fn eof_trailing_backslash_normalization_preserves_parity_and_comments() {
    use crate::parser::{
        parse_inline_style_full_cascade, parse_property_descriptors_full_cascade,
        parse_single_lowered_declaration,
    };

    // 1. 奇数连续反斜杠归一最后一枚为 U+FFFD；偶数保持转义反斜杠不动；字符串/URL/注释/转义空格按规范保留。
    for (css, want_raw) in [
        (r"#e { --x: foo\", "foo\u{FFFD}"),
        (r"#e { --x: foo\\", r"foo\\"),
        (r"#e { --x: foo\\\", "foo\\\\\u{FFFD}"),
        (r"#e { --x: \", "\u{FFFD}"),
        (r"#e { --x: \\", r"\\"),
        (r"#e { --x: -\", "-\u{FFFD}"),
        (r"#e { --x: --\", "--\u{FFFD}"),
        (r"#e { --x: #foo\", "#foo\u{FFFD}"),
        (r"#e { --x: #\", "#\u{FFFD}"),
        (r"#e { --x: @foo\", "@foo\u{FFFD}"),
        (r"#e { --x: @\", "@\u{FFFD}"),
        (r"#e { --x: 10px\", "10px\u{FFFD}"),
        (r"#e { --x: 10\", "10\u{FFFD}"),
        (r"#e { --x: 10px\\", r"10px\\"),
        (r#"#e { --x: "foo\"#, r#""foo""#),
        (r#"#e { --x: "foo\\"#, r#""foo\\""#),
        (r"#e { --x: url(foo\", "url(\"foo\u{FFFD}\")"),
        (r"#e { --x: foo /*c*/ bar\", "foo /*c*/ bar\u{FFFD}"),
        (r"#e { --x: foo /* \", "foo"),
        (r"#e { --x: foo +\", "foo +\u{FFFD}"),
        (
            r"#e { --x: var(--missing, foo\",
            "var(--missing, foo\u{FFFD})",
        ),
        (r"#e { --x: var(--missing, foo\\", r"var(--missing, foo\\)"),
        (
            r"#e { --x: var(--missing, foo\\\",
            "var(--missing, foo\\\\\u{FFFD})",
        ),
        (r"#e { --x: (foo\", "(foo\u{FFFD})"),
        (r"#e { --x: [foo\", "[foo\u{FFFD}]"),
        (r"#e { --x: {foo\", "{foo\u{FFFD}}"),
        (
            "#e { --x: var(--missing, foo\\\n",
            "var(--missing, foo\\\n)",
        ),
        (r"#e { --x: foo\ ; }", r"foo\ "),
    ] {
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).expect("full cascade");
        let ParsedRule::Style { declarations, .. } = &sheet.rules[0] else {
            panic!("expected style rule for `{css}`");
        };
        assert_eq!(declarations[0].raw_value, want_raw, "sheet `{css}`");
    }

    // 2. inline、结构化下沉声明与 `@property` 描述符同步归一尾部悬空反斜杠。
    let inline = parse_inline_style_full_cascade(r"--x: var(--missing, foo\").unwrap();
    assert_eq!(inline[0].raw_value, "var(--missing, foo\u{FFFD})");

    let lowered_odd = parse_single_lowered_declaration("--x", r"foo\", false)
        .unwrap()
        .unwrap();
    assert_eq!(lowered_odd.raw_value, "foo\u{FFFD}");
    let lowered_even = parse_single_lowered_declaration("--x", r"foo\\", false)
        .unwrap()
        .unwrap();
    assert_eq!(lowered_even.raw_value, r"foo\\");

    let prop_sheet = parse_stylesheet(
        r#"@property --px { syntax: "*"; inherits: false; initial-value: foo\"#,
        SelectorProfile::FullCascade,
    )
    .unwrap();
    let ParsedRule::Property {
        rule: prop_rule, ..
    } = &prop_sheet.rules[0]
    else {
        panic!("expected property rule");
    };
    assert_eq!(prop_rule.initial_value.as_deref(), Some("foo\u{FFFD}"));

    let desc_rule = parse_property_descriptors_full_cascade(
        "--px2",
        &[
            ("syntax".to_owned(), r#""*""#.to_owned()),
            ("inherits".to_owned(), "false".to_owned()),
            ("initial-value".to_owned(), r"foo\".to_owned()),
        ],
    )
    .unwrap()
    .unwrap();
    assert_eq!(desc_rule.initial_value.as_deref(), Some("foo\u{FFFD}"));
}

#[test]
fn trim_css_ascii_ws_and_trim_end_preserve_escapes_and_unclosed_tokens() {
    use crate::lexer::{trim_css_ascii_ws, trim_end_css_ascii_ws};

    for (input, want_end, want_both) in [
        ("  foo  ", "  foo", "foo"),
        (r"  foo\   ", r"  foo\ ", r"foo\ "),
        (r"\ ", r"\ ", r"\ "),
        (r"  \   ", r"  \ ", r"\ "),
        (r"foo\20 ", r"foo\20 ", r"foo\20 "),
        (r"foo\20  ", r"foo\20 ", r"foo\20 "),
        (r"foo\a ", r"foo\a ", r"foo\a "),
        (r"foo\a  ", r"foo\a ", r"foo\a "),
        (r"foo\9 ", r"foo\9 ", r"foo\9 "),
        (r"foo\\ ", r"foo\\", r"foo\\"),
        (r"foo\\\ ", r"foo\\\ ", r"foo\\\ "),
        ("foo\\\n", "foo\\\n", "foo\\\n"),
        ("foo\\\n/*c*/  ", "foo\\\n/*c*/", "foo\\\n/*c*/"),
        ("\"unclosed  ", "\"unclosed  ", "\"unclosed  "),
        ("url(foo  ", "url(foo  ", "url(foo  "),
        ("/* unclosed  ", "/* unclosed  ", "/* unclosed  "),
        ("   ", "", ""),
    ] {
        assert_eq!(trim_end_css_ascii_ws(input), want_end, "end `{input:?}`");
        assert_eq!(trim_css_ascii_ws(input), want_both, "both `{input:?}`");
    }
}

#[test]
fn recover_declaration_value_eof_recovers_open_constructs_and_preserves_invalid_guards() {
    use crate::parser::recover_declaration_value_eof;

    for (raw, want) in [
        (r"url(foo\", "url(\"foo\u{FFFD}\")"),
        ("url(foo", "url(\"foo\")"),
        ("\"abc", "\"abc\""),
        ("\"abc\\", "\"abc\""),
        ("\"abc\\\\", "\"abc\\\\\""),
        ("calc(1px + 2px", "calc(1px + 2px)"),
        ("(1 + 2", "(1 + 2)"),
        ("[a", "[a]"),
        ("{a", "{a}"),
        ("url(\"foo\\", "url(\"foo\")"),
        ("/* unclosed", ""),
        ("10px /* unclosed", "10px"),
        ("(foo\\\n/*c*/ ", "(foo\\\n)"),
        ("var(--missing, foo\\\n/*c*/ ", "var(--missing, foo\\\n)"),
        (r"foo\", "foo\u{FFFD}"),
        (r"foo\\", r"foo\\"),
        // 畸形/顶层禁用记号必须保持原样，由下游校验拒绝。
        ("10px;", "10px;"),
        ("bad)", "bad)"),
        ("\"abc\n", "\"abc\n"),
        ("url(a b)", "url(a b)"),
        ("10px !important", "10px !important"),
        ("10px !important (1", "10px !important (1"),
    ] {
        assert_eq!(recover_declaration_value_eof(raw), want, "raw `{raw:?}`");
    }

    let deep = "(".repeat(70);
    assert_eq!(recover_declaration_value_eof(&deep), deep);
}

#[test]
fn escaped_trailing_space_in_preludes_and_restricted_selectors_survives_parsing() {
    // Restricted 与 FullCascade 下选择器、@container、嵌套 @container 均保留转义尾空格。
    let restricted =
        parse_stylesheet(r"#esc_id\  { color: red; }", SelectorProfile::Restricted).unwrap();
    let ParsedRule::Style { selector, .. } = &restricted.rules[0] else {
        panic!("expected style rule");
    };
    assert_eq!(
        selector.selectors[0].head.simples[0],
        crate::selector::SimpleSelector::Id("esc_id ".to_owned())
    );

    let cq_sheet = parse_stylesheet(
        r"@container a\  { .c { color: red; } } .c { @container b\  { color: blue; } }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    let mut names = Vec::new();
    for rule in &cq_sheet.rules {
        if let ParsedRule::Style { conditions, .. } = rule {
            for cond in conditions.iter() {
                if let RuleCondition::Container(list) = cond.as_ref() {
                    names.push(list.queries[0].name.clone());
                }
            }
        }
    }
    assert_eq!(names, vec![Some("a ".to_owned()), Some("b ".to_owned())]);
}

#[test]
fn container_unknown_boolean_emits_general_enclosed_and_eof_backslash_comment_survives() {
    for unknown in ["(unknown-bool)", "(min-width)", "(max-width)", "(color)"] {
        let cq = parse_container_query(unknown, SelectorProfile::FullCascade).unwrap();
        assert!(
            matches!(
                cq.condition,
                Some(ContainerCondition::Feature(ContainerFeature::Other(_)))
            ),
            "`{unknown}` must parse as general-enclosed Other, got {:?}",
            cq.condition
        );
    }
    for known in [
        "(width)",
        "(inline-size)",
        "(height)",
        "(block-size)",
        "(aspect-ratio)",
        "(orientation)",
    ] {
        let cq = parse_container_query(known, SelectorProfile::FullCascade).unwrap();
        assert!(
            matches!(
                cq.condition,
                Some(ContainerCondition::Feature(ContainerFeature::Boolean(_)))
            ),
            "`{known}` must remain Boolean, got {:?}",
            cq.condition
        );
    }

    for (css, want_raw) in [
        (
            ".e1 { --x: var(--missing, foo\\\n/*c*/ ",
            "var(--missing, foo\\\n)",
        ),
        (".e2 { --a: (foo\\\n/*c*/ ", "(foo\\\n)"),
        (".e3 { --a: [foo\\\n/*c*/ ", "[foo\\\n]"),
        (".e4 { --a: {foo\\\n/*c*/ ", "{foo\\\n}"),
        (".e5 { --a: (foo\\\r\n/*c*/ ", "(foo\\\r\n)"),
        (".e6 { --a: (foo\\\n/*c1*//*c2*/ ", "(foo\\\n)"),
    ] {
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
        let ParsedRule::Style { declarations, .. } = &sheet.rules[0] else {
            panic!("expected style rule for `{css:?}`");
        };
        assert_eq!(declarations[0].raw_value, want_raw, "case `{css:?}`");
    }
}

#[test]
fn backslash_newline_boundaries_survive_eof_recovery_supports_style_and_lowered_parsers() {
    use crate::at_rule::{SupportsCondition, parse_supports_condition};
    use crate::parser::{
        parse_property_descriptors_full_cascade, parse_single_lowered_declaration,
        recover_declaration_value_eof,
    };

    // 1. `recover_declaration_value_eof` 在未闭合注释场景下保留 `\<newline>` 边界并剥离后续多余空格。
    for (raw, want) in [
        ("foo\\\n/* unclosed", "foo\\\n"),
        ("foo\\\n   /* unclosed", "foo\\\n"),
        ("foo\\\r\n/* unclosed", "foo\\\r\n"),
    ] {
        assert_eq!(recover_declaration_value_eof(raw), want, "raw `{raw:?}`");
    }

    // 2. `@supports` 声明与 `selector(...)` 保留 `\<newline>`（不折叠为 EOF 转义）。
    for (query, want) in [
        ("(animation-name: foo\\\n)", "foo\\\n"),
        ("(animation-name: foo\\\n/*c*/)", "foo\\\n"),
    ] {
        let cond = parse_supports_condition(query, SelectorProfile::FullCascade).unwrap();
        assert_eq!(
            cond,
            SupportsCondition::Declaration {
                property: "animation-name".to_owned(),
                value: want.to_owned(),
            },
            "supports `{query:?}`"
        );
    }
    for (query, want_sel) in [
        ("selector(.foo\\\n)", ".foo\\\n"),
        ("selector(#foo\\\n)", "#foo\\\n"),
    ] {
        let cond = parse_supports_condition(query, SelectorProfile::FullCascade).unwrap();
        assert_eq!(
            cond,
            SupportsCondition::Selector(want_sel.to_owned()),
            "supports selector `{query:?}`"
        );
    }

    // 3. `@container style(...)` 保留 `foo\\\n` 原文（含注释与 `!important` 剥离后）。
    for query in [
        "style(--a: foo\\\n)",
        "style(--a: foo\\\n/*c*/)",
        "style(--a: foo\\\n !important)",
    ] {
        let cq = parse_container_query(query, SelectorProfile::FullCascade).unwrap();
        let Some(ContainerCondition::Feature(ContainerFeature::Style(StyleCondition::Feature(
            StyleFeature::CustomProp {
                value: Some(raw), ..
            },
        )))) = &cq.condition
        else {
            panic!("expected CustomProp style feature for `{query:?}`");
        };
        assert_eq!(raw, "foo\\\n", "style query `{query:?}`");
    }

    // 4. 样式表、结构化下沉声明与 `@property initial-value` 同步保留 `foo\\\n`。
    for css in [
        "#e { --a: foo\\\n/*c*/; }",
        "#e { --a: foo\\\n !important; }",
        "#e { --a: foo\\\n/* unclosed",
    ] {
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
        let ParsedRule::Style { declarations, .. } = &sheet.rules[0] else {
            panic!("expected style rule for `{css:?}`");
        };
        assert_eq!(declarations[0].raw_value, "foo\\\n", "sheet `{css:?}`");
    }

    let lowered = parse_single_lowered_declaration("--a", "foo\\\n/*c*/", false)
        .unwrap()
        .unwrap();
    assert_eq!(lowered.raw_value, "foo\\\n");

    let prop_desc = parse_property_descriptors_full_cascade(
        "--a",
        &[
            ("syntax".to_owned(), "\"<custom-ident>\"".to_owned()),
            ("inherits".to_owned(), "false".to_owned()),
            ("initial-value".to_owned(), "foo\\\n/*c*/".to_owned()),
        ],
    )
    .unwrap()
    .unwrap();
    assert_eq!(prop_desc.initial_value.as_deref(), Some("foo\\\n"));
}
