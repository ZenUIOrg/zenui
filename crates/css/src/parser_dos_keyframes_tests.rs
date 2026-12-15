//! 样式表解析器 DoS 防护（`@keyframes` / `@layer` / 规则上限与共享条件链）及 `attr()` 单记号解析回归测试。

use std::sync::Arc;

use crate::at_rule::{
    MAX_KEYFRAME_DECLS_PER_RULE, MAX_KEYFRAME_OFFSETS_PER_STOP, MAX_KEYFRAME_STOPS,
    MAX_LAYER_NAME_BYTES,
};
use crate::lexer::{CssToken, consume_first_attr_number, tokenize};
use crate::parser::{ParsedRule, parse_stylesheet};
use crate::selector::SelectorProfile;

#[test]
fn keyframes_preserves_fractional_offsets_and_enforces_dos_limits() {
    let sheet = parse_stylesheet(
        "@keyframes pulse { from, 0.5%, 33.333%, 99.5%, to { opacity: 0.5; transform: scale(1); } }",
        SelectorProfile::FullCascade,
    )
    .expect("fractional keyframe offsets must parse");
    let [ParsedRule::Keyframes { rule, .. }] = sheet.rules.as_slice() else {
        panic!("expected single @keyframes rule");
    };
    assert_eq!(rule.name, "pulse");
    assert_eq!(rule.stops.len(), 1);
    assert_eq!(rule.stops[0].offsets, vec![0.0, 0.5, 33.333, 99.5, 100.0]);
    assert_eq!(rule.stops[0].declarations.len(), 2);

    // 单停点偏移数达到上限（64）放行，超过上限（65）拒绝。
    let ok_offsets = (0..MAX_KEYFRAME_OFFSETS_PER_STOP)
        .map(|i| format!("{i}%"))
        .collect::<Vec<_>>()
        .join(", ");
    let ok_css = format!("@keyframes ok {{ {ok_offsets} {{ opacity: 1; }} }}");
    assert!(parse_stylesheet(&ok_css, SelectorProfile::FullCascade).is_ok());

    let too_many_offsets = (0..=MAX_KEYFRAME_OFFSETS_PER_STOP)
        .map(|i| format!("{i}%"))
        .collect::<Vec<_>>()
        .join(", ");
    let bad_offsets_css = format!("@keyframes bad {{ {too_many_offsets} {{ opacity: 1; }} }}");
    assert!(parse_stylesheet(&bad_offsets_css, SelectorProfile::FullCascade).is_err());

    // 停点数超过上限（513）拒绝。
    let mut too_many_stops = String::from("@keyframes many {");
    for i in 0..=MAX_KEYFRAME_STOPS {
        let pct = (i as f64) * 100.0 / (MAX_KEYFRAME_STOPS as f64);
        too_many_stops.push_str(&format!("{pct:.3}% {{ opacity: 1; }} "));
    }
    too_many_stops.push('}');
    assert!(parse_stylesheet(&too_many_stops, SelectorProfile::FullCascade).is_err());

    // 总声明数超过上限拒绝。
    let decl_block = "opacity: 1; ".repeat(MAX_KEYFRAME_DECLS_PER_RULE / 2 + 1);
    let too_many_decls =
        format!("@keyframes big {{ from {{ {decl_block} }} to {{ {decl_block} }} }}");
    assert!(parse_stylesheet(&too_many_decls, SelectorProfile::FullCascade).is_err());
}

