use super::*;

#[test]
fn capability_matrix_enforces_calc_timing_container_and_nested_at_rules() {
    use zenui_css::parser::{parse_inline_style, parse_stylesheet};
    use zenui_css::selector::SelectorProfile;

    let check_decl = |css: &str| {
        let decl = &parse_inline_style(css).unwrap()[0];
        CapabilityMatrix::CURRENT.check_declaration(decl)
    };

    // 类型化 `calc()` 校验：拒绝非法单位组合与跨量纲类型，放行合法混合运算与 `infinity * 1px`。
    for ok_css in [
        "width: calc(100% - 16px)",
        "width: calc(var(--spacing) * 4)",
        "width: calc(1 / 2 * 100%)",
        "border-radius: calc(infinity * 1px)",
        "rotate: calc(45deg * -1)",
        "transition-duration: calc(150ms * 2)",
        "opacity: calc(50% + 10%)",
        "z-index: calc(10 + 5)",
        "white-space: nowrap",
        "white-space: normal",
        "object-position: left top",
        "object-position: top left",
        "object-position: center",
        "transition-timing-function: cubic-bezier(0.4, 0, 0.2, 1)",
        "transition: opacity 150ms cubic-bezier(0.4, 0, 0.2, 1)",
    ] {
        assert!(
            check_decl(ok_css).is_ok(),
            "`{ok_css}` should pass S01 CURRENT, got {:?}",
            check_decl(ok_css)
        );
    }

    for bad_css in [
        "width: calc(1px * 2px)",
        "width: calc(1px + 2)",
        "width: calc(1px + 1s)",
        "width: calc(10px / 0)",
        "width: calc(10px / (1 - 1))",
        "width: calc(10cqw)",
        "border-width: calc(50%)",
        "transition-duration: calc(1px)",
        "opacity: calc(1px)",
        "z-index: calc(1px)",
        "rotate: calc(10px)",
        "color: oklab(calc(1px) 0 0)",
        "transition-timing-function: cubic-bezier(2, 0, -1, 1)",
        "transition-timing-function: cubic-bezier(0.4, 0, 0.2)",
        "transition-timing-function: steps(0)",
        "transition-timing-function: steps(1, jump-none)",
        "transition-timing-function: steps(foo)",
        "transition: opacity color 1s",
        "transition: opacity ease linear 1s",
        "transition: opacity 150ms 50ms 20ms",
        "transition: opacity 150ms cubic-bezier(2, 0, 0, 1)",
        "object-position: left right",
        "object-position: top bottom",
        "object-position: start end",
        "container-name: default",
        "display: (flex)",
        "width: [10px]",
    ] {
        assert!(
            matches!(
                check_decl(bad_css).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_css}` should be Unsupported in S01, got {:?}",
            check_decl(bad_css)
        );
    }

    // 合法阶跃缓动、`white-space: pre` 与 `-webkit-line-clamp` 返回明确步骤的 Deferred。
    assert!(matches!(
        check_decl("transition-timing-function: steps(4, end)")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    assert!(matches!(
        check_decl("transition: opacity 150ms step-end")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    assert!(matches!(
        check_decl("white-space: pre").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    assert!(matches!(
        check_decl("-webkit-line-clamp: 2").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));

    // 不变量 8：`container-type` / `container` 不可在条件选择器或动态 `@media`/`@container` 下声明。
    for conditional_ct in [
        "@media (width >= 48rem) { .card { container-type: inline-size; } }",
        "@container (width >= 20rem) { .inner { container-type: inline-size; } }",
        ".card:hover { container-type: inline-size; }",
        ".card[data-open] { container: card / inline-size; }",
    ] {
        let sheet = parse_stylesheet(conditional_ct, SelectorProfile::Restricted).unwrap();
        assert!(
            matches!(
                CapabilityMatrix::CURRENT
                    .check_sheet(&sheet)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{conditional_ct}` must be rejected by ADR-0075 invariant 8"
        );
    }
    // 无条件声明（含 `:scope`）以及条件下的 `container-name` 仍放行。
    for ok_ct in [
        ".card { container-type: inline-size; }",
        ":scope { container-type: inline-size; }",
        "@media (width >= 48rem) { .card { container-name: wide; } }",
    ] {
        let sheet = parse_stylesheet(ok_ct, SelectorProfile::Restricted).unwrap();
        assert!(
            CapabilityMatrix::CURRENT.check_sheet(&sheet).is_ok(),
            "`{ok_ct}` should pass S01"
        );
    }

    // 嵌套在死 `@supports` 分支内的 `@keyframes` / `@property` 被正确裁剪；
    // `@supports` 中转义属性名 `--a\:b` 复解析安全；`@media` / `@container` 拒绝 `var()`。
    let mut dead_kf = parse_stylesheet(
        "@supports (backdrop-filter: blur(8px)) { @keyframes fade { from { opacity: 0; } to { opacity: 1; } } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    CapabilityMatrix::CURRENT
        .check_and_prune_sheet(&mut dead_kf)
        .unwrap();
    assert!(dead_kf.rules.is_empty());

    let bad_media_prop = parse_stylesheet(
        "@media (unknown-feat: 1) { @property --x { syntax: \"*\"; inherits: false; } }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert!(
        CapabilityMatrix::CURRENT
            .check_sheet(&bad_media_prop)
            .is_err()
    );
    let media_var_prop = parse_stylesheet(
        "@media (width >= var(--bp)) { @property --x { syntax: \"*\"; inherits: false; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(
        CapabilityMatrix::CURRENT
            .check_sheet(&media_var_prop)
            .is_err()
    );

    let escaped_supports = parse_stylesheet(
        r"@supports (--a\:b: 1) { .ok { display: flex; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(CapabilityMatrix::CURRENT.rule_supports_active(&escaped_supports.rules[0]));

    let media_var = parse_stylesheet(
        "@media (width >= var(--bp)) { .a { display: flex; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(CapabilityMatrix::CURRENT.check_sheet(&media_var).is_err());

    let cq_var = parse_stylesheet(
        "@container (width >= calc(var(--bp) + 10px)) { .a { display: flex; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(CapabilityMatrix::CURRENT.check_sheet(&cq_var).is_err());

    // `ParenBlock` / `BracketBlock` 在 `ValuePool` 中往返无损。
    let paren_decl = &parse_inline_style("--raw: (flex) [10px];").unwrap()[0];
    let compact = Decl::try_from_parsed(paren_decl).unwrap();
    assert_eq!(compact.value.to_css_value(), paren_decl.value);

    // 事务性自定义属性驻留、剪枝后 hooks 同步、`container` 简写、
    // `transition-property` 列表、`box-shadow` 连续长度、无单位 0 拒绝与单选择器 `@supports`。
    let nan_custom = zenui_css::parser::ParsedDeclaration {
        property: "--poison-nan-txn".to_owned(),
        value: zenui_css::value::CssValue::Number(f64::NAN),
        raw_value: "NaN".to_owned(),
        important: false,
    };
    assert_eq!(
        Decl::try_from_parsed(&nan_custom),
        Err(DeclInternError::NonFiniteNumber)
    );
    assert!(
        !super::property::is_custom_interned("--poison-nan-txn"),
        "failed Value conversion must not intern custom property name"
    );

    let mut ghost_sheet = parse_stylesheet(
        "@supports (display: bogus) { .ghost { color: red; } } .alive { display: flex; }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert_eq!(ghost_sheet.hooks, vec!["ghost", "alive"]);
    CapabilityMatrix::CURRENT
        .check_and_prune_sheet(&mut ghost_sheet)
        .unwrap();
    assert_eq!(ghost_sheet.rules.len(), 1);
    assert_eq!(ghost_sheet.hooks, vec!["alive"]);

    // `container` 简写省略 `/` 表示 `container-name` + `container-type: normal`（S02）。
    for deferred_c in [
        "container: inline-size",
        "container: size",
        "container: sidebar",
    ] {
        assert!(
            matches!(
                check_decl(deferred_c).unwrap_err().status,
                CapabilityStatus::Deferred { step: "S02", .. }
            ),
            "`{deferred_c}` should be Deferred(S02)"
        );
    }
    assert!(matches!(
        check_decl("container: and").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(check_decl("container: card / inline-size").is_ok());

    // `display: -webkit-box` 对齐 S03（`line-clamp-*`）。
    assert!(matches!(
        check_decl("display: -webkit-box").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));

    // `transition-property` 拒绝列表内 `none`/CSS-wide/非标识符，无单位 `0` 与不连续阴影长度被拒。
    for bad_decl in [
        "transition-property: color, initial",
        "transition-property: color, inherit",
        "transition-property: none, color",
        "transition-property: none, none",
        "transition-property: width, initial",
        "transition-property: 123px",
        "transition-duration: 0",
        "rotate: 0",
        "transform: rotate(1)",
        "transform: rotate(calc(0))",
        "box-shadow: 2px red 4px",
        "box-shadow: 2px 4px red var(--extra)",
    ] {
        assert!(
            matches!(
                check_decl(bad_decl).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_decl}` must be Unsupported in S01, got {:?}",
            check_decl(bad_decl)
        );
    }
    assert!(check_decl("transition-property: none").is_ok());
    assert!(check_decl("transition-property: inherit").is_ok());
    assert!(matches!(
        check_decl("transition-property: initial")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    assert!(check_decl("transition: none 150ms").is_ok());
    assert!(check_decl("transition-duration: 0ms").is_ok());
    assert!(check_decl("rotate: 0deg").is_ok());
    assert!(check_decl("transform: rotate(0)").is_ok());
    assert!(matches!(
        check_decl("transform: skew(0)").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    assert!(check_decl("box-shadow: red 2px 4px").is_ok());
    assert!(check_decl("box-shadow: 2px 4px red").is_ok());

    // `@supports selector(...)` 仅接受单个复杂选择器（拒绝逗号列表）。
    let multi_sel_sup = zenui_css::at_rule::parse_supports_condition(
        "selector(.a, .b)",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(!CapabilityMatrix::CURRENT.evaluate_supports(&multi_sel_sup));
    let single_sel_sup =
        zenui_css::at_rule::parse_supports_condition("selector(.a)", SelectorProfile::Restricted)
            .unwrap();
    assert!(CapabilityMatrix::CURRENT.evaluate_supports(&single_sel_sup));

    // 标准简写 `font`/`list-style`/`border-inline-start` 可驻留为 `Decl`，且
    // `text-wrap-mode: balance` / `text-wrap: balance bogus` 闭默认返回 Unsupported。
    for std_decl in [
        "font: inherit",
        "list-style: none",
        "border-inline-start: 1px solid red",
    ] {
        let parsed = &parse_inline_style(std_decl).unwrap()[0];
        let compact = Decl::try_from_parsed(parsed).unwrap();
        assert!(matches!(compact.property, PropertyId::Standard(_)));
    }
    assert!(matches!(
        check_decl("text-wrap-mode: balance").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("text-wrap: balance bogus").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("text-wrap: wrap balance").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S08", .. }
    ));

    // 注释分隔 `@supports` 边界、`(not: flex)`、`!important`、`text-wrap: auto`、
    // `text-decoration-line` / `outline-style` 精确分级与 `outline-color: auto`。
    let eval_sup = |raw: &str| {
        let c = zenui_css::at_rule::parse_supports_condition(raw, SelectorProfile::Restricted)
            .unwrap_or_else(|e| panic!("failed to parse @supports `{raw}`: {e}"));
        CapabilityMatrix::CURRENT.evaluate_supports(&c)
    };
    assert!(!eval_sup("(display: fl/*x*/ex)"));
    assert!(!eval_sup("(padding: 1/*x*/px)"));
    assert!(!eval_sup("(color: rgb/*x*/(0 0 0))"));
    assert!(!eval_sup("selector(vi/*x*/ew)"));
    assert!(eval_sup("(border: 1px/*x*/solid/*x*/red)"));
    assert!(eval_sup("not (not: flex)"));
    assert!(eval_sup("(display: flex !important)"));
    assert!(!eval_sup("(display: flex !important bogus)"));

    assert!(check_decl("text-wrap: auto").is_ok());
    assert!(check_decl("text-wrap: wrap auto").is_ok());
    assert!(check_decl("text-wrap: auto nowrap").is_ok());
    assert!(matches!(
        check_decl("text-wrap-mode: auto").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("text-decoration-line: underline red")
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("text-decoration-line: underline none")
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("text-decoration-line: underline overline")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    assert!(matches!(
        check_decl("outline-style: solid solid").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("outline-color: auto").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));

    // 转义科学计数法维度、自定义属性顶层 `!`、裸 `--`、border/outline 简写精确分级与 `calc(-1px)` 夹紧语义。
    assert!(!eval_sup(r"(opacity: 0\65 0)"));
    assert!(!eval_sup(r"(padding: 1\65 1px)"));
    assert!(!eval_sup(r"(opacity: 1\65 -1)"));
    assert!(!eval_sup("(--x: 1 ! bogus)"));
    assert!(!eval_sup("(--x: 1 !important bogus)"));
    assert!(eval_sup("(--x: (!))"));
    assert!(PropertyId::try_from_css_name("--").is_err());
    assert!(matches!(
        CapabilityMatrix::CURRENT.property_name_status("--"),
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("border: 1px dashed bogus").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("outline-style: hidden").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("outline: 1px hidden red").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("border-style: hidden").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    assert!(matches!(
        check_decl("text-decoration: underline none")
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("text-decoration: none red").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    assert!(check_decl("padding: calc(-1px)").is_ok());
    assert!(check_decl("transition-duration: calc(-1s)").is_ok());

    // `\<newline>` 坏转义在 `@supports` 中保持 false、裸 `--` 禁止经 `Decl::try_from_parsed`
    // 驻留或作为 S01 过渡目标、`outline` `auto` 归入 `<outline-style>`、`text-decoration` 槽位唯一性，
    // 以及多值/简写非法项优先返回 `Unsupported`。
    assert!(!eval_sup("selector(.\\\na)"));
    assert!(!eval_sup("(container-name: \\\na)"));
    let synthetic_bare = zenui_css::parser::ParsedDeclaration {
        property: "--".to_owned(),
        raw_value: "1".to_owned(),
        value: zenui_css::value::CssValue::Number(1.0),
        important: false,
    };
    assert!(matches!(
        Decl::try_from_parsed(&synthetic_bare),
        Err(DeclInternError::UnknownProperty(p)) if p == "--"
    ));
    assert!(!super::property::is_custom_interned("--"));
    assert!(matches!(
        check_decl("transition-property: --").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    assert!(matches!(
        check_decl("transition: -- 150ms").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));

    for deferred_outline in [
        "outline-style: auto",
        "outline: auto",
        "outline: auto 1px",
        "outline: 1px auto",
        "outline: 2px auto red",
        "outline: auto red",
    ] {
        assert!(
            matches!(
                check_decl(deferred_outline).unwrap_err().status,
                CapabilityStatus::Deferred { step: "S03", .. }
            ),
            "`{deferred_outline}` should be Deferred(S03)"
        );
    }
    for bad_outline in [
        "outline: auto solid",
        "outline: solid auto",
        "outline: 2px solid auto",
        "outline: 2px auto auto",
    ] {
        assert!(
            matches!(
                check_decl(bad_outline).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_outline}` must be Unsupported"
        );
    }

    for deferred_td in [
        "text-decoration: red",
        "text-decoration: dashed",
        "text-decoration: wavy",
        "text-decoration: solid",
        "text-decoration: 2px",
        "text-decoration: from-font",
        "text-decoration: underline wavy red 2px",
    ] {
        assert!(
            matches!(
                check_decl(deferred_td).unwrap_err().status,
                CapabilityStatus::Deferred { step: "S03", .. }
            ),
            "`{deferred_td}` should be Deferred(S03)"
        );
    }
    for bad_td in [
        "text-decoration: underline underline",
        "text-decoration: solid dashed",
        "text-decoration: red blue",
        "text-decoration: 2px 4px",
        "text-decoration: auto from-font",
        "text-decoration: none none",
    ] {
        assert!(
            matches!(
                check_decl(bad_td).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_td}` must be Unsupported"
        );
    }

    for bad_multi in [
        "box-shadow: inset bogus",
        "box-shadow: inset 0 2px -4px #000",
        "box-shadow: bogus, invalid",
        "overflow: clip bogus",
        "border-radius: / 1px",
        "border-radius: 1px / 2px / 3px",
        "border-radius: 1px 2px 3px 4px 5px",
        "transition-duration: bogus, invalid",
        "transition-timing-function: bogus, invalid",
        "transition: 10px, 20px",
        "transition: opacity color, transform 150ms",
    ] {
        assert!(
            matches!(
                check_decl(bad_multi).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_multi}` must be Unsupported"
        );
    }
    assert!(matches!(
        check_decl("transition: opacity 150ms, transform 200ms")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    assert!(matches!(check_decl("box-shadow: red var(--a)"), Ok(())));
}

#[test]
fn preserves_whitespace_boundaries_and_closes_capability_gaps() {
    use zenui_css::parser::parse_inline_style;
    use zenui_css::value::{CalcExpr, CssValue, parse_value};

    // 1. 保留自定义属性与 `var()` 回退值中的记号邻接/空白边界（避免 `1px+2px` 与 `1px + 2px` 在驻留池合流）。
    let calc_unspaced =
        Decl::try_from_parsed(&parse_inline_style("width: calc(var(--x, 1px+2px))").unwrap()[0])
            .unwrap();
    let calc_spaced =
        Decl::try_from_parsed(&parse_inline_style("width: calc(var(--x, 1px + 2px))").unwrap()[0])
            .unwrap();
    assert_ne!(calc_unspaced, calc_spaced);
    let calc_unspaced_v = calc_unspaced.value.to_css_value();
    let CssValue::Calc(CalcExpr::Var {
        fallback_raw: Some(fb_u),
        ..
    }) = &calc_unspaced_v
    else {
        panic!("expected CalcExpr::Var");
    };
    let calc_spaced_v = calc_spaced.value.to_css_value();
    let CssValue::Calc(CalcExpr::Var {
        fallback_raw: Some(fb_s),
        ..
    }) = &calc_spaced_v
    else {
        panic!("expected CalcExpr::Var");
    };
    assert!(parse_value(&format!("calc({fb_u})")).is_err());
    assert!(parse_value(&format!("calc({fb_s})")).is_ok());

    let custom_unspaced =
        Decl::try_from_parsed(&parse_inline_style("--x: 1px+2px").unwrap()[0]).unwrap();
    let custom_commented =
        Decl::try_from_parsed(&parse_inline_style("--x: 1px/*c*/+2px").unwrap()[0]).unwrap();
    let custom_spaced =
        Decl::try_from_parsed(&parse_inline_style("--x: 1px + 2px").unwrap()[0]).unwrap();
    let custom_empty = Decl::try_from_parsed(&parse_inline_style("--x:;").unwrap()[0]).unwrap();
    let custom_space = Decl::try_from_parsed(&parse_inline_style("--x: ;").unwrap()[0]).unwrap();
    assert_ne!(custom_unspaced, custom_commented);
    assert_ne!(custom_commented, custom_spaced);
    assert_ne!(custom_unspaced, custom_spaced);
    assert_eq!(custom_empty, custom_space);
    assert_eq!(
        custom_commented.value.author_custom_text().as_deref(),
        Some("1px/*c*/+2px")
    );
    assert_eq!(
        custom_commented.value.raw_custom_text(),
        custom_unspaced.value.raw_custom_text()
    );
    assert_eq!(
        custom_spaced.value.raw_custom_text().as_deref(),
        Some("1px + 2px")
    );
    assert_eq!(
        zenui_css::lexer::tokenize(&custom_commented.value.raw_custom_text().unwrap())
            .unwrap()
            .into_iter()
            .map(|t| t.token)
            .collect::<Vec<_>>(),
        zenui_css::lexer::tokenize("1px+2px")
            .unwrap()
            .into_iter()
            .map(|t| t.token)
            .collect::<Vec<_>>()
    );
    assert!(
        parse_value(&format!(
            "calc({})",
            custom_commented.value.raw_custom_text().unwrap()
        ))
        .is_err()
    );
    assert_eq!(
        zenui_css::lexer::tokenize(&custom_unspaced.value.raw_custom_text().unwrap())
            .unwrap()
            .into_iter()
            .map(|t| t.token)
            .collect::<Vec<_>>(),
        zenui_css::lexer::tokenize("1px+2px")
            .unwrap()
            .into_iter()
            .map(|t| t.token)
            .collect::<Vec<_>>()
    );
    assert!(
        parse_value(&format!(
            "calc({})",
            custom_unspaced.value.raw_custom_text().unwrap()
        ))
        .is_err()
    );
    assert!(
        parse_value(&format!(
            "calc({})",
            custom_spaced.value.raw_custom_text().unwrap()
        ))
        .is_ok()
    );

    let check_decl = |css: &str| {
        let parsed = parse_inline_style(css).expect("declaration parses");
        CapabilityMatrix::CURRENT.check_declaration(&parsed[0])
    };

    // 2. `transform` 遇延后函数时不早退，后续非法或 3D 项必须返回 Unsupported。
    for bad_transform in [
        "transform: skew(10deg) bogus()",
        "transform: skew(10deg) translateZ(1px)",
        "transform: matrix(1, 0, 0, 1, 0, 0) scale(1, 2, 3)",
    ] {
        assert!(
            matches!(
                check_decl(bad_transform).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_transform}` must be Unsupported"
        );
    }
    assert!(matches!(
        check_decl("transform: skew(10deg) translateX(4px)")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));

    // 3. `box-shadow` 拒绝 `inset 2px 4px red var(--extra)`，保留负 spread-radius 放行。
    assert!(matches!(
        check_decl("box-shadow: inset 2px 4px red var(--extra)")
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(check_decl("box-shadow: 0 0 0 -1px red").is_ok());
    assert!(matches!(
        check_decl("box-shadow: 2px 4px inset var(--color)")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));

    // 4. `text-decoration` 要求 line 关键字连续；`border-radius: 0 / 0` 为 Deferred(S03)；
    // `transition` 第 2 个 `<time>`（delay）允许负值；`aspect-ratio: auto <ratio>` 为 Deferred(S02)。
    for split_td in [
        "text-decoration: underline red overline",
        "text-decoration: underline solid overline",
        "text-decoration: underline 2px overline",
    ] {
        assert!(
            matches!(
                check_decl(split_td).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{split_td}` must be Unsupported"
        );
    }
    assert!(matches!(
        check_decl("text-decoration: underline overline red")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    assert!(matches!(
        check_decl("border-radius: 0 / 0").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    assert!(matches!(
        check_decl("border-radius: 1 / 2").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("transition: opacity 150ms -50ms")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    assert!(matches!(
        check_decl("transition: opacity -150ms 50ms")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    for deferred_ar in [
        "aspect-ratio: auto 16 / 9",
        "aspect-ratio: 16 / 9 auto",
        "aspect-ratio: auto 1.5",
    ] {
        assert!(
            matches!(
                check_decl(deferred_ar).unwrap_err().status,
                CapabilityStatus::Deferred { step: "S02", .. }
            ),
            "`{deferred_ar}` should be Deferred(S02)"
        );
    }
    for bad_ar in [
        "aspect-ratio: auto auto",
        "aspect-ratio: auto -1 / 2",
        "aspect-ratio: auto 16 / 0",
    ] {
        assert!(
            matches!(
                check_decl(bad_ar).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_ar}` must be Unsupported"
        );
    }
}

#[test]
fn box_shadow_nfa_aspect_flex_integer_and_custom_raw_regressions() {
    use zenui_css::at_rule::parse_supports_condition;
    use zenui_css::parser::parse_inline_style;
    use zenui_css::selector::SelectorProfile;
    use zenui_css::value::CssValue;

    let check_decl = |css: &str| {
        let parsed = parse_inline_style(css).expect("declaration parses");
        CapabilityMatrix::CURRENT.check_declaration(&parsed[0])
    };

    // 1. 自定义属性任意 `<declaration-value>`（`{ ... }`、`@keyword`）可驻留并往返，`--x: !important` 归为空值。
    let brace_decl = &parse_inline_style("--tokens: { color: red; };").unwrap()[0];
    let at_decl = &parse_inline_style("--token: @foo;").unwrap()[0];
    let brace_compact = Decl::try_from_parsed(brace_decl).unwrap();
    let at_compact = Decl::try_from_parsed(at_decl).unwrap();
    assert_eq!(
        brace_compact.value.raw_custom_text().as_deref(),
        Some("{ color: red; }")
    );
    assert_eq!(
        brace_compact.value.to_css_value(),
        CssValue::RawTokens("{ color: red; }".to_owned())
    );
    assert_eq!(at_compact.value.raw_custom_text().as_deref(), Some("@foo"));
    assert!(
        CapabilityMatrix::CURRENT
            .check_declaration(brace_decl)
            .is_ok()
    );
    assert!(CapabilityMatrix::CURRENT.check_declaration(at_decl).is_ok());

    let empty_plain = Decl::try_from_parsed(&parse_inline_style("--x:;").unwrap()[0]).unwrap();
    let empty_imp =
        Decl::try_from_parsed(&parse_inline_style("--x: !important").unwrap()[0]).unwrap();
    let space_only = Decl::try_from_parsed(&parse_inline_style("--x: ;").unwrap()[0]).unwrap();
    assert_eq!(empty_imp.value, empty_plain.value);
    assert_eq!(empty_imp.value, Value::Empty);
    assert_eq!(empty_imp.value, space_only.value);
    assert!(empty_imp.important);

    let nonempty_imp =
        Decl::try_from_parsed(&parse_inline_style("--x: 1px !important").unwrap()[0]).unwrap();
    assert_eq!(nonempty_imp.value.raw_custom_text().as_deref(), Some("1px"));

    // `@supports` 保留自定义属性空值/空格与 `{ ... }` / `@foo`。
    for sup_ok in [
        "(--x:)",
        "(--x: )",
        "(--tokens: { color: red; })",
        "(--token: @foo)",
    ] {
        let cond = parse_supports_condition(sup_ok, SelectorProfile::Restricted).unwrap();
        assert!(
            CapabilityMatrix::CURRENT.evaluate_supports(&cond),
            "`@supports {sup_ok}` should evaluate true"
        );
    }

    // 2. `box-shadow` 自动机拒绝不可满足的 `var()` 布局，放行所有可满足排列。
    for bad_shadow in [
        "box-shadow: var(--x) red 2px",
        "box-shadow: inset var(--x) red 2px",
        "box-shadow: 2px red var(--x)",
        "box-shadow: 2px 4px red var(--extra)",
        "box-shadow: inset 2px 4px red var(--extra)",
        "box-shadow: 0 2px -4px #000",
    ] {
        assert!(
            matches!(
                check_decl(bad_shadow).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_shadow}` must be Unsupported"
        );
    }
    for ok_shadow in [
        "box-shadow: var(--x) 2px red",
        "box-shadow: 2px var(--x) red",
        "box-shadow: red 2px var(--x)",
        "box-shadow: var(--x) red 2px 4px",
        "box-shadow: red var(--a)",
        "box-shadow: 0 0 0 -1px red",
    ] {
        assert!(
            check_decl(ok_shadow).is_ok(),
            "`{ok_shadow}` should pass S01 CURRENT, got {:?}",
            check_decl(ok_shadow)
        );
    }

    // 3. `aspect-ratio` 含 `var()` / `calc()` 的单比例放行；`flex` 单值数值 `calc()` 放行。
    for ok_ar in [
        "aspect-ratio: var(--w) / var(--h)",
        "aspect-ratio: calc(16) / 9",
        "aspect-ratio: 16 / var(--h)",
        "aspect-ratio: 16 / 9",
    ] {
        assert!(
            check_decl(ok_ar).is_ok(),
            "`{ok_ar}` should pass S01 CURRENT, got {:?}",
            check_decl(ok_ar)
        );
    }
    assert!(matches!(
        check_decl("aspect-ratio: 0 / 9").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("aspect-ratio: calc(16px) / 9")
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));

    assert!(check_decl("flex: calc(1)").is_ok());
    assert!(check_decl("flex: calc(1 + 1)").is_ok());
    assert!(matches!(
        check_decl("flex: calc(1px)").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S02", .. }
    ));
    assert!(matches!(
        check_decl("flex: calc(1deg)").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));

    // 4. `<integer>` 严格记号校验（拒绝 `2.0` / `1e2`，放行 `calc(2.0)`）与 `container` 含 `var()`。
    for bad_int in [
        "z-index: 2.0",
        "z-index: 1e2",
        "grid-column: 2.0",
        "grid-column: 1 / 2.0",
        "grid-column: span 2.0",
        "grid-column-start: 2.0",
    ] {
        assert!(
            matches!(
                check_decl(bad_int).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_int}` must be Unsupported"
        );
    }
    assert!(check_decl("z-index: calc(2.0)").is_ok());
    assert!(check_decl("z-index: -10").is_ok());
    assert!(check_decl("container: var(--name) / inline-size").is_ok());
    assert!(check_decl("container-name: card var(--extra)").is_ok());
    assert!(check_decl("container: card / var(--type)").is_ok());
    assert!(matches!(
        check_decl("position: sticky").unwrap_err().status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        check_decl("position: fixed").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S02", .. }
    ));

    // 5. 非 `calc()` 的 `±infinity` 拒绝驻留、`calc(infinity * 1px)` 保持合法、
    // `repeat()` / `steps()` `<integer>` 严格记号校验、`transition: var(--dur) -150ms`、
    // `background` 逐层语法分级与 `color-mix(in display-p3, ...)` / `hwb(0 0 0)` 放行。
    for non_finite in [
        CssValue::Number(f64::INFINITY),
        CssValue::Number(f64::NEG_INFINITY),
        CssValue::Percentage(f64::INFINITY),
        CssValue::Dimension {
            value: f64::INFINITY,
            unit: zenui_css::value::Unit::Px,
        },
        CssValue::Ratio {
            numerator: f64::INFINITY,
            denominator: 1.0,
        },
        CssValue::List {
            separator: zenui_css::value::ListSeparator::Space,
            items: vec![CssValue::Number(f64::INFINITY)],
        },
    ] {
        assert_eq!(
            Value::try_from_css(&non_finite),
            Err(DeclInternError::NonFiniteNumber)
        );
    }
    let inf_custom = zenui_css::parser::ParsedDeclaration {
        property: "--poison-inf-txn".to_owned(),
        raw_value: "inf".to_owned(),
        value: CssValue::Number(f64::INFINITY),
        important: false,
    };
    assert_eq!(
        Decl::try_from_parsed(&inf_custom),
        Err(DeclInternError::NonFiniteNumber)
    );
    assert!(!super::property::is_custom_interned("--poison-inf-txn"));
    let rounded_full = &parse_inline_style("border-radius: calc(infinity * 1px)").unwrap()[0];
    assert!(matches!(
        Decl::try_from_parsed(rounded_full).unwrap().value,
        Value::Calc(_)
    ));

    for bad_fn_int in [
        "grid-template-columns: repeat(2.0, 1fr)",
        "grid-template-columns: repeat(1e2, 1fr)",
        "grid-template-rows: repeat(2.0, 1fr)",
        "grid-template-columns: repeat(2, 1fr) repeat(2.0, 1fr)",
        "transition-timing-function: steps(2.0)",
        "transition-timing-function: steps(1e2)",
        "transition: opacity 150ms steps(2.0)",
        "transition: opacity 150ms cubic-bezier(0.4, 0.0, 0.2, 1.0), opacity 150ms steps(2.0)",
    ] {
        assert!(
            matches!(
                check_decl(bad_fn_int).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_fn_int}` must be Unsupported"
        );
    }
    assert!(check_decl("grid-template-columns: repeat(calc(2.0), 1fr)").is_ok());
    assert!(check_decl("grid-template-columns: repeat(2, 0.0)").is_ok());
    assert!(
        !CapabilityMatrix::CURRENT.evaluate_supports(
            &parse_supports_condition(
                "(grid-template-columns: repeat(2.0, 1fr))",
                SelectorProfile::Restricted
            )
            .unwrap()
        )
    );
    assert!(
        CapabilityMatrix::CURRENT.evaluate_supports(
            &parse_supports_condition(
                "(grid-template-columns: repeat(calc(2.0), 1fr))",
                SelectorProfile::Restricted
            )
            .unwrap()
        )
    );
    assert!(matches!(
        check_decl("transition-timing-function: steps(calc(2.0))")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    assert!(matches!(
        check_decl("transition: var(--dur) -150ms")
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));

    for bad_bg in [
        "background: red red",
        "background: red blue",
        "background: /",
        "background: center /",
        "background: red, blue",
        "background: linear-gradient(red, blue) linear-gradient(green, yellow)",
        "background: center no-repeat / cover",
        "background: center red / cover",
        "background: var(--img) center /",
        "background: var(--img) center / no-repeat",
        "background: var(--img) url(a.png) / cover",
    ] {
        assert!(
            matches!(
                check_decl(bad_bg).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_bg}` must be Unsupported"
        );
    }
    for deferred_bg in [
        "background: url(https://example.test/a/*b*/c.png) center / cover no-repeat, linear-gradient(red, blue) #fff",
        "background: center / var(--sz) no-repeat",
        "background: var(--pos) / cover",
        "background-image: url()",
    ] {
        assert!(
            matches!(
                check_decl(deferred_bg).unwrap_err().status,
                CapabilityStatus::Deferred { step: "S03", .. }
            ),
            "`{deferred_bg}` should be Deferred(S03)"
        );
    }
    for bad_tr in [
        "transition: var(--dur) -150ms -200ms",
        "transition: -150ms -200ms opacity",
    ] {
        assert!(
            matches!(
                check_decl(bad_tr).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_tr}` must be Unsupported"
        );
    }
    assert!(check_decl("color: color-mix(in display-p3, red, blue)").is_ok());
    assert!(check_decl("color: color-mix(in oklab, red 0%, blue 0%)").is_ok());
    assert!(check_decl("color: hwb(0 0 0)").is_ok());
    assert!(check_decl("color: var(--x,,)").is_ok());
    assert!(
        CapabilityMatrix::CURRENT.evaluate_supports(
            &parse_supports_condition(
                "(color: color-mix(in oklab, red 0%, blue 0%))",
                SelectorProfile::Restricted
            )
            .unwrap()
        )
    );
    assert!(CapabilityMatrix::CURRENT.evaluate_supports(
        &parse_supports_condition("(color: var(--x,,))", SelectorProfile::Restricted).unwrap()
    ));

    // 整数上下文 `calc()` 拒绝非有限/越界常量结果（保留动态 `var()` 与长度 `calc(infinity * 1px)`），
    // `animation` 拒绝明显非法字面量并保留合法延后简写。
    for bad_calc_or_anim in [
        "z-index: calc(infinity)",
        "z-index: calc(-infinity)",
        "z-index: calc(infinity - infinity)",
        "grid-template-columns: repeat(calc(infinity), 1fr)",
        "grid-template-columns: repeat(calc(0), 1fr)",
        "grid-template-columns: repeat(calc(-1), 1fr)",
        "grid-column-start: calc(infinity)",
        "grid-column-start: calc(0)",
        "grid-column: span calc(0)",
        "transition-timing-function: steps(calc(infinity))",
        "transition-timing-function: steps(calc(0))",
        "transition-timing-function: steps(calc(1), jump-none)",
        "animation: 123px",
        "animation: #fff",
        "animation: -1s -2s fade",
        "animation: default 1s",
        "animation: steps(2.0) 1s fade",
        // 全量数值/色道/百分比 `calc()` 非有限与 `NaN`、`cubic-bezier` 常量 x 越界。
        "flex-grow: calc(infinity)",
        "flex-grow: calc(infinity - infinity)",
        "flex-shrink: calc(-infinity)",
        "flex: calc(infinity)",
        "flex: calc(infinity) 1 auto",
        "aspect-ratio: calc(infinity)",
        "aspect-ratio: calc(infinity) / 9",
        "line-height: calc(infinity)",
        "font-weight: calc(infinity)",
        "stroke-width: calc(infinity)",
        "color: rgb(calc(infinity) 0 0)",
        "color: rgb(calc(infinity - infinity) 0 0)",
        "color: hsl(calc(infinity) 50% 50%)",
        "color: hsl(calc(infinity * 1deg) 50% 50%)",
        "color: color-mix(in oklab, red calc(infinity * 1%), blue)",
        "opacity: calc(infinity * 1%)",
        "opacity: calc((infinity - infinity) * 1%)",
        "scale: calc(infinity * 1%)",
        "width: calc((infinity - infinity) * 1px)",
        "width: calc(0 * infinity * 1px)",
        "transition-timing-function: cubic-bezier(calc(-1), 0, 0, 1)",
        "transition-timing-function: cubic-bezier(calc(2), 0, 0, 1)",
        "transition-timing-function: linear(0)",
    ] {
        assert!(
            matches!(
                check_decl(bad_calc_or_anim).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_calc_or_anim}` must be Unsupported in CURRENT"
        );
    }
    for ok_calc_expr in [
        "border-radius: calc(infinity * 1px)",
        "z-index: calc(2.0)",
        "z-index: calc(var(--z) + 1)",
        "grid-template-columns: repeat(calc(2.0), 1fr)",
        "grid-template-columns: repeat(calc(var(--cols) + 1), 1fr)",
        "grid-column-start: calc(2.5)",
        "transition-timing-function: cubic-bezier(calc(0.5), 0, 0, 1)",
    ] {
        assert!(
            check_decl(ok_calc_expr).is_ok(),
            "`{ok_calc_expr}` should pass CURRENT"
        );
    }
    assert!(matches!(
        check_decl("background: 0 / 0").unwrap_err().status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    for def_s06 in [
        "transition-timing-function: steps(calc(2.0))",
        "transition-timing-function: steps(calc(2), jump-none)",
        "transition-timing-function: linear(0, 1)",
        "transition-timing-function: linear(0, 0.25 50%, 1)",
        "transition: opacity -150ms",
        "transition: -150ms 300ms opacity",
        "transition: var(--dur) -150ms 100ms",
        "animation: -1s fade",
        "animation: -1s 2s fade",
        "animation: highlight 1s",
        "animation: canvas 1s",
        "animation: currentColor 1s",
        r#"animation: "default" 1s"#,
        "animation: fade-in 300ms ease-in-out infinite",
        "animation: var(--animate-bounce)",
        "animation: spin 1s linear infinite, pulse 2s ease",
    ] {
        assert!(
            matches!(
                check_decl(def_s06).unwrap_err().status,
                CapabilityStatus::Deferred { step: "S06", .. }
            ),
            "`{def_s06}` should be Deferred(S06)"
        );
    }

    // 跨单位常量折叠、禁止 `<number> + <percentage>`、`flex`/`aspect-ratio`/`transition`/
    // `linear()`/`<auto-repeat>`/`<bg-position>`/`var()` 回退值与 `@supports` 全量回归。
    for bad_cross_unit in [
        // 混合可换算单位常量 `calc()` 非有限/NaN
        "color: hsl(calc(infinity * 1deg + 0rad) 50% 50%)",
        "color: hsl(calc(infinity * 1turn + 0deg) 50% 50%)",
        "width: calc(infinity * 1pt - infinity * 1px)",
        "transition-duration: calc(infinity * 1s - infinity * 1ms)",
        "transition-duration: calc(infinity * 1s)",
        "rotate: calc(infinity * 1deg)",
        "opacity: calc(NaN)",
        "width: calc(NaN * 1px)",
        "color: rgb(calc(NaN) 0 0)",
        // 禁止 `<number> + <percentage>`
        "opacity: calc(50% + 0.5)",
        "scale: calc(100% + 1)",
        "transform: scale(calc(1 + 10%))",
        // `flex` 非法前置无单位 `0` / 数值 `calc()` 基底
        "flex: 0 1 1",
        "flex: calc(0) 1 1",
        "flex: 1 1 calc(0)",
        // `aspect-ratio` 常量非正 `calc()`
        "aspect-ratio: calc(0)",
        "aspect-ratio: calc(-1)",
        "aspect-ratio: calc(0) / 9",
        "aspect-ratio: 16 / calc(0)",
        // `transition-property` / `transition` 拒绝 `default` 与多图层 `none` 与重复槽位
        "transition-property: default",
        "transition-property: color, default",
        "transition: default 150ms",
        "transition: none, color 150ms",
        "transition: none 150ms, color 150ms",
        "transition: color 150ms, none 150ms",
        "transition: color 150ms allow-discrete normal",
        "transition: color 150ms ease linear",
        // Chrome 158 简写自左向右贪心匹配：`ease` 占据 easing 槽位后 `cubic-bezier(...)` 报冲突。
        "transition: ease 150ms cubic-bezier(0.4, 0, 0.2, 1)",
        "animation: ease 1s cubic-bezier(0.4, 0, 0.2, 1)",
        "animation: infinite 1s 2",
        // `linear()` 拒绝首尾分裂百分比
        "transition-timing-function: linear(10% 0 20%, 1)",
        // CSS Grid `<auto-repeat>` 必须为 `<fixed-size>`、至多一个、且列表内其余轨道均为 `<fixed-size>`
        "grid-template-columns: repeat(auto-fill, 1fr)",
        "grid-template-columns: repeat(auto-fill, 1fr 100px)",
        "grid-template-columns: repeat(auto-fill, auto)",
        "grid-template-columns: repeat(auto-fill, minmax(auto, 1fr))",
        "grid-template-columns: repeat(auto-fill, minmax(1fr, 100px))",
        "grid-template-columns: repeat(auto-fill, fit-content(100px))",
        "grid-template-columns: repeat(auto-fill, 100px) repeat(auto-fit, 100px)",
        "grid-template-columns: 1fr repeat(auto-fill, 100px)",
        "grid-template-columns: repeat(2, 1fr) repeat(auto-fill, 100px)",
        // `background` 非法 `<bg-position>` 与重复 `text` 裁剪盒
        "background: url(a.png) left right",
        "background: url(a.png) top bottom",
        "background: url(a.png) top 10px",
        "background: url(a.png) 10px left",
        "background: url(a.png) 10px 20px 30px",
        "background: url(a.png) 10px 20px 30px 40px",
        "background: url(a.png) left top 10px 20px",
        "background: url(a.png) 10px 20px left",
        "background: url(a.png) center 10px 20px",
        "background: url(a.png) text text",
    ] {
        assert!(
            matches!(
                check_decl(bad_cross_unit).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_cross_unit}` must be Unsupported in CURRENT, got {:?}",
            check_decl(bad_cross_unit)
        );
    }
    // `min(50%, 0.5)` 在解析期即因 `<percentage>` 与 `<number>` 量纲不兼容被拒绝。
    assert!(parse_inline_style("opacity: min(50%, 0.5)").is_err());
    assert!(
        CompiledSheet::parse_css(".x { opacity: min(50%, 0.5); }", CapabilityMatrix::CURRENT)
            .is_err()
    );

    for ok_grid_and_calc in [
        "opacity: calc(10%)",
        "opacity: calc(50% * 2)",
        "scale: calc(100% + 50%)",
        "aspect-ratio: calc(16) / calc(9)",
        "grid-template-columns: repeat(auto-fill, 100px 200px)",
        "grid-template-columns: repeat(auto-fill, minmax(100px, 1fr))",
        "grid-template-columns: repeat(auto-fill, minmax(auto, 100px))",
        "grid-template-columns: repeat(auto-fill, 0)",
        "grid-template-columns: 100px repeat(auto-fill, 100px)",
        "grid-template-columns: repeat(2, 100px) repeat(auto-fill, 100px)",
        "grid-column: 2 span",
        "grid-column: 2 / 3 span",
    ] {
        assert!(
            check_decl(ok_grid_and_calc).is_ok(),
            "`{ok_grid_and_calc}` should pass CURRENT, got {:?}",
            check_decl(ok_grid_and_calc)
        );
    }

    for def_s02_flex in [
        "flex: 0px 1 1",
        "flex: calc(0px) 1 1",
        "flex: auto 0 0",
        "flex: 1 calc(0)",
        "flex: calc(0) 1",
        "flex: calc(var(--x)) 1 1",
        "flex: calc(var(--x) * 2) 1 1",
    ] {
        assert!(
            matches!(
                check_decl(def_s02_flex).unwrap_err().status,
                CapabilityStatus::Deferred { step: "S02", .. }
            ),
            "`{def_s02_flex}` should be Deferred(S02)"
        );
    }

    for def_s03_bg in [
        "background: url(a.png) left 10px top 20px / 50% auto",
        "background: url(a.png) left 10px top",
        "background: url(a.png) center 10px",
        "background: url(a.png) 10px center",
        "background: url(a.png) left top 10px",
        "background: url(a.png) text border-box",
        "background: url(a.png) border-box text",
    ] {
        assert!(
            matches!(
                check_decl(def_s03_bg).unwrap_err().status,
                CapabilityStatus::Deferred { step: "S03", .. }
            ),
            "`{def_s03_bg}` should be Deferred(S03)"
        );
    }

    for def_s06_motion in [
        "transition-property: red",
        "transition-property: transparent",
        "transition-property: currentColor",
        "transition-property: canvas",
        "transition: red 1s",
        "transition: transparent 150ms",
        "transition: currentColor 150ms ease",
        "transition: normal normal 150ms",
        "transition: allow-discrete normal 150ms",
        "transition: allow-discrete allow-discrete 150ms",
        "transition: ease ease 150ms",
        "transition: cubic-bezier(0.4, 0, 0.2, 1) 150ms ease",
        "animation: cubic-bezier(0.4, 0, 0.2, 1) 1s ease",
        "animation: 2 1s infinite",
        "transition-timing-function: linear(10% 0, 1)",
        "transition-timing-function: linear(10% 20% 0, 1)",
        "transition-timing-function: linear(0 10%, 50% 1)",
    ] {
        assert!(
            matches!(
                check_decl(def_s06_motion).unwrap_err().status,
                CapabilityStatus::Deferred { step: "S06", .. }
            ),
            "`{def_s06_motion}` should be Deferred(S06), got {:?}",
            check_decl(def_s06_motion)
        );
    }

    // `@supports` 中任意合法 `var()` 回退值与 `FULL_CASCADE` 下的 `calc(NaN)`。
    for sup_ok in ["(color: var(--x, @foo))", "(color: var(--x, {color:red;}))"] {
        let cond =
            zenui_css::at_rule::parse_supports_condition(sup_ok, SelectorProfile::Restricted)
                .unwrap();
        assert!(CapabilityMatrix::CURRENT.evaluate_supports(&cond));
    }
    for sup_false in [
        "(color: var(--x, 1;2))",
        "(color: var(--x, !foo))",
        "(color: var(--x, var(foo)))",
        "(opacity: calc(50% + 0.5))",
        "(opacity: calc(NaN))",
    ] {
        let cond =
            zenui_css::at_rule::parse_supports_condition(sup_false, SelectorProfile::Restricted)
                .unwrap();
        assert!(
            !CapabilityMatrix::CURRENT.evaluate_supports(&cond),
            "`{sup_false}` must evaluate false in CURRENT"
        );
    }
    let nan_cond = zenui_css::at_rule::parse_supports_condition(
        "(opacity: calc(NaN))",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    assert!(CapabilityMatrix::FULL_CASCADE.evaluate_supports(&nan_cond));

    // CSS Values 4 阶梯/三角/指数数学函数在 FULL_CASCADE 与 Decl 驻留中无损解析，在 S01 CURRENT 中闭默认拒绝。
    for (prop, val) in [
        ("width", "calc(round(10px, 2px))"),
        ("width", "round(nearest, 10px, 2px)"),
        ("opacity", "calc(round(1 + 2))"),
        ("width", "calc(mod(10px, 3px))"),
        ("color", "oklch(mod(0.5 + 0.1, 1) 0.2 120)"),
        ("color", "hsl(atan2(1px, 2px) 50% 50%)"),
    ] {
        let parsed = Decl::parse_inline(&format!("{prop}: {val}"))
            .unwrap_or_else(|e| panic!("Decl::parse_inline failed on `{prop}: {val}`: {e}"));
        assert_eq!(parsed.len(), 1);
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .check_declaration_css(prop, val)
                .is_ok(),
            "`{prop}: {val}` should pass FULL_CASCADE"
        );
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css(prop, val)
                .is_err(),
            "`{prop}: {val}` must not pass S01 CURRENT"
        );
    }
    assert!(
        CapabilityMatrix::CURRENT
            .check_stylesheet_css(
                r#"@property --step { syntax: "<length>"; inherits: false; initial-value: round(10em, 2em); }"#
            )
            .is_err()
    );

    // CalcExpr::MathFn 驻留键区分关键字参数、不同舍入策略与不同参数元数，且等价声明命中同一 Value。
    let r_plain = Decl::parse_inline("width: round(10px, 2px)").unwrap()[0];
    let r_plain_again = Decl::parse_inline("width: round(10px, 2px)").unwrap()[0];
    let r_nearest = Decl::parse_inline("width: round(nearest, 10px, 2px)").unwrap()[0];
    let r_up = Decl::parse_inline("width: round(up, 10px, 2px)").unwrap()[0];
    let r_down = Decl::parse_inline("width: round(down, 10px, 2px)").unwrap()[0];
    let h2 = Decl::parse_inline("width: hypot(3px, 4px)").unwrap()[0];
    let h3 = Decl::parse_inline("width: hypot(3px, 4px, 5px)").unwrap()[0];
    assert_eq!(r_plain, r_plain_again);
    assert_ne!(r_plain, r_nearest);
    assert_ne!(r_plain, r_up);
    assert_ne!(r_up, r_down);
    assert_ne!(h2, h3);
    assert_eq!(
        r_up.value.to_css_value(),
        zenui_css::value::parse_value("round(up, 10px, 2px)").unwrap()
    );

    // `@property` 在 S01 CURRENT 下拒绝 3D 变换初值（Unsupported）并延后 2D `skew`/`matrix`（S03），
    // 防止通过 `transform: var(--t)` 绕过 2D 能力边界；`FULL_CASCADE` 正常放行。
    for prop_3d in [
        "@property --t { syntax: \"<transform-function>\"; inherits: false; initial-value: perspective(1px); } .a { transform: var(--t); }",
        "@property --t { syntax: \"<transform-function>\"; inherits: false; initial-value: translateZ(4px); } .a { transform: var(--t); }",
        "@property --t { syntax: \"<transform-list>\"; inherits: false; initial-value: translateX(4px) rotateX(45deg); } .a { transform: var(--t); }",
        "@property --t { syntax: \"<transform-function>\"; inherits: false; initial-value: matrix3d(1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1); }",
    ] {
        let err = CapabilityMatrix::CURRENT
            .check_stylesheet_css(prop_3d)
            .expect_err("3D @property transform must be rejected in CURRENT");
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { reason, .. } if reason.contains("3D")),
            "expected 3D Unsupported for `{prop_3d}`, got {:?}",
            err.status
        );
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .check_stylesheet_css(prop_3d)
                .is_ok(),
            "FULL_CASCADE must accept valid CSS `{prop_3d}`"
        );
    }
    let err_skew = CapabilityMatrix::CURRENT
        .check_stylesheet_css(
            "@property --t { syntax: \"<transform-function>\"; inherits: false; initial-value: skew(10deg); } .a { transform: var(--t); }",
        )
        .expect_err("skew @property transform must be deferred to S03 in CURRENT");
    assert!(matches!(
        err_skew.status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    let err_skew_bogus = CapabilityMatrix::CURRENT
        .check_stylesheet_css(
            "@property --t { syntax: \"<transform-function>\"; inherits: false; initial-value: skew(10deg) bogus; }",
        )
        .expect_err("malformed skew @property initial-value must be Unsupported");
    assert!(matches!(
        err_skew_bogus.status,
        CapabilityStatus::Unsupported { .. }
    ));

    // `@media <type> and not (...)`、含数学函数范围查询的 `@container` 与仅具名 `@container` 的能力边界。
    assert!(
        CapabilityMatrix::CURRENT
            .check_stylesheet_css(
                "@media screen and not (width >= 40rem) { .a { display: flex; } }"
            )
            .is_ok()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_stylesheet_css(
                "@container (calc(10rem + 2rem) <= width) { .a { display: flex; } }"
            )
            .is_ok()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_stylesheet_css("@container sidebar { .inner { color: red; } }")
            .is_err()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_stylesheet_css("@container sidebar { .inner { color: red; } }")
            .is_ok()
    );

    // CSS Images 4 单色标渐变（参考 Chrome 158 `CSS.supports === true`）归类为 Deferred(S03)，非 Unsupported。
    for single_stop in [
        ".a { background-image: linear-gradient(red); }",
        ".a { background-image: radial-gradient(red); }",
        ".a { background-image: conic-gradient(red); }",
    ] {
        let err = CapabilityMatrix::CURRENT
            .check_stylesheet_css(single_stop)
            .expect_err("single-stop gradient must be deferred to S03 in CURRENT");
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step: "S03", .. }),
            "`{single_stop}` expected Deferred(S03), got {:?}",
            err.status
        );
    }
}
