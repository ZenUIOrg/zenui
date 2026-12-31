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

#[test]
fn min_max_clamp_reject_compound_dimensions_at_parse_time() {
    use crate::value::parse_value;

    for bad in [
        "min(10px * 10px, 20px * 20px)",
        "max(10px * 10px, 20px * 20px)",
        "clamp(10px * 10px, 15px * 15px, 20px * 20px)",
        "calc(min(10px * 10px, 20px * 20px) / 10px)",
        "calc(max((10px + 50%) * 2px, 10px * 10px) / 10px)",
    ] {
        assert!(
            parse_value(bad).is_err(),
            "`{bad}` must fail parse-time dimensional validation"
        );
    }

    for ok in [
        "min(10px, 50%)",
        "max(10px, var(--x))",
        "clamp(10px, 50%, 100px)",
        "calc(calc(10px * 10px) / 1px)",
    ] {
        assert!(
            parse_value(ok).is_ok(),
            "`{ok}` must remain valid CSS Values 4 math"
        );
    }
}

#[test]
fn container_orientation_and_aspect_ratio_parse_in_full_cascade_only() {
    for raw in [
        "(orientation: portrait)",
        "(orientation: landscape)",
        "(aspect-ratio > 1)",
        "(aspect-ratio >= 16 / 9)",
        "(min-aspect-ratio: 3 / 2)",
        "(max-aspect-ratio: 2 / 1)",
    ] {
        let cq = parse_container_query(raw, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("failed to parse `@container {raw}`: {e}"));
        assert!(
            cq.features.iter().any(|f| matches!(
                f,
                ContainerFeature::Orientation(_) | ContainerFeature::AspectRatio { .. }
            )),
            "`{raw}` should parse into orientation/aspect-ratio container feature"
        );
        assert!(
            parse_container_query(raw, SelectorProfile::Restricted).is_err(),
            "`{raw}` must stay rejected in Restricted profile"
        );
    }
}

#[test]
fn full_cascade_drops_malformed_subst_decls_and_preserves_color_ident_case() {
    use crate::parser::{ParsedRule, parse_inline_style, parse_inline_style_full_cascade};
    use crate::value::{CssColor, CssValue, parse_value, validate_declaration_value_str};

    let sheet = parse_stylesheet(
        r#"
        .box {
            --ok: 10px;
            --v: var(--ok, attr());
            width: 20px;
            width: var(--ok, attr());
            content: "prev";
            content: var(--ok, attr(123));
            margin: attr(data-m, 10px 20px);
            padding: attr(data-ok, "a", "b");
        }
        "#,
        SelectorProfile::FullCascade,
    )
    .expect("malformed substitution declarations must be dropped per-declaration in FullCascade");
    let [ParsedRule::Style { declarations, .. }] = sheet.rules.as_slice() else {
        panic!("expected single style rule");
    };
    let props: Vec<&str> = declarations.iter().map(|d| d.property.as_str()).collect();
    assert_eq!(props, vec!["--ok", "width", "content", "margin", "padding"]);

    // 严格模式（`parse_inline_style` / `Restricted`）继续返回 `Err`。
    assert!(parse_inline_style("width: var(--ok, attr())").is_err());
    assert!(parse_inline_style("--v: var(--ok, attr())").is_err());
    assert!(parse_inline_style("--v: attr(data-x, var())").is_err());
    let fc_inline = parse_inline_style_full_cascade("width: 20px; width: var(--ok, attr());")
        .expect("FullCascade inline drops malformed substitution declaration");
    assert_eq!(fc_inline.len(), 1);
    assert_eq!(fc_inline[0].raw_value, "20px");

    // 统一 `<declaration-value>` 校验器覆盖 `var()` 与 CSS Values 5 `attr()`。
    for ok in [
        "",
        " ",
        "10px !important",
        "!important",
        "attr(data-x)",
        "attr(data-x, )",
        "attr(data-x, 1, 2, 3)",
        "attr(data-x px, 10px)",
        "attr(data-x %, 50%)",
        "attr(data-x type(<length> | <percentage>), 10px)",
        "attr(data-x type(*))",
        "attr(data-x type(foo))",
    ] {
        assert!(
            validate_declaration_value_str(ok, true, true).is_ok(),
            "expected `{ok}` to be valid declaration value"
        );
    }
    for bad in [
        "!",
        "var()",
        "attr()",
        "var(--ok, attr())",
        "attr(data-ok, var())",
        "attr(data-x a b)",
        "attr(data-x type(<bogus>))",
        "attr(data-x type())",
        "attr(data-x, 10px !important)",
    ] {
        assert!(
            validate_declaration_value_str(bad, true, true).is_err(),
            "expected `{bad}` to be rejected"
        );
    }

    // 颜色标识符保留原始 ASCII 大小写供非纯色属性 `<custom-ident>` 无损读取。
    for (raw, expected) in [
        ("Red", "Red"),
        ("red", "red"),
        ("Field", "Field"),
        ("field", "field"),
        ("CurrentColor", "CurrentColor"),
    ] {
        let parsed = parse_value(raw).unwrap();
        let CssValue::Color(c) = &parsed else {
            panic!("expected color for `{raw}`");
        };
        assert_eq!(c.ident_text(), Some(expected));
        assert!(matches!(
            c,
            CssColor::Named { .. } | CssColor::System { .. } | CssColor::CurrentColor(_)
        ));
    }
}

