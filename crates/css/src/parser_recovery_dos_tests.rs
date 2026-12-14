//! 解析器条件共享、数学表达式运算符上界与 `FullCascade` `@property`/`@keyframes` 容错回归测试。

use std::sync::Arc;

use crate::at_rule::{
    ContainerCondition, ContainerFeature, MAX_KEYFRAME_STOPS, MAX_MEDIA_QUERIES_PER_LIST,
    StyleCondition, StyleFeature, parse_container_query, parse_media_query_list,
};
use crate::parser::{
    ParsedRule, parse_inline_style, parse_inline_style_full_cascade, parse_stylesheet,
};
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

#[test]
fn property_full_cascade_preserves_substitution_descriptors_and_recovers_malformed_delimiters() {
    // 1. `FullCascade` 下合法的 `var()`/`attr()` 描述符必须覆盖先前 `initial-value`，交由规则级校验使其失效。
    let var_overwrite = parse_stylesheet(
        r#"
            @property --p1 { syntax: "<color>"; inherits: true; initial-value: green; initial-value: var(--x); }
            @property --p2 { syntax: "<color>"; inherits: true; initial-value: green; initial-value: attr(data-x); }
            @property --p3 { syntax: "*"; inherits: false; initial-value: var(--x, ); }
            @property --p4 { syntax: "<color>"; inherits: true; initial-value: var(--x); initial-value: green; }
        "#,
        SelectorProfile::FullCascade,
    )
    .expect("FullCascade preserves substitution initial-value descriptors");
    assert_eq!(var_overwrite.rules.len(), 4);
    let init_of = |idx: usize| -> Option<&str> {
        let ParsedRule::Property { rule, .. } = &var_overwrite.rules[idx] else {
            panic!("expected property rule at {idx}");
        };
        rule.initial_value.as_deref()
    };
    assert_eq!(init_of(0), Some("var(--x)"));
    assert_eq!(init_of(1), Some("attr(data-x)"));
    assert_eq!(init_of(2), Some("var(--x, )"));
    assert_eq!(init_of(3), Some("green"));

    // 2. 畸形 `var()`/`attr()`、含 `!important` 或孤立闭括号 `)` / `]` 仅丢弃该描述符，保留先前有效 `initial-value`。
    let recover_sheet = parse_stylesheet(
        r#"
            @property --r1 { syntax: "<color>"; inherits: false; initial-value: green; initial-value: var(); }
            @property --r2 { syntax: "<color>"; inherits: false; initial-value: green; initial-value: attr(); }
            @property --r3 { syntax: "<color>"; inherits: false; initial-value: green; initial-value: var(--x, red !important); }
            @property --r4 { syntax: "<color>"; inherits: false; initial-value: green; initial-value: ); }
            @property --r5 { syntax: "<color>"; inherits: false; initial-value: green; foo: ]; }
            @property --r6 { syntax: "<color>"; inherits: false; initial-value: green; initial-value: red !important; }
        "#,
        SelectorProfile::FullCascade,
    )
    .expect("FullCascade recovers malformed @property descriptors");
    assert_eq!(recover_sheet.rules.len(), 6);
    for idx in 0..6 {
        let ParsedRule::Property { rule, .. } = &recover_sheet.rules[idx] else {
            panic!("expected property rule at {idx}");
        };
        assert_eq!(
            rule.initial_value.as_deref(),
            Some("green"),
            "descriptor recovery failed at rule {idx}"
        );
    }

    // 3. `@keyframes` 块内孤立闭括号仅丢弃该条声明，其余合法声明保留。
    let kf = parse_stylesheet(
        "@keyframes kf1 { from { color: red; width: ); padding-top: 7px; } }",
        SelectorProfile::FullCascade,
    )
    .expect("FullCascade keyframes recovers past unmatched closing delimiter");
    assert_eq!(kf.rules.len(), 1);
    let ParsedRule::Keyframes { rule, .. } = &kf.rules[0] else {
        panic!("expected keyframes rule");
    };
    assert_eq!(rule.stops.len(), 1);
    let props: Vec<&str> = rule.stops[0]
        .declarations
        .iter()
        .map(|(p, _, _)| p.as_str())
        .collect();
    assert_eq!(props, vec!["color", "padding-top"]);

    // 4. `Restricted` 仍严格拒绝 `initial-value: var(--x)` 与孤立闭括号。
    assert!(
        parse_stylesheet(
            r#"@property --p { syntax: "<color>"; inherits: false; initial-value: var(--x); }"#,
            SelectorProfile::Restricted,
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@keyframes kf1 { from { color: red; width: ); } }",
            SelectorProfile::Restricted,
        )
        .is_err()
    );
}

