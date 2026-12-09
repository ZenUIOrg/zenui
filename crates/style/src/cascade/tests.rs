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
    assert_contract::<Parse, ParseInput<'static>, Sheet, ReadsNothing>();
    assert_contract::<Compose, ComposeInput, StyleSet, ReadsNothing>();
    assert_contract::<Resolve, ResolveInput<'static>, ComputedStyle, ReadsThemeAndEnvironment>();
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
    let input = ComposeInput::new()
        .with_recipe(&RECIPE)
        .with_scope(&SCOPE)
        .with_caller(&CALLER)
        .with_inline(InlineDecl::new(Property::Width, StyleValue::Points(12)));
    let parts = input.into_parts();

    assert!(parts.base().is_empty());
    assert_eq!(
        parts.components(),
        [SheetRef::new(&RECIPE), SheetRef::new(&SCOPE)],
        "配方与作用域表都在 components 原点，配方在前",
    );
    assert_eq!(parts.utilities(), [SheetRef::new(&CALLER)]);
    assert_eq!(
        parts.inline(),
        [InlineDecl::new(Property::Width, StyleValue::Points(12))],
    );
}

#[test]
fn style_sets_intern_by_content_and_compare_by_handle() {
    let parts = || {
        ComposeInput::new()
            .with_scope(&SCOPE)
            .with_caller(&CALLER)
            .into_parts()
    };
    let first = StyleSet::intern(parts());
    let second = StyleSet::intern(parts());
    assert_eq!(first, second);
    assert_eq!(first.parts(), parts());

    let with_extra = StyleSet::intern(
        ComposeInput::new()
            .with_scope(&SCOPE)
            .with_caller(&CALLER)
            .with_caller(&OTHER)
            .into_parts(),
    );
    assert_ne!(first, with_extra);
    assert_eq!(with_extra.parts().utilities().len(), 2);

    // 同一原点内的重复 sheet 只留一份；跨原点不合并。
    let duplicated = StyleSet::intern(
        ComposeInput::new()
            .with_scope(&SCOPE)
            .with_scope(&SCOPE)
            .with_caller(&SCOPE)
            .into_parts(),
    );
    assert_eq!(duplicated.parts().components(), [SheetRef::new(&SCOPE)]);
    assert_eq!(duplicated.parts().utilities(), [SheetRef::new(&SCOPE)]);

    assert!(StyleSet::EMPTY.is_empty());
    assert_eq!(StyleSet::intern(StyleSetParts::new()), StyleSet::EMPTY);
    assert!(!first.is_empty());
    assert_eq!(Compose::run(ComposeInput::new()), StyleSet::EMPTY);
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
fn class_token_sheets_intern_by_content() {
    let first = Sheet::interned_class_tokens(&["flex", "gap-3"]);
    let second = Sheet::interned_class_tokens(&["flex", "gap-3"]);
    let other = Sheet::interned_class_tokens(&["flex"]);
    assert!(std::ptr::eq(first, second));
    assert!(!std::ptr::eq(first, other));
    assert_eq!(first.tokens(), Some(&["flex", "gap-3"][..]));
    assert_eq!(SheetRef::new(first), SheetRef::new(second));
    assert_ne!(SheetRef::new(first), SheetRef::new(other));
    // 当前的限制：驻留按书写顺序比较，顺序不同就是两张表；步骤 1 的规范化
    // 会消除这个差别。
    let reordered = Sheet::interned_class_tokens(&["gap-3", "flex"]);
    assert!(!std::ptr::eq(first, reordered));
}

#[test]
fn distinct_scope_sheets_with_the_same_hooks_stay_two_component_sheets() {
    static COPY: Sheet = Sheet::scope(&["card", "row"]);
    let set = StyleSet::intern(
        ComposeInput::new()
            .with_scope(&COPY)
            .with_scope(&SCOPE)
            .into_parts(),
    );
    assert_eq!(
        set.parts().components(),
        [SheetRef::new(&COPY), SheetRef::new(&SCOPE)],
    );
}

#[test]
fn resolve_and_animate_inputs_expose_the_contract_fields() {
    let facts = Facts { _private: () };
    let inherited = Inherited { _private: () };
    let environment = Environment { _private: () };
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

    let from = ComputedStyle { _private: () };
    let to = ComputedStyle { _private: () };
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
    use zenui_css::parser::parse_inline_style;
    use zenui_css::value::{CssValue, Unit};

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
        CssValue::Color(zenui_css::value::CssColor::Oklch { .. })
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
    use zenui_css::value::{ColorMixStop, ColorSpace, CssColor, HueInterpolationMethod};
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
        })
    );
    assert_eq!(
        hex_red.value.to_css_value(),
        CssValue::Color(CssColor::Hex([255, 0, 0, 255]))
    );
}