#[test]
fn full_cascade_var_raw_tokens_and_attr_type_case_url_rules() {
    use crate::parser::{
        ParsedRule, parse_inline_style, parse_inline_style_full_cascade, parse_stylesheet,
    };
    use crate::selector::SelectorProfile;
    use crate::value::{CssValue, validate_declaration_value_str};

    let inline = parse_inline_style_full_cascade(
        "width: calc(10px var(--rhs)); background: , var(--a); color: rgb(var(--x) garbage);",
    )
    .unwrap();
    assert_eq!(inline.len(), 3);
    assert!(matches!(inline[0].value, CssValue::RawTokens(_)));
    assert!(matches!(inline[1].value, CssValue::RawTokens(_)));
    assert!(matches!(inline[2].value, CssValue::RawTokens(_)));

    // 严格内联模式（`CURRENT`）仍拒绝这些非常规语法。
    assert!(parse_inline_style("width: calc(10px var(--rhs));").is_err());
    assert!(parse_inline_style("background: , var(--a);").is_err());

    let sheet = parse_stylesheet(
        ".a { width: calc(10px var(--op) 20px); }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    let [ParsedRule::Style { declarations, .. }] = sheet.rules.as_slice() else {
        panic!("expected style rule");
    };
    assert_eq!(declarations.len(), 1);
    assert!(matches!(declarations[0].value, CssValue::RawTokens(_)));

    // `attr(... type(<LENGTH>))` 大小写敏感拒绝；`attr(... type(<url>))` 按 CSS Values 5 安全限制拒绝。
    assert!(
        validate_declaration_value_str("attr(data-w type(<length>), 10px)", true, true).is_ok()
    );
    assert!(
        validate_declaration_value_str("attr(data-w type(<LENGTH>), 10px)", true, true).is_err()
    );
    assert!(
        validate_declaration_value_str("attr(data-u type(<url>), url(a.png))", true, true).is_err()
    );
    assert!(
        validate_declaration_value_str("attr(data-u type(<url> | <color>), red)", true, true)
            .is_err()
    );
}