#[test]
fn full_cascade_recovers_balanced_braces_in_property_and_keyframes_and_bounds_depth() {
    // 1. `@property` 内顶层配对 `{ ... }` 语句在 `FullCascade` 下按 `;` 边界丢弃，不中止整张样式表。
    let sheet = parse_stylesheet(
        r#"
            @property --p1 { syntax: "<color>"; inherits: false; initial-value: red; foo: { bar: 1; }; }
            @property --p2 { syntax: "<color>"; inherits: false; initial-value: red; .nested { color: blue; } }
            @property --p5 { syntax: "<color>"; inherits: false; foo: { bar: 1; }; initial-value: green; }
            @property --p6 { syntax: "<color>"; .nested { syntax: "<length>"; } inherits: false; initial-value: purple; }
            @property --p8 { syntax: "<color>"; inherits: false; initial-value: red; foo: { bar: 1; } initial-value: yellow; }
        "#,
        SelectorProfile::FullCascade,
    )
    .expect("FullCascade recovers balanced brace statements inside @property");
    let props: Vec<(&str, Option<&str>)> = sheet
        .rules
        .iter()
        .filter_map(|r| match r {
            ParsedRule::Property { rule, .. } => {
                Some((rule.name.as_str(), rule.initial_value.as_deref()))
            }
            _ => None,
        })
        .collect();
    // `--p6` 缺少 `}` 后的 `;`，`inherits: false;` 随 `.nested { ... }` 一并被吃掉导致注册失效；
    // `--p8` 同理将 `initial-value: yellow;` 随 `foo: { ... }` 吃掉，保留先前有效 `red`。
    assert_eq!(
        props,
        vec![
            ("--p1", Some("red")),
            ("--p2", Some("red")),
            ("--p5", Some("green")),
            ("--p8", Some("red")),
        ]
    );

    // 2. `@keyframes` 停点块内的配对 `{ ... }` 语句同样按分号边界恢复。
    let kf_sheet = parse_stylesheet(
        r#"
            @keyframes kf1 { from { opacity: 0; foo: { bar: 1; }; color: blue; } to { opacity: 1; } }
            @keyframes kf2 { from { opacity: 0; .nested { color: red; } color: blue; } }
        "#,
        SelectorProfile::FullCascade,
    )
    .expect("FullCascade recovers balanced brace statements inside @keyframes");
    assert_eq!(kf_sheet.rules.len(), 2);
    let stop0_props = |idx: usize| -> Vec<&str> {
        let ParsedRule::Keyframes { rule, .. } = &kf_sheet.rules[idx] else {
            panic!("expected keyframes rule at {idx}");
        };
        rule.stops[0]
            .declarations
            .iter()
            .map(|(p, _, _)| p.as_str())
            .collect()
    };
    assert_eq!(stop0_props(0), vec!["opacity", "color"]);
    assert_eq!(stop0_props(1), vec!["opacity"]);

    // 3. 超过 `MAX_VALUE_DEPTH` 的深层 `{ ... }` 嵌套在容错块内仍触发硬深度上限报错。
    let deep = format!(
        r#"@property --deep {{ syntax: "<color>"; inherits: false; initial-value: red; foo: {}{}; }}"#,
        "{".repeat(70),
        "}".repeat(70)
    );
    let err = parse_stylesheet(&deep, SelectorProfile::FullCascade).unwrap_err();
    assert!(
        err.message().contains("exceeds maximum"),
        "expected hard nesting depth error, got {err}"
    );

    // 4. `Restricted` 档仍严格拒绝声明块内的 `{ ... }`。
    assert!(
        parse_stylesheet(
            r#"@property --p { syntax: "<color>"; inherits: false; initial-value: red; foo: { bar: 1; }; }"#,
            SelectorProfile::Restricted,
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            "@keyframes kf1 { from { opacity: 0; foo: { bar: 1; }; } }",
            SelectorProfile::Restricted,
        )
        .is_err()
    );
}

#[test]
fn full_cascade_recovers_malformed_keyframes_headers_and_trailing_garbage() {
    let malformed = [
        "@keyframes { from { opacity: 0; } }",
        "@keyframes 123 { from { opacity: 0; } }",
        "@keyframes a b { from { opacity: 0; } }",
        "@keyframes none { from { opacity: 0; } }",
        "@keyframes initial { from { opacity: 0; } }",
        r#"@keyframes "" { from { opacity: 0; } }"#,
        "@keyframes ;",
        "@keyframes foo;",
    ];
    for header in malformed {
        let css = format!("{header} .ok {{ color: green; }}");
        let parsed = parse_stylesheet(&css, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("FullCascade should recover past `{header}`: {e}"));
        assert_eq!(
            parsed.rules.len(),
            1,
            "malformed `{header}` should be dropped leaving only `.ok`"
        );
        assert!(matches!(parsed.rules[0], ParsedRule::Style { .. }));

        assert!(
            parse_stylesheet(&css, SelectorProfile::Restricted).is_err(),
            "Restricted profile must still reject `{header}`"
        );
    }

    // 带引号的 `"none"` 与带尾部垃圾的 `kf5` 均在 `FullCascade` 下保留合法停点及后续规则。
    let sheet = parse_stylesheet(
        r#"
            @keyframes "none" { from { opacity: 0; } }
            @keyframes kf5 { from { opacity: 0; } trailing garbage }
            .ok { color: green; }
        "#,
        SelectorProfile::FullCascade,
    )
    .expect("quoted none keyframes and trailing garbage recovery");
    assert_eq!(sheet.rules.len(), 3);
    let ParsedRule::Keyframes { rule: quoted, .. } = &sheet.rules[0] else {
        panic!("expected quoted keyframes");
    };
    assert_eq!(quoted.name, "none");
    let ParsedRule::Keyframes { rule: kf5, .. } = &sheet.rules[1] else {
        panic!("expected kf5 keyframes");
    };
    assert_eq!(kf5.stops.len(), 1);
    assert!(matches!(sheet.rules[2], ParsedRule::Style { .. }));
}

