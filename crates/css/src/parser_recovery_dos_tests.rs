//! 解析器条件共享、数学表达式运算符上界与 `FullCascade` `@property`/`@keyframes` 容错回归测试。

use std::sync::Arc;

use crate::at_rule::{
    MAX_KEYFRAME_STOPS, MAX_MEDIA_QUERIES_PER_LIST, parse_container_query, parse_media_query_list,
};
use crate::parser::{ParsedRule, parse_inline_style, parse_stylesheet};
use crate::selector::SelectorProfile;

#[test]
fn nested_conditions_and_layer_decls_share_arc_pointers_and_bound_media_lists() {
    let outer_queries = vec!["screen"; MAX_MEDIA_QUERIES_PER_LIST].join(", ");
    let mut inner = String::new();
    for i in 0..200 {
        inner.push_str(&format!(
            "@media (min-width: {i}px) {{ .c{i} {{ color: red; }} }}"
        ));
    }
    let css = format!("@media {outer_queries} {{ {inner} }}");
    let sheet = parse_stylesheet(&css, SelectorProfile::FullCascade).expect("bounded media list");
    assert_eq!(sheet.rules.len(), 200);
    let first_outer = match &sheet.rules[0] {
        ParsedRule::Style { conditions, .. } => Arc::clone(&conditions[0]),
        _ => panic!("expected style rule"),
    };
    for rule in &sheet.rules[1..] {
        let ParsedRule::Style { conditions, .. } = rule else {
            panic!("expected style rule");
        };
        assert!(
            Arc::ptr_eq(&first_outer, &conditions[0]),
            "nested sibling blocks must share the outer RuleCondition Arc without deep cloning"
        );
    }

    // 超过 MAX_MEDIA_QUERIES_PER_LIST 的逗号媒体列表必须被拒绝。
    let too_many = vec!["screen"; MAX_MEDIA_QUERIES_PER_LIST + 1].join(", ");
    assert!(parse_media_query_list(&too_many, SelectorProfile::Restricted).is_err());
    assert!(parse_media_query_list(&too_many, SelectorProfile::FullCascade).is_err());

    // 同一 `@media` 下大量 `@layer` 声明应 O(1) 共享文档级条件切片，无二次方退化。
    let layers = (0..5_000)
        .map(|i| format!("l{i:04}"))
        .collect::<Vec<_>>()
        .join(", ");
    let layer_css = format!("@media (min-width: 1px) {{ @layer {layers}; }}");
    let layer_sheet = parse_stylesheet(&layer_css, SelectorProfile::FullCascade).unwrap();
    assert_eq!(layer_sheet.layer_decls.len(), 5_000);
    let first_conds = &layer_sheet.layer_decls[0].conditions;
    assert!(Arc::ptr_eq(
        first_conds,
        &layer_sheet.layer_decls[4_999].conditions
    ));
}

#[test]
fn media_and_container_queries_share_operator_budget_across_nested_parens() {
    // 4 层嵌套括号，每层 20 次 `and` => 总计 > 64 次逻辑运算，必须被共享预算拒绝。
    let branch = vec!["(width > 1px)"; 21].join(" and ");
    let media_nested = format!("({branch}) and ({branch}) and ({branch}) and ({branch})");
    assert!(parse_media_query_list(&media_nested, SelectorProfile::FullCascade).is_err());

    let cq_nested = format!("({branch}) and ({branch}) and ({branch}) and ({branch})");
    assert!(parse_container_query(&cq_nested, SelectorProfile::FullCascade).is_err());

    // 未超限时保持正常解析。
    let ok_branch = ["(width > 1px)"; 5].join(" and ");
    let ok_nested = format!("({ok_branch}) and ({ok_branch})");
    assert!(parse_media_query_list(&ok_nested, SelectorProfile::FullCascade).is_ok());
    assert!(parse_container_query(&ok_nested, SelectorProfile::FullCascade).is_ok());
}

#[test]
fn calc_shares_operator_budget_across_parens_and_caps_variadic_math_args() {
    let mut expr = "1px".to_owned();
    for _ in 0..8 {
        expr = format!("({expr}{})", " + 1px".repeat(12));
    }
    assert!(
        parse_inline_style(&format!("width: calc({expr});")).is_err(),
        "nested parenthesized calc() must share total MAX_CALC_OPS across paren levels"
    );

    let many_args = vec!["1px"; 65].join(", ");
    assert!(parse_inline_style(&format!("width: min({many_args});")).is_err());
    assert!(parse_inline_style(&format!("width: max({many_args});")).is_err());
    assert!(parse_inline_style(&format!("width: hypot({many_args});")).is_err());

    let ok_args = ["1px"; 8].join(", ");
    assert!(parse_inline_style(&format!("width: min({ok_args});")).is_ok());
    assert!(parse_inline_style(&format!("width: max({ok_args});")).is_ok());
    assert!(parse_inline_style(&format!("width: hypot({ok_args});")).is_ok());
}