#[test]
fn public_recursive_css_ast_types_survive_deep_trees_without_stack_overflow() {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    use crate::at_rule::{
        ContainerCondition, ContainerFeature, MediaCondition, MediaFeature, StyleCondition,
        StyleFeature, SupportsCondition,
    };
    use crate::lexer::{MacroToken, MacroTokenKind};
    use crate::parser::desugar_top_level_selector;
    use crate::selector::{
        ComplexSelector, CompoundSelector, PseudoClass, PseudoElement, SelectorList,
        SimpleSelector, Specificity,
    };
    use crate::syntax::{Delimiter, Spacing, Token, scan};
    use crate::value::{CalcExpr, CssColor, CssValue};

    const DEPTH: usize = 50_000;

    // 1. MediaCondition / ContainerCondition / SupportsCondition (+ evaluate)
    let mut mc = MediaCondition::Feature(MediaFeature::Other {
        name: "x".to_owned(),
        value: None,
    });
    let mut cc = ContainerCondition::Feature(ContainerFeature::Other("x".to_owned()));
    let mut stc = StyleCondition::Feature(StyleFeature::CustomProp {
        name: "--x".to_owned(),
        value: Some("1".to_owned()),
    });
    let mut sc = SupportsCondition::Declaration {
        property: "color".to_owned(),
        value: "red".to_owned(),
    };
    for _ in 0..DEPTH {
        mc = MediaCondition::Not(Box::new(mc));
        cc = ContainerCondition::Not(Box::new(cc));
        stc = StyleCondition::Not(Box::new(stc));
        sc = SupportsCondition::Not(Box::new(sc));
    }
    assert_eq!(mc, mc.clone());
    assert_eq!(cc, cc.clone());
    assert_eq!(stc, stc.clone());
    assert_eq!(sc, sc.clone());
    assert!(sc.evaluate(&|_, _| true, &|_| false));
    let _ = format!("{mc:?}");
    let _ = format!("{cc:?}");
    let _ = format!("{stc:?}");
    let _ = format!("{sc:?}");
    drop(mc);
    drop(cc);
    drop(stc);
    drop(sc);

    // 2. CssValue / CalcExpr / CssColor
    let mut val = CssValue::Number(1.0);
    let mut calc = CalcExpr::Number(1.0);
    for _ in 0..DEPTH {
        val = CssValue::ParenBlock(Box::new(val));
        calc = CalcExpr::Neg(Box::new(calc));
    }
    let col = CssColor::Rgb {
        r: Box::new(val.clone()),
        g: Box::new(CssValue::Number(0.0)),
        b: Box::new(CssValue::Number(0.0)),
        alpha: None,
    };
    assert_eq!(val, val.clone());
    assert_eq!(calc, calc.clone());
    assert_eq!(col, col.clone());
    let _ = format!("{val:?}");
    let _ = format!("{calc:?}");
    let _ = format!("{col:?}");
    drop(col);
    drop(calc);
    drop(val);

    // 3. ComplexSelector / PseudoClass / PseudoElement (+ specificity & collect_class_hooks)
    let mut sel = ComplexSelector {
        head: CompoundSelector {
            element: None,
            simples: vec![SimpleSelector::Class("leaf".to_owned())],
            pseudo_element: None,
        },
        tail: Vec::new(),
    };
    for _ in 0..DEPTH {
        sel = ComplexSelector {
            head: CompoundSelector {
                element: None,
                simples: vec![SimpleSelector::PseudoClass(PseudoClass::Is(vec![sel]))],
                pseudo_element: None,
            },
            tail: Vec::new(),
        };
    }
    let sel_clone = sel.clone();
    assert_eq!(sel, sel_clone);
    let mut h1 = DefaultHasher::new();
    let mut h2 = DefaultHasher::new();
    sel.hash(&mut h1);
    sel_clone.hash(&mut h2);
    assert_eq!(h1.finish(), h2.finish());
    assert_eq!(sel.specificity(), Specificity::CLASS);
    let mut hooks = Vec::new();
    sel.collect_class_hooks(&mut hooks);
    assert_eq!(hooks, vec!["leaf".to_owned()]);
    let _ = format!("{sel:?}");
    let live_res = desugar_top_level_selector(SelectorList {
        selectors: vec![sel_clone],
    })
    .expect("deep live selector without nesting survives desugar_top_level_selector");
    assert!(live_res.is_some());
    drop(live_res);
    drop(sel);

    // 深层死分支与深层含 `&` 选择器调用公开 `desugar_top_level_selector` 均不得栈溢出。
    let mut dead_sel = ComplexSelector {
        head: CompoundSelector {
            element: None,
            simples: vec![SimpleSelector::PseudoClass(PseudoClass::Is(Vec::new()))],
            pseudo_element: None,
        },
        tail: Vec::new(),
    };
    let mut amp_sel = ComplexSelector {
        head: CompoundSelector {
            element: None,
            simples: vec![SimpleSelector::Nesting],
            pseudo_element: None,
        },
        tail: Vec::new(),
    };
    for _ in 0..DEPTH {
        dead_sel = ComplexSelector {
            head: CompoundSelector {
                element: None,
                simples: vec![SimpleSelector::PseudoClass(PseudoClass::Is(vec![dead_sel]))],
                pseudo_element: None,
            },
            tail: Vec::new(),
        };
        amp_sel = ComplexSelector {
            head: CompoundSelector {
                element: None,
                simples: vec![SimpleSelector::PseudoClass(PseudoClass::Is(vec![amp_sel]))],
                pseudo_element: None,
            },
            tail: Vec::new(),
        };
    }
    assert!(
        desugar_top_level_selector(SelectorList {
            selectors: vec![dead_sel]
        })
        .expect("deep dead selector returns Ok(None)")
        .is_none()
    );
    assert!(
        desugar_top_level_selector(SelectorList {
            selectors: vec![amp_sel]
        })
        .unwrap_err()
        .message()
        .contains("maximum node budget")
    );

    let mut pe = PseudoElement::Before;
    for _ in 0..DEPTH {
        pe = PseudoElement::Chained(Box::new(pe), Box::new(PseudoElement::After));
    }
    assert_eq!(pe, pe.clone());
    assert_eq!(
        pe.specificity(),
        Specificity::new(0, 0, u16::try_from(DEPTH + 1).unwrap())
    );
    drop(pe);

    // 4. MacroToken & Token (+ scan depth bound)
    let mut mtok = MacroToken::ident("x", false);
    let mut tok = Token::Ident("x".to_owned());
    for _ in 0..DEPTH {
        mtok = MacroToken {
            spaced_before: false,
            kind: MacroTokenKind::Group {
                delimiter: Delimiter::Parenthesis,
                tokens: vec![mtok],
            },
        };
        tok = Token::Group {
            delimiter: Delimiter::Brace,
            tokens: vec![
                Token::Punct {
                    ch: '@',
                    spacing: Spacing::Joint,
                },
                Token::Ident("media".to_owned()),
                tok,
            ],
        };
    }
    assert_eq!(mtok, mtok.clone());
    assert_eq!(tok, tok.clone());
    let _ = format!("{mtok:?}");
    let _ = format!("{tok:?}");
    assert!(scan(&[tok.clone()]).is_err());
    drop(mtok);
    drop(tok);
}