#[test]
fn full_cascade_recovers_braces_in_parens_and_stray_delims_in_keyframes_property_media_and_style() {
    // 1. `@keyframes` 停点前奏含孤立 `)`/`]` 仅跳过坏停点，保留后续 `to`。
    for css in [
        "@keyframes kf { from { opacity: 0; } bad) { opacity: 0.5; } to { opacity: 1; } }",
        "@keyframes kf { from { opacity: 0; } bad] { opacity: 0.5; } to { opacity: 1; } }",
        "@keyframes kf { from { opacity: 0; } ) { opacity: 0.5; } to { opacity: 1; } }",
    ] {
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
        assert_eq!(sheet.rules.len(), 1);
        let ParsedRule::Keyframes { rule, .. } = &sheet.rules[0] else {
            panic!("expected keyframes");
        };
        assert_eq!(
            rule.stops.len(),
            2,
            "must retain both from and to for `{css}`"
        );
        assert_eq!(rule.stops[0].offsets, vec![0.0]);
        assert_eq!(rule.stops[1].offsets, vec![100.0]);
    }

    // 2. `(...)`/`[...]` 内嵌的 `}` 不得提前关闭外层 `{ ... }` 块（CSS Syntax 3 简单块匹配）。
    let kf_inner = parse_stylesheet(
        "@keyframes kf { from { opacity: 0; --x: ( } ); } to { opacity: 1; } }",
        SelectorProfile::FullCascade,
    )
    .expect("brace inside parens must not close keyframe block");
    let ParsedRule::Keyframes { rule: kf_r, .. } = &kf_inner.rules[0] else {
        panic!("expected keyframes");
    };
    assert_eq!(kf_r.stops.len(), 2);
    assert_eq!(kf_r.stops[0].declarations.len(), 1);
    assert_eq!(kf_r.stops[0].declarations[0].0, "opacity");

    // 3. `@keyframes`/`@property`/`@media` 畸形前奏（含孤立 `)`）仅丢弃该规则，保留后续规则。
    for css in [
        "@keyframes bad) { from { opacity: 0; } } #r1 { color: rgb(1, 2, 3); }",
        r#"@property --bad) { syntax: "<color>"; inherits: false; initial-value: red; } #r1 { color: rgb(1, 2, 3); }"#,
        "@media (min-width: 1px)) { #m1 { color: red; } } #r1 { color: rgb(1, 2, 3); }",
        "@media ) { #m1 { color: red; } } #r1 { color: rgb(1, 2, 3); }",
    ] {
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("FullCascade should recover `{css}`: {e}"));
        assert_eq!(sheet.rules.len(), 1, "only #r1 should survive for `{css}`");
        assert!(matches!(sheet.rules[0], ParsedRule::Style { .. }));
    }

    // 4. `StyleFullCascade` 样式块与内联样式对孤立闭括号、`( } )`、`foo: { bar: 1; };` 及顶层尾部垃圾逐条恢复。
    let style_sheet = parse_stylesheet(
        "#d1 { color: rgb(1, 2, 3); width: 1px); height: 20px; }
         #d2 { --x: ( } ); color: rgb(4, 5, 6); }
         #d3 { color: rgb(7, 8, 9); foo: { bar: 1; }; padding-top: 9px; }
         trailing garbage",
        SelectorProfile::FullCascade,
    )
    .expect("FullCascade style block and trailing garbage recovery");
    assert_eq!(style_sheet.rules.len(), 3);
    let props_of = |idx: usize| -> Vec<&str> {
        let ParsedRule::Style { declarations, .. } = &style_sheet.rules[idx] else {
            panic!("expected style rule {idx}");
        };
        declarations.iter().map(|d| d.property.as_str()).collect()
    };
    assert_eq!(props_of(0), vec!["color", "height"]);
    assert_eq!(props_of(1), vec!["color"]);
    assert_eq!(props_of(2), vec!["color", "padding-top"]);

    let inline_decls = parse_inline_style_full_cascade(
        "color: rgb(1, 2, 3); width: ); foo: { bar: 1; }; padding-top: 7px;",
    )
    .expect("FullCascade inline recovery");
    let inline_props: Vec<&str> = inline_decls.iter().map(|d| d.property.as_str()).collect();
    assert_eq!(inline_props, vec!["color", "padding-top"]);

    // 5. `Restricted` 与未闭合 `{` / 深度硬上限仍严格返回 `Err`。
    assert!(
        parse_stylesheet(
            ".a { color: red; width: 1px); height: 2px; }",
            SelectorProfile::Restricted,
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            ".a { color: red; } trailing garbage",
            SelectorProfile::Restricted,
        )
        .is_err()
    );
    let eof_block =
        parse_stylesheet(".a { color: red;", SelectorProfile::FullCascade).expect("EOF auto-close");
    assert_eq!(eof_block.rules.len(), 1);
    assert!(
        parse_stylesheet(".a { color: red;", SelectorProfile::Restricted)
            .unwrap_err()
            .message()
            .contains("unterminated")
    );
}

#[test]
fn full_cascade_recovers_style_block_braces_minified_colons_and_nested_at_rules() {
    // 1. 样式块内非自定义属性遇到顶层 `{ ... }` 时按 CSS Syntax 3 在闭合 `}` 结束当前项（无需尾随 `;`），
    //    不吞掉后续声明或嵌套规则；自定义属性与括号内 `{ ... }` 仍继续扫描至顶层 `;`。
    let css = r#"
        #r1 { color: rgb(1, 2, 3); foo: { bar: 1; } padding-top: 9px; }
        #r2 { color: rgb(1, 2, 3); foo: 1px { bar: 1; } padding-top: 9px; }
        #r3 { color: rgb(1, 2, 3); foo: { bar: 1; } .c { padding-top: 9px; } color: rgb(4, 5, 6); }
        #c1 { color: rgb(1, 2, 3); --x: { bar: 1; } padding-top: 9px; }
        #p1 { color: rgb(1, 2, 3); foo: ({ bar: 1; }) padding-top: 9px; }
        #m1 { color: rgb(1, 2, 3); color:rgb(9,9,9) { bar: 1; }; padding-top: 9px; }
        #m2 { color: rgb(1, 2, 3); foo:1px { bar: 1; } padding-top: 9px; }
        #m3 { color: rgb(1, 2, 3); foo:#fff { bar: 1; } padding-top: 9px; }
        #ok { color: rgb(1, 2, 3); span:first-child { padding-top: 9px; } margin-top: 7px; }
    "#;
    let sheet = parse_stylesheet(css, SelectorProfile::FullCascade)
        .expect("FullCascade style block brace and minified colon recovery");
    let props_for_id = |target: &str| -> Vec<String> {
        let mut out = Vec::new();
        for r in &sheet.rules {
            if let ParsedRule::Style {
                selector,
                declarations,
                ..
            } = r
                && selector.selectors.iter().any(|c| {
                    c.tail.is_empty()
                        && c.head.simples.iter().any(|s| {
                            matches!(s, crate::selector::SimpleSelector::Id(id) if id == target)
                        })
                })
            {
                for d in declarations {
                    out.push(d.property.clone());
                }
            }
        }
        out
    };
    assert_eq!(props_for_id("r1"), vec!["color", "padding-top"]);
    assert_eq!(props_for_id("r2"), vec!["color", "padding-top"]);
    assert_eq!(props_for_id("r3"), vec!["color", "color"]);
    assert!(
        sheet.rules.iter().any(|r| matches!(
            r,
            ParsedRule::Style { selector, declarations, .. }
                if !selector.selectors[0].tail.is_empty()
                    && declarations.iter().any(|d| d.property == "padding-top")
        )),
        "nested `.c` rule after `foo: {{ bar: 1; }}` must survive"
    );
    assert_eq!(props_for_id("c1"), vec!["color", "--x"]);
    assert_eq!(props_for_id("p1"), vec!["color"]);
    assert_eq!(props_for_id("m1"), vec!["color", "padding-top"]);
    assert_eq!(props_for_id("m2"), vec!["color", "padding-top"]);
    assert_eq!(props_for_id("m3"), vec!["color", "padding-top"]);
    assert_eq!(props_for_id("ok"), vec!["color", "margin-top"]);

    // 2. 样式块内嵌套 `@media`/`@container`/`@supports`/`@starting-style`/`@layer`/未知 at-rule 畸形或无块时单条恢复。
    let nested_at_css = r#"
        #n1 { color: rgb(1, 2, 3); @media ) { color: red; } height: 20px; }
        #n2 { color: rgb(1, 2, 3); @media (min-width: 1px); height: 20px; }
        #n3 { color: rgb(1, 2, 3); @container ) { color: red; } height: 20px; }
        #n4 { color: rgb(1, 2, 3); @supports ) { color: red; } height: 20px; }
        #n5 { color: rgb(1, 2, 3); @supports (foo ] bar) { color: red; } height: 20px; }
        #n6 { color: rgb(1, 2, 3); padding-top: 5px; @media (min-width: 1px) }
    "#;
    let nested_sheet = parse_stylesheet(nested_at_css, SelectorProfile::FullCascade)
        .expect("FullCascade nested at-rule recovery");
    assert_eq!(nested_sheet.rules.len(), 6);
    for (idx, expected) in [
        (0, vec!["color", "height"]),
        (1, vec!["color", "height"]),
        (2, vec!["color", "height"]),
        (3, vec!["color", "height"]),
        (4, vec!["color", "height"]),
        (5, vec!["color", "padding-top"]),
    ] {
        let ParsedRule::Style { declarations, .. } = &nested_sheet.rules[idx] else {
            panic!("expected rule {idx}");
        };
        let got: Vec<&str> = declarations.iter().map(|d| d.property.as_str()).collect();
        assert_eq!(got, expected, "nested at-rule case #{idx}");
    }
}

