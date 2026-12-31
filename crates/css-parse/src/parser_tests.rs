use super::*;
use crate::selector::Combinator;
use crate::value::CssValue;
use crate::value::{ColorSpace, CssColor};

#[test]
fn parses_inline_style_with_important_and_color_mix() {
    let decls = parse_inline_style(
        "background: color-mix(in oklab, var(--color-brand) 12%, transparent); padding: 8px !important;",
    )
    .unwrap();
    assert_eq!(decls.len(), 2);
    assert_eq!(decls[0].property, "background");
    assert!(!decls[0].important);
    assert!(matches!(
        decls[0].value,
        CssValue::Color(CssColor::ColorMix {
            space: ColorSpace::Oklab,
            ..
        })
    ));
    assert_eq!(decls[1].property, "padding");
    assert!(decls[1].important);
}

#[test]
fn parses_design_doc_css_block_end_to_end() {
    let css = r#"
        .card { --sheen: oklch(1 0 0 / 0.35); }
        [data-slot="row"]:has(:checked) [data-slot="label"] { color: var(--color-brand); }
        @container (width >= 30rem) {
            [data-slot="rows"] { grid-template-columns: repeat(2, minmax(0, 1fr)); }
        }
        @media (prefers-reduced-motion: reduce) {
            [data-slot="progress"]::after { animation: none; }
        }
        @keyframes sheen {
            from { translate: -100% 0; }
            to { translate: 100% 0; }
        }
        @property --sheen {
            syntax: "<color>";
            inherits: false;
            initial-value: transparent;
        }
    "#;
    let sheet = parse_stylesheet(css, SelectorProfile::Restricted).unwrap();
    assert_eq!(sheet.hooks, vec!["card"]);
    assert_eq!(sheet.rules.len(), 6);
    assert!(matches!(sheet.rules[4], ParsedRule::Keyframes { .. }));
    assert!(matches!(sheet.rules[5], ParsedRule::Property { .. }));
}

