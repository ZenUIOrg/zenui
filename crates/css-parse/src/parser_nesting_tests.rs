use crate::at_rule::{MediaType, parse_media_query_list};
use crate::parser::{ParsedRule, RuleCondition, parse_stylesheet};
use crate::selector::SelectorProfile;

#[test]
fn conditional_layer_decls_capture_document_conditions_and_ignore_container() {
    let css = r#"
        @media (max-width: 1px) { @layer high; }
        @supports (display: grid) { @layer mid { .a { color: red; } } }
        @container (width > 9999px) { @layer cq_layer; }
        @layer outer {
            @media (max-width: 1px) { @layer inner; }
        }
        @layer low { .x { color: red; } }
        @layer high { .x { color: blue; } }
    "#;
    let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
    // 条件块内的 `@layer high;` 与后续无条件 `@layer high { ... }` 均保留在 `layer_decls` 中，
    // 供求值期按文档级条件决定最终生效顺序。
    let highs: Vec<_> = sheet
        .layer_decls
        .iter()
        .filter(|d| d.name == "high")
        .collect();
    assert_eq!(highs.len(), 2);
    assert_eq!(highs[0].conditions.len(), 1);
    assert!(matches!(
        highs[0].conditions[0].as_ref(),
        RuleCondition::Media(_)
    ));
    assert!(highs[1].conditions.is_empty());

    let mid = sheet.layer_decls.iter().find(|d| d.name == "mid").unwrap();
    assert_eq!(mid.conditions.len(), 1);
    assert!(matches!(
        mid.conditions[0].as_ref(),
        RuleCondition::Supports(_)
    ));

    // `@container` 属于元素级条件，不门控 `@layer` 声明顺序。
    let cq = sheet
        .layer_decls
        .iter()
        .find(|d| d.name == "cq_layer")
        .unwrap();
    assert!(cq.conditions.is_empty());

    let nested_inner = sheet
        .layer_decls
        .iter()
        .find(|d| d.name == "outer.inner")
        .unwrap();
    assert_eq!(nested_inner.conditions.len(), 1);
}

#[test]
fn multilevel_nesting_under_pseudo_element_preserves_live_grandchildren_and_budget() {
    let css = r#"
        .dead::before {
            .inner {
                color: green;
                #t1:not(&) { color: red; }
                #t2:is(&, .y) { color: red; }
                .deep { #t3:not(&) { color: red; } }
            }
            @media all { #t4:not(&) { color: red; } }
            > .b { #t5:not(&) { color: red; } }
            > .dead-only { color: green; }
            & { #t6:not(&) { color: red; } }
            :is(&) { #t9:not(&) { color: red; } }
            #t8:not(:has(&)) { color: red; }
        }
        .live, .dead::before {
            .inner { #t10 { color: red; } }
        }
    "#;
    let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
    let style_rules: Vec<_> = sheet
        .rules
        .iter()
        .filter(|r| matches!(r, ParsedRule::Style { declarations, .. } if !declarations.is_empty()))
        .collect();
    // 死分支 `.inner { color: green; }` 与 `> .dead-only` 不得产出规则，而全部 9 条活后代规则均完整保留。
    assert_eq!(style_rules.len(), 9);
    assert!(sheet.hooks.contains(&"y".to_owned()));
    assert!(!sheet.hooks.contains(&"dead-only".to_owned()));

    // 死分支仍消耗整表嵌套预算，防止海量空嵌套规则绕过 DoS 上限。
    let mut flood = String::from(".dead::before { ");
    for _ in 0..70_000 {
        flood.push_str(".a { } ");
    }
    flood.push('}');
    assert!(
        parse_stylesheet(&flood, SelectorProfile::FullCascade).is_err(),
        "dead nested branches must still spend stylesheet nesting budget"
    );
}

#[test]
fn relative_color_math_accepts_nested_dimensional_calc_and_unknown_media_types() {
    let valid_colors = r#"
        .a {
            color: rgb(from red calc(r + calc(10px) / 5px) g b);
            background-color: hsl(from red calc(h + calc(10px) / 5px) s l);
            border-top-color: oklch(from red calc(l + calc(1px) / 10px) c h);
            border-right-color: hwb(from red calc(h + min(10px, 20px) / 5px) w b);
            border-bottom-color: lab(from red calc(l + calc(10em) / 5px) a b);
            border-left-color: lch(from red calc(l + calc(10%) / 5%) c h);
            outline-color: oklab(from red calc(l + calc(10px * 2px) / (5px * 2px)) a b);
            text-decoration-color: color(from red srgb calc(r + calc(10px) / 5px) g b);
        }
    "#;
    let sheet = parse_stylesheet(valid_colors, SelectorProfile::FullCascade).unwrap();
    assert_eq!(sheet.rules.len(), 1);

    // 最终量纲非 `<number>`/`<percentage>`/`<angle>` 的相对色表达式在 `Restricted` 下拒绝、
    // 在 `FullCascade` 下按 CSS Syntax 3 仅丢弃该条声明而不中止同规则其他声明。
    let bad = ".a { color: rgb(from red calc(r + calc(10px)) g b); }";
    assert!(parse_stylesheet(bad, SelectorProfile::Restricted).is_err());
    let bad_full = parse_stylesheet(bad, SelectorProfile::FullCascade).unwrap();
    assert!(
        bad_full.rules.iter().all(
            |r| matches!(r, ParsedRule::Style { declarations, .. } if declarations.is_empty())
        )
    );

    // `FullCascade` 接受标准未知媒体类型（如 `speech`）与 `not speech`；`Restricted` 仍严格拒绝。
    let mq = parse_media_query_list("speech, screen", SelectorProfile::FullCascade).unwrap();
    assert_eq!(mq.queries.len(), 2);
    assert_eq!(mq.queries[0].media_type, Some(MediaType::Other));
    assert_eq!(mq.queries[1].media_type, Some(MediaType::Screen));
    let not_speech = parse_media_query_list("not speech", SelectorProfile::FullCascade).unwrap();
    assert!(not_speech.queries[0].negated);
    assert_eq!(not_speech.queries[0].media_type, Some(MediaType::Other));
    assert!(parse_media_query_list("speech", SelectorProfile::Restricted).is_err());
    assert!(parse_media_query_list("only", SelectorProfile::FullCascade).is_err());
}
