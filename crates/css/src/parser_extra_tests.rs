use crate::at_rule::{
    ContainerCondition, ContainerFeature, SupportsCondition, parse_container_query,
    parse_supports_condition,
};
use crate::parser::{ParsedRule, parse_stylesheet};
use crate::selector::{SelectorProfile, Specificity};

#[test]
fn pseudo_element_nesting_preserves_intermediate_specificity_and_prunes_dead_hooks() {
    let css = r#"
        .a::before {
            #id1 { .t1:not(&) { color: rgb(255, 0, 0); } }
            &:is(.mid) { .t2:not(&) { color: rgb(255, 0, 0); } }
            .x, .y { .t3:not(&) { color: rgb(255, 0, 0); } }
            > .child { .t4:not(&) { color: rgb(255, 0, 0); } }
            .ghost { color: green; }
            .a-dead, .b-live:not(&) { color: blue; }
        }
    "#;
    let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
    let live_rules: Vec<_> = sheet
        .rules
        .iter()
        .filter_map(|r| match r {
            ParsedRule::Style {
                selector,
                declarations,
                ..
            } if !declarations.is_empty() => Some((selector, declarations)),
            _ => None,
        })
        .collect();
    assert_eq!(live_rules.len(), 5);
    assert_eq!(live_rules[0].0.max_specificity(), Specificity::new(1, 1, 0));
    assert_eq!(live_rules[1].0.max_specificity(), Specificity::new(0, 2, 0));
    assert_eq!(live_rules[2].0.max_specificity(), Specificity::new(0, 2, 0));
    assert_eq!(live_rules[3].0.max_specificity(), Specificity::new(0, 2, 0));
    // `.a-dead` 分支在伪元素父级下死掉被剪除，仅保留 `.b-live:not(:is())`。
    assert_eq!(live_rules[4].0.selectors.len(), 1);
    assert!(!sheet.hooks.contains(&"ghost".to_owned()));
    assert!(!sheet.hooks.contains(&"a-dead".to_owned()));
    assert!(sheet.hooks.contains(&"b-live".to_owned()));
}

#[test]
fn nested_layer_blocks_and_ignored_statements_inside_style_rules() {
    let css = r#"
        @layer a, b;
        .nl {
            @layer b { color: rgb(4, 5, 6); }
            @layer a { color: rgb(1, 2, 3); }
            @layer { color: rgb(7, 8, 9); }
            @layer c, d;
            color: rgb(9, 9, 9);
        }
        @layer outer {
            .nl {
                @layer inner {
                    & .child { color: rgb(10, 11, 12); }
                }
            }
        }
        .cond {
            @media (min-width: 1px) {
                @layer m { color: rgb(13, 14, 15); }
            }
        }
    "#;
    let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
    assert!(sheet.layer_order.contains(&"a".to_owned()));
    assert!(sheet.layer_order.contains(&"b".to_owned()));
    assert!(sheet.layer_order.contains(&"(anonymous#1)".to_owned()));
    assert!(sheet.layer_order.contains(&"outer.inner".to_owned()));
    assert!(sheet.layer_order.contains(&"m".to_owned()));
    // 样式规则体内的声明式 `@layer c, d;` 不是合法嵌套分组规则，应被忽略而不登记层名。
    assert!(!sheet.layer_order.contains(&"c".to_owned()));
    assert!(!sheet.layer_order.contains(&"d".to_owned()));

    let m_decl = sheet.layer_decls.iter().find(|d| d.name == "m").unwrap();
    assert_eq!(m_decl.conditions.len(), 1);

    // `Restricted` 档位仍拒绝 `@layer`。
    assert!(
        parse_stylesheet(
            ".nl { @layer a { color: red; } }",
            SelectorProfile::Restricted
        )
        .is_err()
    );
}

#[test]
fn boolean_container_features_parse_in_full_cascade_and_fail_in_restricted() {
    for raw in [
        "(width)",
        "(inline-size)",
        "(height)",
        "(block-size)",
        "(aspect-ratio)",
        "(orientation)",
        "not (width)",
        "((width) and (height))",
        "card (width)",
        "card not (height)",
    ] {
        let cq = parse_container_query(raw, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("failed to parse `@container {raw}`: {e}"));
        assert!(
            cq.features
                .iter()
                .any(|f| matches!(f, ContainerFeature::Boolean(_))),
            "`{raw}` should record boolean container feature"
        );
        assert!(
            parse_container_query(raw, SelectorProfile::Restricted).is_err(),
            "`{raw}` must stay rejected in Restricted profile"
        );
    }

    let cq = parse_container_query("(WIDTH)", SelectorProfile::FullCascade).unwrap();
    assert_eq!(
        cq.condition,
        Some(ContainerCondition::Feature(ContainerFeature::Boolean(
            "width".to_owned()
        )))
    );
}

#[test]
fn supports_general_enclosed_parses_as_false_in_full_cascade_only() {
    for raw in [
        "unknown-fn(foo)",
        "(unknown-fn(foo))",
        "(foo bar)",
        "(display: flex; color: red)",
        "()",
    ] {
        let cond = parse_supports_condition(raw, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("failed to parse `@supports {raw}` in FullCascade: {e}"));
        assert_eq!(cond, SupportsCondition::GeneralEnclosed);
        assert!(!cond.evaluate(&|_, _| true, &|_| true));
        assert!(
            parse_supports_condition(raw, SelectorProfile::Restricted).is_err(),
            "`{raw}` must remain rejected in Restricted profile"
        );
    }

    let negated =
        parse_supports_condition("not unknown-fn(foo)", SelectorProfile::FullCascade).unwrap();
    assert!(negated.evaluate(&|_, _| false, &|_| false));

    let disj =
        parse_supports_condition("(foo bar) or (display: flex)", SelectorProfile::FullCascade)
            .unwrap();
    assert!(disj.evaluate(&|p, v| p == "display" && v == "flex", &|_| false));

    // 未闭合分隔符仍必须报错，不可被 `<general-enclosed>` 吞掉。
    assert!(parse_supports_condition("(foo [bar)", SelectorProfile::FullCascade).is_err());
    assert!(parse_supports_condition("unknown-fn([a)", SelectorProfile::FullCascade).is_err());
}