#[test]
fn inline_tolerant_declaration_list_recovers_after_at_rule_blocks_only() {
    use crate::parser::parse_inline_style_full_cascade;

    // 1. 顶层 `@keyword ... { ... }` 块在配对外层 `}` 立即结束，后续合法声明完整恢复。
    for (css, expected_props) in [
        (
            "@media { color: red; } background-color: green;",
            vec!["background-color"],
        ),
        (
            "@media (min-width: 1px) { a: 1 } background-color: green;",
            vec!["background-color"],
        ),
        (
            "@supports (display: flex) { color: red; } background-color: green;",
            vec!["background-color"],
        ),
        (
            "@layer foo { .a { color: red } } background-color: green;",
            vec!["background-color"],
        ),
        (
            "padding-top: 10px; @unknown { foo: { bar: 1 } } padding-bottom: 20px;",
            vec!["padding-top", "padding-bottom"],
        ),
        (
            "@foo bar; background-color: green;",
            vec!["background-color"],
        ),
    ] {
        let decls = parse_inline_style_full_cascade(css).expect(css);
        let names: Vec<&str> = decls.iter().map(|d| d.property.as_str()).collect();
        assert_eq!(names, expected_props, "inline `{css}`");
    }

    // 2. 非 `@` 语句中的 `{ ... }` 不会在 `}` 处提前切分，继续吞至 `;` 或 EOF。
    for dropped in [
        "foo { color: red; } background-color: green;",
        "color: { red } background-color: green;",
        ".a { color: red; } background-color: green;",
        "&:hover { color: red; } background-color: green;",
        "{ foo: bar } background-color: green;",
    ] {
        let decls = parse_inline_style_full_cascade(dropped).expect(dropped);
        assert!(
            decls.is_empty(),
            "non-at-rule block must swallow trailing decl in `{dropped}`, got {decls:?}"
        );
    }

    // 自定义属性保留原始 `{ ... }` 记号，不误拆后续声明。
    let custom =
        parse_inline_style_full_cascade("--x: { color: red; } background-color: green;").unwrap();
    assert_eq!(custom.len(), 1);
    assert_eq!(custom[0].property, "--x");
    assert_eq!(
        custom[0].raw_value,
        "{ color: red; } background-color: green"
    );
}