#[test]
fn layer_and_conditions_share_arc_and_enforce_qualified_name_limit() {
    let sheet = parse_stylesheet(
        "@media (min-width: 640px) { @layer utilities { .a { color: red; } .b { color: blue; } } }",
        SelectorProfile::FullCascade,
    )
    .expect("media + layer rules must parse");
    assert_eq!(sheet.rules.len(), 2);
    let (
        ParsedRule::Style {
            conditions: c0,
            layer: l0,
            ..
        },
        ParsedRule::Style {
            conditions: c1,
            layer: l1,
            ..
        },
    ) = (&sheet.rules[0], &sheet.rules[1])
    else {
        panic!("expected two style rules");
    };
    assert!(
        Arc::ptr_eq(c0, c1),
        "rules in same block must share conditions Arc"
    );
    assert!(
        Arc::ptr_eq(l0.as_ref().unwrap(), l1.as_ref().unwrap()),
        "rules in same @layer block must share layer Arc"
    );

    // 嵌套 `@layer` 限定名超出 MAX_LAYER_NAME_BYTES 时在拼接分配前显式报错。
    let seg = "x".repeat(200);
    let mut nested = String::new();
    let depth = (MAX_LAYER_NAME_BYTES / 200) + 2;
    for _ in 0..depth {
        nested.push_str(&format!("@layer {seg} {{ "));
    }
    nested.push_str(".a { color: red; }");
    for _ in 0..depth {
        nested.push_str(" }");
    }
    assert!(
        parse_stylesheet(&nested, SelectorProfile::FullCascade).is_err(),
        "nested @layer exceeding MAX_LAYER_NAME_BYTES must be rejected"
    );
}

#[test]
fn consume_first_attr_number_matches_single_token_semantics() {
    for (input, expected) in [
        ("0.5", 0.5),
        ("/*c*/0.5", 0.5),
        ("/*a*//*b*/10", 10.0),
        ("10/*c*/", 10.0),
        ("10 20", 10.0),
        ("10 foo", 10.0),
        ("10;", 10.0),
        ("10 !important", 10.0),
        ("10, 20", 10.0),
        ("10)", 10.0),
        ("10/*", 10.0),
        ("10\"unclosed", 10.0),
        ("10.", 10.0),
        ("10 + 20", 10.0),
        ("1e2", 100.0),
        ("+10", 10.0),
        (".5", 0.5),
        ("-0", 0.0),
    ] {
        let got = consume_first_attr_number(input)
            .unwrap_or_else(|| panic!("expected `{input}` to parse as number"));
        assert!(
            (got - expected).abs() < 1e-12,
            "input `{input}`: expected {expected}, got {got}"
        );
    }

    for rejected in [
        "",
        " 10",
        "/*c*/ 10",
        "/*unterminated",
        "10px",
        "10%",
        "0.5foo",
        "10e",
        "abc",
    ] {
        assert_eq!(
            consume_first_attr_number(rejected),
            None,
            "expected `{rejected}` to be rejected"
        );
    }
}