#[test]
fn full_cascade_recovers_top_level_invalid_selectors_and_unknown_at_rules() {
    let css = r#"
        bad) { color: red; }
        ??? { color: red; }
        .a, { color: red; }
        @unknown-foo bar { .z { color: red; } }
        @starting-style extra { .z { color: red; } }
        @starting-style;
        @supports (foo ] bar) { .z { color: red; } }
        .ok { color: rgb(0, 128, 0); }
    "#;
    let sheet = parse_stylesheet(css, SelectorProfile::FullCascade)
        .expect("FullCascade drops invalid top-level selectors and unknown at-rules");
    assert_eq!(sheet.rules.len(), 1);
    let ParsedRule::Style {
        selector,
        declarations,
        ..
    } = &sheet.rules[0]
    else {
        panic!("expected surviving `.ok` rule");
    };
    assert_eq!(selector.selectors.len(), 1);
    assert_eq!(declarations.len(), 1);
    assert_eq!(declarations[0].property, "color");

    // Restricted 档继续对非法选择器、未知 at-rule 与畸形 `@starting-style` 严格报错。
    for bad in [
        "bad) { color: red; } .ok { color: green; }",
        "@unknown-foo bar { .ok { color: green; } }",
        "@starting-style extra { .ok { color: green; } }",
        "@starting-style; .ok { color: green; }",
    ] {
        assert!(
            parse_stylesheet(bad, SelectorProfile::Restricted).is_err(),
            "Restricted must reject `{bad}`"
        );
    }
}

#[test]
fn full_cascade_qualified_rules_and_keyframes_treat_semicolons_as_prelude_tokens() {
    // 1. 顶层与分组规则列表中的 `;` 不终止限定规则前奏，而会并入前奏直到 `{ ... }` 块结束。
    let empty_cases = [
        ".bad; .good { color: rgb(1, 2, 3); }",
        "; .good { color: rgb(1, 2, 3); }",
        "@media all { .bad; .good { color: rgb(20, 21, 22); } }",
        "; @media all { .good { color: rgb(30, 31, 32); } }",
        ".bad; @media all { .good { color: rgb(30, 31, 32); } }",
        "; @layer a; .good { color: rgb(30, 31, 32); }",
    ];
    for css in empty_cases {
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("FullCascade parse `{css}`: {e}"));
        assert!(
            sheet.rules.is_empty(),
            "expected no surviving rules for `{css}`, got {}",
            sheet.rules.len()
        );
        assert!(
            sheet.layer_decls.is_empty(),
            "stray `;` prelude must not register `@layer` for `{css}`"
        );
    }

    // 2. 紧跟 `}` 的杂散 `;` 吞掉下一条规则（含 `@media`），但后续规则在块闭合后正常恢复。
    for (css, expected_rules) in [
        (
            ".a { color: rgb(4, 5, 6); }; .good { color: rgb(7, 8, 9); }",
            1,
        ),
        (
            ".a { color: rgb(4, 5, 6); }; @media all { .good { color: rgb(30, 31, 32); } }",
            1,
        ),
        (
            "; @media all { .x { color: rgb(1, 1, 1); } } .good { color: rgb(30, 31, 32); }",
            1,
        ),
        (
            ".bad; .good { color: rgb(1, 2, 3); } .after { color: rgb(9, 9, 9); }",
            1,
        ),
        ("@layer a; .good { color: rgb(40, 41, 42); }", 1),
        ("@unknown foo; .good { color: rgb(50, 51, 52); }", 1),
    ] {
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("FullCascade parse `{css}`: {e}"));
        assert_eq!(sheet.rules.len(), expected_rules, "case `{css}`");
    }

    // 3. `@keyframes` 停点列表中 `;` 归入停点前奏，而嵌套未知 at-rule 在其自身 `;` 处终止。
    let kf_css = r#"
        @keyframes k1 { bad; from { opacity: 0; } to { opacity: 1; } }
        @keyframes k2 { ; from { opacity: 0; } to { opacity: 1; } }
        @keyframes k3 { from { opacity: 0; }; to { opacity: 1; } }
        @keyframes k4 { from { opacity: 0; }; @unknown foo; to { opacity: 1; } }
        @keyframes k5 { @unknown foo; from { opacity: 0; } to { opacity: 1; } }
    "#;
    let kf_sheet =
        parse_stylesheet(kf_css, SelectorProfile::FullCascade).expect("keyframes semicolon cases");
    assert_eq!(kf_sheet.rules.len(), 5);
    let stop_offsets: Vec<(&str, Vec<Vec<f64>>)> = kf_sheet
        .rules
        .iter()
        .map(|r| match r {
            ParsedRule::Keyframes { rule: kf, .. } => (
                kf.name.as_str(),
                kf.stops.iter().map(|s| s.offsets.clone()).collect(),
            ),
            other => panic!("expected keyframes rule, got {other:?}"),
        })
        .collect();
    assert_eq!(
        stop_offsets,
        vec![
            ("k1", vec![vec![100.0]]),
            ("k2", vec![vec![100.0]]),
            ("k3", vec![vec![0.0]]),
            ("k4", vec![vec![0.0]]),
            ("k5", vec![vec![0.0], vec![100.0]]),
        ]
    );

    // 4. 样式规则块内部仍允许空声明 `;` 并隔离错误声明。
    let nested_css = r#"
        #p1 { .bad; .good { padding-top: 9px; } color: rgb(1, 2, 3); }
        #p2 { ; color: rgb(1, 2, 3); }
        #p3 { .a { padding-top: 5px; }; .good { padding-top: 9px; } }
    "#;
    let nested_sheet =
        parse_stylesheet(nested_css, SelectorProfile::FullCascade).expect("style-block semicolons");
    assert!(nested_sheet.rules.len() >= 4);

    // 5. Restricted 档下顶层/关键帧杂散 `;` 与 `@keyframes` 内 at-rule 均严格拒绝。
    for bad in [
        "; .good { color: red; }",
        ".a { color: red; }; .b { color: blue; }",
        "@keyframes k { ; from { opacity: 0; } }",
        "@keyframes k { @unknown foo; from { opacity: 0; } }",
    ] {
        assert!(
            parse_stylesheet(bad, SelectorProfile::Restricted).is_err(),
            "Restricted must reject `{bad}`"
        );
    }
}

