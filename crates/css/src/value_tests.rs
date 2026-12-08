use super::*;

#[test]
fn parses_color_mix_oklch_var_and_calc() {
    let mix = parse_value("color-mix(in oklab, var(--color-brand) 12%, transparent)").unwrap();
    assert!(matches!(
        mix,
        CssValue::Color(CssColor::ColorMix {
            space: ColorSpace::Oklab,
            ..
        })
    ));

    let oklch = parse_value("oklch(0.72 0.19 145 / 0.5)").unwrap();
    assert!(matches!(
        oklch,
        CssValue::Color(CssColor::Oklch { alpha: Some(_), .. })
    ));

    let calc = parse_value("calc(var(--spacing) * 4)").unwrap();
    assert!(matches!(calc, CssValue::Calc(CalcExpr::Mul(_, _))));

    let fallback = parse_value("var(--radius, 8px)").unwrap();
    assert!(matches!(
        fallback,
        CssValue::Var {
            ref name,
            fallback: Some(_)
        } if name == "--radius"
    ));
}

#[test]
fn parses_hex_system_and_current_color() {
    assert_eq!(parse_hex_color("f0a"), Some([255, 0, 170, 255]));
    assert_eq!(parse_hex_color("11223380"), Some([0x11, 0x22, 0x33, 0x80]));
    assert_eq!(
        parse_value("currentColor").unwrap(),
        CssValue::Color(CssColor::CurrentColor)
    );
    assert_eq!(
        parse_value("CanvasText").unwrap(),
        CssValue::Color(CssColor::System(SystemColor::CanvasText))
    );
}

#[test]
fn unquoted_url_preserves_percent_and_dimension_units() {
    let expect_url = |input: &str, expected: &str| {
        assert_eq!(
            parse_value(input).unwrap_or_else(|e| panic!("failed to parse `{input}`: {e}")),
            CssValue::Function {
                name: "url".to_owned(),
                args: vec![CssValue::String(expected.to_owned())],
            }
        );
    };
    expect_url("url(/assets/2x.png)", "/assets/2x.png");
    expect_url(
        "url(https://example.com/100%20ok.png)",
        "https://example.com/100%20ok.png",
    );
    expect_url(
        "url(data:image/svg+xml,%3Csvg%3E)",
        "data:image/svg+xml,%3Csvg%3E",
    );
    expect_url(
        "url(data:image/png;base64,0aBc=)",
        "data:image/png;base64,0aBc=",
    );
}

#[test]
fn rejects_invalid_color_mix_stops_multi_token_channels_and_long_calc_chains() {
    assert!(parse_value("color-mix(in oklab, var(--color-red-500) bogus, transparent)").is_err());
    assert!(parse_value("color-mix(in oklab, red 10% 20%, blue)").is_err());
    assert!(parse_value("color-mix(in oklab, bogus, blue)").is_err());
    assert!(parse_value("rgb(1 2, 3, 4)").is_err());

    let long_calc = format!(
        "calc({})",
        std::iter::repeat_n("1px", 80)
            .collect::<Vec<_>>()
            .join(" + ")
    );
    assert!(parse_value(&long_calc).is_err());
}