#[test]
fn full_cascade_property_and_keyframes_recover_invalid_decls_while_restricted_stays_strict() {
    // 1. `@property` 在 FullCascade 下忽略单条含 `!important` / 杂散 `!` / 无效 syntax 的描述符。
    let prop_css = r#"
        @property --p1 { syntax: "<color>"; inherits: false; initial-value: green; foo: bar !important; }
        @property --p2 { syntax: "<color>"; inherits: false; initial-value: blue; initial-value: green !important; }
        @property --p3 { syntax: "<color>"; inherits: false; initial-value: green; foo: bar !baz; }
        @property --p4 { syntax: "<color>"; syntax: "<bogus>"; inherits: false; initial-value: green; }
        @property --p5 { syntax: "*"; inherits: false; initial-value: red !important; }
        @property --p6 { syntax: "<color>"; inherits: false; initial-value: red; initial-value: notacolor; }
    "#;
    let sheet = parse_stylesheet(prop_css, SelectorProfile::FullCascade).unwrap();
    let props: Vec<_> = sheet
        .rules
        .iter()
        .filter_map(|r| match r {
            ParsedRule::Property { rule, .. } => Some(rule),
            _ => None,
        })
        .collect();
    assert_eq!(props.len(), 6);
    assert_eq!(props[0].name, "--p1");
    assert_eq!(props[0].initial_value.as_deref(), Some("green"));
    assert_eq!(props[1].name, "--p2");
    assert_eq!(props[1].initial_value.as_deref(), Some("blue"));
    assert_eq!(props[2].name, "--p3");
    assert_eq!(props[2].initial_value.as_deref(), Some("green"));
    assert_eq!(props[3].name, "--p4");
    assert_eq!(props[3].syntax.as_deref(), Some("<color>"));
    assert_eq!(props[4].name, "--p5");
    assert_eq!(props[4].initial_value, None);
    assert_eq!(props[5].name, "--p6");
    assert_eq!(props[5].initial_value.as_deref(), Some("notacolor"));

    // 2. `@keyframes` 在 FullCascade 下忽略单条 `!important`/畸形声明及无效停点，保留有效停点与声明。
    let kf_css = r#"
        @keyframes fade {
            from { opacity: 0.25; color: red !important; bogus-no-colon; }
            badstop { opacity: 0.5; }
            to { opacity: 0.75; }
        }
    "#;
    let kf_sheet = parse_stylesheet(kf_css, SelectorProfile::FullCascade).unwrap();
    assert_eq!(kf_sheet.rules.len(), 1);
    let ParsedRule::Keyframes { rule: kf, .. } = &kf_sheet.rules[0] else {
        panic!("expected keyframes rule");
    };
    assert_eq!(kf.stops.len(), 2);
    assert_eq!(kf.stops[0].offsets, vec![0.0]);
    assert_eq!(kf.stops[0].declarations.len(), 1);
    assert_eq!(kf.stops[0].declarations[0].0, "opacity");
    assert_eq!(kf.stops[1].offsets, vec![100.0]);
    assert_eq!(kf.stops[1].declarations.len(), 1);

    // 3. `FullCascade` 下超量无效停点仍受 MAX_KEYFRAME_STOPS 上限约束。
    let too_many_bad_stops = format!(
        "@keyframes flood {{ {} }}",
        "badstop { opacity: 1; } ".repeat(MAX_KEYFRAME_STOPS + 1)
    );
    assert!(parse_stylesheet(&too_many_bad_stops, SelectorProfile::FullCascade).is_err());

    // 4. `Restricted` 档位仍保持严格报错。
    assert!(
        parse_stylesheet(
            r#"@property --p { syntax: "<color>"; inherits: false; initial-value: green; foo: bar !important; }"#,
            SelectorProfile::Restricted,
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@keyframes fade { from { opacity: 0.25; color: red !important; } }",
            SelectorProfile::Restricted,
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@keyframes fade { badstop { opacity: 0.5; } }",
            SelectorProfile::Restricted,
        )
        .is_err()
    );
}
