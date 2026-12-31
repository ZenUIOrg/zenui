use super::*;

static SCOPE: Sheet = Sheet::scope(&["card", "row"]);
static RECIPE: Sheet = Sheet::scope(&["btn"]);
static CALLER: Sheet = Sheet::class_tokens(&["flex", "gap-3"]);
static OTHER: Sheet = Sheet::class_tokens(&["block"]);

// `view!` 的展开期断言就在 const 上下文里读 sheet 的 hook 列表。
const _: () = assert!(SCOPE.declares_hook("card"));
const _: () = assert!(SCOPE.declares_hook("row"));
const _: () = assert!(!SCOPE.declares_hook("flex"));
const _: () = assert!(!CALLER.declares_hook("card"));
const _: () = assert!(!Sheet::EMPTY.declares_hook("card"));

/// 阶段契约的编译期断言：输入、输出与读取的外部状态都是关联类型。
fn assert_contract<S, I, O, R>()
where
    S: Stage<Input<'static> = I, Output = O, Reads = R>,
{
}

#[test]
fn stages_read_only_what_the_contract_allows() {
    assert_contract::<
        Parse,
        ParseInput<'static>,
        Result<CompiledSheet, SheetParseError>,
        ReadsNothing,
    >();
    assert_contract::<Compose, ComposeInput, Result<StyleSet, StyleSetInternError>, ReadsNothing>();
    assert_contract::<
        Resolve,
        ResolveInput<'static>,
        Result<ComputedStyle, ResolveError>,
        ReadsThemeAndEnvironment,
    >();
    assert_contract::<Animate, AnimateInput<'static>, ComputedStyle, ReadsClock>();
}

#[test]
fn origin_precedence_is_a_total_order_with_important_reversed() {
    let ascending = [
        (Origin::Base, Importance::Normal),
        (Origin::Components, Importance::Normal),
        (Origin::Utilities, Importance::Normal),
        (Origin::Inline, Importance::Normal),
        (Origin::Utilities, Importance::Important),
        (Origin::Components, Importance::Important),
        (Origin::Base, Importance::Important),
        (Origin::Inline, Importance::Important),
    ];
    let ranks: Vec<u8> = ascending
        .iter()
        .map(|(origin, importance)| origin.precedence(*importance))
        .collect();
    assert_eq!(ranks, (0..8).collect::<Vec<_>>());

    // 八个组合一个不漏：四个原点乘两种重要性，名次恰好是 0..8。
    let origins = [
        Origin::Base,
        Origin::Components,
        Origin::Utilities,
        Origin::Inline,
    ];
    let mut all: Vec<u8> = origins
        .iter()
        .flat_map(|origin| {
            [Importance::Normal, Importance::Important]
                .into_iter()
                .map(|importance| origin.precedence(importance))
        })
        .collect();
    all.sort_unstable();
    assert_eq!(all, (0..8).collect::<Vec<_>>());

    // normal 的层序：base < components < utilities < inline。
    let normal = [
        Origin::Base,
        Origin::Components,
        Origin::Utilities,
        Origin::Inline,
    ];
    for pair in normal.windows(2) {
        assert!(
            pair[0].precedence(Importance::Normal) < pair[1].precedence(Importance::Normal),
            "{:?} < {:?}",
            pair[0],
            pair[1],
        );
    }
    // important 的层序是 normal 的反转，inline 留在最上层。
    let important = [
        Origin::Utilities,
        Origin::Components,
        Origin::Base,
        Origin::Inline,
    ];
    for pair in important.windows(2) {
        assert!(
            pair[0].precedence(Importance::Important) < pair[1].precedence(Importance::Important),
            "{:?} < {:?}",
            pair[0],
            pair[1],
        );
    }
    for origin in [Origin::Base, Origin::Components, Origin::Utilities] {
        assert_eq!(
            origin.layer_rank(Importance::Important),
            2 - origin.layer_rank(Importance::Normal),
            "{origin:?}",
        );
    }
    assert_eq!(Origin::Inline.layer_rank(Importance::Normal), 3);
    assert_eq!(Origin::Inline.layer_rank(Importance::Important), 3);
    assert_eq!(Origin::Inline.precedence(Importance::Important), 7);
    // 全部 normal 声明低于全部 important 声明。
    for origin in origins {
        assert!(
            origin.precedence(Importance::Normal) < 4,
            "{origin:?} 的 normal 声明应在 important 之下",
        );
    }
}

#[test]
fn compose_layers_inputs_by_origin_without_merging() {
    let inline = InlineDecl::parse_css("width: 12px;", CapabilityMatrix::CURRENT).unwrap()[0];
    let input = ComposeInput::new()
        .with_recipe(&RECIPE)
        .with_scope(&SCOPE)
        .with_caller(&CALLER)
        .with_inline(inline);
    let parts = input.into_parts();

    assert!(parts.base().is_empty());
    assert_eq!(
        parts.components(),
        [SheetRef::new(&RECIPE), SheetRef::new(&SCOPE)],
        "配方与作用域表都在 components 原点，配方在前",
    );
    assert_eq!(parts.utilities(), [SheetRef::new(&CALLER)]);
    assert_eq!(parts.inline(), [inline]);
}

#[test]
fn style_sets_intern_by_content_and_compare_by_handle() {
    let parts = || {
        ComposeInput::new()
            .with_scope(&SCOPE)
            .with_caller(&CALLER)
            .into_parts()
    };
    let first = StyleSet::try_intern(parts()).unwrap();
    let second = StyleSet::try_intern(parts()).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.parts(), parts());

    let with_extra = StyleSet::try_intern(
        ComposeInput::new()
            .with_scope(&SCOPE)
            .with_caller(&CALLER)
            .with_caller(&OTHER)
            .into_parts(),
    )
    .unwrap();
    assert_ne!(first, with_extra);
    assert_eq!(with_extra.parts().utilities().len(), 2);

    // 同一原点内的重复 sheet 只留一份；跨原点不合并。
    let duplicated = StyleSet::try_intern(
        ComposeInput::new()
            .with_scope(&SCOPE)
            .with_scope(&SCOPE)
            .with_caller(&SCOPE)
            .into_parts(),
    )
    .unwrap();
    assert_eq!(duplicated.parts().components(), [SheetRef::new(&SCOPE)]);
    assert_eq!(duplicated.parts().utilities(), [SheetRef::new(&SCOPE)]);

    assert!(StyleSet::EMPTY.is_empty());
    assert_eq!(
        StyleSet::try_intern(StyleSetParts::new()).unwrap(),
        StyleSet::EMPTY
    );
    assert!(!first.is_empty());
    assert_eq!(Compose::run(ComposeInput::new()).unwrap(), StyleSet::EMPTY);
}

#[test]
fn sheets_carry_their_source_and_hooks() {
    assert!(SCOPE.is_scope());
    assert_eq!(SCOPE.tokens(), None);
    assert_eq!(SCOPE.hooks(), ["card", "row"]);
    assert!(!CALLER.is_scope());
    assert_eq!(CALLER.tokens(), Some(&["flex", "gap-3"][..]));
    assert!(CALLER.hooks().is_empty());
    assert!(Sheet::EMPTY.is_scope());
    assert!(Sheet::EMPTY.hooks().is_empty());
}

#[test]
fn sheet_refs_compare_by_identity_not_by_hook_list() {
    static COPY: Sheet = Sheet::scope(&["card", "row"]);
    assert_ne!(SheetRef::new(&SCOPE), SheetRef::new(&COPY));
    assert_eq!(SheetRef::new(&SCOPE), SheetRef::new(&SCOPE));
    assert!(std::ptr::eq(SheetRef::new(&SCOPE).sheet(), &SCOPE));
}

#[test]
fn distinct_scope_sheets_with_the_same_hooks_stay_two_component_sheets() {
    static COPY: Sheet = Sheet::scope(&["card", "row"]);
    let set = StyleSet::try_intern(
        ComposeInput::new()
            .with_scope(&COPY)
            .with_scope(&SCOPE)
            .into_parts(),
    )
    .unwrap();
    assert_eq!(
        set.parts().components(),
        [SheetRef::new(&COPY), SheetRef::new(&SCOPE)],
    );
}