#[test]
fn rejects_important_in_property_and_keyframes_and_unknown_at_rules() {
    assert!(
        parse_stylesheet(
            "@property --x { syntax: \"*\"; inherits: false !important; }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@keyframes k { from { opacity: 0 !important; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@layer custom { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
}

#[test]
fn parse_css_tokens_preserves_exact_whitespace_and_rust_string_escapes() {
    use crate::lexer::MacroToken as Mt;
    use crate::syntax::Delimiter;

    let id = |s: &str, sp: bool| Mt::ident(s, sp);
    let p = |ch: char, sp: bool| Mt::punct(ch, sp);
    let lit = |s: &str, sp: bool| Mt::literal(s, sp);

    // 1. 复合选择器 vs 后代选择器、连续负值与普通/原始 Rust 字符串转义全部保真还原。
    let tokens = vec![
        // .a.b { translate: -10px -20px; box-shadow: inset -2px -4px 6px <hex black>; }
        p('.', false),
        id("a", false),
        p('.', false),
        id("b", false),
        Mt::group(
            Delimiter::Brace,
            vec![
                id("translate", true),
                p(':', false),
                p('-', true),
                lit("10px", false),
                p('-', true),
                lit("20px", false),
                p(';', false),
                id("box", true),
                p('-', false),
                id("shadow", false),
                p(':', false),
                id("inset", true),
                p('-', true),
                lit("2px", false),
                p('-', true),
                lit("4px", false),
                lit("6px", true),
                p('#', true),
                lit("000", false),
                p(';', false),
            ],
            true,
        ),
        // .a .b { color: red; }
        p('.', true),
        id("a", false),
        p('.', true),
        id("b", false),
        Mt::group(
            Delimiter::Brace,
            vec![
                id("color", true),
                p(':', false),
                id("red", true),
                p(';', false),
            ],
            true,
        ),
        // button.primary:hover { content: "a\nb"; }
        id("button", true),
        p('.', false),
        id("primary", false),
        p(':', false),
        id("hover", false),
        Mt::group(
            Delimiter::Brace,
            vec![
                id("content", true),
                p(':', false),
                lit(r#""a\nb""#, true),
                p(';', false),
            ],
            true,
        ),
        // .card :hover { content: r"\201C"; }
        p('.', true),
        id("card", false),
        p(':', true),
        id("hover", false),
        Mt::group(
            Delimiter::Brace,
            vec![
                id("content", true),
                p(':', false),
                lit(r#"r"\201C""#, true),
                p(';', false),
            ],
            true,
        ),
        // [data-open].on { width: calc(100% - 8px); }
        Mt::group(
            Delimiter::Bracket,
            vec![id("data", false), p('-', false), id("open", false)],
            true,
        ),
        p('.', false),
        id("on", false),
        Mt::group(
            Delimiter::Brace,
            vec![
                id("width", true),
                p(':', false),
                id("calc", true),
                Mt::group(
                    Delimiter::Parenthesis,
                    vec![
                        lit("100", false),
                        p('%', false),
                        p('-', true),
                        lit("8px", true),
                    ],
                    false,
                ),
                p(';', false),
            ],
            true,
        ),
    ];

    let sheet = parse_css_tokens(&tokens, SelectorProfile::Restricted).unwrap();
    assert_eq!(sheet.rules.len(), 5);
    assert_eq!(sheet.hooks, vec!["a", "b", "primary", "card", "on"]);

    // .a.b 是单个复合选择器（无 tail）；.a .b 有 Descendant tail。
    let ParsedRule::Style {
        selector: s0,
        declarations: d0,
        ..
    } = &sheet.rules[0]
    else {
        panic!("expected rule 0");
    };
    assert!(s0.selectors[0].tail.is_empty());
    assert_eq!(d0[0].property, "translate");
    assert!(matches!(
        &d0[0].value,
        CssValue::List { items, .. } if items.len() == 2
    ));
    assert_eq!(d0[1].property, "box-shadow");
    assert!(matches!(
        &d0[1].value,
        CssValue::List { items, .. } if items.len() == 5
    ));

    let ParsedRule::Style { selector: s1, .. } = &sheet.rules[1] else {
        panic!("expected rule 1");
    };
    assert_eq!(s1.selectors[0].tail.len(), 1);
    assert_eq!(s1.selectors[0].tail[0].0, Combinator::Descendant);

    // "a\nb" 按 Rust 转义解码为真实换行；r"\201C" 保留 CSS 转义为 U+201C。
    let ParsedRule::Style {
        selector: s2,
        declarations: d2,
        ..
    } = &sheet.rules[2]
    else {
        panic!("expected rule 2");
    };
    assert!(s2.selectors[0].tail.is_empty());
    assert_eq!(d2[0].value, CssValue::String("a\nb".to_owned()));

    let ParsedRule::Style {
        selector: s3,
        declarations: d3,
        ..
    } = &sheet.rules[3]
    else {
        panic!("expected rule 3");
    };
    assert_eq!(s3.selectors[0].tail.len(), 1);
    assert_eq!(d3[0].value, CssValue::String("\u{201C}".to_owned()));

    // [data-open].on 为单复合选择器且 calc(100% - 8px) 解析成功。
    let ParsedRule::Style {
        selector: s4,
        declarations: d4,
        ..
    } = &sheet.rules[4]
    else {
        panic!("expected rule 4");
    };
    assert!(s4.selectors[0].tail.is_empty());
    assert!(matches!(d4[0].value, CssValue::Calc(_)));

    // 字节串字面量拒绝。
    let bad = vec![
        p('.', false),
        id("x", false),
        Mt::group(
            Delimiter::Brace,
            vec![
                id("content", true),
                p(':', false),
                lit(r#"b"abc""#, true),
                p(';', false),
            ],
            true,
        ),
    ];
    assert!(parse_css_tokens(&bad, SelectorProfile::Restricted).is_err());
}

#[test]
fn parse_css_tokens_handles_property_at_rule_and_raw_strings() {
    use crate::lexer::MacroToken as Mt;
    use crate::syntax::Delimiter;

    let id = |s: &str, sp: bool| Mt::ident(s, sp);
    let p = |ch: char, sp: bool| Mt::punct(ch, sp);
    let lit = |s: &str, sp: bool| Mt::literal(s, sp);

    let tokens = vec![
        // @property --sheen { syntax: r#"<color>"#; inherits: false; initial-value: transparent; }
        p('@', false),
        id("property", false),
        p('-', true),
        p('-', false),
        id("sheen", false),
        Mt::group(
            Delimiter::Brace,
            vec![
                id("syntax", true),
                p(':', false),
                lit(r##"r#"<color>"#"##, true),
                p(';', false),
                id("inherits", true),
                p(':', false),
                id("false", true),
                p(';', false),
                id("initial", true),
                p('-', false),
                id("value", false),
                p(':', false),
                id("transparent", true),
                p(';', false),
            ],
            true,
        ),
    ];
    let sheet = parse_css_tokens(&tokens, SelectorProfile::Restricted).unwrap();
    assert_eq!(sheet.rules.len(), 1);
    let ParsedRule::Property { rule: prop, .. } = &sheet.rules[0] else {
        panic!("expected @property rule");
    };
    assert_eq!(prop.name, "--sheen");
    assert_eq!(prop.syntax.as_deref(), Some("<color>"));
    assert_eq!(prop.inherits, Some(false));
    assert_eq!(prop.initial_value.as_deref(), Some("transparent"));
}

#[test]
fn full_cascade_desugars_nested_selectors_specificity_hooks_and_layers() {
    let css = r#"
        @layer base, utilities;
        @layer utilities {
            #hero { &:hover { color: red; } }
            .a.b { .c { padding: 4px; } }
        }
    "#;
    let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
    assert_eq!(sheet.layer_order, vec!["base", "utilities"]);
    assert_eq!(sheet.hooks, vec!["a", "b", "c"]);
    assert_eq!(sheet.rules.len(), 2);

    let ParsedRule::Style {
        selector: s0,
        layer: l0,
        ..
    } = &sheet.rules[0]
    else {
        panic!("expected style rule 0");
    };
    assert_eq!(l0.as_deref(), Some("utilities"));
    assert_eq!(s0.max_specificity().as_array(), [1, 1, 0]);

    let ParsedRule::Style {
        selector: s1,
        layer: l1,
        ..
    } = &sheet.rules[1]
    else {
        panic!("expected style rule 1");
    };
    assert_eq!(l1.as_deref(), Some("utilities"));
    assert_eq!(s1.max_specificity().as_array(), [0, 3, 0]);
}

#[test]
fn rejects_invalid_at_rules_colors_and_selectors() {
    use crate::selector::parse_selector_list;
    use crate::value::{HueInterpolationMethod, parse_value};

    // At-rules with comments in preludes still succeed; invalid preludes/descriptors fail.
    assert!(
        parse_stylesheet(
            "@starting-style /* comment */ { .a { opacity: 0; } }",
            SelectorProfile::Restricted
        )
        .is_ok()
    );
    assert!(
        parse_stylesheet(
            "@keyframes /* spin */ spin { from /* 0 */ { opacity: 0; } to { opacity: 1; } }",
            SelectorProfile::Restricted
        )
        .is_ok()
    );
    assert!(
        parse_stylesheet(
            "@media not { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@media (40rem <= width > 64rem) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@property --bad name { syntax: \"*\"; inherits: false; }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@property --missing-desc { syntax: \"*\"; }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@keyframes k { 120% { opacity: 0; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@keyframes k { NaN% { opacity: 0; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@supports ((display: flex) extra) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );

    // Color channels & color-mix hue interpolation validation.
    assert!(parse_value("rgb(255 / 0.5)").is_err());
    assert!(matches!(
        parse_value("rgb(var(--ch) / 0.5)").unwrap(),
        CssValue::Function { ref name, .. } if name == "rgb"
    ));
    assert!(parse_value("oklch(0.5 / 0.2)").is_err());
    assert!(parse_value("rgb(255, , 0)").is_err());
    assert!(parse_value("color-mix(in oklab garbage, red, blue)").is_err());
    assert!(parse_value("color-mix(in oklab longer hue, red, blue)").is_err());
    assert!(matches!(
        parse_value("color-mix(in oklch longer hue, red, blue)").unwrap(),
        CssValue::Color(CssColor::ColorMix {
            space: ColorSpace::Oklch,
            hue_method: Some(HueInterpolationMethod::Longer),
            ..
        })
    ));
    assert!(matches!(
        parse_value("dodgerblue").unwrap(),
        CssValue::Color(CssColor::Named {
            name: "dodgerblue",
            ..
        })
    ));

    // Selector An+B missing sign and pseudo-element inside :not()/:has() rejected.
    assert!(parse_selector_list(".a:nth-child(2n 1)", SelectorProfile::Restricted).is_err());
    assert!(parse_selector_list(".a:not(::before)", SelectorProfile::FullCascade).is_err());
    assert!(parse_selector_list(".a:has(::before)", SelectorProfile::FullCascade).is_err());

    // url(...) unquoted URLs, #id hashes, and nested query/recursion bounds.
    assert_eq!(
        parse_value("url(https://example.com/a.png)").unwrap(),
        CssValue::Function {
            name: "url".to_owned(),
            args: vec![CssValue::String("https://example.com/a.png".to_owned())],
        }
    );
    assert_eq!(
        parse_value("url(#icon)").unwrap(),
        CssValue::Function {
            name: "url".to_owned(),
            args: vec![CssValue::String("#icon".to_owned())],
        }
    );
    assert_eq!(
        parse_value("url(data:image/png;base64,AAA=)").unwrap(),
        CssValue::Function {
            name: "url".to_owned(),
            args: vec![CssValue::String("data:image/png;base64,AAA=".to_owned())],
        }
    );
    assert_eq!(
        parse_value("#clip-1").unwrap(),
        CssValue::Hash("clip-1".to_owned())
    );
    assert_eq!(
        parse_value("url()").unwrap(),
        CssValue::Function {
            name: "url".to_owned(),
            args: vec![CssValue::String(String::new())],
        }
    );
    assert!(parse_value("url(a b.png)").is_err());
    assert!(
        parse_stylesheet(
            "@media ((width >= 40rem) (width < 64rem)) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@media ((width >= 30rem) and) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@media (width >= ) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@container (min-width: ) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@supports (display: ) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );

    let deep_parens = format!("{}1{}", "(".repeat(80), ")".repeat(80));
    assert!(parse_value(&deep_parens).is_err());
    let deep_is = format!("{}.a{}", ":is(".repeat(40), ")".repeat(40));
    assert!(parse_selector_list(&deep_is, SelectorProfile::FullCascade).is_err());

    // 非自定义属性拒绝尾随/前导空逗号段；自定义属性保留原始 token。
    assert!(parse_inline_style("color: red,").is_err());
    assert!(parse_inline_style("color: ,red").is_err());
    assert!(parse_inline_style("--custom: a,").is_ok());
}

#[test]
fn full_cascade_enforces_max_block_depth_and_selector_budget_on_nested_rules() {
    let deep_nested = format!(
        "{}color: red;{}",
        ".a { ".repeat(MAX_BLOCK_DEPTH + 4),
        "}".repeat(MAX_BLOCK_DEPTH + 4)
    );
    assert!(
        parse_stylesheet(&deep_nested, SelectorProfile::FullCascade).is_err(),
        "nested style rules exceeding MAX_BLOCK_DEPTH must fail"
    );

    let exponential = format!(
        ".a, .b {{ {} color: red; {} }}",
        "& &, & & { ".repeat(10),
        "}".repeat(10)
    );
    assert!(
        parse_stylesheet(&exponential, SelectorProfile::FullCascade).is_err(),
        "exponentially expanding nested selectors must hit node budget"
    );
}

#[test]
fn full_cascade_preserves_interleaved_declaration_and_nested_rule_source_order() {
    let css = ".a { color: red; & { color: blue; } color: green; }";
    let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
    assert_eq!(sheet.rules.len(), 3);
    let colors: Vec<&str> = sheet
        .rules
        .iter()
        .map(|r| match r {
            ParsedRule::Style { declarations, .. } => declarations[0].raw_value.as_str(),
            _ => panic!("expected style rule"),
        })
        .collect();
    assert_eq!(colors, vec!["red", "blue", "green"]);
}

#[test]
fn parse_css_tokens_raw_string_preserves_backslash_before_newline() {
    use crate::lexer::MacroToken as Mt;
    use crate::syntax::Delimiter;

    for (raw_lit, expected) in [
        ("r\"foo\nbar\"", "foo\nbar"),
        ("r\"foo\\\nbar\"", "foo\\\nbar"),
        ("r\"foo\\\\\nbar\"", "foo\\\nbar"),
        ("r\"foo\\\rbar\"", "foo\\\rbar"),
        ("r\"foo\\\x0Cbar\"", "foo\\\x0Cbar"),
    ] {
        let tokens = vec![
            Mt::punct('.', false),
            Mt::ident("a", false),
            Mt::group(
                Delimiter::Brace,
                vec![
                    Mt::ident("content", true),
                    Mt::punct(':', false),
                    Mt::literal(raw_lit, true),
                    Mt::punct(';', false),
                ],
                true,
            ),
        ];
        let sheet = parse_css_tokens(&tokens, SelectorProfile::Restricted).unwrap();
        let ParsedRule::Style { declarations, .. } = &sheet.rules[0] else {
            panic!("expected style rule");
        };
        assert_eq!(
            declarations[0].value,
            CssValue::String(expected.to_owned()),
            "raw literal `{raw_lit}` mismatch"
        );
    }
}

#[test]
fn full_cascade_recovers_unrecognized_nested_at_rules_while_restricted_rejects() {
    for (css, expected_props) in [
        (".a { @unknown { color: red; } }", &[][..]),
        (".a { @charset \"utf-8\"; color: red; }", &["color"][..]),
        (
            ".a { @starting-style foo { color: red; } padding-top: 4px; }",
            &["padding-top"][..],
        ),
    ] {
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
        let [ParsedRule::Style { declarations, .. }] = sheet.rules.as_slice() else {
            panic!("expected host style rule for `{css}`");
        };
        let got: Vec<&str> = declarations.iter().map(|d| d.property.as_str()).collect();
        assert_eq!(got, expected_props);
    }
    for bad in [
        "@starting-style foo { .a { color: red; } }",
        "@unknown { .a { color: red; } }",
    ] {
        assert!(parse_stylesheet(bad, SelectorProfile::Restricted).is_err());
    }
    // 注释在嵌套 `@starting-style` 中与顶层一致允许存在。
    assert!(
        parse_stylesheet(
            ".a { @starting-style /* note */ { color: red; } }",
            SelectorProfile::FullCascade
        )
        .is_ok()
    );
    // `@property` 非通用语法缺少 `initial-value` 应被拒绝；嵌套于 `@supports` 时保留条件链。
    assert!(
        parse_stylesheet(
            "@property --len { syntax: \"<length>\"; inherits: false; }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@property --any { syntax: \"*\"; inherits: false; }",
            SelectorProfile::Restricted
        )
        .is_ok()
    );
    let cond_sheet = parse_stylesheet(
        "@supports (display: grid) { @keyframes k { from { opacity: 0; } } @property --p { syntax: \"*\"; inherits: false; initial-value: 1; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(matches!(
        &cond_sheet.rules[0],
        ParsedRule::Keyframes { conditions, .. } if conditions.len() == 1
    ));
    assert!(matches!(
        &cond_sheet.rules[1],
        ParsedRule::Property { conditions, .. } if conditions.len() == 1
    ));

    // `@media`/`@container` 拒绝未加括号的 `not (...) and (...)`，`@keyframes` 拒绝未加引号保留关键字，
    // 字符串字面量拒绝未转义 `\r`/`\x0C`。
    assert!(
        parse_stylesheet(
            "@media not (width >= 48rem) and (prefers-color-scheme: dark) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@media not ((width >= 48rem) and (prefers-color-scheme: dark)) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_ok()
    );
    assert!(
        parse_stylesheet(
            "@media not screen and (width >= 48rem) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_ok()
    );
    assert!(
        parse_stylesheet(
            "@container not (width >= 30rem) and (width < 60rem) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@container card not (width >= 30rem) and (width < 60rem) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@container card not ((width >= 30rem) and (width < 60rem)) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_ok()
    );
    assert!(
        parse_stylesheet(
            "@keyframes none { from { opacity: 0; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@keyframes initial { from { opacity: 0; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@keyframes \"none\" { from { opacity: 0; } }",
            SelectorProfile::Restricted
        )
        .is_ok()
    );
    assert!(parse_inline_style("content: \"a\rb\";").is_err());
    assert!(parse_inline_style("content: \"a\x0Cb\";").is_err());
}

#[test]
fn at_rule_media_container_supports_and_selector_grammar_regressions() {
    use crate::at_rule::{
        MediaType, SupportsCondition, parse_container_query, parse_media_query_list,
        parse_supports_condition,
    };
    use crate::selector::parse_selector_list;

    let mq = parse_media_query_list(
        "screen and (width >= 48rem) and (prefers-color-scheme: dark)",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert_eq!(mq.queries.len(), 1);
    assert_eq!(mq.queries[0].media_type, Some(MediaType::Screen));
    assert_eq!(mq.queries[0].features.len(), 2);

    let double =
        parse_media_query_list("(40rem <= width < 64rem)", SelectorProfile::Restricted).unwrap();
    assert_eq!(double.queries[0].features.len(), 2);

    let cq =
        parse_container_query("sidebar (width >= 30rem)", SelectorProfile::Restricted).unwrap();
    assert_eq!(cq.name.as_deref(), Some("sidebar"));
    assert_eq!(cq.features.len(), 1);

    let sup = parse_supports_condition(
        "(display: flex) and (not (backdrop-filter: blur(4px)))",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(sup.evaluate(&|p, _| p == "display", &|_| false));
    assert!(!sup.evaluate(&|_, _| true, &|_| false));

    let quoted =
        parse_supports_condition(r#"(content: "a\"b\\c")"#, SelectorProfile::Restricted).unwrap();
    assert_eq!(
        quoted,
        SupportsCondition::Declaration {
            property: "content".to_owned(),
            value: r#""a\"b\\c""#.to_owned(),
        }
    );

    let long_chain = std::iter::repeat_n("(display: flex)", 80)
        .collect::<Vec<_>>()
        .join(" and ");
    assert!(parse_supports_condition(&long_chain, SelectorProfile::Restricted).is_err());

    for raw in [
        r"selector(.sm\:flex)",
        r"selector(.a\ b)",
        r"selector(.a\ )",
        r#"selector(.a\"b)"#,
        r"selector(.a\\b)",
        r"selector(.\31 x)",
    ] {
        let cond = parse_supports_condition(raw, SelectorProfile::Restricted).unwrap();
        let SupportsCondition::Selector(rendered) = &cond else {
            panic!("expected selector condition for `{raw}`");
        };
        let reparsed = parse_selector_list(rendered, SelectorProfile::Restricted)
            .unwrap_or_else(|e| panic!("failed to reparse `{rendered}` from `{raw}`: {e}"));
        assert_eq!(reparsed.selectors.len(), 1);
    }

    // 注释分隔的 `@supports` token 往返保留边界，不会合并为非法假阳性或漏析假阴性。
    assert_eq!(
        parse_supports_condition("(display: fl/*x*/ex)", SelectorProfile::Restricted).unwrap(),
        SupportsCondition::Declaration {
            property: "display".to_owned(),
            value: "fl/**/ex".to_owned(),
        }
    );
    assert_eq!(
        parse_supports_condition("(padding: 1/*x*/px)", SelectorProfile::Restricted).unwrap(),
        SupportsCondition::Declaration {
            property: "padding".to_owned(),
            value: "1/**/px".to_owned(),
        }
    );
    assert_eq!(
        parse_supports_condition("(color: rgb/*x*/(0 0 0))", SelectorProfile::Restricted).unwrap(),
        SupportsCondition::Declaration {
            property: "color".to_owned(),
            value: "rgb/**/(0 0 0)".to_owned(),
        }
    );
    assert_eq!(
        parse_supports_condition("selector(vi/*x*/ew)", SelectorProfile::Restricted).unwrap(),
        SupportsCondition::Selector("vi/**/ew".to_owned())
    );
    assert_eq!(
        parse_supports_condition(
            "(border: 1px/*x*/solid/*x*/red)",
            SelectorProfile::Restricted
        )
        .unwrap(),
        SupportsCondition::Declaration {
            property: "border".to_owned(),
            value: "1px/**/solid/**/red".to_owned(),
        }
    );
    // `(not: flex)` 是声明查询而非 `not (...)` 嵌套条件。
    assert_eq!(
        parse_supports_condition("(not: flex)", SelectorProfile::Restricted).unwrap(),
        SupportsCondition::Declaration {
            property: "not".to_owned(),
            value: "flex".to_owned(),
        }
    );

    assert!(parse_supports_condition("(display: flex;)", SelectorProfile::Restricted).is_err());
    assert!(
        parse_supports_condition("(display: flex; color: red)", SelectorProfile::Restricted)
            .is_err()
    );
    assert!(
        parse_supports_condition(
            "(display: flex) and (color: red) or (display: grid)",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_supports_condition(
            "not (display: flex) and (color: red)",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_supports_condition(
            "(display: flex) and not (color: red)",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(
        parse_supports_condition(
            "((display: flex) and (color: red)) or (display: grid)",
            SelectorProfile::Restricted
        )
        .is_ok()
    );

    for reserved in [
        "none", "and", "or", "default", "initial", "inherit", "unset",
    ] {
        assert!(
            parse_container_query(
                &format!("{reserved} (width >= 10px)"),
                SelectorProfile::Restricted
            )
            .is_err(),
            "`{reserved}` must be rejected as @container name"
        );
    }

    // `An+B` 词法边界、无引号数字属性选择器与非 ASCII 标识符回归。
    for bad_nth in [
        ":nth-child(n-1 2)",
        ":nth-child(2n-1 2)",
        ":nth-child(-/*c*/3)",
        ":nth-child(-/*c*/n)",
        ":nth-child(+/*c*/3)",
        ":nth-child(2.0n)",
        ":nth-child(2n + +1)",
        ":nth-child(n- -1)",
        ":nth-child(+-n)",
    ] {
        assert!(
            parse_selector_list(bad_nth, SelectorProfile::Restricted).is_err(),
            "`{bad_nth}` must be rejected"
        );
    }
    for ok_nth in [
        ":nth-child(+/*c*/n)",
        ":nth-child(n- 1)",
        ":nth-child(n -1)",
        ":nth-child(n +/*c*/3)",
        ":nth-child(n -/*c*/3)",
        ":nth-child(2n+1)",
        ":nth-child(-n-1)",
    ] {
        assert!(
            parse_selector_list(ok_nth, SelectorProfile::Restricted).is_ok(),
            "`{ok_nth}` should be accepted"
        );
    }
    assert!(parse_selector_list("[data-count=1]", SelectorProfile::Restricted).is_err());
    assert!(parse_selector_list("[data-count=\"1\"]", SelectorProfile::Restricted).is_ok());
    assert!(parse_selector_list(".-é", SelectorProfile::Restricted).is_ok());
    assert!(parse_selector_list(r".\é", SelectorProfile::Restricted).is_ok());

    // `render_tokens` 保留科学计数法歧义维度转义；拒绝声明值中顶层 `!` 与裸 `--`。
    for (raw, expected_val) in [
        (r"(opacity: 0\65 0)", r"0\65 0"),
        (r"(padding: 1\65 1px)", r"1\65 1px"),
        (r"(opacity: 1\65 -1)", r"1\65 -1"),
        (r"(opacity: 0\45 0)", r"0\45 0"),
    ] {
        let cond = parse_supports_condition(raw, SelectorProfile::Restricted).unwrap();
        let SupportsCondition::Declaration { value, .. } = &cond else {
            panic!("expected declaration for `{raw}`");
        };
        assert_eq!(value, expected_val, "round-trip escaped dimension `{raw}`");
    }
    assert!(parse_inline_style("--x: 1 ! bogus").is_err());
    assert!(parse_inline_style("--x: 1 !important bogus").is_err());
    assert!(parse_inline_style("display: flex ! bogus").is_err());
    assert!(parse_inline_style("--x: (!)").is_ok());
    assert!(parse_inline_style("--: 1").is_err());

    // `\<newline>` / `\<CR>` / `\<FF>` 非法转义经 `render_tokens` 往返仍保留为非法转义。
    for bad_esc in ["selector(.\\\na)", "selector(.\\\ra)", "selector(.\\\x0Ca)"] {
        let cond = parse_supports_condition(bad_esc, SelectorProfile::Restricted).unwrap();
        let SupportsCondition::Selector(rendered) = &cond else {
            panic!("expected selector condition for `{bad_esc:?}`");
        };
        assert_eq!(rendered, ".\\\na");
        assert!(parse_selector_list(rendered, SelectorProfile::Restricted).is_err());
    }
    let bad_decl_esc =
        parse_supports_condition("(container-name: \\\na)", SelectorProfile::Restricted).unwrap();
    assert_eq!(
        bad_decl_esc,
        SupportsCondition::Declaration {
            property: "container-name".to_owned(),
            value: "\\\na".to_owned(),
        }
    );

    // 自定义属性支持任意合法 `<declaration-value>`（含 `{ ... }` 块、内嵌 `;`、`@keyword`），
    // 且 `--x: !important` 剥离 `!important` 后为空值，不误归为 `--x: ;` 单空格值。
    let custom_brace = parse_inline_style("--tokens: { color: red; }; --token: @foo;").unwrap();
    assert_eq!(custom_brace.len(), 2);
    assert_eq!(custom_brace[0].property, "--tokens");
    assert_eq!(custom_brace[0].raw_value, "{ color: red; }");
    assert_eq!(
        custom_brace[0].value,
        CssValue::RawTokens("{ color: red; }".to_owned())
    );
    assert_eq!(custom_brace[1].property, "--token");
    assert_eq!(custom_brace[1].raw_value, "@foo");
    assert_eq!(
        custom_brace[1].value,
        CssValue::RawTokens("@foo".to_owned())
    );
    assert!(parse_inline_style("--tokens: { unclosed").is_err());
    assert!(parse_inline_style("--tokens: }").is_err());
    assert!(parse_inline_style("color: @foo").is_err());
    assert!(parse_inline_style("color: { red }").is_err());

    let nested_custom = parse_stylesheet(
        ".card { --tokens: { color: red; }; color: blue; }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert_eq!(nested_custom.rules.len(), 1);
    let ParsedRule::Style { declarations, .. } = &nested_custom.rules[0] else {
        panic!("expected style rule");
    };
    assert_eq!(declarations.len(), 2);
    assert_eq!(declarations[0].property, "--tokens");
    assert_eq!(declarations[1].property, "color");

    let empty_imp = parse_inline_style("--x: !important").unwrap();
    assert_eq!(empty_imp.len(), 1);
    assert!(empty_imp[0].important);
    assert_eq!(empty_imp[0].raw_value, "");
    assert_eq!(empty_imp[0].value, CssValue::Empty);

    let space_only = parse_inline_style("--x: ;").unwrap();
    assert_eq!(space_only[0].raw_value, "");
    assert_eq!(space_only[0].value, CssValue::Empty);
    let nonempty_imp = parse_inline_style("--x: 1px !important").unwrap();
    assert_eq!(nonempty_imp[0].raw_value, "1px");
    assert!(nonempty_imp[0].important);

    // `@supports` 对自定义属性保留空值 vs 单空格区分。
    assert_eq!(
        parse_supports_condition("(--x:)", SelectorProfile::Restricted).unwrap(),
        SupportsCondition::Declaration {
            property: "--x".to_owned(),
            value: String::new(),
        }
    );
    assert_eq!(
        parse_supports_condition("(--x: )", SelectorProfile::Restricted).unwrap(),
        SupportsCondition::Declaration {
            property: "--x".to_owned(),
            value: " ".to_owned(),
        }
    );

    // `@layer` 严格区分声明语句与块语法，拒绝空名、多段名块与空白拼接；匿名块分配独立合成段。
    let ok_layers = parse_stylesheet(
        "@layer base, components.buttons; @layer { .anon { color: red; } } @layer a.b { .ab { color: blue; } }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert_eq!(
        ok_layers.layer_order,
        vec!["base", "components.buttons", "(anonymous#1)", "a.b"]
    );
    let ok_rule_layers: Vec<Option<&str>> = ok_layers
        .rules
        .iter()
        .filter_map(|r| match r {
            ParsedRule::Style { layer, .. } => Some(layer.as_deref()),
            _ => None,
        })
        .collect();
    assert_eq!(ok_rule_layers, vec![Some("(anonymous#1)"), Some("a.b")]);
    for bad_layer in [
        "@layer ;",
        "@layer foo bar;",
        "@layer a, ;",
        "@layer .a;",
        "@layer a.;",
        "@layer a..b;",
        "@layer a . b;",
        "@layer a, b { .x { color: red; } }",
    ] {
        let recovered = parse_stylesheet(
            &format!("{bad_layer} .ok {{ color: green; }}"),
            SelectorProfile::FullCascade,
        )
        .unwrap_or_else(|e| panic!("FullCascade must recover after `{bad_layer}`: {e}"));
        assert!(
            recovered.layer_order.is_empty(),
            "malformed `{bad_layer}` must not register any layer"
        );
        assert_eq!(
            recovered.rules.len(),
            1,
            "malformed `{bad_layer}` must be dropped while preserving `.ok`"
        );
    }
    for bad_single in ["foo bar", "a, b", ".a", "a.", "a..b", "a . b"] {
        assert!(
            crate::parser::parse_single_layer_name(bad_single).is_err(),
            "direct `parse_single_layer_name` must reject `{bad_single}`"
        );
    }

    // 嵌套 `@layer` 限定父层名，匿名子层分配独立子层身份不与父层/无层规则合并。
    let nested_layers = parse_stylesheet(
        "@layer a { @layer b, c; @layer b { .x { color: red; } } @layer { .y { color: blue; } } .p { color: green; } } @layer { .t1 { color: black; } } @layer { .t2 { color: white; } } .unlayered { color: red; }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert_eq!(
        nested_layers.layer_order,
        vec![
            "a",
            "a.b",
            "a.c",
            "a.(anonymous#1)",
            "(anonymous#2)",
            "(anonymous#3)"
        ]
    );
    let rule_layers: Vec<Option<&str>> = nested_layers
        .rules
        .iter()
        .filter_map(|r| match r {
            ParsedRule::Style { layer, .. } => Some(layer.as_deref()),
            _ => None,
        })
        .collect();
    assert_eq!(
        rule_layers,
        vec![
            Some("a.b"),
            Some("a.(anonymous#1)"),
            Some("a"),
            Some("(anonymous#2)"),
            Some("(anonymous#3)"),
            None,
        ]
    );
    let kw_layer = parse_stylesheet(
        "@layer initial { .k { color: green; } }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert_eq!(kw_layer.layer_order, vec!["initial"]);

    let comma_var = parse_inline_style("color: var(--x,,)").unwrap();
    assert!(matches!(
        &comma_var[0].value,
        CssValue::Var {
            name,
            fallback_raw: Some(raw),
            ..
        } if name == "--x" && raw == ","
    ));

    // 转义点号层名与子层分隔符互不冲突；`@supports` 前奏与括号严格校验 `{`/`}`/`[`/`]` 平衡。
    let escaped_layers = parse_stylesheet(
        r"@layer a\.b { .x { color: red; } } @layer a.b { .y { color: blue; } }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert_eq!(escaped_layers.layer_order, vec![r"a\.b", "a.b"]);
    let escaped_rule_layers: Vec<Option<&str>> = escaped_layers
        .rules
        .iter()
        .filter_map(|r| match r {
            ParsedRule::Style { layer, .. } => Some(layer.as_deref()),
            _ => None,
        })
        .collect();
    assert_eq!(escaped_rule_layers, vec![Some(r"a\.b"), Some("a.b")]);

    for bad_supports in [
        "not (display: flex})",
        "not (display: flex])",
        "not (--x: {)",
        "not (--x: [)",
        "not (--x: { ;)",
        "not selector([a)",
        "(--x: { ;)",
    ] {
        assert!(
            parse_supports_condition(bad_supports, SelectorProfile::Restricted).is_err(),
            "`{bad_supports}` must fail to parse"
        );
    }
    for bad_sheet in [
        "@supports not (--x: {) { .a { color: red; } }",
        "@supports not (display: flex}) { .a { color: red; } }",
    ] {
        assert!(
            parse_stylesheet(bad_sheet, SelectorProfile::Restricted).is_err(),
            "`{bad_sheet}` must fail to parse"
        );
    }
    let valid_brace_supports = parse_stylesheet(
        "@supports (--tokens: { color: red; }) { .a { color: red; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert_eq!(valid_brace_supports.rules.len(), 1);

    // `var()` 回退值与 `@property initial-value` 接受任意合法 `<declaration-value>`，
    // 拒绝顶层 `;`、`!` 与错配分隔符。
    for ok_decl in [
        "color: var(--x, @foo)",
        "color: var(--x, {a:b})",
        "color: var(--x, {color:red;})",
        "color: var(--x, { color: red !important; })",
        "color: var(--x, a:b)",
        "color: var(--x, [a;b])",
        "color: var(--x, (a;b))",
        "color: var(--x, rgb(1, 2, 3, 4, 5))",
        "color: var(--x, var(--y, { color: red !important; }))",
        "color: var(--x, )",
        "color: var(--x,)",
    ] {
        let decls =
            parse_inline_style(ok_decl).unwrap_or_else(|e| panic!("`{ok_decl}` should parse: {e}"));
        assert_eq!(decls.len(), 1);
        assert!(matches!(
            &decls[0].value,
            CssValue::Var {
                name,
                fallback: Some(_),
                fallback_raw: Some(_),
            } if name == "--x"
        ));
    }
    for bad_decl in [
        "color: var(--x, 1;2)",
        "color: var(--x, !foo)",
        "color: var(--x, 1 !important)",
        "color: var(--x, {a:b)",
        "color: var(--x, var(--y, 1;2))",
        "color: var(--x, var(--y, !foo))",
        "color: var(--x, var(foo))",
        "color: var(--x, var())",
        "--x: var(--y, 1;2)",
        "--x: var(foo)",
        "--x: var()",
        "color: rgb({a:b})",
    ] {
        assert!(
            parse_inline_style(bad_decl).is_err(),
            "`{bad_decl}` must fail to parse"
        );
    }

    let raw_prop_sheet = parse_stylesheet(
        "@property --p1 { syntax: \"*\"; inherits: false; initial-value: @foo; } \
         @property --p2 { syntax: \"*\"; inherits: false; initial-value: { color: red; }; } \
         @property --p3 { syntax: \"*\"; inherits: false; initial-value: a, ; } \
         @property --p4 { syntax: \"*\"; inherits: false; initial-value: ; } \
         .nested { color: var(--x, {color:red;}); &:hover { color: blue; } }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert_eq!(raw_prop_sheet.rules.len(), 6);
    assert!(matches!(
        &raw_prop_sheet.rules[0],
        ParsedRule::Property { rule, .. } if rule.initial_value.as_deref() == Some("@foo")
    ));
    assert!(matches!(
        &raw_prop_sheet.rules[1],
        ParsedRule::Property { rule, .. } if rule.initial_value.as_deref() == Some("{ color: red; }")
    ));
    for bad_prop in [
        "@property --bad { syntax: \"*\"; inherits: false; initial-value: !foo; }",
        "@property --bad2 { syntax: \"<length>\"; inherits: false; initial-value: ; }",
        "@property --bad3 { syntax: \"*\"; inherits: false; initial-value: var(--y); }",
        "@property --bad4 { syntax: \"*\"; inherits: false; initial-value: { var(--y) }; }",
    ] {
        assert!(
            parse_stylesheet(bad_prop, SelectorProfile::Restricted).is_err(),
            "`{bad_prop}` must fail to parse"
        );
    }

    // CSS 空白仅为 ASCII 空白，NBSP（`\u{00A0}`）是非 ASCII 标识符字符而非空白。
    let nbsp_custom = parse_inline_style("--x: \u{00A0}foo;").unwrap();
    assert_eq!(nbsp_custom.len(), 1);
    assert_eq!(nbsp_custom[0].raw_value, "\u{00A0}foo");
    assert_eq!(
        nbsp_custom[0].value,
        CssValue::Ident("\u{00A0}foo".to_owned())
    );
    for bad_nbsp_sheet in [
        "\u{00A0}.foo { color: red; }",
        "@media \u{00A0}(width >= 640px) { .a { color: red; } }",
        "@supports \u{00A0}(display: flex) { .a { color: red; } }",
    ] {
        assert!(
            parse_stylesheet(bad_nbsp_sheet, SelectorProfile::Restricted).is_err(),
            "`{bad_nbsp_sheet}` must not silently trim NBSP as CSS whitespace"
        );
    }

    // NUL 预处理与 `FullCascade` 下重复/非前导 `&` 嵌套选择器（拒绝 `::before&`、`&div` 与 `Restricted` 下的 `&`）。
    let nul_custom = parse_inline_style("--x: \0foo;").unwrap();
    assert_eq!(nul_custom[0].raw_value, "\u{FFFD}foo");
    assert_eq!(
        nul_custom[0].value,
        CssValue::Ident("\u{FFFD}foo".to_owned())
    );
    for (css, expected_spec) in [
        (".card { && { padding: 8px; } }", (0, 2, 0)),
        (".card { .dark& { color: white; } }", (0, 2, 0)),
        (".card { button& { color: white; } }", (0, 1, 1)),
        (".card { [data-open]& { color: white; } }", (0, 2, 0)),
        (".card { :hover& { color: white; } }", (0, 2, 0)),
        (".card { .a&.b { color: white; } }", (0, 3, 0)),
    ] {
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("`{css}` should parse in FullCascade: {e}"));
        assert_eq!(sheet.rules.len(), 1);
        let ParsedRule::Style { selector, .. } = &sheet.rules[0] else {
            panic!("expected style rule for `{css}`");
        };
        assert_eq!(
            selector.selectors[0].specificity(),
            crate::selector::Specificity::new(expected_spec.0, expected_spec.1, expected_spec.2),
            "unexpected specificity for `{css}`"
        );
    }
    for (bad_nested_sel, bad_amp) in [
        (
            "::before&",
            ".card { ::before& { color: white; } padding-top: 5px; }",
        ),
        ("&div", ".card { &div { color: white; } padding-top: 5px; }"),
    ] {
        assert!(
            crate::selector::parse_nested_selector_list(bad_nested_sel).is_err(),
            "direct `parse_nested_selector_list` must reject `{bad_nested_sel}`"
        );
        let recovered = parse_stylesheet(bad_amp, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("FullCascade must recover `{bad_amp}`: {e}"));
        assert_eq!(recovered.rules.len(), 1);
        let ParsedRule::Style { declarations, .. } = &recovered.rules[0] else {
            panic!("expected host style rule");
        };
        assert_eq!(declarations.len(), 1);
        assert_eq!(declarations[0].property, "padding-top");
    }
    for bad_restricted_amp in [
        "&& { color: red; }",
        ".dark& { color: red; }",
        "& { color: red; }",
    ] {
        assert!(
            parse_stylesheet(bad_restricted_amp, SelectorProfile::Restricted).is_err(),
            "`{bad_restricted_amp}` must fail in Restricted"
        );
    }

    // CSS Nesting Level 1 相对嵌套选择器（`>`/`+`/`~`）与顶层 `&` 脱糖（与 Chrome 158 一致，
    // 顶层 `&` 脱糖为 `:where(:scope)` 且特异度 `(0, 0, 0)`，确保输出 `ParsedSheet` 不残留未解 `&`）。
    fn sheet_has_unresolved_nesting(sheet: &ParsedSheet) -> bool {
        sheet.rules.iter().any(|r| match r {
            ParsedRule::Style { selector, .. } => crate::parser_nesting::list_has_nesting(selector),
            _ => false,
        })
    }

    let top_amp = parse_stylesheet(
        "& { color: red; } &.active { color: blue; } :is(&, .x) { color: green; }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert!(!sheet_has_unresolved_nesting(&top_amp));
    assert_eq!(top_amp.rules.len(), 3);
    let top_specs: Vec<[u16; 3]> = top_amp
        .rules
        .iter()
        .map(|r| match r {
            ParsedRule::Style { selector, .. } => selector.selectors[0].specificity().as_array(),
            _ => panic!("expected style rule"),
        })
        .collect();
    assert_eq!(top_specs, vec![[0, 0, 0], [0, 1, 0], [0, 1, 0]]);

    let rel_sheet = parse_stylesheet(
        ".parent { > .child { color: red; } + .sib { margin: 0; } ~ .rest { padding: 0; } > .a, + .b, &.c { opacity: 1; } > .a & { display: flex; } > .child::before { content: \"\"; } }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert!(!sheet_has_unresolved_nesting(&rel_sheet));
    assert_eq!(rel_sheet.rules.len(), 6);
    assert!(rel_sheet.hooks.contains(&"parent".to_owned()));
    assert!(rel_sheet.hooks.contains(&"child".to_owned()));
    assert!(rel_sheet.hooks.contains(&"sib".to_owned()));
    assert!(rel_sheet.hooks.contains(&"rest".to_owned()));
    let ParsedRule::Style {
        selector: child_sel,
        ..
    } = &rel_sheet.rules[0]
    else {
        panic!("expected style rule");
    };
    assert_eq!(child_sel.selectors[0].tail.len(), 1);
    assert_eq!(
        child_sel.selectors[0].tail[0].0,
        crate::selector::Combinator::Child
    );
    assert_eq!(child_sel.selectors[0].specificity().as_array(), [0, 2, 0]);
    let ParsedRule::Style {
        selector: sib_sel, ..
    } = &rel_sheet.rules[1]
    else {
        panic!("expected style rule");
    };
    assert_eq!(
        sib_sel.selectors[0].tail[0].0,
        crate::selector::Combinator::NextSibling
    );
    let ParsedRule::Style {
        selector: rest_sel, ..
    } = &rel_sheet.rules[2]
    else {
        panic!("expected style rule");
    };
    assert_eq!(
        rest_sel.selectors[0].tail[0].0,
        crate::selector::Combinator::SubsequentSibling
    );
    let ParsedRule::Style {
        selector: mixed_sel,
        ..
    } = &rel_sheet.rules[3]
    else {
        panic!("expected style rule");
    };
    assert_eq!(mixed_sel.selectors.len(), 3);
    assert_eq!(
        mixed_sel.selectors[0].tail[0].0,
        crate::selector::Combinator::Child
    );
    assert_eq!(
        mixed_sel.selectors[1].tail[0].0,
        crate::selector::Combinator::NextSibling
    );
    assert!(mixed_sel.selectors[2].tail.is_empty());
    let ParsedRule::Style {
        selector: rel_and_amp,
        ..
    } = &rel_sheet.rules[4]
    else {
        panic!("expected style rule");
    };
    // `.parent { > .a & }` 等价于 `:is(.parent) > .a :is(.parent)`，特异度 `(0, 3, 0)`。
    assert_eq!(rel_and_amp.selectors[0].tail.len(), 2);
    assert_eq!(
        rel_and_amp.selectors[0].tail[0].0,
        crate::selector::Combinator::Child
    );
    assert_eq!(
        rel_and_amp.selectors[0].tail[1].0,
        crate::selector::Combinator::Descendant
    );
    assert_eq!(rel_and_amp.selectors[0].specificity().as_array(), [0, 3, 0]);

    // `FullCascade` 接受 CSS Media Queries 4 布尔媒体特性（如 `(hover)`、`(prefers-reduced-motion)`），
    // 同时拒绝保留逻辑关键字与 `Restricted` 下的无值特性。
    let bool_mq =
        crate::at_rule::parse_media_query_list("(hover)", SelectorProfile::FullCascade).unwrap();
    assert_eq!(
        bool_mq.queries[0].features,
        vec![crate::at_rule::MediaFeature::Other {
            name: "hover".to_owned(),
            value: None,
        }]
    );
    assert!(
        crate::at_rule::parse_media_query_list(
            "(prefers-reduced-motion)",
            SelectorProfile::FullCascade
        )
        .is_ok()
    );
    assert!(crate::at_rule::parse_media_query_list("(and)", SelectorProfile::FullCascade).is_err());
    assert!(
        crate::at_rule::parse_media_query_list("(hover)", SelectorProfile::Restricted).is_err()
    );

    // 大量唯一 class hook 与 `@layer` 去重应在线性时间完成并保持首次出现顺序。
    let mut many = String::new();
    for i in 0..2000 {
        use std::fmt::Write;
        let _ = writeln!(many, ".c{i} {{ color: red; }}");
    }
    let mut big_sheet = parse_stylesheet(&many, SelectorProfile::Restricted).unwrap();
    assert_eq!(big_sheet.hooks.len(), 2000);
    assert_eq!(big_sheet.hooks[0], "c0");
    assert_eq!(big_sheet.hooks[1999], "c1999");
    big_sheet.rebuild_hooks();
    assert_eq!(big_sheet.hooks.len(), 2000);
    assert_eq!(big_sheet.hooks[1999], "c1999");
}