#[test]
fn media_resolution_color_dpr_grid_and_supports_font_functions_parse_in_full_cascade_only() {
    use crate::at_rule::{
        MediaCondition, MediaFeature, RangeOp, SupportsCondition, parse_media_query_list,
        parse_media_query_list_full_cascade, parse_supports_condition,
    };
    use crate::selector::SelectorProfile;

    // FullCascade parses resolution / color / monochrome / color-index / -webkit-device-pixel-ratio
    // in both colon and range forms.
    let res_q = parse_media_query_list_full_cascade("(resolution >= 96dpi)")
        .expect("full cascade")
        .expect("valid query");
    assert!(matches!(
        res_q.queries[0].features.as_slice(),
        [MediaFeature::Resolution {
            op: RangeOp::Ge,
            ..
        }]
    ));

    let color_q = parse_media_query_list_full_cascade("(min-color: -1) and (color >= 8)")
        .expect("full cascade")
        .expect("valid query");
    assert_eq!(color_q.queries[0].features.len(), 2);
    assert!(matches!(
        color_q.queries[0].features[0],
        MediaFeature::Color {
            op: RangeOp::Ge,
            ..
        }
    ));

    let dpr_q = parse_media_query_list_full_cascade("(-webkit-device-pixel-ratio >= 1)")
        .expect("full cascade")
        .expect("valid query");
    assert!(matches!(
        dpr_q.queries[0].features.as_slice(),
        [MediaFeature::DevicePixelRatio {
            op: RangeOp::Ge,
            ..
        }]
    ));

    // Float literals on integer features (`color: 8.0`, `min-color: 1.5`) and range syntax on `grid`
    // degrade cleanly to `MediaCondition::GeneralEnclosed` in FullCascade.
    for degraded in [
        "(color: 8.0)",
        "(min-color: 1.5)",
        "(grid = 0)",
        "(grid: 0.0)",
    ] {
        let parsed = parse_media_query_list_full_cascade(degraded)
            .expect("tolerant parse")
            .expect("query");
        assert!(
            matches!(
                parsed.queries[0].condition,
                Some(MediaCondition::GeneralEnclosed)
            ),
            "expected `{degraded}` to degrade to GeneralEnclosed, got {:?}",
            parsed.queries[0].condition
        );
    }

    // Restricted profile rejects all new media features.
    for restricted_bad in [
        "(resolution: 1dppx)",
        "(color: 8)",
        "(monochrome: 0)",
        "(color-index: 0)",
        "(-webkit-device-pixel-ratio: 1)",
    ] {
        assert!(
            parse_media_query_list(restricted_bad, SelectorProfile::Restricted).is_err(),
            "Restricted must reject `{restricted_bad}`"
        );
    }

    // `@supports font-tech(<ident>)` and `font-format(<ident>)` in FullCascade vs Restricted.
    let ft = parse_supports_condition("FONT-TECH(color-COLRv1)", SelectorProfile::FullCascade)
        .expect("font-tech");
    assert_eq!(ft, SupportsCondition::FontTech("color-colrv1".to_owned()));
    assert_eq!(ft.clone(), ft);
    assert!(
        ft.evaluate_with_fonts(&|_, _| false, &|_| false, &|t| t == "color-colrv1", &|_| {
            false
        })
    );
    assert!(!ft.evaluate(&|_, _| false, &|_| false));

    let ff = parse_supports_condition("font-format(WOFF2)", SelectorProfile::FullCascade)
        .expect("font-format");
    assert_eq!(ff, SupportsCondition::FontFormat("woff2".to_owned()));
    assert!(ff.evaluate_with_fonts(&|_, _| false, &|_| false, &|_| false, &|f| f == "woff2"));

    // Quoted strings, empty args, and multi-token args degrade to `GeneralEnclosed`.
    for ge in [
        r#"font-format("woff2")"#,
        r#"font-tech("variations")"#,
        "font-tech()",
        "font-format(woff woff2)",
    ] {
        assert_eq!(
            parse_supports_condition(ge, SelectorProfile::FullCascade).expect("tolerant"),
            SupportsCondition::GeneralEnclosed,
            "expected `{ge}` to degrade to GeneralEnclosed"
        );
    }

    assert!(
        parse_supports_condition("font-tech(variations)", SelectorProfile::Restricted).is_err()
    );
    assert!(parse_supports_condition("font-format(woff2)", SelectorProfile::Restricted).is_err());
}