#[test]
fn resolve_and_animate_inputs_expose_the_contract_fields() {
    let facts = Facts::default();
    let environment = Environment::default();
    let inherited = Inherited::root(&environment);
    let resolve = ResolveInput::new(
        StyleSet::EMPTY,
        &facts,
        &inherited,
        &environment,
        ThemeGeneration::new(3),
    );
    assert_eq!(resolve.style_set(), StyleSet::EMPTY);
    assert_eq!(resolve.theme().get(), 3);
    assert!(std::ptr::eq(resolve.facts(), &facts));
    assert!(std::ptr::eq(resolve.inherited(), &inherited));
    assert!(std::ptr::eq(resolve.environment(), &environment));

    let from = ComputedStyle::initial();
    let to = ComputedStyle::initial();
    let animate = AnimateInput::new(&from, &to, Clock::from_millis(16));
    assert!(std::ptr::eq(animate.from(), &from));
    assert!(std::ptr::eq(animate.to(), &to));
    assert_eq!(animate.clock().millis(), 16);
    assert_eq!(ThemeGeneration::INITIAL.get(), 0);
}

#[test]
fn property_id_handles_standard_custom_and_unknown_names() {
    let bg = PropertyId::try_from_css_name("BACKGROUND-COLOR").unwrap();
    assert_eq!(bg, PropertyId::Standard(StandardProperty::BackgroundColor));
    assert_eq!(bg.css_name(), "background-color");
    assert!(!bg.is_inherited());
    assert!(!bg.is_shorthand());

    let color = PropertyId::try_from_css_name("color").unwrap();
    assert!(color.is_inherited());

    let pad_inline = PropertyId::try_from_css_name("padding-inline").unwrap();
    assert!(pad_inline.is_shorthand());
    assert!(pad_inline.is_logical());

    // 继承属性词表含 `word-spacing`、`font-variation-settings`、`image-rendering`。
    for inherited_name in ["word-spacing", "font-variation-settings", "image-rendering"] {
        let prop = PropertyId::try_from_css_name(inherited_name).unwrap();
        assert!(
            matches!(prop, PropertyId::Standard(_)),
            "`{inherited_name}` should be a standard property"
        );
        assert!(
            prop.is_inherited(),
            "`{inherited_name}` should be inherited"
        );
    }

    // 自定义属性保留大小写并默认继承。
    let a = PropertyId::try_from_css_name("--Color-Brand").unwrap();
    let b = PropertyId::try_from_css_name("--color-brand").unwrap();
    let a2 = PropertyId::try_from_css_name("--Color-Brand").unwrap();
    assert_eq!(a, a2);
    assert_ne!(a, b);
    assert!(a.is_custom());
    assert!(a.is_inherited());
    assert_eq!(a.css_name(), "--Color-Brand");

    let unknown = PropertyId::try_from_css_name("future-prop-not-interned");
    assert_eq!(
        unknown,
        Err(PropertyInternError::UnknownProperty(
            "future-prop-not-interned".to_owned()
        ))
    );
    assert!(!super::property::is_custom_interned(
        "future-prop-not-interned"
    ));
}

#[test]
fn decl_and_value_are_compact_copy_eq_and_preserve_symbols() {
    use zenui_css_parse::parser::parse_inline_style;
    use zenui_css_parse::value::{CssValue, Unit};

    assert!(
        std::mem::size_of::<Decl>() <= 24,
        "Decl should stay compact (got {} bytes)",
        std::mem::size_of::<Decl>()
    );

    let decls = parse_inline_style(
        "padding: calc(var(--spacing) * 4); color: currentColor; background-color: #ff0000 !important; --sheen: oklch(1 0 0 / 0.35);",
    )
    .unwrap();
    let converted: Vec<Decl> = decls
        .iter()
        .map(|d| Decl::try_from_parsed(d).unwrap())
        .collect();

    assert_eq!(converted.len(), 4);
    // Copy + Eq
    let copy_decl = converted[0];
    assert_eq!(copy_decl, converted[0]);
    assert!(matches!(converted[0].value, Value::Calc(_)));
    assert!(matches!(
        converted[0].value.to_css_value(),
        CssValue::Calc(_)
    ));
    assert_eq!(converted[1].value, Value::Color(CompactColor::CurrentColor));
    assert_eq!(
        converted[2].value,
        Value::Color(CompactColor::Srgba([255, 0, 0, 255]))
    );
    assert!(converted[2].important);
    assert!(converted[3].property.is_custom());
    assert!(matches!(converted[3].value, Value::CustomRaw(_)));
    assert_eq!(
        converted[3].value.raw_custom_text().as_deref(),
        Some("oklch(1 0 0 / 0.35)")
    );
    assert!(matches!(
        converted[3].value.to_css_value(),
        CssValue::Color(zenui_css_parse::value::CssColor::Oklch { .. })
    ));

    // 同一符号表达式驻留到同一 ValuePoolId，且 -0.0 与 +0.0 相等。
    let neg_zero = Value::try_from_css(&CssValue::Dimension {
        value: -0.0,
        unit: Unit::Px,
    })
    .unwrap();
    let pos_zero = Value::try_from_css(&CssValue::Dimension {
        value: 0.0,
        unit: Unit::Px,
    })
    .unwrap();
    assert_eq!(neg_zero, pos_zero);

    let again = parse_inline_style("padding: calc(var(--spacing) * 4);").unwrap();
    assert_eq!(Decl::try_from_parsed(&again[0]).unwrap(), converted[0]);

    // 非有限浮点数在直存与值池两条路径都必须显式拒绝。
    use zenui_css_parse::value::{ColorMixStop, ColorSpace, CssColor, HueInterpolationMethod};
    assert_eq!(
        Value::try_from_css(&CssValue::Number(f64::NAN)),
        Err(DeclInternError::NonFiniteNumber)
    );
    assert_eq!(
        Value::try_from_css(&CssValue::Color(CssColor::Oklch {
            l: Box::new(CssValue::Number(f64::NAN)),
            c: Box::new(CssValue::Number(0.1)),
            h: Box::new(CssValue::Number(0.0)),
            alpha: None,
        })),
        Err(DeclInternError::NonFiniteNumber)
    );

    // `calc(NaN)` 在 CSS Values 4 中合法解析（`FULL_CASCADE`、自定义属性与 `var()` 回退值），
    // `Decl::try_from_parsed` 必须成功驻留并规范化去重，同时保留自定义属性中的 NBSP 非 ASCII 标识符。
    for nan_decl in [
        "--x: calc(NaN);",
        "color: var(--x, calc(NaN));",
        "opacity: calc(NaN);",
        "color: rgb(calc(NaN) 0 0);",
    ] {
        let parsed_a = &parse_inline_style(nan_decl).unwrap()[0];
        let parsed_b = &parse_inline_style(nan_decl).unwrap()[0];
        let interned_a = Decl::try_from_parsed(parsed_a)
            .unwrap_or_else(|e| panic!("`{nan_decl}` must intern cleanly: {e}"));
        let interned_b = Decl::try_from_parsed(parsed_b).unwrap();
        assert_eq!(interned_a, interned_b);
    }
    let nbsp_decl = &parse_inline_style("--x: \u{00A0}foo;").unwrap()[0];
    let nbsp_interned = Decl::try_from_parsed(nbsp_decl).unwrap();
    assert_eq!(
        nbsp_interned.value.raw_custom_text().as_deref(),
        Some("\u{00A0}foo")
    );

    // CSS 数学常量 `calc(NaN)` 规范驻留等价；语法合法的大字面量 `1e999`/`1e400` 在词法期饱和为有限 `f32::MAX`
    // 并正常驻留，而合成的非有限 `CalcExpr::Number(f64::INFINITY)` 仍拒绝为 `NonFiniteNumber`；
    // `--x: \0foo` 与 `--x: \u{FFFD}foo` 驻留相等。
    let parsed_nan =
        Decl::try_from_parsed(&parse_inline_style("opacity: calc(NaN);").unwrap()[0]).unwrap();
    let parsed_nan_lower =
        Decl::try_from_parsed(&parse_inline_style("opacity: calc(nan);").unwrap()[0]).unwrap();
    assert_eq!(parsed_nan.value, parsed_nan_lower.value);
    assert!(Decl::parse_inline("width: calc(1e999 * 1px)").is_ok());
    assert!(Decl::parse_inline("--big: 1e400").is_ok());
    assert!(matches!(
        Value::try_from_css(&zenui_css_parse::value::CssValue::Calc(
            zenui_css_parse::value::CalcExpr::Number(f64::INFINITY),
        )),
        Err(DeclInternError::NonFiniteNumber)
    ));
    assert!(
        CapabilityMatrix::CURRENT
            .check_inline_style_css("border-radius: calc(infinity * 1px)")
            .is_ok()
    );

    let nul_interned =
        Decl::try_from_parsed(&parse_inline_style("--x: \0foo;").unwrap()[0]).unwrap();
    let fffd_interned =
        Decl::try_from_parsed(&parse_inline_style("--x: \u{FFFD}foo;").unwrap()[0]).unwrap();
    assert_eq!(nul_interned, fffd_interned);
    assert_eq!(
        nul_interned.value.raw_custom_text().as_deref(),
        Some("\u{FFFD}foo")
    );

    // 驻留值池路径同样规范化 `-0.0 == +0.0`，且区分色相插值方向。
    let oklch_neg = Value::try_from_css(&CssValue::Color(CssColor::Oklch {
        l: Box::new(CssValue::Number(0.5)),
        c: Box::new(CssValue::Number(0.1)),
        h: Box::new(CssValue::Number(-0.0)),
        alpha: Some(Box::new(CssValue::Number(1.0))),
    }))
    .unwrap();
    let oklch_pos = Value::try_from_css(&CssValue::Color(CssColor::Oklch {
        l: Box::new(CssValue::Number(0.5)),
        c: Box::new(CssValue::Number(0.1)),
        h: Box::new(CssValue::Number(0.0)),
        alpha: Some(Box::new(CssValue::Number(1.0))),
    }))
    .unwrap();
    assert_eq!(oklch_neg, oklch_pos);

    let red_stop = ColorMixStop {
        color: CssValue::Color(CssColor::Hex([255, 0, 0, 255])),
        percentage: Some(CssValue::Percentage(50.0)),
    };
    let blue_stop = ColorMixStop {
        color: CssValue::Color(CssColor::Hex([0, 0, 255, 255])),
        percentage: None,
    };
    let mix_short = Value::try_from_css(&CssValue::Color(CssColor::ColorMix {
        space: ColorSpace::Oklch,
        hue_method: Some(HueInterpolationMethod::Shorter),
        left: Box::new(red_stop.clone()),
        right: Box::new(blue_stop.clone()),
    }))
    .unwrap();
    let mix_long = Value::try_from_css(&CssValue::Color(CssColor::ColorMix {
        space: ColorSpace::Oklch,
        hue_method: Some(HueInterpolationMethod::Longer),
        left: Box::new(red_stop),
        right: Box::new(blue_stop),
    }))
    .unwrap();
    assert_ne!(mix_short, mix_long);

    // 高精度与超 f32 量程的有限 f64 经值池无损往返，邻近值不会错误相等。
    let fine_a = Value::try_from_css(&CssValue::Number(0.123_456_789_012_345)).unwrap();
    let fine_b = Value::try_from_css(&CssValue::Number(0.123_456_789_012_346)).unwrap();
    assert_ne!(fine_a, fine_b);
    assert_eq!(
        fine_a.to_css_value(),
        CssValue::Number(0.123_456_789_012_345)
    );
    let huge = Value::try_from_css(&CssValue::Number(1e100)).unwrap();
    assert_eq!(huge.to_css_value(), CssValue::Number(1e100));

    // 标准命名色（如 `font-family: red`）保留原始拼写，不与 `#ff0000` 混淆。
    let named_red =
        Decl::try_from_parsed(&parse_inline_style("font-family: red;").unwrap()[0]).unwrap();
    let hex_red =
        Decl::try_from_parsed(&parse_inline_style("font-family: #ff0000;").unwrap()[0]).unwrap();
    assert_ne!(named_red.value, hex_red.value);
    assert_eq!(
        named_red.value.to_css_value(),
        CssValue::Color(CssColor::Named {
            name: "red",
            rgba: [255, 0, 0, 255],
            raw: None,
        })
    );
    assert_eq!(
        hex_red.value.to_css_value(),
        CssValue::Color(CssColor::Hex([255, 0, 0, 255]))
    );
}

