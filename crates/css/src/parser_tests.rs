use super::*;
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
    assert!(parse_value("rgb(var(--ch) / 0.5)").is_err());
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
    assert!(parse_value("url()").is_err());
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
fn full_cascade_rejects_unrecognized_nested_at_rules() {
    assert!(
        parse_stylesheet(
            ".a { @unknown { color: red; } }",
            SelectorProfile::FullCascade
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            ".a { @charset \"utf-8\"; color: red; }",
            SelectorProfile::FullCascade
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            ".a { @starting-style foo { color: red; } }",
            SelectorProfile::FullCascade
        )
        .is_err()
    );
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