#[test]
fn keyframes_preserve_layer_and_restricted_allows_nested_starting_style() {
    let sheet = parse_stylesheet(
        "@layer base { @keyframes fade { from { opacity: 0; } to { opacity: 1; } } }",
        SelectorProfile::FullCascade,
    )
    .expect("parse layered keyframes");
    assert_eq!(sheet.rules.len(), 1);
    match &sheet.rules[0] {
        ParsedRule::Keyframes { rule, layer, .. } => {
            assert_eq!(rule.name, "fade");
            assert_eq!(layer.as_deref(), Some("base"));
        }
        other => panic!("expected Keyframes, got {other:?}"),
    }

    // Restricted 模式支持样式规则内交错嵌套 `@starting-style { ... }` 并严格保持源码顺序。
    let restricted = parse_stylesheet(
        ".dialog { opacity: 1; @starting-style { opacity: 0; } transform: scale(1); }",
        SelectorProfile::Restricted,
    )
    .expect("restricted nested @starting-style");
    assert_eq!(restricted.rules.len(), 3);
    assert!(
        matches!(&restricted.rules[0], ParsedRule::Style { conditions, declarations, .. } if conditions.is_empty() && declarations[0].property == "opacity")
    );
    assert!(
        matches!(&restricted.rules[1], ParsedRule::Style { conditions, declarations, .. } if conditions.len() == 1 && matches!(conditions[0].as_ref(), crate::parser::RuleCondition::StartingStyle) && declarations[0].property == "opacity")
    );
    assert!(
        matches!(&restricted.rules[2], ParsedRule::Style { conditions, declarations, .. } if conditions.is_empty() && declarations[0].property == "transform")
    );

    // 其他嵌套规则在 Restricted 下仍必须拒绝。
    assert!(
        parse_stylesheet(
            ".dialog { opacity: 1; @starting-style { opacity: 0; } @media (min-width: 1px) { opacity: 0.5; } }",
            SelectorProfile::Restricted,
        )
        .is_err()
    );
    assert!(
        parse_stylesheet(
            ".dialog { @starting-style foo { opacity: 0; } }",
            SelectorProfile::Restricted,
        )
        .is_err()
    );
}