#[test]
fn capability_matrix_separates_current_s01_from_full_cascade() {
    use zenui_css_parse::parser::{parse_inline_style, parse_stylesheet};
    use zenui_css_parse::selector::SelectorProfile;

    // S01 当前支持的属性与值应通过 CURRENT 矩阵。
    let ok_decls = parse_inline_style(
        "display: flex; padding-inline: 12px; gap: 8px; background-color: color-mix(in oklab, var(--brand) 20%, transparent); border: 1px solid #ccc; outline: 2px solid #00f; box-shadow: 0 2px 4px #000; box-shadow: var(--shadow-color) 0 2px 4px 1px; animation: var(--animate-spin); animation: initial; transition: opacity 150ms ease; transition-property: color, background-color; text-decoration-line: underline; grid-column: 1 / -1; grid-row: 1 / 3; grid-column-start: 2; grid-template-columns: repeat(2, minmax(0, 1fr)); container-name: field; container: canvas / inline-size; transform: translate(8px, 4px) scale(1.1) rotate(45deg); rotate: calc(45deg * -1); color: oklab(0.6 0.1 -0.1 / 50%); --custom-token: 4px;",
    )
    .unwrap();
    for decl in &ok_decls {
        CapabilityMatrix::CURRENT
            .check_declaration(decl)
            .unwrap_or_else(|err| panic!("unexpected rejection for {}: {err}", decl.property));
    }

    // S02 解锁项在 CURRENT 中放行。
    let s02_ok_decls = parse_inline_style(
        "margin-top: 8px; margin-inline: auto -4px; direction: rtl; box-sizing: content-box; position: fixed; visibility: hidden; flex-basis: 50%; flex-basis: content; flex: auto; flex: 1 0 200px; float: left; clear: both; order: -1; align-content: space-between; justify-items: center; justify-self: end; place-items: center start; inline-size: fit-content; block-size: min-content; overflow: clip; overflow-inline: auto; display: block; display: flow-root; font-family: \"Inter\", sans-serif; color-scheme: dark; aspect-ratio: auto 16 / 9; container-type: normal; container: sidebar; grid-template-areas: \"h h\" \"a b\"; grid-area: h;",
    )
    .unwrap();
    for decl in &s02_ok_decls {
        CapabilityMatrix::CURRENT
            .check_declaration(decl)
            .unwrap_or_else(|err| panic!("unexpected S02 rejection for {}: {err}", decl.property));
    }

    // S03 绘制原语与伪元素相关声明在 CURRENT 中放行。
    let s03_ok_decls = parse_inline_style(
        "border-start-start-radius: 8px; border-style: dashed; border: 2px dashed red; \
         outline-style: dotted; outline: 1px dashed #000; border-top-left-radius: 4px; \
         border-top-color: red; box-shadow: 0 1px 2px #000, 0 2px 4px #111; \
         background-image: linear-gradient(red, blue); background: linear-gradient(red, blue); \
         transform-origin: center; transform: skewX(10deg); text-decoration-line: overline; \
         forced-color-adjust: none; fill: currentColor; image-rendering: pixelated; \
         border-radius: 4px 8px 12px 16px; border-radius: 8px / 16px; border-color: red blue; \
         border-style: solid none; text-decoration: underline wavy red 2px; \
         text-decoration: underline dashed red; text-decoration: underline line-through; \
         box-shadow: inset 0 2px 4px #000; background: red no-repeat center / cover; \
         background: linear-gradient(red, blue), green;",
    )
    .unwrap();
    for decl in &s03_ok_decls {
        CapabilityMatrix::CURRENT
            .check_declaration(decl)
            .unwrap_or_else(|err| panic!("unexpected S03 rejection for {}: {err}", decl.property));
    }

    // S04 新增属性在 CURRENT 中应当全部放行。
    let s04_ok_decls = parse_inline_style(
        "pointer-events: none; pointer-events: auto; isolation: isolate; isolation: auto; \
         user-select: none; -webkit-user-select: text; user-select: all; \
         clip-path: none; clip-path: inset(50%); clip-path: inset(4px 8px round 6px) padding-box; \
         clip-path: circle(50% at center); clip-path: ellipse(40% 25% at left 10px top 20px); \
         clip-path: polygon(evenodd, 0 0, 100% 0, 50% 100%); \
         clip-path: path(\"M 0 0 L 10 0 L 10 10 Z\");",
    )
    .unwrap();
    for decl in &s04_ok_decls {
        CapabilityMatrix::CURRENT
            .check_declaration(decl)
            .unwrap_or_else(|err| panic!("unexpected S04 rejection for {}: {err}", decl.property));
    }

    // S06 动效属性在 CURRENT 边界下全部放行。
    let s06_ok_decls = parse_inline_style(
        "animation: spin 1s linear infinite; animation-duration: 1s; \
         transition-property: width; transition: width 1s; transition: opacity 150ms 50ms; \
         transition-delay: 100ms; transition: 150ms ease; transition: opacity 1s, color 2s; \
         transition-behavior: allow-discrete; animation-direction: alternate; \
         animation-fill-mode: both; animation-play-state: paused;",
    )
    .unwrap();
    for decl in &s06_ok_decls {
        CapabilityMatrix::CURRENT
            .check_declaration(decl)
            .unwrap_or_else(|err| panic!("unexpected S06 rejection for {}: {err}", decl.property));
    }

    // S08 文本引擎扩展属性与值在 CURRENT 中全部放行。
    let s08_ok_decls = parse_inline_style(
        "text-wrap: balance; text-wrap-style: pretty; text-wrap: wrap balance; \
         text-wrap: wrap pretty; text-align: justify; text-indent: 16px hanging each-line; \
         word-spacing: 4px; text-transform: full-width; text-overflow: \"...\"; \
         white-space: pre-wrap; white-space-collapse: preserve-breaks; tab-size: 4; \
         hyphens: auto; font: italic bold 16px/1.5 sans-serif; font-variant-caps: small-caps; \
         font-feature-settings: \"liga\" 1, \"ss01\"; font-variation-settings: \"wght\" 550; \
         -webkit-font-smoothing: antialiased;",
    )
    .unwrap();
    for decl in &s08_ok_decls {
        CapabilityMatrix::CURRENT
            .check_declaration(decl)
            .unwrap_or_else(|err| panic!("unexpected S08 rejection for {}: {err}", decl.property));
    }

    // `will-change`、`contain` 与 `all` 已在 CURRENT 放行（零剩余 `Deferred` 属性）。
    for ok_css in ["will-change: transform;", "contain: layout;", "all: unset;"] {
        let decl = &parse_inline_style(ok_css).unwrap()[0];
        CapabilityMatrix::CURRENT
            .check_declaration(decl)
            .unwrap_or_else(|err| panic!("expected CURRENT to accept `{ok_css}`: {err}"));
        CapabilityMatrix::FULL_CASCADE
            .check_declaration(decl)
            .unwrap();
    }

    // 合法 CSS 但超出 S01 桌面子集的永久不支持项（CURRENT 拒绝并给出建议，FULL_CASCADE 放行）
    // 与语法非法的 CSS 取值（CURRENT 与 FULL_CASCADE 均拒绝，与 `@supports` 及预级联一致）。
    let unsupported_cases: &[(&str, bool)] = &[
        ("display: inline-flex;", true),
        ("display: inline flex;", true),
        ("display: inline grid;", true),
        ("display: 123px;", false),
        ("display: inline;", true),
        ("display: table;", true),
        ("display: contents;", true),
        ("width: red;", false),
        ("color: NaNpx;", false),
        ("cursor: cell;", true),
        ("cursor: copy;", true),
        ("cursor: context-menu;", true),
        ("background: red fixed;", true),
        ("background: url(https://example.com/a.png);", true),
        ("background: bogus;", false),
        ("flex: bogus;", false),
        ("text-decoration: foo bar;", false),
        ("border-style: foo bar;", false),
        ("padding: -1px;", false),
        ("font-size: -1px;", false),
        ("border-width: -1px;", false),
        ("border-radius: -4px;", false),
        ("gap: -2px;", false),
        ("width: -10px;", false),
        ("width: 10cqw;", true),
        ("width: 20ex;", true),
        ("box-shadow: 0 2px -4px #000;", false),
        ("color: oklab(bogus);", false),
        ("color: lab(foo);", false),
        ("color: hwb(1px 2px 3px);", false),
        ("color: color(bogus 1 2 3);", false),
        ("color: light-dark(foo, red);", false),
        ("transform: bogus(10px);", false),
        ("transform: translate(foo);", false),
        ("transform: translate(10px, 20px, 30px);", false),
        ("transform: translateX(1px, 2px);", false),
        ("transform: scale(1, 2, 3);", false),
        ("transform: rotate();", false),
        ("transform: rotate(0, 1, 0, 45deg);", false),
        ("transform: rotateX(45deg);", true),
        ("transform: translate3d(0, 0, 1px);", true),
        ("transform: scale(1), translateZ(1px);", false),
        ("translate: 10px 20px 30px;", true),
        ("scale: 1 1 2;", true),
        ("rotate: x 45deg;", true),
        ("rotate: calc(1 + 2);", false),
        ("grid-column: 1.5 / 2;", false),
        ("grid-column: 0;", false),
        ("grid-column: span 0;", false),
        ("grid-column-start: 1 / 3;", false),
        ("grid-column-start: span 2 / span 2;", false),
        ("grid-template-columns: repeat(bogus);", false),
        ("grid-template-columns: repeat(0, 1fr);", false),
        ("grid-template-columns: none 1fr;", false),
        ("grid-template-columns: -10px;", false),
        ("grid-auto-columns: repeat(2, 1fr);", false),
        ("container-name: none card;", false),
        ("container-name: and;", false),
        ("columns: 2;", true),
        ("table-layout: fixed;", true),
        ("list-style-type: disc;", true),
        ("background-attachment: fixed;", true),
    ];
    for &(css, valid_in_full_cascade) in unsupported_cases {
        let decl = &parse_inline_style(css).unwrap()[0];
        let err = CapabilityMatrix::CURRENT
            .check_declaration(decl)
            .expect_err(&format!("expected CURRENT to reject `{css}`"));
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{css}` should be Unsupported, got {:?}",
            err.status
        );
        assert!(
            err.suggestion().is_some(),
            "`{css}` must provide a suggestion"
        );
        let fc_res = CapabilityMatrix::FULL_CASCADE.check_declaration(decl);
        assert_eq!(
            fc_res.is_ok(),
            valid_in_full_cascade,
            "`{css}` FULL_CASCADE expected ok={valid_in_full_cascade}, got {fc_res:?}"
        );
    }

    // 伪元素 `::before` 在 S03 放行（CURRENT 与 FULL_CASCADE 均通过）。
    let pseudo_sheet = parse_stylesheet(
        ".badge::before { content: \"\"; }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    CapabilityMatrix::CURRENT
        .check_sheet(&pseudo_sheet)
        .expect("::before should pass CURRENT in S03");
    CapabilityMatrix::FULL_CASCADE
        .check_sheet(&pseudo_sheet)
        .unwrap();

    // `@keyframes` 与 `@starting-style` 在 S06 放行（CURRENT 与 FULL_CASCADE 均通过）。
    let kf_sheet = parse_stylesheet(
        "@keyframes spin { from { rotate: 0deg; } to { rotate: 360deg; } }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    CapabilityMatrix::CURRENT
        .check_sheet(&kf_sheet)
        .expect("@keyframes should pass CURRENT in S06");
    CapabilityMatrix::FULL_CASCADE
        .check_sheet(&kf_sheet)
        .unwrap();

    let start_sheet = parse_stylesheet(
        "@starting-style { .card { opacity: 0; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    CapabilityMatrix::CURRENT
        .check_sheet(&start_sheet)
        .expect("@starting-style should pass CURRENT in S06");
    CapabilityMatrix::FULL_CASCADE
        .check_sheet(&start_sheet)
        .unwrap();

    // `:host` 与非法 `@media` 特征值在 CURRENT 拒绝。
    let host_sheet =
        parse_stylesheet(".a:host { color: red; }", SelectorProfile::FullCascade).unwrap();
    assert!(matches!(
        CapabilityMatrix::CURRENT
            .check_sheet(&host_sheet)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    let bad_media = parse_stylesheet(
        "@media (prefers-color-scheme: neon) { .a { color: red; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(matches!(
        CapabilityMatrix::CURRENT
            .check_sheet(&bad_media)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));

    // `@supports` 静态求值与裁剪复用 CapabilityMatrix::CURRENT（含转义 class 选择器往返）。
    let sup_ok = zenui_css_parse::at_rule::parse_supports_condition(
        "(display: grid) and (not (display: bogus))",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(CapabilityMatrix::CURRENT.evaluate_supports(&sup_ok));
    let sup_escaped = zenui_css_parse::at_rule::parse_supports_condition(
        r"selector(.sm\:flex)",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(CapabilityMatrix::CURRENT.evaluate_supports(&sup_escaped));
    let sup_bad = zenui_css_parse::at_rule::parse_supports_condition(
        "(display: bogus)",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(!CapabilityMatrix::CURRENT.evaluate_supports(&sup_bad));
    assert!(
        CapabilityMatrix::CURRENT.evaluate_supports(
            &zenui_css_parse::at_rule::parse_supports_condition(
                "(will-change: transform)",
                SelectorProfile::Restricted,
            )
            .unwrap()
        )
    );
    assert!(
        !CapabilityMatrix::CURRENT.evaluate_supports(
            &zenui_css_parse::at_rule::parse_supports_condition(
                "(perspective: 400px)",
                SelectorProfile::Restricted,
            )
            .unwrap()
        )
    );

    let mut pruned = parse_stylesheet(
        "@supports (display: bogus) { .a { color: red; } } @supports (perspective: 400px) { .b { perspective: 400px; } } @supports (display: grid) { .c { padding: 8px; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    CapabilityMatrix::CURRENT
        .check_and_prune_sheet(&mut pruned)
        .unwrap();
    assert_eq!(pruned.rules.len(), 1);

    let mut active_bad = parse_stylesheet(
        "@supports (display: grid) { .c { perspective: 400px; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(matches!(
        CapabilityMatrix::CURRENT
            .check_and_prune_sheet(&mut active_bad)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));

    // 拒绝未知属性（经能力矩阵或 `Decl::try_from_parsed`）均不得向全局属性驻留表写入条目。
    for idx in 0..64 {
        let prop_name = format!("unknown-poison-{idx}");
        let decl = &parse_inline_style(&format!("{prop_name}: 1px;")).unwrap()[0];
        assert!(CapabilityMatrix::CURRENT.check_declaration(decl).is_err());
        assert!(matches!(
            CapabilityMatrix::CURRENT.property_name_status(&decl.property),
            CapabilityStatus::Unsupported { .. }
        ));
        assert_eq!(
            Decl::try_from_parsed(decl),
            Err(DeclInternError::UnknownProperty(prop_name.clone()))
        );
        assert!(
            !super::property::is_custom_interned(&prop_name),
            "rejected unknown property `{prop_name}` must not enter the global interner"
        );
    }

    // Tier-1 公共 API 仅使用 `zenui-style` 自有类型，不暴露内部解析器 AST，且完整覆盖声明/选择器/查询/样式表校验。
    let parsed_decls = Decl::parse_inline(
        "color: CanvasText; display: inherit !important; --x: 1px+2px; --y: 1px + 2px;",
    )
    .unwrap();
    assert_eq!(parsed_decls.len(), 4);
    assert_eq!(
        parsed_decls[0].value,
        Value::Color(CompactColor::System(CascadeSystemColor::CanvasText))
    );
    assert_eq!(
        parsed_decls[1].value,
        Value::Wide(CascadeWideKeyword::Inherit)
    );
    assert!(parsed_decls[1].important);
    assert_ne!(parsed_decls[2].value, parsed_decls[3].value);
    assert_eq!(
        parsed_decls[2].value.raw_custom_text().as_deref(),
        Some("1px/**/+2px")
    );
    assert_eq!(
        parsed_decls[3].value.raw_custom_text().as_deref(),
        Some("1px + 2px")
    );
    assert!(matches!(
        Decl::parse_inline("color: ;"),
        Err(DeclParseError::Parse(_))
    ));
    assert!(matches!(
        Decl::parse_inline("unknown-prop: 1px;"),
        Err(DeclParseError::Intern(DeclInternError::UnknownProperty(_)))
    ));

    assert!(matches!(
        CapabilityMatrix::CURRENT.pseudo_element_name_status("before"),
        CapabilityStatus::Supported
    ));
    assert!(matches!(
        CapabilityMatrix::CURRENT.pseudo_element_name_status("::marker"),
        CapabilityStatus::Unsupported { .. }
    ));
    assert_eq!(
        CapabilityMatrix::CURRENT.evaluate_supports_css("(display: flex)"),
        Ok(true)
    );
    assert_eq!(
        CapabilityMatrix::CURRENT.evaluate_supports_css("(will-change: transform)"),
        Ok(true)
    );
    assert_eq!(
        CapabilityMatrix::CURRENT.evaluate_supports_css("(perspective: 400px)"),
        Ok(false)
    );
    assert!(
        CapabilityMatrix::CURRENT
            .evaluate_supports_css("(display: flex;")
            .is_err()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_declaration_css("padding", "1rem")
            .is_ok()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_declaration_css("padding", "1rem;")
            .is_err()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_inline_style_css("display: flex; gap: 8px;")
            .is_ok()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_selector_css(".card:hover", false)
            .is_ok()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_selector_css("&:hover", true)
            .is_ok()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_media_query_css("(width >= 48rem)")
            .is_ok()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_container_query_css("card (width >= 30rem)")
            .is_ok()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .check_stylesheet_css("@supports (perspective: 400px) { .a { perspective: 400px; } } .b { display: flex; }")
            .is_ok()
    );
    assert!(matches!(
        CapabilityMatrix::CURRENT
            .check_stylesheet_css(".b { perspective: 400px; }")
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));

    // `FULL_CASCADE` 下的 `check_declaration_css` 仍强制单声明语法校验，仅放行能力矩阵检查。
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_declaration_css("backdrop-filter", "blur(8px)")
            .is_ok()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_declaration_css("--custom", "1px")
            .is_ok()
    );
    for (bad_prop, bad_val) in [
        ("color", "red; background: blue"),
        ("color", "\"unterminated"),
        ("color", "red !important"),
        ("", ""),
        ("--", "1"),
        ("color: red; padding", "1px"),
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .check_declaration_css(bad_prop, bad_val)
                .is_err(),
            "FULL_CASCADE.check_declaration_css({bad_prop:?}, {bad_val:?}) must reject malformed input"
        );
    }

    // `CURRENT.check_selector_css(..., true)` 允许 `&` 占位符但仍强制受限选择器结构边界。
    assert!(
        CapabilityMatrix::CURRENT
            .check_selector_css("& .card:hover", true)
            .is_ok()
    );
    for bad_sel in [":has(.a .b)", ":not(.a > .b)", "div&", ":has(~ .a)"] {
        assert!(
            matches!(
                CapabilityMatrix::CURRENT
                    .check_selector_css(bad_sel, true)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_sel}` must be rejected even with allow_nesting_selector=true"
        );
    }

    // 颜色函数内含 `var()` 通道列表与 CSS Color 5 省略方法 `color-mix()` 均可解析并通过。
    for var_color_decl in [
        "color: rgb(var(--channels))",
        "color: hsl(var(--channels))",
        "color: oklch(var(--channels))",
        "color: rgb(var(--rg), 0)",
        "color: rgb(var(--ch) / 0.5)",
        "color: oklch(var(--x) / 0.5)",
        "color: color(srgb var(--a) 0.5)",
        "color: color-mix(red, blue)",
        "color: color-mix(red 30%, blue)",
        "color: color-mix(in oklab, var(--args))",
        "color: color-mix(in oklab, hsl(var(--primary)) 50%, transparent)",
        "color: color-mix(in oklab, rgb(var(--channels)), blue)",
        "color: color-mix(in oklab, oklch(var(--brand)), transparent)",
        "color: color-mix(var(--method), red, blue)",
        "color: color-mix(in var(--space), red, blue)",
    ] {
        let decls = Decl::parse_inline(var_color_decl)
            .unwrap_or_else(|e| panic!("`{var_color_decl}` should parse into Decl: {e}"));
        assert_eq!(decls.len(), 1);
        assert!(
            CapabilityMatrix::CURRENT
                .check_inline_style_css(var_color_decl)
                .is_ok(),
            "`{var_color_decl}` must pass CURRENT"
        );
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .check_inline_style_css(var_color_decl)
                .is_ok(),
            "`{var_color_decl}` must pass FULL_CASCADE"
        );
    }
    for bad_var_color_decl in [
        "color: oklch(0.5, 0.1, var(--h))",
        "color: oklch(var(--a), var(--b))",
        "color: oklch(var(--x) 1px)",
        "color: rgb(red, var(--x))",
        "color: rgb(var(--x) garbage)",
        "color: rgb(var(--r), 0, 0, 0, 0)",
        "color: rgb(var(--rg), 0 / 0.5)",
        "color: rgb(var(--rg), 0 / 0.5 / 0.5)",
        "color: rgb(var(--rg), calc(infinity))",
        "color: hsl(var(--h), 50% / 0.5)",
        "color: oklab(var(--l), 0.1, 0.2)",
        "color: oklab(var(--l) bogus)",
        "color: lab(var(--l), 1, 2)",
        "color: lch(var(--l), 1, 2)",
        "color: hwb(var(--h), 1%, 2%)",
        "color: color(srgb var(--a) calc(infinity))",
        "color: color(var(--a) / 0.5 / 0.5)",
        "color: light-dark(var(--a) calc(infinity))",
        "color: color-mix(in oklab, oklab(var(--l), 0.1, 0.2), blue)",
        "color: color-mix(in var(--space) calc(infinity), red, blue)",
        "color: color-mix(in var(--space), red calc(infinity * 1%), blue)",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_inline_style_css(bad_var_color_decl)
                .is_err(),
            "provably invalid color function `{bad_var_color_decl}` must fail CURRENT"
        );
    }
    for ok_prop_name in [
        r"\63 olor",
        r"--a\/\*b\*\/c",
        r"--foo\/\*bar",
        r"--\2f\2a\2a\2f",
        r"--a\5c\0a",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .property_name_status(ok_prop_name)
                .is_supported(),
            "valid escaped property `{ok_prop_name}` must be Supported"
        );
    }
    for bad_prop_name in ["--foo bar", "--foo;color:red", "--foo:1", "--bad name"] {
        assert!(
            !CapabilityMatrix::CURRENT
                .property_name_status(bad_prop_name)
                .is_supported(),
            "malformed raw property name `{bad_prop_name}` must be rejected"
        );
    }

    // `@property` 在 `CURRENT` 下按 CSS Properties & Values 1 校验 `syntax`、计算独立性与 `initial-value` 类型匹配。
    for bad_prop_rule in [
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: red; }",
        "@property --x { syntax: \"bogus???\"; inherits: false; initial-value: 1px; }",
        "@property --x { syntax: \"<LENGTH>\"; inherits: false; initial-value: 1px; }",
        "@property --x { syntax: \"<transform-list>+\"; inherits: false; initial-value: translateX(1px); }",
        "@property --x { syntax: \"initial | <length>\"; inherits: false; initial-value: 0px; }",
        "@property --x { syntax: \"<length>\"; inherits: false; }",
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: 1rem; }",
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: calc(10px + 1em); }",
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: var(--other); }",
        "@property --x { syntax: \"*\"; inherits: false; initial-value: var(--other); }",
        "@property --x { syntax: \"*\"; inherits: false; initial-value: env(safe-area-inset-top); }",
        "@property --x { syntax: \"*\"; inherits: false; initial-value: attr(data-x); }",
        "@property --x { syntax: \"*\"; inherits: false; initial-value: if(media(width > 0): red; else: blue); }",
        "@property --x { syntax: \"*\"; inherits: false; initial-value: initial; }",
        "@property --x { syntax: \"*\"; inherits: false; initial-value: a ) b; }",
        "@property --x { syntax: \"<integer>\"; inherits: false; initial-value: 2.0; }",
        "@property --x { syntax: \"<integer>+\"; inherits: false; initial-value: 1 2.0; }",
        "@property --x { syntax: \"<integer>#\"; inherits: false; initial-value: 1, 2.0; }",
        "@property --x { syntax: \"<angle>\"; inherits: false; initial-value: 0; }",
        "@property --x { syntax: \"Foo\"; inherits: false; initial-value: foo; }",
        "@property --x { syntax: \"red\"; inherits: false; initial-value: RED; }",
        "@property --x { syntax: \"currentcolor\"; inherits: false; initial-value: currentColor; }",
        "@property --x { syntax: \"Canvas+\"; inherits: false; initial-value: canvas canvas; }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(bogus); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(bogus); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: conic-gradient(bogus); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: image-set(bogus); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(50%, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(to right, 50%, red); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(red, 50%); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(red, 20%, 40%, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(50%, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: conic-gradient(50%, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(circle circle, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(closest-side farthest-side, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(circle 10px 20px, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(circle 10%, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(10%, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(ellipse 10px, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(10px ellipse 20px, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(10px 20px 30px, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(closest-side 10px, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(-10px, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(at left right, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(at top left 10px, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(circle in oklch at center, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: conic-gradient(from 45deg at left right, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: conic-gradient(from 45deg in oklch at center, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: conic-gradient(at center from 45deg, red, blue); }",
        "@property --x { syntax: \"<string>\"; inherits: false; initial-value: hello; }",
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: calc((infinity - infinity) * 1px); }",
        "@property --x { syntax: \"<transform-function>\"; inherits: false; initial-value: translate(bogus); }",
        "@property --x { syntax: \"<transform-function>\"; inherits: false; initial-value: translate(1em); }",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_stylesheet_css(bad_prop_rule)
                .is_err(),
            "invalid @property rule must be rejected in CURRENT: `{bad_prop_rule}`"
        );
    }
    for ok_prop_rule in [
        "@property --x { syntax: \"*\"; inherits: false; }",
        "@property --x { syntax: \"*\"; inherits: false; initial-value: solid; }",
        "@property --x { syntax: \"*\"; inherits: false; initial-value: 1em; }",
        "@property --x { syntax: \"*\"; inherits: false; initial-value: calc(1em + 1px); }",
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: 0; }",
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: 10px; }",
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: calc(10px + 2px); }",
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: calc(infinity * 1px); }",
        "@property --x { syntax: \"<string>\"; inherits: false; initial-value: \"hello\"; }",
        "@property --x { syntax: \"<color>\"; inherits: false; initial-value: #0000; }",
        "@property --x { syntax: \"<color>\"; inherits: false; initial-value: currentColor; }",
        "@property --x { syntax: \"<angle>\"; inherits: false; initial-value: 0deg; }",
        "@property --x { syntax: \"<integer>\"; inherits: false; initial-value: 2; }",
        "@property --x { syntax: \"<integer>\"; inherits: false; initial-value: calc(1 + 1); }",
        "@property --x { syntax: \"<integer>+\"; inherits: false; initial-value: 1 2; }",
        "@property --x { syntax: \"<integer>+\"; inherits: false; initial-value: 1 calc(2 + 3); }",
        "@property --x { syntax: \"none | <length>\"; inherits: false; initial-value: none; }",
        "@property --x { syntax: \"Foo\"; inherits: false; initial-value: Foo; }",
        "@property --x { syntax: \"Red\"; inherits: false; initial-value: Red; }",
        "@property --x { syntax: \"RED\"; inherits: false; initial-value: RED; }",
        "@property --x { syntax: \"currentColor\"; inherits: false; initial-value: currentColor; }",
        "@property --x { syntax: \"Canvas+\"; inherits: false; initial-value: Canvas Canvas; }",
        "@property --x { syntax: \"Red#\"; inherits: false; initial-value: Red, Red; }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(red); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(red, 50%, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(to right, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(in oklch to right, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(in oklch longer hue 45deg, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(circle at center, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(in oklch circle at center, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(circle 10px, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(10px circle, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(10% 20%, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: radial-gradient(ellipse 10px 20% at left 10px top 20px, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: conic-gradient(from 45deg, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: conic-gradient(in oklch from 45deg at center, red, blue); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: image-set(url(a.png) 1x); }",
        "@property --x { syntax: \"<image>\"; inherits: false; initial-value: image-set(\"a.png\" 2x type(\"image/png\")); }",
        "@property --x { syntax: \"<transform-function>\"; inherits: false; initial-value: translate(10px); }",
        "@property --x { syntax: \"<length>+\"; inherits: false; initial-value: 1px 2px; }",
        "@property --x { syntax: \"<color>#\"; inherits: false; initial-value: red, blue; }",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_stylesheet_css(ok_prop_rule)
                .is_ok(),
            "valid @property rule must pass CURRENT: `{ok_prop_rule}`"
        );
    }
}

