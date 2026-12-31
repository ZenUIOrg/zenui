use super::*;

#[test]
fn computes_adr_0074_specificity_counterexamples() {
    let hover_p4 =
        parse_complex_selector(".hover\\:p-4:hover", SelectorProfile::Restricted).unwrap();
    let dark_p2 = parse_complex_selector(".dark\\:p-2", SelectorProfile::Restricted).unwrap();
    assert_eq!(hover_p4.specificity().as_array(), [0, 2, 0]);
    assert_eq!(dark_p2.specificity().as_array(), [0, 1, 0]);
    assert!(hover_p4.specificity() > dark_p2.specificity());

    let has_h1 = parse_complex_selector(".has-h1:has(h1)", SelectorProfile::FullCascade).unwrap();
    assert_eq!(has_h1.specificity().as_array(), [0, 1, 1]);
    assert!(hover_p4.specificity() > has_h1.specificity());

    let where_sel =
        parse_complex_selector(".a:where(#id, .b:hover)", SelectorProfile::Restricted).unwrap();
    assert_eq!(where_sel.specificity().as_array(), [0, 1, 0]);

    let is_sel = parse_complex_selector(
        ".a:is(view, [data-open]:hover)",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert_eq!(is_sel.specificity().as_array(), [0, 3, 0]);

    let before = parse_complex_selector(".a::before", SelectorProfile::Restricted).unwrap();
    assert_eq!(before.specificity().as_array(), [0, 1, 1]);
}

#[test]
fn restricted_profile_rejects_unsupported_forms_with_hints() {
    assert!(parse_selector_list("div", SelectorProfile::Restricted).is_err());
    assert!(parse_selector_list(".a::marker", SelectorProfile::Restricted).is_err());
    assert!(parse_selector_list(".a:has(:has(.b))", SelectorProfile::Restricted).is_err());
    assert!(parse_selector_list(".a:has(.b .c)", SelectorProfile::Restricted).is_err());
    assert!(parse_selector_list(".a:not(.b > .c)", SelectorProfile::Restricted).is_err());
    assert!(parse_selector_list("[data-x|=en]", SelectorProfile::Restricted).is_err());
    assert!(
        parse_selector_list(
            "[data-slot=\"row\"]:has(:checked) [data-slot=\"label\"]",
            SelectorProfile::Restricted
        )
        .is_ok()
    );
}

#[test]
fn an_plus_b_matches_expected_positions() {
    let odd = parse_an_plus_b(&tokenize("odd").unwrap(), 0).unwrap();
    assert!(odd.matches(1) && !odd.matches(2) && odd.matches(3));
    let first_three = parse_an_plus_b(&tokenize("-n+3").unwrap(), 0).unwrap();
    assert!(first_three.matches(1) && first_three.matches(3) && !first_three.matches(4));
}

#[test]
fn attribute_selector_preserves_explicit_i_and_s_flags() {
    let parse_flag = |sel: &str| {
        let parsed = parse_complex_selector(sel, SelectorProfile::Restricted).unwrap();
        match &parsed.head.simples[0] {
            SimpleSelector::Attribute(a) => a.case_sensitivity,
            other => panic!("expected attribute selector, got {other:?}"),
        }
    };
    assert_eq!(parse_flag("[data-k=v]"), AttrCaseSensitivity::Default);
    assert_eq!(parse_flag("[data-k=v i]"), AttrCaseSensitivity::Insensitive);
    assert_eq!(parse_flag("[data-k=v s]"), AttrCaseSensitivity::Sensitive);
    assert_eq!(parse_flag("[data-k=v S]"), AttrCaseSensitivity::Sensitive);
    assert!(parse_complex_selector("[data-k=v x]", SelectorProfile::Restricted).is_err());

    // 伪元素不得出现在组合符之前，`An+B` 系数与 `n` 或前导一元符号之后不得有空白。
    assert!(parse_selector_list(".a::before .b", SelectorProfile::FullCascade).is_err());
    assert!(parse_selector_list(".a::after > .b", SelectorProfile::FullCascade).is_err());
    assert!(parse_an_plus_b(&tokenize("2 n + 1").unwrap(), 0).is_err());
    assert!(parse_an_plus_b(&tokenize("2/*c*/n").unwrap(), 0).is_err());
    assert!(parse_an_plus_b(&tokenize("o d d").unwrap(), 0).is_err());
    assert!(parse_an_plus_b(&tokenize("+ 3").unwrap(), 0).is_err());
    assert!(parse_an_plus_b(&tokenize("- n").unwrap(), 0).is_err());
    assert!(parse_an_plus_b(&tokenize("2n + 1").unwrap(), 0).is_ok());
    assert!(parse_an_plus_b(&tokenize("+n").unwrap(), 0).is_ok());
    assert!(parse_an_plus_b(&tokenize("-n + 3").unwrap(), 0).is_ok());
}

#[test]
fn combinator_chain_length_is_bounded() {
    let ok_chain = std::iter::repeat_n(".a", MAX_COMBINATOR_CHAIN + 1)
        .collect::<Vec<_>>()
        .join(" > ");
    assert!(parse_complex_selector(&ok_chain, SelectorProfile::FullCascade).is_ok());

    let too_long = std::iter::repeat_n(".a", MAX_COMBINATOR_CHAIN + 2)
        .collect::<Vec<_>>()
        .join(" > ");
    let err = parse_complex_selector(&too_long, SelectorProfile::FullCascade).unwrap_err();
    assert!(
        err.message().contains("combinator chain"),
        "unexpected error: {}",
        err.message()
    );
}

#[test]
fn full_cascade_is_and_where_are_forgiving_while_not_and_unforgiving_stay_strict() {
    // FullCascade `:is()` 与 `:where()` 丢弃非法分支并保留有效分支。
    let is_mixed = parse_complex_selector(
        ":is(.a, .b::before, :unknown-foo)",
        SelectorProfile::FullCascade,
    )
    .expect("forgiving :is");
    assert_eq!(is_mixed.specificity().as_array(), [0, 1, 0]);
    match &is_mixed.head.simples[0] {
        SimpleSelector::PseudoClass(PseudoClass::Is(list)) => assert_eq!(list.len(), 1),
        other => panic!("expected :is(), got {other:?}"),
    }

    let where_mixed =
        parse_complex_selector(":where(.a, .b::before)", SelectorProfile::FullCascade)
            .expect("forgiving :where");
    assert_eq!(where_mixed.specificity().as_array(), [0, 0, 0]);
    match &where_mixed.head.simples[0] {
        SimpleSelector::PseudoClass(PseudoClass::Where(list)) => assert_eq!(list.len(), 1),
        other => panic!("expected :where(), got {other:?}"),
    }

    // 空列表或全部非法时返回合法但不命中任何元素的空列表，特异性为 0。
    for empty_like in [":is()", ":is(,)", ":is(.a::before)", ":where(.a::before)"] {
        let parsed = parse_complex_selector(empty_like, SelectorProfile::FullCascade)
            .expect("empty forgiving selector");
        assert_eq!(parsed.specificity().as_array(), [0, 0, 0]);
    }

    // `:not()`、受限档位与非容错入口保持严格校验。
    assert!(parse_complex_selector(":not(.a, .b::before)", SelectorProfile::FullCascade).is_err());
    assert!(parse_complex_selector(":is(.a, :unknown-foo)", SelectorProfile::Restricted).is_err());
    assert!(
        parse_complex_selector_unforgiving(":is(.a, :unknown-foo)", SelectorProfile::FullCascade)
            .is_err()
    );
    assert!(parse_complex_selector_unforgiving(":is()", SelectorProfile::FullCascade).is_err());
    assert!(
        parse_complex_selector_unforgiving(":is(.a, .b)", SelectorProfile::FullCascade).is_ok()
    );

    // 嵌套深度上限仍不可被容错解析静默吞掉。
    let mut deep = ".a".to_owned();
    for _ in 0..=MAX_SELECTOR_DEPTH {
        deep = format!(":is({deep})");
    }
    let err = parse_complex_selector(&deep, SelectorProfile::FullCascade).unwrap_err();
    assert!(
        err.message().contains("maximum depth"),
        "expected depth error, got: {}",
        err.message()
    );
}

#[test]
fn full_cascade_parses_webkit_details_marker() {
    let sel = parse_complex_selector(".m *::-webkit-details-marker", SelectorProfile::FullCascade)
        .unwrap();
    assert_eq!(
        sel.tail[0].1.pseudo_element,
        Some(PseudoElement::Other("-webkit-details-marker".to_owned()))
    );
}

#[test]
fn selectors_4_nth_child_of_and_strict_supports_selector() {
    let nth = parse_complex_selector(
        ":nth-child(2n+1 of .x, #hero)",
        SelectorProfile::FullCascade,
    )
    .expect("parse :nth-child(... of S)");
    // 特异性为 (0, 1, 0) + max(spec(S)) = (0, 1, 0) + (1, 0, 0) = (1, 1, 0)。
    assert_eq!(nth.specificity().as_array(), [1, 1, 0]);
    let mut hooks = Vec::new();
    nth.collect_class_hooks(&mut hooks);
    assert_eq!(hooks, vec!["x".to_owned()]);

    let nth_last =
        parse_complex_selector(":nth-last-child(2 of .a, .b)", SelectorProfile::FullCascade)
            .expect("parse :nth-last-child(... of S)");
    assert_eq!(nth_last.specificity().as_array(), [0, 2, 0]);

    // `of S` 按非容错语义解析，拒绝未知伪类、空列表、伪元素、`:nth-of-type(... of ...)` 及受限档位。
    for bad in [
        ":nth-child(1 of .x, :unknown-bad)",
        ":nth-child(1 of )",
        ":nth-child(1 of .x::before)",
        ":nth-of-type(1 of .x)",
    ] {
        assert!(
            parse_complex_selector(bad, SelectorProfile::FullCascade).is_err(),
            "expected `{bad}` to be rejected"
        );
    }
    assert!(parse_complex_selector(":nth-child(2n+1 of .x)", SelectorProfile::Restricted).is_err());

    // 嵌套规则中 `of S` 内的 `&` 正确展开。
    let parsed = crate::parser::parse_stylesheet(
        ".card { &:nth-child(2n+1 of &.active) { color: red; } }",
        SelectorProfile::FullCascade,
    )
    .expect("nested :nth-child(... of &)");
    assert_eq!(parsed.rules.len(), 1);

    // `@supports selector(...)` 严格入口：`:dir(up)` / `::marker` / `:-moz-focusring` 合法，未知伪元素/厂商伪类拒绝。
    assert!(parse_complex_selector_unforgiving(":dir(up)", SelectorProfile::FullCascade).is_ok());
    assert!(parse_complex_selector_unforgiving("::marker", SelectorProfile::FullCascade).is_ok());
    assert!(
        parse_complex_selector_unforgiving(":-moz-focusring", SelectorProfile::FullCascade).is_ok()
    );
    assert!(parse_complex_selector_unforgiving("::bogus", SelectorProfile::FullCascade).is_err());
    assert!(
        parse_complex_selector_unforgiving(":-webkit-bogus", SelectorProfile::FullCascade).is_err()
    );

    // 样式表中的 `:nth-child(2n of :is(.a, :bogus))` 合法（内层 `:is()` 保持容错），
    // 但 `@supports selector(...)` 严格入口下内层 `:is()` 也不可容错通过未知伪类。
    assert!(
        parse_complex_selector(
            ":nth-child(2n of :is(.a, :bogus))",
            SelectorProfile::FullCascade
        )
        .is_ok(),
        "nested forgiving :is() inside `of S` must remain valid in stylesheets"
    );
    assert!(
        parse_complex_selector_unforgiving(
            ":nth-child(2n of :is(.a, :bogus))",
            SelectorProfile::FullCascade
        )
        .is_err(),
        "nested :is() inside `of S` must be unforgiving in @supports selector()"
    );
    assert!(
        parse_complex_selector_unforgiving(
            ":nth-child(2n of :is(.a, .b))",
            SelectorProfile::FullCascade
        )
        .is_ok()
    );

    // 函数式伪元素、函数式伪类与伪元素后用户交互伪类对齐标准与浏览器规则。
    for ok in [
        "::part(foo)",
        "::part(foo bar)",
        "::slotted(.item)",
        "::highlight(search)",
        "::picker(select)",
        "::view-transition-group(root)",
        ":lang(en, \"zh-CN\")",
        ":host",
        ":host(.active)",
        ":host-context(.dark)",
        "::file-selector-button:hover",
        "::file-selector-button:focus-visible",
        "::part(btn):hover:active",
    ] {
        assert!(
            parse_complex_selector_unforgiving(ok, SelectorProfile::FullCascade).is_ok(),
            "expected `{ok}` to parse under FullCascade"
        );
    }
    for bad in [
        "::before:hover",
        "::after:focus",
        "::marker:hover",
        "::part()",
        "::slotted(.a .b)",
        "::bogus(foo)",
        ":lang()",
    ] {
        assert!(
            parse_complex_selector_unforgiving(bad, SelectorProfile::FullCascade).is_err(),
            "expected `{bad}` to be rejected under FullCascade"
        );
    }
}

#[test]
fn shadow_specificity_trailing_pseudos_chaining_vendor_and_large_an_plus_b() {
    // 1. `:host(S)` / `:host-context(S)` / `::slotted(S)` 与级联伪元素链精确累加参数特异性。
    assert_eq!(
        parse_complex_selector_unforgiving(":host(#id)", SelectorProfile::FullCascade)
            .unwrap()
            .specificity()
            .as_array(),
        [1, 1, 0]
    );
    assert_eq!(
        parse_complex_selector_unforgiving(":host(.a)", SelectorProfile::FullCascade)
            .unwrap()
            .specificity()
            .as_array(),
        [0, 2, 0]
    );
    assert_eq!(
        parse_complex_selector_unforgiving(":host-context(#id)", SelectorProfile::FullCascade)
            .unwrap()
            .specificity()
            .as_array(),
        [1, 1, 0]
    );
    assert_eq!(
        parse_complex_selector_unforgiving("::slotted(#id)", SelectorProfile::FullCascade)
            .unwrap()
            .specificity()
            .as_array(),
        [1, 0, 1]
    );
    assert_eq!(
        parse_complex_selector_unforgiving("::slotted(.a)", SelectorProfile::FullCascade)
            .unwrap()
            .specificity()
            .as_array(),
        [0, 1, 1]
    );
    assert_eq!(
        parse_complex_selector_unforgiving("::part(x)::before", SelectorProfile::FullCascade)
            .unwrap()
            .specificity()
            .as_array(),
        [0, 0, 2]
    );

    // 2. `::file-selector-button` 仅允许用户交互伪类，而 `::part(...)` 允许元素状态伪类并递归限制 `:is/:where/:not`。
    for ok in [
        "::file-selector-button:is(:hover)",
        "::file-selector-button:not(:focus)",
        "::part(x):checked",
        "::part(x):valid",
        "::part(x):read-only",
        "::part(x):dir(ltr)",
        "::part(x):lang(en)",
        "::part(x):is(:checked)",
        "::part(x)::before",
        "::part(x):hover::before",
        "::part(x)::file-selector-button:hover",
        "::slotted(.a)::before",
        "::before::marker",
    ] {
        assert!(
            parse_complex_selector_unforgiving(ok, SelectorProfile::FullCascade).is_ok(),
            "expected `{ok}` to be accepted"
        );
    }
    for bad in [
        "::file-selector-button:disabled",
        "::file-selector-button:enabled",
        "::file-selector-button:is(.foo)",
        "::file-selector-button:not(:disabled)",
        "::part(x):is(.foo)",
        "::part(x):not(.foo)",
        "::part(x):first-child",
        "::part(x):inert",
        "::part(x):has(div)",
        "::part(x)::part(y)",
        "::part(x)::before:hover",
    ] {
        assert!(
            parse_complex_selector_unforgiving(bad, SelectorProfile::FullCascade).is_err(),
            "expected `{bad}` to be rejected"
        );
    }
    // 样式表模式下 `::part(x):is(:hover, .foo)` 容错剥离非法分支 `.foo`，保留 `:hover`（特异性 `[0, 1, 1]`）。
    let forged =
        parse_complex_selector("::part(x):is(:hover, .foo)", SelectorProfile::FullCascade).unwrap();
    assert_eq!(forged.specificity().as_array(), [0, 1, 1]);
    assert!(
        parse_complex_selector_unforgiving(
            "::part(x):is(:hover, .foo)",
            SelectorProfile::FullCascade
        )
        .is_err()
    );

    // 3. 未知厂商伪类与未知非 `-webkit-*` 伪元素在样式表模式下亦严格拒绝，防止 `:not()` 误活或 `:is()` 特异性膨胀。
    for bad in [
        ":-webkit-bogus",
        ":-moz-bogus",
        ".a:not(.b:-webkit-bogus)",
        "::bogus",
        "::-moz-bogus",
    ] {
        assert!(
            parse_complex_selector(bad, SelectorProfile::FullCascade).is_err(),
            "expected unknown pseudo `{bad}` to be rejected even in stylesheet mode"
        );
    }
    let is_pruned =
        parse_complex_selector(":is(.a, #x:-webkit-bogus)", SelectorProfile::FullCascade).unwrap();
    assert_eq!(is_pruned.specificity().as_array(), [0, 1, 0]);
    for known in [
        ":-moz-focusring",
        ":-moz-ui-invalid",
        "::-webkit-inner-spin-button",
        "::-webkit-details-marker",
    ] {
        assert!(
            parse_complex_selector_unforgiving(known, SelectorProfile::FullCascade).is_ok(),
            "expected known vendor pseudo `{known}` to remain accepted"
        );
    }

    // 4. `An+B` 超出 `i32` 字面量范围时饱和解析而不误杀混合选择器列表。
    for big in [
        ":nth-child(2147483648)",
        ":nth-child(-2147483649)",
        ":nth-child(2147483648n+1)",
        ":nth-child(2n-2147483648)",
    ] {
        assert!(
            parse_complex_selector_unforgiving(big, SelectorProfile::FullCascade).is_ok(),
            "expected saturating An+B `{big}` to parse cleanly"
        );
    }
}

#[test]
fn trailing_policy_in_not_and_three_level_pseudo_element_chaining() {
    // 1. `:not(...)` 透传伪元素尾随策略，使内层容错 `:is()`/`:where()` 按相同策略裁剪非法分支，
    //    而 `@supports selector(...)` 非容错模式保持拒绝。
    for (sel, expected_spec) in [
        (
            "::details-content:not(:is(:open, :popover-open, [open]))",
            [0, 1, 1],
        ),
        ("::part(a):not(:is(:hover, .bad))", [0, 1, 1]),
        ("::part(a):is(:hover, :not(:is(:focus, .bad)))", [0, 1, 1]),
        ("::part(a):not(:is(.bad))", [0, 0, 1]),
    ] {
        let parsed = parse_complex_selector(sel, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("stylesheet mode should parse `{sel}`: {e}"));
        assert_eq!(
            parsed.specificity().as_array(),
            expected_spec,
            "unexpected specificity for `{sel}`"
        );
        assert!(
            parse_complex_selector_unforgiving(sel, SelectorProfile::FullCascade).is_err(),
            "unforgiving mode must reject `{sel}`"
        );
    }

    // 2. 三级伪元素链 `::part/::details-content/::slotted + ::before/::after + ::marker` 放行，
    //    非法多级链及 `::slotted()` 后的非树附着伪元素（`::selection`/`::first-line`/`::first-letter`）拒绝。
    for (ok, expected_spec) in [
        ("::part(a)::before::marker", [0, 0, 3]),
        ("::part(a)::after::marker", [0, 0, 3]),
        ("::details-content::before::marker", [0, 0, 3]),
        ("::details-content::after::marker", [0, 0, 3]),
        ("::slotted(.a)::before::marker", [0, 1, 3]),
        ("::slotted(.a)::after::marker", [0, 1, 3]),
        ("::part(a)::selection", [0, 0, 2]),
        ("::part(a)::first-line", [0, 0, 2]),
        ("::details-content::first-letter", [0, 0, 2]),
    ] {
        let parsed = parse_complex_selector_unforgiving(ok, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("expected `{ok}` to be accepted: {e}"));
        assert_eq!(
            parsed.specificity().as_array(),
            expected_spec,
            "unexpected specificity for `{ok}`"
        );
    }
    for bad in [
        "::part(a)::before::after",
        "::part(a)::after::before",
        "::part(a)::before::marker::marker",
        "::before::marker::marker",
        "::slotted(.a)::before::after",
        "::slotted(.a)::selection",
        "::slotted(.a)::first-line",
        "::slotted(.a)::first-letter",
        "::part(a)::part(b)",
        "::details-content::part(b)",
        "::slotted(.a)::part(b)",
        "::details-content::slotted(.a)",
        "::part(a)::before::backdrop",
    ] {
        assert!(
            parse_complex_selector_unforgiving(bad, SelectorProfile::FullCascade).is_err(),
            "expected `{bad}` to be rejected"
        );
    }

    // 3. 元素背书伪元素（`::details-content` / `::part(...)` / `::picker(...)`）及 `::slotted(...)` 的完整级联链与深度上限。
    for (ok, expected_spec) in [
        ("::details-content::details-content", [0, 0, 2]),
        ("::details-content::backdrop", [0, 0, 2]),
        ("::details-content::view-transition", [0, 0, 2]),
        ("::details-content::highlight(foo)", [0, 0, 2]),
        ("::details-content::scroll-marker", [0, 0, 2]),
        ("::details-content::-webkit-scrollbar", [0, 0, 2]),
        ("::part(x)::details-content", [0, 0, 2]),
        ("::part(x)::backdrop", [0, 0, 2]),
        ("::part(x)::details-content::before", [0, 0, 3]),
        ("::part(x)::details-content::before::marker", [0, 0, 4]),
        ("::part(x)::scroll-button(up)", [0, 0, 2]),
        ("::picker(select)::checkmark", [0, 0, 2]),
        ("::slotted(.a)::backdrop", [0, 1, 2]),
        ("::slotted(.a)::details-content", [0, 1, 2]),
        ("::slotted(.a)::details-content::before", [0, 1, 3]),
        ("::slotted(.a)::details-content::selection", [0, 1, 3]),
    ] {
        let parsed = parse_complex_selector_unforgiving(ok, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("expected `{ok}` to be accepted: {e}"));
        assert_eq!(
            parsed.specificity().as_array(),
            expected_spec,
            "unexpected specificity for `{ok}`"
        );
    }
    let deep_chain = "::details-content".repeat(40);
    assert!(
        parse_complex_selector(&deep_chain, SelectorProfile::FullCascade).is_err(),
        "excessive pseudo-element chain depth must be rejected"
    );

    // 4. 作用域选择器（`:host()` / `:host-context()` / `::slotted()`）向内透传禁止 `:has()` 与复合选择器约束，
    //    `:nth-child(... of S)` 重置复合约束但仍禁止 `:has()`。
    for scope_bad in [
        ":host(:has(.a))",
        ":host(:not(.a > .b))",
        ":host(:is(.a > .b))",
        ":host(:where(.a > .b))",
        ":host(:is(:has(.a)))",
        ":host(:nth-child(2n of :has(.a)))",
        ":host-context(:has(.a))",
        ":host-context(:not(.a .b))",
        ":host-context(:is(.a > .b))",
        "::slotted(:has(.a))",
        "::slotted(:not(.a .b))",
        "::slotted(:is(.a > .b))",
        "::slotted(:nth-last-child(2n of :has(.a)))",
    ] {
        assert!(
            parse_complex_selector_unforgiving(scope_bad, SelectorProfile::FullCascade).is_err(),
            "unforgiving mode must reject `{scope_bad}`"
        );
    }
    for strict_sheet_bad in [
        ":host(:has(.a))",
        ":host(:not(.a > .b))",
        ":host-context(:not(.a .b))",
        "::slotted(:has(.a))",
        "::slotted(:not(.a > .b))",
        ":host(:nth-child(2n of :has(.a)))",
    ] {
        assert!(
            parse_complex_selector(strict_sheet_bad, SelectorProfile::FullCascade).is_err(),
            "stylesheet mode must reject `{strict_sheet_bad}`"
        );
    }
    // 样式表模式下 `:is()` / `:where()` 容错剥离非法复杂分支或 `:has()` 分支，特异性不虚高。
    for (forgiving_sel, expected_spec) in [
        (":host(:is(.a, .b > .c))", [0, 2, 0]),
        (":host(:is(.a, :has(.b)))", [0, 2, 0]),
        (":host(:is(.a > .b))", [0, 1, 0]),
        (":host(:not(:is(.a > .b)))", [0, 1, 0]),
        ("::slotted(:is(.a, .b > .c))", [0, 1, 1]),
    ] {
        let parsed = parse_complex_selector(forgiving_sel, SelectorProfile::FullCascade)
            .unwrap_or_else(|e| panic!("stylesheet mode should parse `{forgiving_sel}`: {e}"));
        assert_eq!(
            parsed.specificity().as_array(),
            expected_spec,
            "unexpected specificity for `{forgiving_sel}`"
        );
    }
    for scope_ok in [
        ":host(:is(.a))",
        ":host(:not(.a))",
        ":host(:nth-child(2n of .a > .b))",
        "::slotted(:nth-child(2n of .a > .b))",
        ":host(.a):has(.b)",
        ":host(:host(.a))",
    ] {
        assert!(
            parse_complex_selector_unforgiving(scope_ok, SelectorProfile::FullCascade).is_ok(),
            "expected `{scope_ok}` to be accepted"
        );
    }
}

#[test]
fn pseudo_element_grammars_chaining_trailing_policies_and_nth_child_scope_propagation() {
    // 1. 伪元素参数文法：`::picker(select)`、`::scroll-button(...)`、`::cue(...)`、
    //    `::cue-region` 移除、`::interest-button` 与 `::view-transition-*` `<pt-name-and-class-selector>`。
    for ok in [
        "::picker(select)",
        "::scroll-button(*)",
        "::scroll-button(up)",
        "::scroll-button(down)",
        "::scroll-button(left)",
        "::scroll-button(right)",
        "::scroll-button(block-start)",
        "::scroll-button(block-end)",
        "::scroll-button(inline-start)",
        "::scroll-button(inline-end)",
        "::cue",
        "::cue(b)",
        "::cue(.a#b[c])",
        "::cue(b, .a)",
        "::interest-button",
        "::view-transition-group-children(foo)",
        "::view-transition-group-children(foo.bar)",
        "::view-transition-old(*.cls)",
        "::view-transition-new(.cls)",
        "::view-transition-image-pair(*)",
    ] {
        assert!(
            parse_complex_selector_unforgiving(ok, SelectorProfile::FullCascade).is_ok(),
            "expected `{ok}` to be accepted"
        );
    }
    for bad in [
        "::picker(foo)",
        "::picker()",
        "::scroll-button",
        "::scroll-button()",
        "::scroll-button(foo)",
        "::cue()",
        "::cue(b > i)",
        "::cue(b i)",
        "::cue(:has(.a))",
        "::cue-region",
        "::cue-region(b)",
        "::view-transition-old()",
        "::view-transition-old(foo .cls)",
    ] {
        assert!(
            parse_complex_selector_unforgiving(bad, SelectorProfile::FullCascade).is_err(),
            "expected `{bad}` to be rejected"
        );
    }

    // 2. 链式组合与尾随伪类策略（对齐 Chrome 158）：
    for ok in [
        "::column::scroll-marker",
        "::part(a)::column::scroll-marker",
        "::part(a)::cue",
        "::slotted(div)::interest-button",
        "::picker(select):hover",
        "::picker(select):focus-visible",
        "::picker(select):disabled",
        "::scroll-button(up):hover",
        "::scroll-button(up):disabled",
        "::scroll-button(up):enabled",
        "::scroll-marker:target-current",
        "::scroll-marker:hover",
        "::scroll-marker-group:hover",
        "::scroll-marker-group:focus-within",
        "::cue:hover",
        "::cue:focus",
        "::search-text:current",
        "::selection:window-inactive",
        "::view-transition-old(root):only-child",
    ] {
        assert!(
            parse_complex_selector_unforgiving(ok, SelectorProfile::FullCascade).is_ok(),
            "expected trailing/chained selector `{ok}` to be accepted"
        );
    }
    for bad in [
        "::part(a)::cue(v)",
        "::slotted(div)::column",
        "::picker(select):first-child",
        "::picker(select):inert",
        "::scroll-button(up):checked",
        "::scroll-marker:checked",
        "::scroll-marker-group:focus",
        "::cue:disabled",
        "::cue(b):hover",
        "::search-text:hover",
        "::selection:hover",
        "::view-transition-old(root):hover",
    ] {
        assert!(
            parse_complex_selector_unforgiving(bad, SelectorProfile::FullCascade).is_err(),
            "expected trailing/chained selector `{bad}` to be rejected"
        );
    }

    // 3. `:nth-child(... of S)` 在 `:host()` / `:host-context()` / `::slotted()` / `::cue()` 内保持外层复合约束，
    //    不让 `:is()` / `:not()` 逃逸复合选择器限制。
    for bad in [
        ":host(:nth-child(2n of :is(.a > .b)))",
        ":host(:nth-child(2n of :not(.a > .b)))",
        ":host-context(:nth-child(2n of :is(.a .b)))",
        "::slotted(:nth-child(2n of :is(.a > .b)))",
        "::slotted(:nth-child(2n of :not(.a > .b)))",
        "::cue(:nth-child(2n of :is(.a > .b)))",
        "::cue(:nth-child(2n of :not(.a > .b)))",
    ] {
        assert!(
            parse_complex_selector_unforgiving(bad, SelectorProfile::FullCascade).is_err(),
            "unforgiving mode must reject `{bad}`"
        );
    }
    let pruned = parse_complex_selector(
        ":host(:nth-child(2n of :is(.a > .b)))",
        SelectorProfile::FullCascade,
    )
    .expect("stylesheet mode forgives `:is(.a > .b)` to empty inside `:host(:nth-child(...))`");
    assert_eq!(
        pruned.specificity().as_array(),
        [0, 2, 0],
        "forgiven `:is(.a > .b)` inside `:host(:nth-child(...))` must not inflate specificity"
    );
    assert!(
        parse_complex_selector(
            ":host(:nth-child(2n of :not(.a > .b)))",
            SelectorProfile::FullCascade,
        )
        .is_err(),
        "unforgiving `:not(.a > .b)` inside `:host(:nth-child(...))` must still reject"
    );
    for ok in [
        ":host(:nth-child(2n of .a > .b))",
        "::slotted(:nth-child(2n of .a > .b))",
        "::cue(:nth-child(2n of .a > .b))",
        ":host(:nth-child(2n of :is(.a)))",
    ] {
        assert!(
            parse_complex_selector_unforgiving(ok, SelectorProfile::FullCascade).is_ok(),
            "expected `{ok}` to be accepted"
        );
    }

    // 4. 空语言范围 `:lang("")` 拒绝，连字符属性选择器 `[attr|=val]` 仅在 `FullCascade` 放行。
    for bad_lang in [":lang(\"\")", ":lang(\"\", en)", ":lang(en, \"\")"] {
        assert!(
            parse_complex_selector_unforgiving(bad_lang, SelectorProfile::FullCascade).is_err(),
            "empty language range `{bad_lang}` must be rejected"
        );
    }
    assert!(
        parse_complex_selector_unforgiving("[lang|=\"en\"]", SelectorProfile::FullCascade).is_ok(),
        "`[lang|=\"en\"]` must parse in FullCascade"
    );
    assert!(
        parse_complex_selector_unforgiving("[lang|=\"en\"]", SelectorProfile::Restricted).is_err(),
        "`[lang|=\"en\"]` must remain rejected in Restricted profile"
    );
}

#[test]
fn legacy_single_colon_pseudo_elements_match_chrome_158() {
    for (src, expected_pe) in [
        (":before", PseudoElement::Before),
        (":BEFORE", PseudoElement::Before),
        (":after", PseudoElement::After),
        (":AfTeR", PseudoElement::After),
        (":first-line", PseudoElement::Other("first-line".to_owned())),
        (":FIRST-LINE", PseudoElement::Other("first-line".to_owned())),
        (
            ":first-letter",
            PseudoElement::Other("first-letter".to_owned()),
        ),
        (
            ":First-Letter",
            PseudoElement::Other("first-letter".to_owned()),
        ),
    ] {
        let sel = parse_complex_selector_unforgiving(src, SelectorProfile::FullCascade)
            .unwrap_or_else(|err| panic!("expected `{src}` to parse in FullCascade: {err}"));
        assert_eq!(
            sel.head.pseudo_element,
            Some(expected_pe),
            "selector `{src}`"
        );
        assert_eq!(
            sel.specificity().as_array(),
            [0, 0, 1],
            "specificity `{src}`"
        );
        assert!(
            parse_complex_selector_unforgiving(src, SelectorProfile::Restricted).is_err(),
            "Restricted profile must reject legacy single-colon `{src}`"
        );
    }

    for accepted in [
        "div:before",
        ".a:after",
        "p:first-line",
        "p:first-letter",
        ":hover:before",
        ":focus:after",
        ":hover:first-line",
        ":hover:first-letter",
        ":before::marker",
        ":after::marker",
        "::part(x):before",
        "::part(x):after",
        "::part(x):first-line",
        "::part(x):first-letter",
        "::part(x):hover:before",
        "::part(x):is(:hover):before",
        "::slotted(div):before",
        "::slotted(div):after",
        "::details-content:before",
    ] {
        assert!(
            parse_complex_selector_unforgiving(accepted, SelectorProfile::FullCascade).is_ok(),
            "expected `{accepted}` to be accepted in FullCascade"
        );
    }

    for rejected in [
        ":first-line::marker",
        ":first-letter::marker",
        "::part(x):before:hover",
        "::slotted(div):first-line",
        "::slotted(div):first-letter",
        ":before:hover",
        ":after:hover",
        ":first-line:hover",
        ":first-letter:hover",
        ":before:is(:hover)",
        ":before:after",
        "::before:after",
        ":before::after",
        "::before:before",
        ":before:first-line",
        ":before::first-line",
        ":is(:before)",
        ":where(:before)",
        ":not(:before)",
        ":has(:before)",
        ":is(div:before)",
        ":not(div:before)",
        ":has(> :before)",
        ":placeholder",
        ":selection",
        ":marker",
        ":backdrop",
        ":file-selector-button",
        ":cue",
        ":part(x)",
        ":slotted(div)",
        ":details-content",
        ":view-transition",
        ":-webkit-scrollbar",
        ": before",
        ":before()",
        ":first-line()",
        ":before.cls",
        ":before#id",
        ":before[a]",
        ":before div",
        ":before > div",
        ":before + div",
    ] {
        assert!(
            parse_complex_selector_unforgiving(rejected, SelectorProfile::FullCascade).is_err(),
            "expected `{rejected}` to be rejected in unforgiving FullCascade"
        );
    }

    let forgiving = parse_complex_selector(".f:is(.f, :before)", SelectorProfile::FullCascade)
        .expect("forgiving `:is(.f, :before)` keeps `.f` and drops `:before`");
    assert_eq!(forgiving.specificity().as_array(), [0, 2, 0]);
}

#[test]
fn collect_class_hooks_preserves_first_appearance_order_and_stack_safety() {
    use super::{ComplexSelector, CompoundSelector, PseudoClass, SimpleSelector};
    use crate::parse_stylesheet;

    for (css, expected) in [
        (".a:not(.b).c { color: red; }", vec!["a", "b", "c"]),
        (
            ".a:is(.b, .c).d:has(.e).f { color: red; }",
            vec!["a", "b", "c", "d", "e", "f"],
        ),
        (
            ":nth-child(2n of .a, .b).c { color: red; }",
            vec!["a", "b", "c"],
        ),
        (
            ":is(.a:not(.b).c).d { color: red; }",
            vec!["a", "b", "c", "d"],
        ),
        (
            ".a:not(.b).c > .d:where(.e).f { color: red; }",
            vec!["a", "b", "c", "d", "e", "f"],
        ),
        (
            ".a:not(.a).b:is(.b, .c) { color: red; }",
            vec!["a", "b", "c"],
        ),
    ] {
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).expect(css);
        assert_eq!(sheet.hooks, expected, "hooks order for `{css}`");
    }

    // 50,000 层嵌套 `:is(...)` 保持迭代栈安全并维持严格前序首次出现顺序。
    let mut inner = parse_complex_selector(".leaf", SelectorProfile::FullCascade).unwrap();
    for _ in 0..50_000 {
        inner = ComplexSelector {
            head: CompoundSelector {
                element: None,
                simples: vec![SimpleSelector::PseudoClass(PseudoClass::Is(vec![inner]))],
                pseudo_element: None,
            },
            tail: Vec::new(),
        };
    }
    let root = ComplexSelector {
        head: CompoundSelector {
            element: None,
            simples: vec![
                SimpleSelector::Class("first".to_owned()),
                SimpleSelector::PseudoClass(PseudoClass::Is(vec![inner])),
                SimpleSelector::Class("last".to_owned()),
            ],
            pseudo_element: None,
        },
        tail: Vec::new(),
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    root.collect_class_hooks_into(&mut out, &mut seen);
    assert_eq!(out, vec!["first", "leaf", "last"]);
}

#[test]
fn promoted_standard_pseudo_classes_parse_with_first_class_variants_and_part_support() {
    for (css, restricted_css, expected_pc, allowed_in_restricted) in [
        ("a:any-link", ".a:any-link", PseudoClass::AnyLink, true),
        ("a:link", ".a:link", PseudoClass::Link, true),
        (
            "input:read-write",
            ".a:read-write",
            PseudoClass::ReadWrite,
            true,
        ),
        ("div:defined", ".a:defined", PseudoClass::Defined, false),
        ("dialog:modal", ".a:modal", PseudoClass::Modal, false),
        (
            "div:fullscreen",
            ".a:fullscreen",
            PseudoClass::Fullscreen,
            false,
        ),
    ] {
        let full = parse_complex_selector(css, SelectorProfile::FullCascade).expect(css);
        assert_eq!(
            full.head.simples,
            vec![SimpleSelector::PseudoClass(expected_pc.clone())]
        );
        assert_eq!(full.specificity().as_array(), [0, 1, 1]);
        assert_eq!(
            parse_complex_selector(restricted_css, SelectorProfile::Restricted).is_ok(),
            allowed_in_restricted,
            "Restricted profile parity for `{restricted_css}`"
        );
        // `::part(...)` 尾随上述 6 个标准伪类在 FullCascade 下均应合法。
        let pseudo_suffix = css.split_once(':').unwrap().1;
        let part_sel = format!("x-el::part(btn):{pseudo_suffix}");
        let parsed_part =
            parse_complex_selector(&part_sel, SelectorProfile::FullCascade).expect(&part_sel);
        assert_eq!(
            parsed_part.head.simples,
            vec![SimpleSelector::PseudoClass(expected_pc)]
        );
    }
}