#[test]
fn capability_matrix_separates_current_s01_from_full_cascade() {
    use zenui_css::parser::{parse_inline_style, parse_stylesheet};
    use zenui_css::selector::SelectorProfile;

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

    // 延后步骤项在 CURRENT 中必须返回对应步骤编号（S02–S09），在 FULL_CASCADE 中放行。
    let deferred_cases = [
        ("margin-top: 8px;", "S02"),
        ("direction: rtl;", "S02"),
        ("box-sizing: content-box;", "S02"),
        ("position: sticky;", "S02"),
        ("visibility: hidden;", "S02"),
        ("flex-basis: 50%;", "S02"),
        ("float: left;", "S02"),
        ("display: flow-root;", "S02"),
        ("font-family: sans-serif;", "S02"),
        ("color-scheme: dark;", "S02"),
        ("border-top-radius: 8px;", "S03"),
        ("border-start-radius: 8px;", "S03"),
        ("pointer-events: none;", "S04"),
        ("border-style: dashed;", "S03"),
        ("border: 2px dashed red;", "S03"),
        ("outline-style: dotted;", "S03"),
        ("outline: 1px dashed #000;", "S03"),
        ("border-top-left-radius: 4px;", "S03"),
        ("border-top-color: red;", "S03"),
        ("box-shadow: 0 1px 2px #000, 0 2px 4px #111;", "S03"),
        ("background-image: linear-gradient(red, blue);", "S03"),
        ("background: linear-gradient(red, blue);", "S03"),
        ("background: url(https://example.com/a.png);", "S03"),
        ("transform-origin: center;", "S03"),
        ("transform: skewX(10deg);", "S03"),
        ("text-decoration-line: overline;", "S03"),
        ("forced-color-adjust: none;", "S03"),
        ("fill: currentColor;", "S03"),
        ("image-rendering: pixelated;", "S03"),
        ("isolation: isolate;", "S04"),
        ("clip-path: inset(0);", "S04"),
        ("filter: blur(4px);", "S05"),
        ("mix-blend-mode: multiply;", "S05"),
        ("animation: spin 1s linear infinite;", "S06"),
        ("animation-duration: 1s;", "S06"),
        ("transition-property: width;", "S06"),
        ("transition: width 1s;", "S06"),
        ("transition: opacity 150ms 50ms;", "S06"),
        ("transition-delay: 100ms;", "S06"),
        ("scroll-margin-top: 8px;", "S06"),
        ("will-change: transform;", "S07"),
        ("contain: layout;", "S07"),
        ("text-wrap: balance;", "S08"),
        ("text-wrap-style: pretty;", "S08"),
        ("display: block;", "S02"),
        ("display: flow-root;", "S02"),
        ("width: min-content;", "S02"),
        ("container-type: normal;", "S02"),
        ("overflow: clip;", "S02"),
        ("flex: 1 0 200px;", "S02"),
        ("flex: auto;", "S02"),
        ("border-radius: 4px 8px 12px 16px;", "S03"),
        ("border-radius: 8px / 16px;", "S03"),
        ("border-color: red blue;", "S03"),
        ("border-style: solid none;", "S03"),
        ("text-decoration: underline wavy red 2px;", "S03"),
        ("text-decoration: underline dashed red;", "S03"),
        ("text-decoration: underline line-through;", "S03"),
        ("box-shadow: inset 0 2px 4px #000;", "S03"),
        ("background: red no-repeat center / cover;", "S03"),
        ("background: red, blue;", "S03"),
        ("transition: 150ms ease;", "S06"),
        ("transition: opacity 1s, color 2s;", "S06"),
        ("text-wrap: wrap balance;", "S08"),
        ("text-wrap: wrap pretty;", "S08"),
        ("text-align: justify;", "S08"),
        ("backdrop-filter: blur(8px);", "S09"),
        ("mask-image: linear-gradient(black, transparent);", "S09"),
    ];
    for (css, expected_step) in deferred_cases {
        let decl = &parse_inline_style(css).unwrap()[0];
        let err = CapabilityMatrix::CURRENT
            .check_declaration(decl)
            .expect_err(&format!("expected CURRENT to defer `{css}`"));
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step, .. } if step == expected_step),
            "`{css}` should be Deferred({expected_step}), got {:?}",
            err.status
        );
        CapabilityMatrix::FULL_CASCADE
            .check_declaration(decl)
            .unwrap();
    }

    // 永久不支持项在 CURRENT 中必须给出替代建议，但在 FULL_CASCADE 中放行。
    let unsupported_cases = [
        "display: inline-flex;",
        "display: inline flex;",
        "display: inline grid;",
        "display: block flow-root;",
        "display: 123px;",
        "display: inline;",
        "display: table;",
        "display: contents;",
        "width: red;",
        "color: NaNpx;",
        "cursor: wait;",
        "cursor: move;",
        "cursor: auto;",
        "background: red fixed;",
        "background: bogus;",
        "flex: bogus;",
        "text-decoration: foo bar;",
        "border-style: foo bar;",
        "padding: -1px;",
        "font-size: -1px;",
        "border-width: -1px;",
        "border-radius: -4px;",
        "gap: -2px;",
        "width: -10px;",
        "width: 10cqw;",
        "width: 20ch;",
        "box-shadow: 0 2px -4px #000;",
        "color: oklab(bogus);",
        "color: lab(foo);",
        "color: hwb(1px 2px 3px);",
        "color: color(bogus 1 2 3);",
        "color: light-dark(foo, red);",
        "transform: bogus(10px);",
        "transform: translate(foo);",
        "transform: translate(10px, 20px, 30px);",
        "transform: translateX(1px, 2px);",
        "transform: scale(1, 2, 3);",
        "transform: rotate();",
        "transform: rotate(0, 1, 0, 45deg);",
        "transform: rotateX(45deg);",
        "transform: translate3d(0, 0, 1px);",
        "transform: scale(1), translateZ(1px);",
        "translate: 10px 20px 30px;",
        "scale: 1 1 2;",
        "rotate: x 45deg;",
        "rotate: calc(1 + 2);",
        "grid-column: 1.5 / 2;",
        "grid-column: 0;",
        "grid-column: span 0;",
        "grid-column-start: 1 / 3;",
        "grid-column-start: span 2 / span 2;",
        "grid-template-columns: repeat(bogus);",
        "grid-template-columns: repeat(0, 1fr);",
        "grid-template-columns: none 1fr;",
        "grid-template-columns: -10px;",
        "grid-auto-columns: repeat(2, 1fr);",
        "container-name: none card;",
        "container-name: and;",
        "columns: 2;",
        "table-layout: fixed;",
        "list-style-type: disc;",
        "background-attachment: fixed;",
    ];
    for css in unsupported_cases {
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
        CapabilityMatrix::FULL_CASCADE
            .check_declaration(decl)
            .unwrap();
    }

    // 伪元素 `::before` 延后到 S03，CURRENT 拒绝、FULL_CASCADE 放行。
    let pseudo_sheet = parse_stylesheet(
        ".badge::before { content: \"\"; }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    let err = CapabilityMatrix::CURRENT
        .check_sheet(&pseudo_sheet)
        .expect_err("expected ::before to be deferred in S01");
    assert!(matches!(
        err.status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    CapabilityMatrix::FULL_CASCADE
        .check_sheet(&pseudo_sheet)
        .unwrap();

    // `@keyframes` 延后到 S06，CURRENT 拒绝、FULL_CASCADE 放行。
    let kf_sheet = parse_stylesheet(
        "@keyframes spin { from { rotate: 0deg; } to { rotate: 360deg; } }",
        SelectorProfile::FullCascade,
    )
    .unwrap();
    let err = CapabilityMatrix::CURRENT
        .check_sheet(&kf_sheet)
        .expect_err("expected @keyframes to be deferred in S01");
    assert!(matches!(
        err.status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    CapabilityMatrix::FULL_CASCADE
        .check_sheet(&kf_sheet)
        .unwrap();

    // `@starting-style` 延后到 S06，CURRENT 拒绝、FULL_CASCADE 放行。
    let start_sheet = parse_stylesheet(
        "@starting-style { .card { opacity: 0; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    let err = CapabilityMatrix::CURRENT
        .check_sheet(&start_sheet)
        .expect_err("expected @starting-style to be deferred in S01");
    assert!(matches!(
        err.status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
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
    let sup_ok = zenui_css::at_rule::parse_supports_condition(
        "(display: grid) and (not (display: bogus))",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(CapabilityMatrix::CURRENT.evaluate_supports(&sup_ok));
    let sup_escaped = zenui_css::at_rule::parse_supports_condition(
        r"selector(.sm\:flex)",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(CapabilityMatrix::CURRENT.evaluate_supports(&sup_escaped));
    let sup_bad = zenui_css::at_rule::parse_supports_condition(
        "(display: bogus)",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(!CapabilityMatrix::CURRENT.evaluate_supports(&sup_bad));
    assert!(
        !CapabilityMatrix::CURRENT.evaluate_supports(
            &zenui_css::at_rule::parse_supports_condition(
                "(backdrop-filter: blur(8px))",
                SelectorProfile::Restricted,
            )
            .unwrap()
        )
    );

    let mut pruned = parse_stylesheet(
        "@supports (display: bogus) { .a { color: red; } } @supports (backdrop-filter: blur(8px)) { .b { backdrop-filter: blur(8px); } } @supports (display: grid) { .c { padding: 8px; } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    CapabilityMatrix::CURRENT
        .check_and_prune_sheet(&mut pruned)
        .unwrap();
    assert_eq!(pruned.rules.len(), 1);

    let mut active_bad = parse_stylesheet(
        "@supports (display: grid) { .c { backdrop-filter: blur(8px); } }",
        SelectorProfile::Restricted,
    )
    .unwrap();
    assert!(matches!(
        CapabilityMatrix::CURRENT
            .check_and_prune_sheet(&mut active_bad)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S09", .. }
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
}

#[test]
fn capability_matrix_enforces_round5_calc_timing_container_and_nested_at_rules() {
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
        "color: rgb(calc(1px) 0 0)",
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

    // Round-6：事务性自定义属性驻留、剪枝后 hooks 同步、`container` 简写、
    // `transition-property` 列表、`box-shadow` 连续长度、无单位 0 拒绝与单选择器 `@supports`。
    let nan_custom = zenui_css::parser::ParsedDeclaration {
        property: "--poison-nan-round6".to_owned(),
        value: zenui_css::value::CssValue::Number(f64::NAN),
        raw_value: "NaN".to_owned(),
        important: false,
    };
    assert_eq!(
        Decl::try_from_parsed(&nan_custom),
        Err(DeclInternError::NonFiniteNumber)
    );
    assert!(
        !super::property::is_custom_interned("--poison-nan-round6"),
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
    for bad_r6 in [
        "transition-property: color, initial",
        "transition-property: color, inherit",
        "transition-property: none, color",
        "transition-property: none, none",
        "transition-property: width, initial",
        "transition-property: 123px",
        "transition-duration: 0",
        "rotate: 0",
        "transform: rotate(0)",
        "box-shadow: 2px red 4px",
        "box-shadow: 2px 4px red var(--extra)",
    ] {
        assert!(
            matches!(
                check_decl(bad_r6).unwrap_err().status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_r6}` must be Unsupported in S01, got {:?}",
            check_decl(bad_r6)
        );
    }
    assert!(check_decl("transition-property: none").is_ok());
    assert!(check_decl("transition-property: initial").is_ok());
    assert!(check_decl("transition: none 150ms").is_ok());
    assert!(check_decl("transition-duration: 0ms").is_ok());
    assert!(check_decl("rotate: 0deg").is_ok());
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

    // Round-7：标准简写 `font`/`list-style`/`border-inline-start` 可驻留为 `Decl`，且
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

    // Round-8：注释分隔 `@supports` 边界、`(not: flex)`、`!important`、`text-wrap: auto`、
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
    assert!(check_decl("outline-color: auto").is_ok());

    // Round-9：转义科学计数法维度、自定义属性顶层 `!`、裸 `--`、border/outline 简写精确分级与 `calc(-1px)` 夹紧语义。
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

    // Round-10：`\<newline>` 坏转义在 `@supports` 中保持 false、裸 `--` 禁止经 `Decl::try_from_parsed`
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
fn round11_preserves_whitespace_boundaries_and_closes_capability_gaps() {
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
    let CssValue::Calc(CalcExpr::Var {
        fallback_raw: Some(fb_u),
        ..
    }) = calc_unspaced.value.to_css_value()
    else {
        panic!("expected CalcExpr::Var");
    };
    let CssValue::Calc(CalcExpr::Var {
        fallback_raw: Some(fb_s),
        ..
    }) = calc_spaced.value.to_css_value()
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
    assert_eq!(custom_unspaced, custom_commented);
    assert_ne!(custom_unspaced, custom_spaced);
    assert_ne!(custom_empty, custom_space);
    assert_eq!(
        custom_spaced.value.raw_custom_text().as_deref(),
        Some("1px + 2px")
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
        CapabilityStatus::Unsupported { .. }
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
