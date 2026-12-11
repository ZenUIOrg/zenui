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
fn full_cascade_parses_webkit_details_marker() {
    let sel = parse_complex_selector(".m *::-webkit-details-marker", SelectorProfile::FullCascade)
        .unwrap();
    assert_eq!(
        sel.tail[0].1.pseudo_element,
        Some(PseudoElement::Other("-webkit-details-marker".to_owned()))
    );
}