#[test]
fn current_matrix_rejects_invalid_var_wrapped_color_channels() {
    for bad in [
        "rgb(var(--x) garbage, 0)",
        "hsl(var(--h) 10px, 50%)",
        "hsl(var(--h), 50% 50%)",
        "oklch(bogus(var(--x)))",
        "rgb(bogus(var(--x)))",
        "color(srgb bogus(var(--x)))",
        "color(srgb 1 0 / var(--a))",
        "rgb(calc(1px + var(--x)))",
        "oklch(calc(1px + var(--x)))",
        "rgb((var(--x) 10px))",
        "color-mix(bogus(var(--x)))",
        "color-mix(in oklab, bogus(var(--x)))",
        "light-dark(bogus(var(--x)))",
        "rgb(from bogus(var(--x)))",
        "oklch(from bogus(var(--x)) 10px 20px)",
        "rgb(from var(--c) / )",
        "oklch(from var(--c) l c h / )",
        "color(from var(--c) / )",
        "rgb(from var(--c) 10px 20px 30px)",
        "rgb(from red 10px 20px 30px / var(--a))",
        "oklab(from bogus(var(--x)))",
        "lab(from bogus(var(--x)))",
        "lch(from bogus(var(--x)))",
        "hwb(from bogus(var(--x)))",
        "color(from bogus(var(--x)))",
        "color(from red srgb x y z / var(--a))",
        "color(from var(--c) srgb r g)",
        "hsl(50%, var(--sl))",
        "hsl(var(--hs), 120deg)",
        "hsl(50% var(--sl))",
        "hwb(50% var(--wb))",
        "oklch(120deg var(--ch))",
        "lch(120deg var(--ch))",
        "rgb(1 2 3 4 var(--x))",
        "oklch(0.5 0.1 120 0.5 var(--x))",
        "color(srgb 1 2 3 4 var(--x))",
        "rgb(1 2 var(--x) 3 4 / 0.5)",
        "rgb(1 2 3 / 0.5 0.5 var(--x))",
        "rgb(1 2 3 / 0.5 var(--x) 0.5)",
        "oklch(0.5 0.1 120 / 0.5 0.5 var(--x))",
        "color(srgb 1 2 3 / 0.5 0.5 var(--x))",
        "light-dark(red blue var(--x))",
        "light-dark(var(--x) red blue)",
        "hsl(120deg var(--x) 120deg)",
        "hsl(0 var(--x) 120deg)",
        "hwb(120deg var(--x) 120deg)",
        "hsl(120deg var(--x) 120deg, var(--y))",
        "hsl(from var(--c) 50% 50% 120deg)",
        "hsl(var(--x) 120deg 120deg)",
        "oklch(var(--x) 120deg 120deg)",
        "hsl(120deg, 50 var(--x))",
        "rgb(1 var(--x) 2 3 4)",
        "rgb(1 2 var(--x) 3 4)",
        "oklch(0.5 0.1 var(--x) 120 0.5)",
        "color(srgb 1 2 var(--x) 3 4)",
        "color(from var(--c) r g x)",
        "color(from var(--c) r y b)",
        "color(from var(--c) r g b / x)",
        "hsl(var(--x) 120deg)",
        "hsl(var(--x) 120deg 50%)",
        "hwb(var(--x) 120deg)",
        "hwb(var(--x) 120deg 50%)",
        "oklch(var(--x) 0.1 50%)",
        "oklch(var(--x) 0.5 0.1 50%)",
        "lch(var(--x) 0.1 50%)",
        "lch(var(--x) 0.5 0.1 50%)",
        "hsl(var(--x) 120deg, 50%)",
        "hsl(from var(--c) 120deg)",
        "hsl(from var(--c) 120deg 50%)",
        "hwb(from var(--c) 120deg)",
        "oklch(from var(--c) 0.1 50%)",
        "lch(from var(--c) 0.1 50%)",
        "rgb(255, 50%, var(--b))",
        "rgb(100%, 0.5, var(--b))",
        "rgb(100%, 50%, 0.5, var(--a))",
        "color(var(--x) r x b)",
        "color-mix(in srgb shorter var(--x), red, blue)",
        "color-mix(in srgb var(--x) shorter hue, red, blue)",
        "color-mix(in in var(--x), red, blue)",
        "color-mix(in oklab oklch var(--x), red, blue)",
        "color-mix(in hue var(--x), red, blue)",
        "color-mix(in oklch shorter hue var(--x) longer hue, red, blue)",
        "color-mix(in oklab, red blue var(--x))",
        "color-mix(in oklab, 10% 20% var(--x))",
        "color-mix(red 50%, blue 20% 30% var(--x))",
        "color-mix(red blue var(--x))",
        "color-mix(red, blue var(--x) green)",
        "color-mix(in var(--s), red 150%, blue)",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css("color", bad)
                .is_err(),
            "invalid var()-wrapped color channel must be rejected in CURRENT: `color: {bad}`"
        );
    }
    for ok in [
        "rgb(var(--rg), 0)",
        "rgb(1 2 3 var(--x) 0.5)",
        "rgb(1 2 3 / 0.5 var(--x))",
        "hsl(200deg, var(--sl))",
        "hsl(120deg, 50% var(--x))",
        "hsl(var(--h) 120deg var(--sl))",
        "hsl(var(--h), 50)",
        "hsl(120deg, var(--s), 50)",
        "hsl(var(--origin) h s l)",
        "rgb(var(--a), 50%, 0.5)",
        "rgb(100%, var(--gb), 0.5)",
        "rgb(var(--r) 50%, 50%, 0.5)",
        "rgb(255, var(--g), 50%)",
        "color(var(--origin) r g b)",
        "oklch(var(--ch) / 0.5)",
        "rgb(from red r g b)",
        "hsl(from red h s l / 50%)",
        "oklch(from red l c h / 50%)",
        "oklab(from rgb(0 0 0 / 0.1) l a b / 50%)",
        "lab(from red l a b)",
        "lch(from red l c h)",
        "hwb(from red h w b)",
        "color(from red srgb r g b / 50%)",
        "color(from red xyz x y z / 50%)",
        "rgb(from var(--c))",
        "rgb(from var(--c) var(--ch))",
        "oklch(from var(--c) var(--lch))",
        "oklch(from var(--c) var(--lch) / 50%)",
        "oklab(from var(--c) var(--lab))",
        "lab(from var(--c) var(--lab))",
        "lch(from var(--c) var(--lch))",
        "hwb(from var(--c) var(--hwb))",
        "color(from var(--c) srgb var(--rgb))",
        "color(from var(--c) srgb var(--rgb) / 50%)",
        "color(from var(--c) r g b / alpha)",
        "color(from var(--c) x y z / alpha)",
        "color(from red xyz x y z / var(--a))",
        "color(srgb var(--rgb))",
        "color(var(--space) 1 0 0)",
        "color-mix(in oklab, var(--stops))",
        "color-mix(in var(--s) shorter hue, red, blue)",
        "color-mix(in oklch var(--m) hue, red, blue)",
        "color-mix(in oklab, red var(--x) blue)",
        "color-mix(in oklab, red 50% var(--x))",
        "color-mix(var(--all))",
        "light-dark(var(--pair))",
        "light-dark(red var(--x))",
        "light-dark(red var(--comma) blue)",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css("color", ok)
                .is_ok(),
            "valid dynamic/relative color must pass CURRENT: `color: {ok}`"
        );
    }

    // 静态相对颜色在 `FULL_CASCADE`、`@supports` 与 `@property` 下保持单调一致。
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_declaration_css("color", "rgb(from red r g b)")
            .is_ok()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(color: rgb(from red r g b))")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::CURRENT
            .evaluate_supports_css("(color: rgb(from red r g b))")
            .unwrap()
    );
    for ok_prop in [
        "@property --c { syntax: \"<color>\"; inherits: false; initial-value: rgb(from red r g b); }",
        "@property --c { syntax: \"<color>\"; inherits: false; initial-value: oklab(from rgb(0 0 0 / 0.1) l a b / 50%); }",
        "@property --c { syntax: \"<color>\"; inherits: false; initial-value: color(from red xyz x y z / 50%); }",
        "@property --g { syntax: \"<image>\"; inherits: false; initial-value: conic-gradient(red calc(10% + 10deg), blue); }",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_stylesheet_css(ok_prop)
                .is_ok(),
            "valid @property rule must pass CURRENT: `{ok_prop}`"
        );
    }

    // `background` 简写复用渐变/image-set/cross-fade 文法校验：非法渐变与非桌面图像源报 Unsupported，合法渐变在 S03 放行。
    for bad_bg in [
        "linear-gradient(bogus)",
        "linear-gradient(bogus, var(--x))",
        "linear-gradient(bogus(var(--x)))",
        "linear-gradient(bogus var(--x), blue)",
        "linear-gradient(red, bogus var(--x))",
        "linear-gradient(red, to top var(--x))",
        "linear-gradient(red, 45deg var(--x))",
        "linear-gradient(10% var(--x), blue)",
        "linear-gradient(top var(--x), red, blue)",
        "linear-gradient(red, 10%, 20%, var(--x))",
        "linear-gradient(to top, 50%, var(--x))",
        "linear-gradient(to top, 20% var(--x))",
        "linear-gradient(red, 10%, 20% var(--x))",
        "linear-gradient(red, 10% 20% var(--x))",
        "linear-gradient(red, var(--x) 10% blue)",
        "linear-gradient(var(--x) 10% blue, green)",
        "linear-gradient(red blue var(--x))",
        "linear-gradient(red 10% 20% 30% var(--x), blue)",
        "linear-gradient(red to top var(--x), blue)",
        "linear-gradient(var(--a) to top, 50%, blue)",
        "linear-gradient(var(--a) to top)",
        "linear-gradient(to var(--x) to top, red, blue)",
        "linear-gradient(to top in srgb shorter var(--x), red, blue)",
        "linear-gradient(to top in srgb var(--x) shorter hue, red, blue)",
        "linear-gradient(in oklch shorter hue var(--x) longer hue, red, blue)",
        "linear-gradient(45deg var(--x) to top, red, blue)",
        "linear-gradient(to top var(--x) 45deg, red, blue)",
        "linear-gradient(to var(--x) 45deg, red, blue)",
        "linear-gradient(45deg var(--x) 90deg, red, blue)",
        "linear-gradient(to left var(--x) right, red, blue)",
        "linear-gradient(var(--a) to, red, blue)",
        "linear-gradient(in var(--sp) shorter, red, blue)",
        "radial-gradient(circle circle, red, blue)",
        "radial-gradient(circle circle var(--x), red, blue)",
        "radial-gradient(circle 10% var(--x), red, blue)",
        "radial-gradient(10% var(--x) circle, red, blue)",
        "radial-gradient(10px 20px var(--x) circle, red, blue)",
        "radial-gradient(at center var(--x) circle, red, blue)",
        "radial-gradient(circle var(--x) ellipse, red, blue)",
        "radial-gradient(closest-side 10px var(--x), red, blue)",
        "radial-gradient(circle, 50%, var(--x))",
        "radial-gradient(left var(--x), red, blue)",
        "conic-gradient(from 0deg, 50%, var(--x))",
        "conic-gradient(from 0deg 10px var(--x), red, blue)",
        "conic-gradient(at center var(--x) from 0deg, red, blue)",
        "conic-gradient(from var(--a) at, red, blue)",
        "conic-gradient(from var(--a) at top 10px, red, blue)",
        "conic-gradient(45deg var(--x), red, blue)",
        "conic-gradient(red 10px var(--x), blue)",
        "conic-gradient(var(--x) red 10px, blue)",
        "conic-gradient(red, 10px var(--x))",
        "image-set(bogus)",
        "image-set(bogus var(--x))",
        "image-set(2x var(--x))",
        "image-set(url(a.png) 2x 3x var(--x))",
        "image-set(image-set(url(a.png) 1x) var(--x))",
        "image-set(image-set(url(a.png) 1x) 2x)",
        "image-set(cross-fade(image-set(url(a.png) 1x) 50%, url(b.png)) 2x)",
        "image-set(linear-gradient(bogus var(--x), blue) 2x)",
        "image-set(cross-fade(bogus) 1x)",
        "cross-fade(bogus)",
        "10px red var(--x) / cover",
        "image-set(url(a.png) var(--res))",
        "image-set(var(--src) 2x type(\"image/webp\"))",
        "image-set(linear-gradient(to var(--dir), red, blue) 2x)",
        "image-set(linear-gradient(to var(--dir), red, blue) 2x, var(--fallback))",
        "image-set(cross-fade(url(a.png) 50%, url(b.png)) 1x)",
        "image-set(url(a.png) type(var(--t)) 2x)",
        "cross-fade(url(a.png) 50%, url(b.png))",
        "cross-fade(url(a.png) 50%, image-set(url(b.png) 1x))",
    ] {
        let err = CapabilityMatrix::CURRENT
            .check_declaration_css("background", bad_bg)
            .expect_err("invalid or unsupported background image must fail CURRENT");
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "{bad_bg}: {:?}",
            err.status
        );
    }
    for ok_gradient_bg in [
        "linear-gradient(red, blue)",
        "linear-gradient(var(--tw-gradient-stops))",
        "linear-gradient(to top, red, 50%, var(--x))",
        "linear-gradient(to var(--dir), red, blue)",
        "linear-gradient(var(--x) to top, red, blue)",
        "linear-gradient(var(--x) 50%, blue)",
        "linear-gradient(in oklch var(--m) hue to top, red, blue)",
        "linear-gradient(red, 10%, var(--x) 20%)",
        "radial-gradient(circle var(--sz) at center, red, blue)",
        "radial-gradient(circle var(--x) 10%, red, blue)",
        "radial-gradient(10px 20px var(--x) ellipse, red, blue)",
        "radial-gradient(50% var(--ry), red, blue)",
        "conic-gradient(red calc(10% + 10deg), blue)",
        "conic-gradient(from 0deg var(--x) 90deg, red, blue)",
        "conic-gradient(from var(--ang) at 50% 50%, red, blue)",
        "conic-gradient(from 0deg at right 10px var(--y), red, blue)",
    ] {
        CapabilityMatrix::CURRENT
            .check_declaration_css("background", ok_gradient_bg)
            .unwrap_or_else(|e| panic!("valid gradient `{ok_gradient_bg}` must pass: {e:?}"));
    }
}