#[test]
fn style_query_feature_strips_trailing_important_and_marks_malformed_values_unsupported() {
    let parse_single_style = |query: &str| -> StyleFeature {
        let cq = parse_container_query(query, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("expected `{query}` to parse, got {e}"));
        match &cq.condition {
            Some(ContainerCondition::Feature(ContainerFeature::Style(
                StyleCondition::Feature(feat),
            ))) => feat.clone(),
            other => panic!("unexpected AST for `{query}`: {other:?}"),
        }
    };

    // 单个尾部 `!important`（不区分大小写、允许空白与注释）按声明语法剥离。
    for (query, expected_val) in [
        ("style(--x: 1 !important)", "1"),
        ("style(--x: 1 !IMPORTANT)", "1"),
        ("style(--x: 1 ! important)", "1"),
        ("style(--x: 1 /* comment */ !important)", "1"),
        ("style(--unset: initial !important)", "initial"),
        ("style(--empty: !important)", ""),
        ("style(--empty:   !important)", ""),
        ("style(--x: var(--a) !important)", "var(--a)"),
    ] {
        assert_eq!(
            parse_single_style(query),
            StyleFeature::CustomProp {
                name: query
                    .split("--")
                    .nth(1)
                    .and_then(|s| s.split(':').next())
                    .map(|n| format!("--{n}"))
                    .expect("prop name"),
                value: Some(expected_val.to_owned()),
            },
            "query `{query}`"
        );
    }

    // 非法 `<declaration-value>`（双 `!important`、杂散 `!`、顶层 `;`、畸形 `var()`/`attr()`、回退中含 `!`/`;`）
    // 均退化为 `StyleFeature::Unsupported`（三值逻辑 `Unknown`），而非伪装成有效自定义属性值。
    for malformed in [
        "style(--x: 1 !important !important)",
        "style(--x: 1 !foo)",
        "style(--x: 1 !)",
        "style(--x: 1; 2)",
        "style(--x: var())",
        "style(--x: var(foo))",
        "style(--x: var(--a b))",
        "style(--x: attr())",
        "style(--x: attr(data-v foo bar))",
        "style(--x: attr(data-v type(<bogus>)))",
        "style(--x: attr(data-v type(<url>)))",
        "style(--x: var(--missing, 1 !important))",
        "style(--x: var(--missing, 1; 2))",
    ] {
        assert_eq!(
            parse_single_style(malformed),
            StyleFeature::Unsupported,
            "malformed `<style-feature>` must become Unsupported: `{malformed}`"
        );
    }
    assert!(parse_container_query("style(--x: [1))", SelectorProfile::FullCascade).is_err());

    // 超深嵌套声明值在 `style()` 内仍触发硬深度限制错误（不可悄悄吞掉）。
    let deep_val = format!("style(--x: {}1{})", "(".repeat(80), ")".repeat(80));
    let err = parse_container_query(&deep_val, SelectorProfile::FullCascade)
        .expect_err("deeply nested style feature value must fail hard depth bound");
    assert!(
        err.message().contains("maximum depth"),
        "unexpected error: {err}"
    );

    // CSS Syntax 3 输入流预处理：`style(--x: a\0b)` 必须把 NUL 规范化为 U+FFFD，与声明侧保持一致。
    assert_eq!(
        parse_single_style("style(--x: foo\0bar)"),
        StyleFeature::CustomProp {
            name: "--x".to_owned(),
            value: Some("foo\u{FFFD}bar".to_owned()),
        }
    );
}

