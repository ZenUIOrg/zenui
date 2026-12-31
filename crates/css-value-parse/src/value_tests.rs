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
            fallback: Some(_),
            fallback_raw: Some(ref raw),
        } if name == "--radius" && raw == " 8px"
    ));
}

#[test]
fn parses_hex_system_and_current_color() {
    assert_eq!(parse_hex_color("f0a"), Some([255, 0, 170, 255]));
    assert_eq!(parse_hex_color("11223380"), Some([0x11, 0x22, 0x33, 0x80]));
    assert_eq!(
        parse_value("currentColor").unwrap(),
        CssValue::Color(CssColor::CurrentColor(Some(Box::from("currentColor"))))
    );
    assert_eq!(
        parse_value("currentcolor").unwrap(),
        CssValue::Color(CssColor::CurrentColor(None))
    );
    assert_eq!(
        parse_value("CanvasText").unwrap(),
        CssValue::Color(CssColor::System {
            color: SystemColor::CanvasText,
            raw: Some(Box::from("CanvasText")),
        })
    );
    assert_eq!(
        parse_value("canvastext").unwrap(),
        CssValue::Color(CssColor::System {
            color: SystemColor::CanvasText,
            raw: None,
        })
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
    // CSS Syntax Level 3：未加引号的 `url(...)` 内不执行 `/* ... */` 注释剥离。
    expect_url(
        "url(https://example.test/a/*b*/c.png)",
        "https://example.test/a/*b*/c.png",
    );
    expect_url("url(https://example.test/a/*)", "https://example.test/a/*");
    expect_url(
        r#"url("https://example.test/a b.png")"#,
        "https://example.test/a b.png",
    );
    expect_url("url()", "");
    expect_url("url(   )", "");
    expect_url(r#"url("")"#, "");
    assert!(parse_value("url(https://example.test/a b.png)").is_err());

    // `color-mix()` 支持 CSS Color 4 全部预定义直角与极坐标颜色空间。
    for (space_name, expected_space) in [
        ("display-p3", ColorSpace::DisplayP3),
        ("a98-rgb", ColorSpace::A98Rgb),
        ("prophoto-rgb", ColorSpace::ProphotoRgb),
        ("rec2020", ColorSpace::Rec2020),
        ("xyz", ColorSpace::Xyz),
        ("xyz-d50", ColorSpace::XyzD50),
        ("xyz-d65", ColorSpace::XyzD65),
    ] {
        let parsed = parse_value(&format!("color-mix(in {space_name}, red, blue)")).unwrap();
        assert!(
            matches!(
                parsed,
                CssValue::Color(CssColor::ColorMix { space, .. }) if space == expected_space
            ),
            "`color-mix(in {space_name}, ...)` should parse as {expected_space:?}"
        );
    }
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

#[test]
fn validates_channel_color_grammars_strictly() {
    // 合法形式：空格语法、传统 rgb/hsl 逗号语法、none、角度与 calc/var 通道
    assert!(parse_value("rgb(255, 0, 128)").is_ok());
    assert!(parse_value("rgba(100%, 0%, 50%, 0.5)").is_ok());
    assert!(parse_value("rgb(255 0 128 / 50%)").is_ok());
    assert!(parse_value("rgb(none 0 128 / none)").is_ok());
    assert!(parse_value("hsl(120deg, 50%, 50%)").is_ok());
    assert!(parse_value("hsl(120 50 50 / 0.5)").is_ok());
    assert!(parse_value("oklch(0.7 0.2 145deg / 50%)").is_ok());
    assert!(parse_value("oklch(70% none 145)").is_ok());

    // CSS Color 4 禁止 oklch() 使用逗号语法，且拒绝非数值/非角度通道
    assert!(parse_value("oklch(0.5, 0.1, 20)").is_err());
    assert!(parse_value("oklch(0.5, 0.1, 20, 0.5)").is_err());
    assert!(parse_value("oklch(red blue green)").is_err());
    assert!(parse_value("rgb(\"a\", \"b\", \"c\")").is_err());
    assert!(parse_value("rgb(255, 50%, 0)").is_err());
    assert!(parse_value("rgb(10px 20px 30px)").is_err());
    assert!(parse_value("hsl(120, 50, 50)").is_err());
    assert!(parse_value("hsl(10px 50% 50%)").is_err());

    // `color-mix()` 百分比界限校验（允许两项均为 `0%`，与 CSS Color 5 / Chrome 一致）
    assert!(parse_value("color-mix(in oklab, red -50%, blue 50%)").is_err());
    assert!(parse_value("color-mix(in oklab, red 200%, blue)").is_err());
    assert!(parse_value("color-mix(in oklab, red 0%, blue 0%)").is_ok());
    assert!(parse_value("color-mix(in oklab, red 0%, blue 100%)").is_ok());

    // 函数空逗号实参与裸括号/方括号分组保留
    assert!(parse_value("translate(10px, )").is_err());
    assert!(parse_value("scale(, 1, , 2, )").is_err());
    assert!(parse_value("repeat(2, , 1fr)").is_err());
    assert!(parse_value("light-dark(red, , blue)").is_err());
    assert!(matches!(
        parse_value("(flex)").unwrap(),
        CssValue::ParenBlock(_)
    ));
    assert!(matches!(
        parse_value("[1fr]").unwrap(),
        CssValue::BracketBlock(_)
    ));

    // `calc()` 二元 `+`/`-` 两侧必须有空白，`*`/`/` 不强制要求空白。
    assert!(parse_value("calc(10px + 5px)").is_ok());
    assert!(parse_value("calc(10px * 2 + 5px)").is_ok());
    assert!(parse_value("calc(1/2 * 100%)").is_ok());
    assert!(parse_value("calc(10px+ 5px)").is_err());
    assert!(parse_value("calc(10px +(5px))").is_err());
    assert!(parse_value("calc((10px)-(5px))").is_err());
}

#[test]
fn preserves_var_fallback_whitespace_boundaries_for_calc_substitution() {
    let unspaced = parse_value("calc(var(--x, 1px+2px))").unwrap();
    let spaced = parse_value("calc(var(--x, 1px + 2px))").unwrap();
    let commented = parse_value("calc(var(--x, 1px/*c*/+2px))").unwrap();
    assert_ne!(unspaced, spaced);
    assert_eq!(unspaced, commented);

    let CssValue::Calc(CalcExpr::Var {
        fallback_raw: Some(raw_unspaced),
        ..
    }) = &unspaced
    else {
        panic!("expected CalcExpr::Var with fallback_raw");
    };
    let CssValue::Calc(CalcExpr::Var {
        fallback_raw: Some(raw_spaced),
        ..
    }) = &spaced
    else {
        panic!("expected CalcExpr::Var with fallback_raw");
    };
    assert_eq!(raw_spaced, " 1px + 2px");
    assert_eq!(
        tokenize(raw_unspaced).unwrap().len(),
        tokenize(" 1px+2px").unwrap().len()
    );
    // 代换回 `calc(...)` 时未留白版本非法、留白版本合法。
    assert!(parse_value(&format!("calc({raw_unspaced})")).is_err());
    assert!(parse_value(&format!("calc({raw_spaced})")).is_ok());

    // 区分 `var(--x,)`（空回退）与 `var(--x, )`（单空格回退）。
    let empty_fb = parse_value("var(--x,)").unwrap();
    let space_fb = parse_value("var(--x, )").unwrap();
    assert_ne!(empty_fb, space_fb);

    // CSS Values 4 `calc()` 无一元 `+`/`-` 运算符，带符号数字/维度/关键字须作为单个词法单元。
    for bad_calc in [
        "calc(- 1px)",
        "calc(+ 1px)",
        "calc(-(1px))",
        "calc(-var(--x))",
        "calc(1px * - 2)",
        "calc(+infinity * 1px)",
        "calc(-(2))",
        "foo([)])",
    ] {
        assert!(
            parse_value(bad_calc).is_err(),
            "`{bad_calc}` must be rejected"
        );
    }
    for ok_calc in [
        "calc(-1rem + 2px)",
        "calc(1px * -1)",
        "calc(1px - -1px)",
        "calc(-infinity * 1px)",
        "calc(infinity * 1px)",
        "calc(NaN)",
        "calc(NaN * 1px)",
    ] {
        assert!(parse_value(ok_calc).is_ok(), "`{ok_calc}` should parse");
    }

    // 传统逗号 `rgb()`/`hsl()` 中 `calc()` 的同质性/类型严格校验与 `color-mix()` 通道校验。
    for bad_color in [
        "rgb(255, 0, calc(50%))",
        "rgb(255, 0, calc(50% + 10%))",
        "rgb(100%, 0%, calc(0))",
        "rgb(calc(10% + 5) 0 0)",
        "rgb(calc(1px) 0 0)",
        "rgb(255, 0, 0, calc(50% + 0.5))",
        "rgb(255, 0, 0, calc(1px))",
        "rgb(255, 0, none)",
        "hsl(120, calc(50), 50%)",
        "hsl(120, calc(50 + 10), 50%)",
        "hsl(calc(120deg + 60), 50%, 50%)",
        "hsl(calc(1px) 50% 50%)",
        "hsl(120, 50%, 50%, none)",
        "oklch(calc(50% + 0.1) 0.2 250)",
        "oklch(0.6 0.2 calc(180 + 90deg))",
        "oklch(calc(1px) 0 0)",
        "color-mix(in srgb, red calc(10px), blue)",
    ] {
        assert!(
            parse_value(bad_color).is_err(),
            "`{bad_color}` must fail to parse"
        );
    }
    for ok_color in [
        "rgb(255, 0, calc(128 + 0))",
        "rgb(100%, 0%, calc(50% + 10%))",
        "rgb(255, 0, 0, calc(50%))",
        "rgb(255, 0, 0, calc(0.5))",
        "rgb(255 0 none)",
        "hsl(120, calc(50% + 10%), 50%)",
        "hsl(calc(1turn + 90deg), 50%, 50%)",
        "hsl(calc(120 + 60), 50%, 50%)",
        "oklch(calc(50% + 10%) 0.2 250)",
        "color-mix(in srgb, red calc(50% + 10%), blue)",
    ] {
        assert!(parse_value(ok_color).is_ok(), "`{ok_color}` should parse");
    }

    // CSS Custom Properties 1：颜色函数内含 `var()` 通道列表时保留为符号级 `Function`，
    // 同时仍严格拒绝非法 `var(--)` / `var(foo)`。
    for (var_color, expected_fn) in [
        ("rgb(var(--channels))", "rgb"),
        ("rgba(var(--channels))", "rgba"),
        ("rgb(var(--rg), 0)", "rgb"),
        ("rgb(var(--rgb) / 50%)", "rgb"),
        ("hsl(var(--channels))", "hsl"),
        ("hsla(var(--h), var(--sl))", "hsla"),
        ("oklch(var(--channels))", "oklch"),
        ("oklch(var(--lch) / var(--a))", "oklch"),
        ("color-mix(in oklab, var(--args))", "color-mix"),
        ("color-mix(var(--method), red, blue)", "color-mix"),
        ("color-mix(in var(--space), red, blue)", "color-mix"),
    ] {
        let parsed =
            parse_value(var_color).unwrap_or_else(|e| panic!("`{var_color}` should parse: {e}"));
        assert!(
            matches!(parsed, CssValue::Function { ref name, .. } if name == expected_fn),
            "`{var_color}` should preserve symbolic `{expected_fn}()` function"
        );
    }
    // `color-mix()` 支持 CSS Color 5 省略插值方法（默认 `in oklab`）及含 `var()` 通道列表的符号颜色函数。
    for ok_mix in [
        "color-mix(red, blue)",
        "color-mix(red 30%, blue)",
        "color-mix(in oklab, hsl(var(--primary)) 50%, transparent)",
        "color-mix(in oklab, rgb(var(--channels)), blue)",
        "color-mix(in oklab, oklch(var(--brand)), transparent)",
        "color-mix(in oklab, color-mix(in oklab, var(--a)), transparent)",
    ] {
        let parsed = parse_value(ok_mix).unwrap_or_else(|e| panic!("`{ok_mix}` should parse: {e}"));
        assert!(
            matches!(parsed, CssValue::Color(CssColor::ColorMix { .. })),
            "`{ok_mix}` should parse as ColorMix"
        );
    }
    assert!(matches!(
        parse_value("color-mix(red, blue)").unwrap(),
        CssValue::Color(CssColor::ColorMix {
            space: ColorSpace::Oklab,
            hue_method: None,
            ..
        })
    ));
    assert!(parse_value("rgb(from var(--c) r g b / 50%)").is_ok());
    assert!(parse_value("oklch(from var(--c) l c h / 50%)").is_ok());
    for bad_var_color in [
        "rgb(var(--))",
        "hsl(var(foo))",
        "oklch(var(--a;b))",
        "oklch(0.5, 0.1, var(--h))",
        "oklch(var(--a), var(--b))",
        "oklch(var(--x) / 0.5 / 0.5)",
        "oklch(var(--x) 1px)",
        "oklch(var(--x) / 10px)",
        "oklch(var(--x) / 0.5 0.5)",
        "oklch(var(--x) /)",
        "rgb(red, var(--x))",
        "rgb(var(--x) garbage)",
        "rgb(var(--r), 0, 0, 0, 0)",
        "rgb(var(--rg), 0 / 0.5)",
        "hsl(var(--h), 50% / 0.5)",
        "hsl(var(--h), 50%, 50%, 0.5, 1)",
        "color-mix(red, blue, green)",
        "color-mix(red var(--x), blue, green)",
        "color-mix(bogus, var(--x))",
        "color-mix(in var(--space), red, 1px)",
        "color-mix(in oklab, red, blue, green)",
    ] {
        assert!(
            parse_value(bad_var_color).is_err(),
            "`{bad_var_color}` must reject invalid `var()` or comma/slash color syntax"
        );
    }
}

#[test]
fn parses_css_values_4_math_functions_top_level_nested_in_calc_and_in_colors() {
    for ok_math in [
        "round(1 + 2)",
        "round(10px, 2px)",
        "round(nearest, 10px, 2px)",
        "round(up, 1.5)",
        "round(down, 10px, 2px)",
        "round(to-zero, 10px, 2px)",
        "calc(round(1 + 2))",
        "calc(round(10px, 2px))",
        "calc(round(nearest, 10px, 2px))",
        "calc(mod(10px, 3px))",
        "calc(rem(10px, 3px))",
        "calc(sin(45deg) * 10px)",
        "calc(cos(0) * 1px)",
        "calc(tan(45deg) * 1px)",
        "calc(asin(0.5))",
        "calc(acos(0.5))",
        "calc(atan(1))",
        "calc(atan2(1px, 2px))",
        "calc(pow(2, 3) * 1px)",
        "calc(sqrt(4) * 1px)",
        "calc(hypot(3px))",
        "calc(hypot(3px, 4px, 5px))",
        "calc(log(10) * 1px)",
        "calc(log(10, 2) * 1px)",
        "calc(exp(1) * 1px)",
        "calc(abs(-10px))",
        "calc(sign(-10px) * 10px)",
        "min(round(10px, 2px), mod(20px, 7px))",
        "oklch(mod(0.5 + 0.1, 1) 0.2 120)",
        "hsl(atan2(1px, 2px) 50% 50%)",
        "rgb(calc(sign(10px) * 100) 0 0)",
        "rgb(round(1.5) 0 0)",
        "rgb(round(up, 1.5) 0 0)",
        "rgb(round(50%, 10%) 0 0)",
        "rgb(round(var(--x)) 0 0)",
        "hsl(round(120deg, 30deg) 50% 50%)",
        "color-mix(in oklab, red round(50%, 10%), blue)",
        "color-mix(in oklab, red round(var(--x)), blue)",
        "color-mix(in oklab, red round(up, var(--x)), blue)",
        "hsl(120deg, round(var(--x)), 50%)",
        "rgb(calc(10px / 2px) 0 0)",
        "oklch(calc(10px / 20px) 0.2 120)",
        "rgb(calc(var(--x) / 2px) 0 0)",
    ] {
        assert!(
            parse_value(ok_math).is_ok(),
            "`{ok_math}` should parse cleanly"
        );
    }

    // CSS 函数名按 ASCII 大小写不敏感分发，不应落入通用 `CssValue::Function`。
    assert!(matches!(
        parse_value("CALC(1px + 2px)"),
        Ok(CssValue::Calc(_))
    ));
    assert!(matches!(
        parse_value("MIN(1px, 2px)"),
        Ok(CssValue::Calc(_))
    ));
    assert!(matches!(
        parse_value("ROUND(UP, 10px, 2px)"),
        Ok(CssValue::Calc(_))
    ));
    assert!(
        matches!(parse_value("VAR(--spacing)"), Ok(CssValue::Var { ref name, .. }) if name == "--spacing")
    );
    assert!(matches!(parse_value("RGB(1 2 3)"), Ok(CssValue::Color(_))));
    assert!(matches!(
        parse_value("OKLCH(0.5 0.2 120)"),
        Ok(CssValue::Color(_))
    ));
    assert!(matches!(
        parse_value("COLOR-MIX(in oklab, red, blue)"),
        Ok(CssValue::Color(_))
    ));
    assert_eq!(
        parse_value("URL(a.png)").unwrap(),
        parse_value("url(a.png)").unwrap()
    );
    assert_eq!(
        parse_value("URL(\"a.png\")").unwrap(),
        parse_value("url(\"a.png\")").unwrap()
    );
    for ok_dynamic_math in [
        "rgb(calc(10px / var(--x)) 0 0)",
        "oklch(calc(10px / var(--x)) 0.2 120)",
        "hsl(120deg calc(10px / var(--x)) 50%)",
        "round(var(--strategy), 10px, 2px)",
        "round(var(--strategy, up), 10px, 2px)",
        "rgb(round(var(--s), 100, 10) 0 0)",
        "rgb(round(var(--s), 100%, 10%) 0 0)",
    ] {
        assert!(
            parse_value(ok_dynamic_math).is_ok(),
            "`{ok_dynamic_math}` should parse cleanly"
        );
    }

    for bad_math in [
        "calc(round())",
        "calc(round(nearest))",
        "calc(round(bogus, 10px, 2px))",
        "calc(round(10px, 2px, 3px))",
        "round(calc(1 + 2), 10px, 2px)",
        "calc(round(nearest, 10px, 2px, 1px))",
        "calc(mod(10px))",
        "calc(mod(10px, 3px, 1px))",
        "calc(rem(10px))",
        "calc(sin(1deg, 2deg))",
        "calc(atan2(1px))",
        "calc(pow(2))",
        "calc(sqrt(4, 2))",
        "calc(hypot())",
        "calc(log(10, 2, 3))",
        "calc(abs())",
        "calc(sign(1, 2))",
        "calc(foo(1px))",
        "rgb(round(nearest, 10px, 2px) 0 0)",
        "rgb(round(var(--s), 10px, 2px) 0 0)",
        "rgb(calc(abs(10px) * 100) 0 0)",
        "rgb(round(50%) 0 0)",
        "rgb(round(up, 50%) 0 0)",
        "hsl(round(120deg) 50% 50%)",
        "color-mix(in oklab, red round(50%), blue)",
        "color-mix(in srgb, red 150%, blue)",
        "color-mix(in srgb, red -10%, blue)",
    ] {
        assert!(
            parse_value(bad_math).is_err(),
            "`{bad_math}` must fail to parse"
        );
    }

    for (raw_url, expected) in [
        (r"url(foo\ bar)", "foo bar"),
        ("url(foo\\\tbar)", "foo\tbar"),
        (r"url(foo\20 bar)", "foo bar"),
        (r"u\72 l(foo\ bar)", "foo bar"),
    ] {
        assert_eq!(
            parse_value(raw_url).unwrap_or_else(|e| panic!("`{raw_url:?}` failed: {e}")),
            CssValue::Function {
                name: "url".to_owned(),
                args: vec![CssValue::String(expected.to_owned())],
            },
            "`{raw_url:?}`"
        );
    }
    for bad_url in [
        "url(foo\\\nbar)",
        "url(foo\\\rbar)",
        "url(foo\\\r\nbar)",
        "url(foo\\\x0cbar)",
    ] {
        assert!(parse_value(bad_url).is_err(), "`{bad_url:?}` must fail");
    }
}

#[test]
fn check_relative_color_math_fn_resists_deep_and_wide_asts() {
    use crate::value::{CalcExpr, ColorChannelSlot, ListSeparator, check_relative_color_math_fn};

    let mut deep_paren = CssValue::Ident("r".to_owned());
    for _ in 0..50_000 {
        deep_paren = CssValue::ParenBlock(Box::new(deep_paren));
    }
    assert!(!check_relative_color_math_fn(
        "calc",
        &[deep_paren],
        ColorChannelSlot::NumPct,
        &["r", "g", "b", "alpha"],
    ));

    let mut deep_neg = CalcExpr::Number(1.0);
    for _ in 0..50_000 {
        deep_neg = CalcExpr::Neg(Box::new(deep_neg));
    }
    assert!(check_relative_color_math_fn(
        "calc",
        &[CssValue::Calc(deep_neg)],
        ColorChannelSlot::NumPct,
        &["r", "g", "b", "alpha"],
    ));

    let mut deep_add = CalcExpr::Number(1.0);
    for _ in 0..100 {
        deep_add = CalcExpr::Add(Box::new(deep_add), Box::new(CalcExpr::Number(1.0)));
    }
    assert!(!check_relative_color_math_fn(
        "calc",
        &[CssValue::Calc(deep_add)],
        ColorChannelSlot::NumPct,
        &["r", "g", "b", "alpha"],
    ));

    let mut deep_list = CssValue::Ident("r".to_owned());
    for _ in 0..50_000 {
        deep_list = CssValue::List {
            separator: ListSeparator::Space,
            items: vec![deep_list],
        };
    }
    assert!(check_relative_color_math_fn(
        "calc",
        &[deep_list],
        ColorChannelSlot::NumPct,
        &["r", "g", "b", "alpha"],
    ));

    let wide = CssValue::List {
        separator: ListSeparator::Space,
        items: vec![CssValue::Number(1.0); 50_000],
    };
    assert!(!check_relative_color_math_fn(
        "calc",
        &[wide],
        ColorChannelSlot::NumPct,
        &["r", "g", "b", "alpha"],
    ));

    let valid_rel = CssValue::List {
        separator: ListSeparator::Space,
        items: vec![
            CssValue::Ident("r".to_owned()),
            CssValue::Delim('+'),
            CssValue::Number(0.1),
        ],
    };
    assert!(check_relative_color_math_fn(
        "calc",
        &[valid_rel],
        ColorChannelSlot::NumPct,
        &["r", "g", "b", "alpha"],
    ));

    let invalid_dim = CssValue::List {
        separator: ListSeparator::Space,
        items: vec![
            CssValue::Ident("r".to_owned()),
            CssValue::Delim('+'),
            CssValue::Dimension {
                value: 10.0,
                unit: Unit::Px,
            },
        ],
    };
    assert!(!check_relative_color_math_fn(
        "calc",
        &[invalid_dim],
        ColorChannelSlot::NumPct,
        &["r", "g", "b", "alpha"],
    ));
}

#[test]
fn hsl_legacy_comma_flag_preserved_across_parse_clone_and_eq() {
    let legacy = parse_value("hsl(0, 150%, 75%)").expect("legacy comma hsl");
    let modern = parse_value("hsl(0 150% 75%)").expect("modern space hsl");
    assert_ne!(legacy, modern);
    assert!(matches!(
        &legacy,
        CssValue::Color(CssColor::Hsl {
            legacy_comma: true,
            ..
        })
    ));
    assert!(matches!(
        &modern,
        CssValue::Color(CssColor::Hsl {
            legacy_comma: false,
            ..
        })
    ));
    assert_eq!(legacy.clone(), legacy);
    assert_eq!(modern.clone(), modern);
    assert_ne!(legacy.clone(), modern.clone());

    let legacy_a = parse_value("hsla(0, 150%, 75%, 0.5)").expect("legacy comma hsla");
    let modern_a = parse_value("hsla(0 150% 75% / 0.5)").expect("modern space hsla");
    assert_ne!(legacy_a, modern_a);
    assert_eq!(legacy_a.clone(), legacy_a);
    assert_eq!(modern_a.clone(), modern_a);
}

#[test]
fn calc_size_parses_valid_forms_and_rejects_invalid_grammar_and_dimensions() {
    use crate::value::CalcExpr;

    let ok_cases = [
        "calc-size(any, 100px)",
        "calc-size(auto, size + 10px)",
        "calc-size(AUTO, SIZE * 2)",
        "calc-size(min-content, size + 50%)",
        "calc-size(max-content, clamp(none, size, 10rem))",
        "calc-size(fit-content, min(size, 100px))",
        "calc-size(stretch, abs(size - 50px))",
        "calc-size(content, size / 2)",
        "calc-size(-webkit-fill-available, size)",
        "calc-size(100px + 50%, size)",
        "calc-size(-10px, size)",
        "calc-size(calc(50% + 2rem), size + 1rem)",
        "calc-size(calc-size(any, 100px), size * 2)",
        "calc-size(auto, sign(size) * 10px)",
    ];
    for input in ok_cases {
        let val = parse_value(input).unwrap_or_else(|e| panic!("expected `{input}` ok: {e:?}"));
        assert_eq!(val.clone(), val);
        assert!(!format!("{val:?}").is_empty());
        assert!(matches!(
            &val,
            CssValue::Function { name, args } if name == "calc-size" && args.len() == 2
        ));
    }

    // Verify `CalcExpr::SizeKeyword` round-trips through Clone/Eq/Debug.
    let sz = CalcExpr::SizeKeyword;
    assert_eq!(sz.clone(), CalcExpr::SizeKeyword);
    assert_eq!(format!("{sz:?}"), "SizeKeyword");

    let bad_cases = [
        "calc-size()",
        "calc-size(auto)",
        "calc-size(auto, size, 10px)",
        "calc-size(, size)",
        "calc-size(auto, )",
        "calc-size(any, size)",
        "calc-size(any, min(size, 10px))",
        "calc-size(none, size)",
        "calc-size(contain, size)",
        "calc-size(fit-content(100px), size)",
        "calc-size(0, size)",
        "calc-size(auto, 0)",
        "calc-size(size, 10px)",
        "calc-size(auto, size * size)",
        "calc-size(auto, size / size)",
        "calc-size(auto, size / 2px)",
        "calc-size(auto, 100px / size)",
        "calc-size(auto, size + 10)",
        "calc-size(auto, -size)",
        "calc-size(auto, calc-size(auto, size))",
        "calc(calc-size(auto, size) + 10px)",
        "calc(size + 10px)",
    ];
    for input in bad_cases {
        assert!(
            parse_value(input).is_err(),
            "expected `{input}` to be rejected at parse time"
        );
    }
}