#[test]
fn parse_single_property_blocks_declaration_smuggling_and_allows_valid_values() {
    // 合法单属性与速记展开均通过；空值表示不发射声明。
    assert!(
        InlineDecl::parse_single_property("width", "   ", CapabilityMatrix::CURRENT)
            .expect("empty")
            .is_empty()
    );
    let width = InlineDecl::parse_single_property("width", "120px", CapabilityMatrix::CURRENT)
        .expect("single width");
    assert_eq!(width.len(), 1);
    let pad = InlineDecl::parse_single_property("padding", "8px 16px", CapabilityMatrix::CURRENT)
        .expect("shorthand padding");
    assert_eq!(pad.len(), 1);
    // 引号字符串内的分号属于字符串词法单元，不应被误判为顶层声明分隔符。
    let quoted =
        InlineDecl::parse_single_property("--label", "\"a; b\"", CapabilityMatrix::CURRENT)
            .expect("quoted semicolon");
    assert_eq!(quoted.len(), 1);
    let font_quoted = InlineDecl::parse_single_property(
        "font-family",
        "\"Foo;Bar\", sans-serif",
        CapabilityMatrix::CURRENT,
    )
    .expect("quoted semicolon in font-family");
    assert_eq!(font_quoted.len(), 1);
    let custom_paren =
        InlineDecl::parse_single_property("--token", "(a; b)", CapabilityMatrix::CURRENT)
            .expect("parenthesized semicolon in custom property");
    assert_eq!(custom_paren.len(), 1);

    // 顶层分号偷渡第二条声明、未闭合分组、非法属性名全部被拒绝。
    for (prop, bad_val) in [
        ("width", "10px; background-color: red"),
        ("width", "10px;"),
        ("width", "; color: red"),
        ("width", "10px !important; color: red"),
        ("--a", "1; --b: 2"),
        ("width", "calc(10px"),
        ("width", "10px)"),
        ("width", "/* comment only */"),
        ("width: 10px; color", "red"),
        ("", "10px"),
    ] {
        assert!(
            InlineDecl::parse_single_property(prop, bad_val, CapabilityMatrix::CURRENT).is_err(),
            "expected `{prop}: {bad_val}` to be rejected"
        );
    }
}