#[test]
fn numeric_literals_exceeding_f32_max_saturate_preserving_raw_is_int_and_f64_precision() {
    let max_literal = f64::from(f32::MAX);
    let big_int = "9".repeat(310);
    let neg_big_int = format!("-{big_int}");

    let t_pos = tokenize("1e400").unwrap();
    assert!(matches!(
        &t_pos[0].token,
        CssToken::Number { raw, value, is_int: false }
            if raw == "1e400" && *value == max_literal
    ));

    let t_neg = tokenize("-1e400").unwrap();
    assert!(matches!(
        &t_neg[0].token,
        CssToken::Number { raw, value, is_int: false }
            if raw == "-1e400" && *value == -max_literal
    ));

    let t_dim = tokenize("1e400px").unwrap();
    assert!(matches!(
        &t_dim[0].token,
        CssToken::Dimension { raw, value, unit }
            if raw == "1e400" && *value == max_literal && unit == "px"
    ));

    let t_pct = tokenize("1e400%").unwrap();
    assert!(matches!(
        &t_pct[0].token,
        CssToken::Percentage { raw, value }
            if raw == "1e400" && *value == max_literal
    ));

    let t_int = tokenize(&big_int).unwrap();
    assert!(matches!(
        &t_int[0].token,
        CssToken::Number { raw, value, is_int: true }
            if raw == &big_int && *value == max_literal
    ));

    let t_neg_int = tokenize(&neg_big_int).unwrap();
    assert!(matches!(
        &t_neg_int[0].token,
        CssToken::Number { raw, value, is_int: true }
            if raw == &neg_big_int && *value == -max_literal
    ));

    // Exact clamp boundary: `1e38` stays exact, while `1e39`, `-1e39`, `1e50`, `1e308` saturate to `±f32::MAX`.
    let t_in_range = tokenize("1e38").unwrap();
    assert!(matches!(
        &t_in_range[0].token,
        CssToken::Number { raw, value, is_int: false }
            if raw == "1e38" && *value == 1e38
    ));
    for (src, expected) in [
        ("1e39", max_literal),
        ("-1e39", -max_literal),
        ("1e50", max_literal),
        ("1e308", max_literal),
    ] {
        let toks = tokenize(src).unwrap();
        assert!(matches!(
            &toks[0].token,
            CssToken::Number { raw, value, is_int: false }
                if raw == src && *value == expected
        ));
    }

    // Full `f64` significand precision is preserved inside `[-f32::MAX, +f32::MAX]`.
    let t_precise = tokenize("1000000000000050").unwrap();
    assert!(matches!(
        &t_precise[0].token,
        CssToken::Number { raw, value, is_int: true }
            if raw == "1000000000000050" && *value == 1_000_000_000_000_050.0
    ));

    assert_eq!(consume_first_attr_number("1e400"), Some(max_literal));
    assert_eq!(consume_first_attr_number("-1e400"), Some(-max_literal));
    assert_eq!(consume_first_attr_number("1e39"), Some(max_literal));
    assert_eq!(consume_first_attr_number("1e38"), Some(1e38));
    assert_eq!(consume_first_attr_number(&big_int), Some(max_literal));
}