#[test]
fn full_cascade_recovers_bad_url_bad_string_unterminated_comments_and_cdo_cdc() {
    // 1. bad-url（含转义 `\)`）、自定义属性/回退 bad-url、未闭合注释与未转义换行 bad-string 均按单声明/单规则恢复。
    let css = r#"
        .a { color: rgb(1, 2, 3); }
        .b { background-image: url(bad url); --x: url(a b\)c); order: var(--m, url(bad url)); color: rgb(4, 5, 6); }
        .c { content: "abc
; z-index: 45; }
        .d { color: rgb(7, 8, 9); } /* unterminated trailing comment"#;
    let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).expect("FullCascade bad-url");
    assert_eq!(sheet.rules.len(), 4);
    let props_at = |idx: usize| -> Vec<&str> {
        let ParsedRule::Style { declarations, .. } = &sheet.rules[idx] else {
            panic!("expected style rule at {idx}");
        };
        declarations.iter().map(|d| d.property.as_str()).collect()
    };
    assert_eq!(props_at(0), vec!["color"]);
    assert_eq!(props_at(1), vec!["color"]);
    assert_eq!(props_at(2), vec!["z-index"]);
    assert_eq!(props_at(3), vec!["color"]);

    // 2. inline `style` 容错路径：EOF 处未闭合字符串与 `url(` 自动收口且补齐规范闭合符，未闭合注释忽略至 EOF。
    let inline =
        parse_inline_style_full_cascade("z-index: 53; --s: \"abc").expect("inline eof str");
    assert_eq!(inline.len(), 2);
    assert_eq!(inline[1].property, "--s");
    assert_eq!(inline[1].raw_value, "\"abc\"");
    let inline_url =
        parse_inline_style_full_cascade("z-index: 54; --u: url(a   ").expect("inline eof url");
    assert_eq!(inline_url.len(), 2);
    assert_eq!(inline_url[1].raw_value, "url(\"a\")");
    let inline_cmt =
        parse_inline_style_full_cascade("z-index: 34; /* unterminated").expect("inline eof cmt");
    assert_eq!(inline_cmt.len(), 1);
    assert_eq!(inline_cmt[0].property, "z-index");

    // 3. CDO/CDC (`<!--` / `-->`) 仅在 `FullCascade` 顶层规则列表跳过，嵌套分组、样式块与 `@keyframes` 均不跳过，
    //    且自定义属性值中 `--y: <!--;` / `--x: -->;` / `--w: --->;` 均合法。
    let cdo_top = parse_stylesheet(
        "<!-- .a { z-index: 1; } --> .b { z-index: 2; } <!-- @layer l1; -->",
        SelectorProfile::FullCascade,
    )
    .expect("top-level CDO/CDC");
    assert_eq!(cdo_top.rules.len(), 2);
    assert_eq!(cdo_top.layer_decls.len(), 1);
    let cdo_nested = parse_stylesheet(
        "@media all { <!-- .a { z-index: 1; } .b { z-index: 2; } } \
         #p { <!-- z-index: 1; --> padding-top: 5px; --x: -->; --y: <!--; --w: --->; } \
         @keyframes k { <!-- from { opacity: 0; } 50% { opacity: 0.5; } --> to { opacity: 1; } }",
        SelectorProfile::FullCascade,
    )
    .expect("nested CDO/CDC");
    assert_eq!(cdo_nested.rules.len(), 3);
    let ParsedRule::Style { declarations, .. } = &cdo_nested.rules[1] else {
        panic!("expected #p rule");
    };
    let p_props: Vec<(&str, &str)> = declarations
        .iter()
        .map(|d| (d.property.as_str(), d.raw_value.as_str()))
        .collect();
    assert_eq!(
        p_props,
        vec![("--x", "-->"), ("--y", "<!--"), ("--w", "--->")]
    );
    let ParsedRule::Keyframes { rule: kf, .. } = &cdo_nested.rules[2] else {
        panic!("expected keyframes");
    };
    assert_eq!(kf.stops.len(), 1);
    assert_eq!(kf.stops[0].offsets, vec![50.0]);

    // Restricted 档保持严格报错。
    for bad in [
        ".b { background-image: url(bad url); }",
        ".d { color: red; } /* unterminated",
        "<!-- .a { color: red; } -->",
    ] {
        assert!(
            parse_stylesheet(bad, SelectorProfile::Restricted).is_err(),
            "Restricted must reject `{bad}`"
        );
    }
}

#[test]
fn full_cascade_prelude_tracks_nested_braces_and_degrades_media_query_lists_per_branch() {
    // 1. `take_prelude_and_block` 在 `()`/`[]` 内配对追踪 `{ ... }`，防止前奏内走私规则。
    let smuggle_css = r#"
        @media ( { ) ; #leak1 { z-index: 3; } } ) { #in1 { z-index: 4; } } #after1 { z-index: 5; }
        @unknown ( { ) ; #leak2 { z-index: 3; } } ) ; #after2 { z-index: 5; }
        [ { ] ; #leak3 { z-index: 3; } } ] { #in3 { z-index: 4; } } #after3 { z-index: 5; }
        #nest4 { .bad ( { ) ; & { z-index: 3; } } ) { z-index: 4; } z-index: 7; }
        @keyframes k { ( { ) ; from { opacity: 0; } } ) { opacity: 0.2; } to { opacity: 1; } }
    "#;
    let sheet = parse_stylesheet(smuggle_css, SelectorProfile::FullCascade).expect("smuggle");
    // 存活规则仅应为 #after1、#after2、#after3、#nest4 (z-index: 7) 与 @keyframes k (仅 100%)。
    assert_eq!(sheet.rules.len(), 5);
    let ParsedRule::Style { declarations, .. } = &sheet.rules[3] else {
        panic!("expected #nest4");
    };
    assert_eq!(declarations.len(), 1);
    assert_eq!(declarations[0].property, "z-index");
    assert_eq!(declarations[0].raw_value, "7");
    let ParsedRule::Keyframes { rule: kf, .. } = &sheet.rules[4] else {
        panic!("expected keyframes");
    };
    assert_eq!(kf.stops.len(), 1);
    assert_eq!(kf.stops[0].offsets, vec![100.0]);

    // 2. W3C Media Queries 4：空 `@media { ... }` 合法恒真；逗号列表逐分支降级 `not all`；全无效非空列表跳过整块。
    let mq_css = r#"
        @media { #m1 { z-index: 1; } }
        @media (min-width: 1px), (invalid $$$) { #m2 { z-index: 2; } }
        @media (invalid $$$), (min-width: 1px) { #m3 { z-index: 3; } }
        @media (min-width: 1px), only (min-width: 1px) { #m4 { z-index: 4; } }
        @media (min-width: 1px), { #m5 { z-index: 5; } }
        @media (min-width: 1px), ) { #m6 { z-index: 6; } }
        @media (min-width: 1px), url(bad url) { #m7 { z-index: 7; } }
        @media , { #dead1 { z-index: 99; } }
        @media invalid $$$ { @layer dead-layer; #dead2 { z-index: 99; } }
        #m8 { @media { z-index: 8; } @media (min-width: 1px), (invalid $$$) { order: 8; } }
    "#;
    let mq_sheet = parse_stylesheet(mq_css, SelectorProfile::FullCascade).expect("mq4 recovery");
    // m1..m7 (7 条) + #m8 内两条嵌套规则 (2 条) = 9 条；dead1/dead2 与 dead-layer 均不产出。
    assert_eq!(mq_sheet.rules.len(), 9);
    assert!(mq_sheet.layer_decls.is_empty());

    // Restricted 仍拒绝空 `@media` 与非法逗号分支。
    assert!(
        parse_stylesheet("@media { .a { color: red; } }", SelectorProfile::Restricted).is_err()
    );
    assert!(
        parse_stylesheet(
            "@media (min-width: 1px), (invalid $$$) { .a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
}

#[test]
fn full_cascade_auto_closes_eof_blocks_and_declarations() {
    use crate::parser::{parse_inline_style, parse_inline_style_full_cascade};

    // 1. 各类 EOF 未闭合 `{` 块在 FullCascade 下按 CSS Syntax 3 自动补齐闭合，保留有效规则/定义。
    let media_eof = parse_stylesheet(
        "@media screen { .box { color: blue; }",
        SelectorProfile::FullCascade,
    )
    .expect("@media EOF auto-close");
    assert_eq!(media_eof.rules.len(), 1);

    let unclosed_str_eof = parse_stylesheet(
        r#".box{color:red} .x{content:"unterminated}"#,
        SelectorProfile::FullCascade,
    )
    .expect("EOF unclosed string + block auto-close");
    assert_eq!(unclosed_str_eof.rules.len(), 2);
    let ParsedRule::Style { declarations, .. } = &unclosed_str_eof.rules[1] else {
        panic!("expected style rule");
    };
    assert_eq!(declarations[0].property, "content");
    assert_eq!(declarations[0].raw_value, r#""unterminated}""#);

    let layer_eof = parse_stylesheet("@layer a { .x { color: red", SelectorProfile::FullCascade)
        .expect("@layer EOF auto-close");
    assert_eq!(layer_eof.rules.len(), 1);
    assert_eq!(layer_eof.layer_order, vec!["a"]);

    let prop_eof = parse_stylesheet(
        r#"@property --peof { syntax: "<length>"; inherits: false; initial-value: 17px"#,
        SelectorProfile::FullCascade,
    )
    .expect("@property EOF auto-close");
    assert_eq!(prop_eof.rules.len(), 1);
    assert!(matches!(
        &prop_eof.rules[0],
        ParsedRule::Property { rule: p, .. } if p.name == "--peof"
    ));

    let kf_eof = parse_stylesheet(
        "@keyframes k { from { opacity: 0",
        SelectorProfile::FullCascade,
    )
    .expect("@keyframes EOF auto-close");
    assert_eq!(kf_eof.rules.len(), 1);
    assert!(matches!(
        &kf_eof.rules[0],
        ParsedRule::Keyframes { rule: k, .. } if k.stops.len() == 1
    ));

    let nested_eof = parse_stylesheet(
        ".a { color: rgb(1, 2, 3); .b { height: 25px",
        SelectorProfile::FullCascade,
    )
    .expect("nested style rule EOF auto-close");
    assert_eq!(nested_eof.rules.len(), 2);

    let supports_eof = parse_stylesheet(
        "@supports (display: block) { .box { color: rgb(1, 2, 3)",
        SelectorProfile::FullCascade,
    )
    .expect("@supports EOF auto-close");
    assert_eq!(supports_eof.rules.len(), 1);

    // 2. 样式表与内联样式中 EOF 未闭合 `calc(`/`var(` 自动收口，先前与尾部声明均存活；
    //    单条畸形声明（缺冒号、`url(foo bar)`、`width: calc(10px; height: 10px;`）仅丢弃坏声明。
    let inline_calc = parse_inline_style_full_cascade("color: rgb(1,2,3); width: calc(10px + 20px")
        .expect("inline EOF calc auto-close");
    assert_eq!(inline_calc.len(), 2);
    assert_eq!(inline_calc[1].property, "width");
    assert_eq!(inline_calc[1].raw_value, "calc(10px + 20px)");

    let inline_var = parse_inline_style_full_cascade("--a: 15px; width: var(--a")
        .expect("inline EOF var auto-close");
    assert_eq!(inline_var.len(), 2);
    assert_eq!(inline_var[1].raw_value, "var(--a)");

    let inline_bad_tail =
        parse_inline_style_full_cascade("color: rgb(1,2,3); width: calc(10px; height: 10px;")
            .expect("inline unclosed bad calc preserves prior decl");
    assert_eq!(inline_bad_tail.len(), 1);
    assert_eq!(inline_bad_tail[0].property, "color");

    let inline_ordinary = parse_inline_style_full_cascade(
        "color: red; bogus; background: url(foo bar); height: 10px;",
    )
    .expect("inline ordinary malformed decl recovery");
    assert_eq!(inline_ordinary.len(), 2);
    assert_eq!(inline_ordinary[0].property, "color");
    assert_eq!(inline_ordinary[1].property, "height");

    // 3. 反向对照：前奏未闭合 `(`/ `[` 吞掉整条规则（0 条规则）；值内未闭合 `(` 吞掉后续规则但保留先前声明。
    for bad_prelude in [
        "@media (min-width: 1px { .box { color: red; } }",
        r#"div[a="1" { color: red; }"#,
    ] {
        let s = parse_stylesheet(bad_prelude, SelectorProfile::FullCascade).unwrap();
        assert_eq!(
            s.rules.len(),
            0,
            "unclosed prelude `{bad_prelude}` must yield 0 rules"
        );
    }
    let swallowed = parse_stylesheet(
        ".a { color: rgb(1,2,3); width: (10px; height: 20px; } .b { color: rgb(4,5,6); }",
        SelectorProfile::FullCascade,
    )
    .expect("unclosed paren in value swallows trailing block");
    assert_eq!(swallowed.rules.len(), 1);
    let ParsedRule::Style { declarations, .. } = &swallowed.rules[0] else {
        panic!("expected style rule");
    };
    assert_eq!(declarations.len(), 1);
    assert_eq!(declarations[0].property, "color");

    // 4. Restricted 样式表与严格 `parse_inline_style` 保持 fail-closed。
    assert!(
        parse_stylesheet(
            "@media screen { .box { color: blue; }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
    assert!(parse_inline_style("color: red; width: calc(10px + 20px").is_err());
    assert!(parse_inline_style("color: red; bogus; height: 10px;").is_err());
}

#[test]
fn full_cascade_eof_layer_statements_and_at_rule_boundaries() {
    // 1. 顶层与嵌套未闭合块内位于 EOF 且无分号的语句型 `@layer` 均按 CSS Syntax 3 恢复注册。
    let top_two = parse_stylesheet("@layer a, b", SelectorProfile::FullCascade)
        .expect("top-level EOF @layer a, b");
    assert_eq!(top_two.layer_order, vec!["a", "b"]);
    assert!(top_two.rules.is_empty());

    let top_one =
        parse_stylesheet("@layer a", SelectorProfile::FullCascade).expect("top-level EOF @layer a");
    assert_eq!(top_one.layer_order, vec!["a"]);

    let top_dotted = parse_stylesheet("@layer a.b, c.d", SelectorProfile::FullCascade)
        .expect("top-level EOF dotted @layer");
    assert_eq!(top_dotted.layer_order, vec!["a.b", "c.d"]);

    let multi = parse_stylesheet("@layer a, b; @layer c", SelectorProfile::FullCascade)
        .expect("chained EOF @layer");
    assert_eq!(multi.layer_order, vec!["a", "b", "c"]);

    let with_unclosed_comment =
        parse_stylesheet("@layer a, b /* unclosed", SelectorProfile::FullCascade)
            .expect("EOF @layer with unclosed comment");
    assert_eq!(with_unclosed_comment.layer_order, vec!["a", "b"]);

    let after_rule = parse_stylesheet(
        ".x { color: red; } @layer a, b",
        SelectorProfile::FullCascade,
    )
    .expect("rule followed by EOF @layer");
    assert_eq!(after_rule.rules.len(), 1);
    assert_eq!(after_rule.layer_order, vec!["a", "b"]);

    let in_media = parse_stylesheet(
        "@media (min-width: 1px) { @layer a, b",
        SelectorProfile::FullCascade,
    )
    .expect("EOF @layer inside unclosed @media");
    assert_eq!(in_media.layer_order, vec!["a", "b"]);
    assert_eq!(in_media.layer_decls.len(), 2);
    assert_eq!(in_media.layer_decls[0].conditions.len(), 1);

    let in_layer = parse_stylesheet(
        "@layer outer { @layer inner1, inner2",
        SelectorProfile::FullCascade,
    )
    .expect("EOF @layer inside unclosed @layer");
    assert_eq!(
        in_layer.layer_order,
        vec!["outer", "outer.inner1", "outer.inner2"]
    );

    let in_supports = parse_stylesheet(
        "@supports (color: red) { @layer s1, s2",
        SelectorProfile::FullCascade,
    )
    .expect("EOF @layer inside unclosed @supports");
    assert_eq!(in_supports.layer_order, vec!["s1", "s2"]);
    assert_eq!(in_supports.layer_decls[0].conditions.len(), 1);

    let in_container = parse_stylesheet(
        "@container (width > 1px) { @layer c1, c2",
        SelectorProfile::FullCascade,
    )
    .expect("EOF @layer inside unclosed @container");
    assert_eq!(in_container.layer_order, vec!["c1", "c2"]);

    // 2. 块级/未知 `@` 规则及畸形 `@layer` 前奏在 EOF 均安全丢弃（0 条规则、0 条层注册）。
    for ignored in [
        "@layer",
        "@media screen",
        "@container foo (width > 1px)",
        "@supports (color: red)",
        "@starting-style",
        "@property --x",
        "@keyframes k",
        "@unknown foo bar",
        "@layer a, (unclosed",
        "@layer a, b !important",
        "@layer a, b, ",
    ] {
        let sheet = parse_stylesheet(ignored, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("FullCascade should ignore `{ignored}`: {e}"));
        assert!(sheet.rules.is_empty(), "expected 0 rules for `{ignored}`");
        assert!(
            sheet.layer_order.is_empty(),
            "expected 0 layers for `{ignored}`"
        );
    }

    // 3. 样式规则块内尾部无分号 `@layer` / `@unknown` 不破坏先前声明且不注册层。
    for nested_tail in [
        ".x { color: red; @layer a, b",
        ".x { color: red; @unknown foo",
    ] {
        let sheet = parse_stylesheet(nested_tail, SelectorProfile::FullCascade)
            .expect("style block preserves prior decl before EOF at-rule");
        assert_eq!(sheet.rules.len(), 1, "case `{nested_tail}`");
        assert!(sheet.layer_order.is_empty(), "case `{nested_tail}`");
        let ParsedRule::Style { declarations, .. } = &sheet.rules[0] else {
            panic!("expected style rule");
        };
        assert_eq!(declarations.len(), 1);
        assert_eq!(declarations[0].property, "color");
    }

    // 4. `SelectorProfile::Restricted` 对无 `;` / `{` 的 EOF `@` 规则保持 fail-closed。
    for restricted_err in ["@layer a, b", "@media screen", "@keyframes k"] {
        assert!(
            parse_stylesheet(restricted_err, SelectorProfile::Restricted).is_err(),
            "Restricted must reject EOF `{restricted_err}`"
        );
    }
}