#[test]
fn element_tree_set_node_attr_bumps_instance_id_under_full_cascade() {
    let mut tree = ElementTree::new();
    let root = tree
        .add_node(None, NodeFacts::new("div"))
        .expect("add root");
    let mut full_env = Environment::new();
    full_env.capability = CapabilityMatrix::FULL_CASCADE;
    let mut dirty = std::collections::BTreeSet::new();

    let before = tree.instance_id();
    assert!(tree.set_node_attr(
        root,
        "data-side",
        Some("bottom".to_owned()),
        &full_env,
        &mut dirty
    ));
    assert_ne!(
        tree.instance_id(),
        before,
        "set_node_attr must bump instance_id under FullCascade so attr()/match caches invalidate"
    );
}

#[test]
fn effective_deps_exempts_runtime_injected_attrs_for_cq_and_hover_while_pruning_static_attrs() {
    let sheet = CompiledSheet::parse_css(
        r#"
        @container (min-width: 150px) {
            .drop[data-drag-over] { width: 200px; }
            .pop-side[data-side="top"] { width: 200px; }
            .pop-align[data-align="end"] { height: 80px; }
            .static-only[data-kind="rare"] { width: 200px; }
        }
        .drop[data-drag-over]:hover { opacity: 0.5; }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .expect("compile sheet");

    let mut drop_facts = NodeFacts::new("view");
    drop_facts.classes.push("drop".to_owned());
    let drop_deps = sheet.effective_deps_for_node(&drop_facts);
    assert!(
        drop_deps.has_container_queries,
        "[data-drag-over] must not be statically pruned from @container deps before drag entry"
    );
    assert!(
        drop_deps.self_states.contains(PseudoStateFlags::HOVER),
        "[data-drag-over]:hover must preserve HOVER self-state dep before drag entry"
    );

    let mut side_facts = NodeFacts::new("view");
    side_facts.classes.push("pop-side".to_owned());
    assert!(
        sheet
            .effective_deps_for_node(&side_facts)
            .has_container_queries,
        "[data-side] must not be statically pruned before overlay placement feedback"
    );

    let mut align_facts = NodeFacts::new("view");
    align_facts.classes.push("pop-align".to_owned());
    assert!(
        sheet
            .effective_deps_for_node(&align_facts)
            .has_container_queries,
        "[data-align] must not be statically pruned before overlay placement feedback"
    );

    let mut static_facts = NodeFacts::new("view");
    static_facts.classes.push("static-only".to_owned());
    assert!(
        !sheet
            .effective_deps_for_node(&static_facts)
            .has_container_queries,
        "unrelated static attribute selectors must still be pruned when absent"
    );
}