#[test]
fn property_duplicate_syntax_descriptor_strict_and_tolerant_parity() {
    use crate::parser::{
        parse_property_descriptors_full_cascade, parse_property_descriptors_strict,
    };

    type DescSlice<'a> = &'a [(&'a str, &'a str)];

    let invalid_cases: &[(&str, DescSlice<'_>)] = &[
        (
            "@property --p { syntax: \"<bogus>\"; syntax: \"*\"; inherits: false; }",
            &[
                ("syntax", "\"<bogus>\""),
                ("syntax", "\"*\""),
                ("inherits", "false"),
            ],
        ),
        (
            "@property --p { syntax: \"*\"; syntax: \"<bogus>\"; inherits: false; }",
            &[
                ("syntax", "\"*\""),
                ("syntax", "\"<bogus>\""),
                ("inherits", "false"),
            ],
        ),
        (
            "@property --p { syntax: \"\"; syntax: \"*\"; inherits: false; }",
            &[
                ("syntax", "\"\""),
                ("syntax", "\"*\""),
                ("inherits", "false"),
            ],
        ),
    ];
    for (css, descs) in invalid_cases {
        let owned: Vec<(String, String)> = descs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        assert!(
            parse_stylesheet(css, SelectorProfile::Restricted).is_err(),
            "Restricted stylesheet parser must reject invalid duplicate syntax: {css}"
        );
        assert!(
            parse_property_descriptors_strict("--p", &owned).is_err(),
            "strict descriptor parser must reject invalid duplicate syntax: {css}"
        );
    }

    let valid_cases: &[(&str, DescSlice<'_>, &str)] = &[
        (
            "@property --p { syntax: \"<length>\"; syntax: \"*\"; inherits: false; }",
            &[
                ("syntax", "\"<length>\""),
                ("syntax", "\"*\""),
                ("inherits", "false"),
            ],
            "*",
        ),
        (
            "@property --p { syntax: \"<length>\"; inherits: false; initial-value: 1rem; initial-value: 0px; }",
            &[
                ("syntax", "\"<length>\""),
                ("inherits", "false"),
                ("initial-value", "1rem"),
                ("initial-value", "0px"),
            ],
            "<length>",
        ),
    ];
    for (css, descs, expected_syntax) in valid_cases {
        let owned: Vec<(String, String)> = descs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let sheet = parse_stylesheet(css, SelectorProfile::Restricted)
            .expect("valid duplicate property descriptors must parse");
        let [ParsedRule::Property { rule, .. }] = sheet.rules.as_slice() else {
            panic!("expected single @property rule");
        };
        let strict =
            parse_property_descriptors_strict("--p", &owned).expect("strict descriptors match");
        assert_eq!(rule.syntax.as_deref(), Some(*expected_syntax));
        assert_eq!(strict.syntax.as_deref(), Some(*expected_syntax));
    }

    // FullCascade tolerant recovery must preserve the valid `syntax` in both descriptor orders.
    let recovery_cases: &[(&str, DescSlice<'_>)] = &[
        (
            "@property --p { syntax: \"<bogus>\"; syntax: \"<color>\"; inherits: false; initial-value: green; }",
            &[
                ("syntax", "\"<bogus>\""),
                ("syntax", "\"<color>\""),
                ("inherits", "false"),
                ("initial-value", "green"),
            ],
        ),
        (
            "@property --p { syntax: \"<color>\"; syntax: \"<bogus>\"; inherits: false; initial-value: green; }",
            &[
                ("syntax", "\"<color>\""),
                ("syntax", "\"<bogus>\""),
                ("inherits", "false"),
                ("initial-value", "green"),
            ],
        ),
    ];
    for (css, descs) in recovery_cases {
        let owned: Vec<(String, String)> = descs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade)
            .expect("FullCascade recovery must keep valid syntax");
        let [ParsedRule::Property { rule, .. }] = sheet.rules.as_slice() else {
            panic!("expected single @property rule");
        };
        let full = parse_property_descriptors_full_cascade("--p", &owned)
            .expect("full cascade parse")
            .expect("valid syntax recovered");
        assert_eq!(rule.syntax.as_deref(), Some("<color>"));
        assert_eq!(full.syntax.as_deref(), Some("<color>"));
    }
}

#[test]
fn supports_preserves_long_whitespace_and_comment_spans_without_breaking_short_comments() {
    use crate::at_rule::{SupportsCondition, parse_supports_condition};

    let spaces = " ".repeat(66_000);
    let comment = format!("/*{}*/", "a".repeat(66_000));
    let long_queries = [
        format!("(transition-timing-function: cubic-bezier(0.1, 0.2, 0.3, 0.4{spaces}))"),
        format!("(width: var(--x,{spaces}1px))"),
        format!("(width: var(--x, {comment} 1px))"),
        format!("(--x: 1px{spaces}2px)"),
        format!("(--x: 1px {comment} 2px)"),
    ];
    for profile in [SelectorProfile::Restricted, SelectorProfile::FullCascade] {
        for q in &long_queries {
            let cond = parse_supports_condition(q, profile).expect("supports query must parse");
            let SupportsCondition::Declaration { ref value, .. } = cond else {
                panic!("expected declaration condition");
            };
            assert!(
                value.len() > 65_536,
                "long @supports value must retain raw byte length > 65536 (got {})",
                value.len()
            );
        }
    }

    // Leading spaces before a short token still trim to a short value, and short comment separation stays intact.
    let leading = format!("(--x:{spaces}1px)");
    let leading_cond = parse_supports_condition(&leading, SelectorProfile::Restricted).unwrap();
    let SupportsCondition::Declaration { ref value, .. } = leading_cond else {
        panic!("expected declaration");
    };
    assert!(value.len() <= 512);
    assert_eq!(
        parse_supports_condition("(display: fl/*x*/ex)", SelectorProfile::Restricted).unwrap(),
        SupportsCondition::Declaration {
            property: "display".to_owned(),
            value: "fl/**/ex".to_owned(),
        }
    );
}
