//! S03 绘制原语类型化 IR、`PseudoElementMask` 与 `CapabilityMatrix::CURRENT` 门禁测试。

use super::*;

fn resolve_current(css: &str, facts: &Facts, parent: Option<&ComputedStyle>) -> ComputedStyle {
    let env = Environment::new();
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT)
        .unwrap_or_else(|e| panic!("CURRENT parse failed for `{css}`: {e}"));
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let inherited = parent.map_or_else(|| Inherited::root(&env), Inherited::from_parent);
    Resolve::resolve_layers(&layers, facts, &inherited, parent, &env)
        .unwrap_or_else(|e| panic!("CURRENT resolve failed for `{css}`: {e}"))
}

#[test]
fn typed_gradients_and_multilayer_bg_resolve_normalize_and_inherit() {
    let facts = Facts::standalone(NodeFacts::new("view").with_class("g"));
    let style = resolve_current(
        r#"
            .g {
                background-image:
                    linear-gradient(in oklch longer hue to top right, red 0%, 25%, blue 50% 80%),
                    repeating-radial-gradient(circle 20px at 30% 40%, #ff0000, #0000ff 10px),
                    repeating-conic-gradient(from 45deg at center, red 0deg, blue 90deg);
                background-size: cover, 40px 20px, contain, 99px 99px;
                background-position: 10px 20px, center, right bottom, 1px 1px;
                background-repeat: no-repeat, repeat space, round, repeat;
                background-origin: content-box, border-box, padding-box, content-box;
                background-clip: padding-box, content-box, text, border-box;
            }
        "#,
        &facts,
        None,
    );

    let imgs = style
        .paint
        .background_images_typed()
        .expect("3 typed gradient layers");
    assert_eq!(imgs.len(), 3);
    match &imgs[0] {
        BackgroundImageLayer::LinearGradient {
            repeating,
            direction,
            interpolation,
            stops,
        } => {
            assert!(!repeating);
            assert_eq!(*direction, LinearGradientDirection::ToTopRight);
            assert_eq!(interpolation.color_space, GradientColorSpace::Oklch);
            assert_eq!(interpolation.hue_direction, GradientHueDirection::Longer);
            // red 0%, hint 25%, blue 50%, blue 80% => 4 stop items
            assert_eq!(stops.len(), 4);
            assert!(matches!(stops[1], GradientStopItem::Hint(_)));
        }
        other => panic!("expected LinearGradient, got {other:?}"),
    }
    match &imgs[1] {
        BackgroundImageLayer::RadialGradient {
            repeating,
            shape,
            size,
            center,
            stops,
            ..
        } => {
            assert!(*repeating);
            assert_eq!(*shape, RadialShape::Circle);
            assert_eq!(*size, RadialSize::CircleRadius(FixedPx::from_f64_px(20.0)));
            assert_eq!(
                center.x,
                LengthPercentage::Percent(FixedPercent::from_f64_percent(30.0))
            );
            assert_eq!(
                center.y,
                LengthPercentage::Percent(FixedPercent::from_f64_percent(40.0))
            );
            assert_eq!(stops.len(), 2);
        }
        other => panic!("expected RadialGradient, got {other:?}"),
    }
    match &imgs[2] {
        BackgroundImageLayer::ConicGradient {
            repeating,
            from_angle,
            stops,
            ..
        } => {
            assert!(*repeating);
            assert_eq!(*from_angle, FixedDeg::from_f64_deg(45.0));
            assert_eq!(stops.len(), 2);
        }
        other => panic!("expected ConicGradient, got {other:?}"),
    }

    // Stage 7 按 3 层 background-image 截断多余第 4 项。
    assert_eq!(style.paint.background_sizes_typed().unwrap().len(), 3);
    assert_eq!(style.paint.background_positions_x_typed().len(), 3);
    assert_eq!(style.paint.background_positions_y_typed().len(), 3);
    let reps = style.paint.background_repeats_typed().unwrap();
    assert_eq!(reps.len(), 3);
    assert_eq!(
        reps[1],
        BackgroundRepeatLayer {
            x: BackgroundRepeatAxis::Repeat,
            y: BackgroundRepeatAxis::Space,
        }
    );
    assert_eq!(style.paint.background_origins_typed().len(), 3);
    assert_eq!(
        style.paint.background_clips_typed(),
        &[
            BackgroundBoxVal::PaddingBox,
            BackgroundBoxVal::ContentBox,
            BackgroundBoxVal::Text,
        ]
    );

    // `currentColor` 渐变继承至子元素不同 `color` 时，类型化色标同步重算。
    let parent_cc = resolve_current(
        ".p { color: rgb(255, 0, 0); background-image: linear-gradient(currentColor, rgb(0, 0, 255)); }",
        &Facts::standalone(NodeFacts::new("view").with_class("p")),
        None,
    );
    let child_cc = resolve_current(
        ".c { color: rgb(0, 255, 0); background-image: inherit; }",
        &Facts::standalone(NodeFacts::new("view").with_class("c")),
        Some(&parent_cc),
    );
    match &child_cc.paint.background_images_typed().unwrap()[0] {
        BackgroundImageLayer::LinearGradient { stops, .. } => {
            assert!(matches!(
                stops[0],
                GradientStopItem::ColorStop { color, .. }
                    if color.to_rgba8() == ColorRgba([0, 255, 0, 255])
            ));
        }
        other => panic!("expected LinearGradient, got {other:?}"),
    }

    // `forced-colors: active` 清空 `background-image` 时同步清空类型化 `bg_layers.images`。
    let forced_env = Environment {
        forced_colors: ForcedColorsPref::Active,
        ..Environment::new()
    };
    let sheet = CompiledSheet::parse_css(
        ".f { background-image: linear-gradient(red, blue); }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let forced = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("f")),
        &Inherited::root(&forced_env),
        None,
        &forced_env,
    )
    .unwrap();
    assert!(forced.paint.background_image.is_none());
    assert!(forced.paint.background_images_typed().is_none());
}

#[test]
fn typed_transform_skew_matrix_transform_box_and_content_val() {
    let facts = Facts::standalone(NodeFacts::new("view").with_class("t"));
    let style = resolve_current(
        r#"
            .t {
                transform: skew(15deg, -5deg) matrix(1, 0, 0, 1, 5000, -3000);
                transform-box: content-box;
                transform-origin: 25% 75%;
            }
            .t::before { content: "hi"; }
            .t::after { content: ""; }
        "#,
        &facts,
        None,
    );

    let fx = style.effects.as_deref().expect("effects");
    assert_eq!(fx.transform_box, TransformBoxVal::ContentBox);
    let ops = fx.transform_ops.as_deref().expect("transform_ops");
    assert_eq!(
        ops,
        &[
            Transform2dOp::Skew(FixedDeg::from_f64_deg(15.0), FixedDeg::from_f64_deg(-5.0),),
            Transform2dOp::Matrix {
                a: FixedFactor::from_f64(1.0),
                b: FixedFactor::from_f64(0.0),
                c: FixedFactor::from_f64(0.0),
                d: FixedFactor::from_f64(1.0),
                e: FixedPx::from_f64_px(5000.0),
                f: FixedPx::from_f64_px(-3000.0),
            },
        ]
    );
    assert_eq!(style.props.content_val, ContentVal::Normal);

    let before_facts = facts
        .clone()
        .with_pseudo_element(Some(CascadePseudoElement::Before));
    let before = resolve_current(
        r#".t::before { content: "hi"; }"#,
        &before_facts,
        Some(&style),
    );
    assert_eq!(before.props.content_val, ContentVal::Text("hi".into()));

    let after_facts = facts.with_pseudo_element(Some(CascadePseudoElement::After));
    let after = resolve_current(r#".t::after { content: ""; }"#, &after_facts, Some(&style));
    assert_eq!(after.props.content_val, ContentVal::Text("".into()));

    let none_before = resolve_current(
        r#".t::before { content: none; }"#,
        &before_facts,
        Some(&style),
    );
    assert_eq!(none_before.props.content_val, ContentVal::None);
}

#[test]
fn pseudo_element_mask_tracks_self_and_descendant_rules_and_current_gates_fail_closed() {
    let sheet = CompiledSheet::parse_css(
        r#"
            .a::before { content: ""; }
            .b::placeholder { color: gray; }
            .p ::selection { background-color: blue; }
            .m::after, .m > .c::before { content: ""; }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .expect("valid S03 pseudo rules");
    let self_mask = sheet.pseudo_element_mask();
    assert!(self_mask.contains(PseudoElementMask::BEFORE));
    assert!(self_mask.contains(PseudoElementMask::AFTER));
    assert!(self_mask.contains(PseudoElementMask::PLACEHOLDER));
    assert!(self_mask.contains(PseudoElementMask::SELECTION));

    let desc_mask = sheet.descendant_pseudo_element_mask();
    assert!(desc_mask.contains(PseudoElementMask::SELECTION));
    assert!(desc_mask.contains(PseudoElementMask::BEFORE));
    assert!(!desc_mask.contains(PseudoElementMask::AFTER));
    assert!(!desc_mask.contains(PseudoElementMask::PLACEHOLDER));

    static CACHE: std::sync::OnceLock<CompiledSheet> = std::sync::OnceLock::new();
    static SCOPE: Sheet = Sheet::scope_css(
        &["a", "b", "p", "m"],
        ".a::before { content: \"\"; } .b::placeholder { color: gray; } .p ::selection { background-color: blue; }",
        &CACHE,
    );
    let style_set = Compose::run(ComposeInput::new().with_scope(&SCOPE)).expect("compose scope");
    let set_mask = style_set.pseudo_element_mask();
    assert!(set_mask.contains(PseudoElementMask::BEFORE));
    assert!(set_mask.contains(PseudoElementMask::PLACEHOLDER));
    assert!(set_mask.contains(PseudoElementMask::SELECTION));
    assert!(!set_mask.contains(PseudoElementMask::AFTER));

    // 闭默认拒绝清单：url()/image-set()/cross-fade()、counter()、3D transform-origin、
    // 伪元素进入函数式伪类或非主体段、text-shadow 负模糊、-webkit-line-clamp 非正数。
    for bad_css in [
        ".x { background-image: url(a.png); }",
        ".x { background-image: image-set(linear-gradient(red, blue) 1x); }",
        ".x { background-image: cross-fade(linear-gradient(red, blue) 50%, linear-gradient(green, yellow)); }",
        ".x::before { content: counter(item); }",
        ".x { transform-origin: 50% 50% 10px; }",
        ".x { text-shadow: 1px 1px -2px red; }",
        ".x { -webkit-line-clamp: 0; }",
        ".x { -webkit-line-clamp: -2; }",
        ":is(.x::before) { color: red; }",
        ":not(.x::after) { color: red; }",
        ".x:has(::before) { color: red; }",
        ".x::before > .y { color: red; }",
        ".x::first-line { color: red; }",
    ] {
        let err = CompiledSheet::parse_css(bad_css, CapabilityMatrix::CURRENT)
            .expect_err(&format!("`{bad_css}` must fail CURRENT"));
        assert!(
            matches!(
                err,
                SheetParseError::Capability(CapabilityError {
                    status: CapabilityStatus::Unsupported { .. },
                    ..
                }) | SheetParseError::Parse(_)
            ),
            "`{bad_css}` expected Unsupported/Parse error, got {err:?}"
        );
    }
}

#[test]
fn inline_declarations_do_not_apply_directly_to_pseudo_elements() {
    let sheet = CompiledSheet::parse_css(
        r#"
            .host::before {
                content: "tag";
                width: 24px;
                background-color: var(--badge-bg);
            }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .expect("parse pseudo sheet");
    let inline = InlineDecl::parse_css(
        "width: 200px; color: rgb(17, 34, 51); --badge-bg: rgb(200, 100, 50);",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse inline decls");
    let layers = StyleLayers {
        components: &[&sheet],
        inline: &inline,
        ..StyleLayers::EMPTY
    };
    let env = Environment::new();
    let host_facts = Facts::standalone(NodeFacts::new("view").with_class("host"));
    let primary = Resolve::resolve_layers(&layers, &host_facts, &Inherited::root(&env), None, &env)
        .expect("resolve primary");
    assert_eq!(
        primary.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_f64_px(200.0)))
    );

    let before_facts = host_facts.with_pseudo_element(Some(CascadePseudoElement::Before));
    let before = Resolve::resolve_layers(
        &layers,
        &before_facts,
        &Inherited::from_parent(&primary),
        Some(&primary),
        &env,
    )
    .expect("resolve ::before");

    // Non-inherited inline `width: 200px` must NOT override `::before`'s `width: 24px`.
    assert_eq!(
        before.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_f64_px(24.0)))
    );
    // Inherited `color` and custom property `--badge-bg` flow via `Inherited::from_parent`.
    assert_eq!(before.text.color, ColorRgba([17, 34, 51, 255]));
    assert_eq!(
        before.paint.background_color,
        ColorRgba([200, 100, 50, 255])
    );
}

#[test]
fn oblique_angle_and_multi_layer_none_background_preserve_typed_fields() {
    let facts = Facts::standalone(NodeFacts::new("view").with_class("ob"));
    let ob = resolve_current(
        r#"
            .ob {
                font-style: oblique 25deg;
                background-image: none, none;
                background-clip: border-box, text;
            }
        "#,
        &facts,
        None,
    );
    assert_eq!(ob.text.font_style, FontStyleVal::Oblique);
    assert_eq!(ob.font_oblique_angle_cdeg(), 2500);
    let imgs = ob
        .paint
        .background_images_typed()
        .expect("multi-layer none preserves layer count");
    assert_eq!(imgs.len(), 2);
    assert_eq!(
        ob.paint.background_clips_typed(),
        &[BackgroundBoxVal::BorderBox, BackgroundBoxVal::Text]
    );

    let child = resolve_current(
        ".c { color: red; }",
        &Facts::standalone(NodeFacts::new("text").with_class("c")),
        Some(&ob),
    );
    assert_eq!(child.text.font_style, FontStyleVal::Oblique);
    assert_eq!(child.font_oblique_angle_cdeg(), 2500);
}

#[test]
fn wide_gamut_gradient_stops_and_var_sibling_position_gates() {
    let facts = Facts::standalone(NodeFacts::new("view").with_class("p3"));
    let p3 = resolve_current(
        ".p3 { background-image: linear-gradient(in display-p3, color(display-p3 1 0 0), color(display-p3 0 0 1)); }",
        &facts,
        None,
    );
    match &p3.paint.background_images_typed().unwrap()[0] {
        BackgroundImageLayer::LinearGradient {
            interpolation,
            stops,
            ..
        } => {
            assert_eq!(interpolation.color_space, GradientColorSpace::DisplayP3);
            let GradientStopItem::ColorStop { color: c0, .. } = stops[0] else {
                panic!("expected color stop 0");
            };
            let (sp0, ch0, a0) = c0
                .wide_components()
                .expect("display-p3 stop must preserve wide color space");
            assert_eq!(sp0, GradientColorSpace::DisplayP3);
            assert_eq!(ch0, [Some(1.0), Some(0.0), Some(0.0)]);
            assert_eq!(a0, Some(1.0));
        }
        other => panic!("expected LinearGradient, got {other:?}"),
    }

    // `var()` sibling tokens in position validators must remain fail-closed.
    let m = CapabilityMatrix::CURRENT;
    for (prop, bad) in [
        ("background-position", "bogus var(--x)"),
        (
            "background-position",
            "var(--x) url(https://example.com/a.png)",
        ),
        ("background-position", "left right var(--x)"),
        ("background-position", "10px 20px 30px var(--x)"),
        ("transform-origin", "bogus var(--x)"),
        ("transform-origin", "var(--x) 45deg"),
        ("transform-origin", "left right var(--x)"),
        ("background", "left right var(--x) / cover"),
        ("background", "var(--a) 10px 20px 30px"),
        ("background", "left 10px top 20px 30px"),
        ("background", "center no-repeat var(--c) / cover"),
        ("background", "var(--a) / cover center"),
    ] {
        assert!(
            m.check_declaration_css(prop, bad).is_err(),
            "{prop}: {bad} must fail closed under CapabilityMatrix::CURRENT"
        );
    }
    for (prop, ok) in [
        ("background-position", "top 10px var(--x)"),
        ("background-position", "var(--x) center"),
        ("transform-origin", "var(--x) 10px"),
        ("transform-origin", "left var(--y)"),
        ("background", "left 10px top 20px var(--c)"),
        ("background", "var(--pos) / cover"),
        ("background", "var(--bg) no-repeat center"),
        ("background", "var(--bg) border-box center / cover"),
        ("background", "var(--bg) left 10px top 20px"),
        ("background", "left 10px top 20px var(--x) / cover"),
        ("background", "left var(--x) 10px top 20px"),
        ("background", "var(--a) no-repeat var(--b) / cover"),
        (
            "background",
            "var(--a) var(--a) var(--a) var(--a) var(--a) var(--a) var(--a) var(--a) left 10px top 20px",
        ),
    ] {
        assert!(
            m.check_declaration_css(prop, ok).is_ok(),
            "{prop}: {ok} must remain valid under CapabilityMatrix::CURRENT"
        );
    }
}

#[test]
fn webkit_box_orient_and_current_color_helpers() {
    let facts = Facts::standalone(NodeFacts::new("view").with_class("box"));

    // 1. `display: -webkit-box` + `-webkit-box-orient` 四种关键字解析、重置与格式化。
    for (kw, expected) in [
        ("horizontal", WebkitBoxOrientVal::Horizontal),
        ("vertical", WebkitBoxOrientVal::Vertical),
        ("inline-axis", WebkitBoxOrientVal::InlineAxis),
        ("block-axis", WebkitBoxOrientVal::BlockAxis),
    ] {
        let css = format!(".box {{ display: -webkit-box; -webkit-box-orient: {kw}; }}");
        let st = resolve_current(&css, &facts, None);
        assert!(st.display_webkit_box);
        assert_eq!(st.layout.display, DisplayVal::FlowRoot);
        assert_eq!(st.webkit_box_orient, expected);
        assert_eq!(
            resolve_format::format_computed_property_default(
                StandardProperty::WebkitBoxOrient,
                &st,
                None,
            ),
            kw
        );
    }

    let flow_root = resolve_current(".box { display: flow-root; }", &facts, None);
    assert!(!flow_root.display_webkit_box);

    // 2. `is_direct_current_color` 与 `has_current_color_expr` 精准区分符号 `currentColor` 与字面色。
    let dec_short = resolve_current(".box { text-decoration: underline; }", &facts, None);
    assert!(dec_short.is_direct_current_color(StandardProperty::TextDecorationColor));

    let dec_lit = resolve_current(".box { text-decoration: underline #ff0000; }", &facts, None);
    assert!(!dec_lit.is_direct_current_color(StandardProperty::TextDecorationColor));

    let icon_cc = resolve_current(
        ".box { fill: currentColor; stroke: currentColor; caret-color: currentColor; text-shadow: 0px 4px 0px; }",
        &facts,
        None,
    );
    assert!(icon_cc.is_direct_current_color(StandardProperty::Fill));
    assert!(icon_cc.is_direct_current_color(StandardProperty::Stroke));
    assert!(icon_cc.is_direct_current_color(StandardProperty::CaretColor));
    assert!(icon_cc.has_current_color_expr(StandardProperty::TextShadow));
}

#[test]
fn eval_current_color_expr_and_composite_re_evaluation() {
    let facts = Facts::standalone(NodeFacts::new("view").with_class("cc"));

    // 1. `color-mix` 与相对颜色 `rgb(from currentColor ...)` 通过预编译 `CompiledCurrentColorExpr` 零解析重求值。
    let mix_st = resolve_current(
        ".cc { color: #0000ff; text-decoration-color: color-mix(in srgb, currentColor 50%, #ffffff); caret-color: rgb(from currentColor r g b / 0.5); accent-color: color-mix(in srgb, currentColor 50%, light-dark(#ffffff, #000000)); fill: color-mix(in srgb, currentColor 50%, #000000); stroke: currentColor; }",
        &facts,
        None,
    );

    let dec_expr = mix_st
        .compiled_current_color_expr(StandardProperty::TextDecorationColor)
        .expect("color-mix text-decoration-color must preserve compiled currentColor expr");
    assert_eq!(
        dec_expr.eval(ColorRgba([255, 0, 0, 255])),
        Some(ColorRgba([255, 128, 128, 255]))
    );
    assert_eq!(
        dec_expr.eval(ColorRgba([0, 255, 0, 255])),
        Some(ColorRgba([128, 255, 128, 255]))
    );

    let caret_expr = mix_st
        .compiled_current_color_expr(StandardProperty::CaretColor)
        .expect("relative color caret-color must preserve compiled currentColor expr");
    let caret_red = caret_expr
        .eval(ColorRgba([255, 0, 0, 255]))
        .expect("eval relative color");
    assert!(
        caret_red.0[0] == 255
            && caret_red.0[1] == 0
            && caret_red.0[2] == 0
            && caret_red.0[3].abs_diff(128) <= 1,
        "expected red at 50% alpha, got {caret_red:?}"
    );

    // 2. `light-dark()` 在声明处已按当前主题冻结，重求值仅替换 `currentColor`。
    let accent_expr = mix_st
        .compiled_current_color_expr(StandardProperty::AccentColor)
        .expect("light-dark + currentColor must preserve compiled expr");
    assert_eq!(
        accent_expr.eval(ColorRgba([255, 0, 0, 255])),
        Some(ColorRgba([255, 128, 128, 255]))
    );

    // 3. 默认黑色上下文下的 `color-mix(in srgb, currentColor 50%, black)` 仍保留预编译表达式供伪元素/图标重求值。
    let fill_expr = mix_st
        .compiled_current_color_expr(StandardProperty::Fill)
        .expect("fill color-mix must preserve compiled expr");
    assert_eq!(
        fill_expr.eval(ColorRgba([0, 255, 0, 255])),
        Some(ColorRgba([0, 128, 0, 255]))
    );
    assert!(mix_st.is_direct_current_color(StandardProperty::Stroke));
}

#[test]
fn compiled_current_color_dark_root_scheme_and_from_font_thickness() {
    assert!(std::mem::size_of::<ComputedStyle>() <= 1024);
    assert_eq!(
        std::mem::size_of::<TextDecorationThicknessVal>(),
        std::mem::size_of::<LengthPercentageOrAuto>()
    );

    let facts = Facts::standalone(NodeFacts::new("view").with_class("x"));

    // 1. `CompiledCurrentColorExpr::eval` 在 `oklch`、`rgb(from ...)` 与 `light-dark()` 下与全量求值完全一致。
    let expr_css = ".x { color: #0000ff; text-decoration-color: color-mix(in oklch, currentColor 50%, #ff0000); caret-color: rgb(from currentColor calc(r * 0.5) g b / 0.8); accent-color: light-dark(color-mix(in srgb, currentColor 50%, #ffffff), color-mix(in srgb, currentColor 50%, #000000)); }";
    let st = resolve_current(expr_css, &facts, None);
    let expected_green = resolve_current(
        ".x { color: #00ff00; text-decoration-color: color-mix(in oklch, currentColor 50%, #ff0000); caret-color: rgb(from currentColor calc(r * 0.5) g b / 0.8); accent-color: light-dark(color-mix(in srgb, currentColor 50%, #ffffff), color-mix(in srgb, currentColor 50%, #000000)); }",
        &facts,
        None,
    );
    assert_eq!(
        st.compiled_current_color_expr(StandardProperty::TextDecorationColor)
            .unwrap()
            .eval(ColorRgba([0, 255, 0, 255])),
        Some(expected_green.text.text_decoration_color)
    );
    assert_eq!(
        st.compiled_current_color_expr(StandardProperty::CaretColor)
            .unwrap()
            .eval(ColorRgba([0, 255, 0, 255])),
        expected_green.paint.caret_color
    );
    assert_eq!(
        st.compiled_current_color_expr(StandardProperty::AccentColor)
            .unwrap()
            .eval(ColorRgba([0, 255, 0, 255])),
        expected_green.paint.accent_color
    );

    // 2. 深色宿主根元素（无 `color` 声明）按深色 `CanvasText`（白色）求值 `color` 与 `color-mix(..., currentColor, ...)`，
    //    同时验证含超界 `calc(120%)` 的 `color-mix()` 预编译模板在子元素继承后按子元素 `color` 正确重求值。
    let mut dark_env = Environment::new();
    dark_env.color_scheme = ColorSchemePref::Dark;
    dark_env.system_colors = SystemColorPalette::dark();
    let root_facts = Facts::standalone(
        NodeFacts::new("view")
            .with_class("r")
            .with_states(super::PseudoStateFlags::ROOT),
    );
    let root_sheet = CompiledSheet::parse_css(
        ".r { border-top-color: color-mix(in srgb, currentColor 50%, #ff0000); background-color: color-mix(in srgb, currentColor calc(120%), #ff0000); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("root sheet");
    let root_layers = StyleLayers {
        utilities: &[&root_sheet],
        ..StyleLayers::EMPTY
    };
    let root_st = Resolve::resolve_layers(
        &root_layers,
        &root_facts,
        &Inherited::root(&dark_env),
        None,
        &dark_env,
    )
    .expect("root dark");
    assert_eq!(root_st.text.color, SystemColorPalette::dark().canvas_text);
    assert_eq!(
        root_st.paint.border_color.top,
        ColorRgba([255, 128, 128, 255])
    );
    let compiled_bg = root_st
        .compiled_current_color_expr(StandardProperty::BackgroundColor)
        .expect("compiled calc(120%) color-mix");
    assert_eq!(
        compiled_bg.eval(ColorRgba([0, 0, 255, 255])),
        Some(ColorRgba([0, 0, 255, 255]))
    );

    let child_sheet = CompiledSheet::parse_css(
        ".c { color: #0000ff; background-color: inherit; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("child sheet");
    let child_layers = StyleLayers {
        utilities: &[&child_sheet],
        ..StyleLayers::EMPTY
    };
    let child_facts = Facts::standalone(NodeFacts::new("view").with_class("c"));
    let child_st = Resolve::resolve_layers(
        &child_layers,
        &child_facts,
        &Inherited::from_parent(&root_st),
        Some(&root_st),
        &dark_env,
    )
    .expect("child inherit");
    assert_eq!(child_st.paint.background_color, ColorRgba([0, 0, 255, 255]));

    // 3. `text-decoration-thickness: from-font` 在 `CURRENT` 与 `FULL_CASCADE` 均保留 `FromFont` 并序列化为 `"from-font"`。
    for matrix in [CapabilityMatrix::CURRENT, CapabilityMatrix::FULL_CASCADE] {
        let mut env = Environment::new();
        env.capability = matrix;
        let sheet = CompiledSheet::parse_css(
            ".x { text-decoration-line: underline; text-decoration-thickness: from-font; }",
            matrix,
        )
        .expect("from-font sheet");
        let layers = StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        };
        let resolved = Resolve::resolve_layers(&layers, &facts, &Inherited::root(&env), None, &env)
            .expect("resolve from-font");
        assert_eq!(
            resolved.text.text_decoration_thickness,
            TextDecorationThicknessVal::FromFont
        );
        assert_eq!(
            resolve_format::format_computed_property_default(
                StandardProperty::TextDecorationThickness,
                &resolved,
                None,
            ),
            "from-font"
        );
    }
}

#[test]
fn compiled_current_color_ir_zero_parse_wide_gamut_mask_and_default_root_color() {
    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("view").with_class("x"));

    // 1. 相对色数学通道矩阵 + 声明处 `em` 长度冻结 + 缺失 `none` 通道语义（零字符串重解析）。
    let math_sheet = CompiledSheet::parse_css(
        ".x {
            font-size: 20px;
            color: #ff0000;
            background-color: rgb(from currentColor calc(r * 0.5) min(g, 128) clamp(none, b + 20, 255) / calc(alpha * 0.8));
            outline-color: hsl(from currentColor round(up, h + 10, 30) s l);
            caret-color: oklch(from currentColor calc(l + 0.1) c calc(h + 90));
            accent-color: color(from currentColor display-p3 calc(r * 0.5) g b);
            border-top-color: rgb(from currentColor calc(r + 2em / 1px) g b);
            border-bottom-color: hsl(from currentColor none calc(h + 50) 50);
        }",
        CapabilityMatrix::CURRENT,
    )
    .expect("math sheet");
    let math_layers = StyleLayers {
        utilities: &[&math_sheet],
        ..StyleLayers::EMPTY
    };
    let parent = Resolve::resolve_layers(&math_layers, &facts, &Inherited::root(&env), None, &env)
        .expect("resolve math parent");

    let target_blue = ColorRgba([40, 200, 240, 255]);
    // 相对色通道公式在编译 IR 与直接级联求值下逐字节完全一致。
    let direct_blue_sheet = CompiledSheet::parse_css(
        ".x {
            font-size: 20px;
            color: rgb(40 200 240);
            background-color: rgb(from currentColor calc(r * 0.5) min(g, 128) clamp(none, b + 20, 255) / calc(alpha * 0.8));
            outline-color: hsl(from currentColor round(up, h + 10, 30) s l);
            caret-color: oklch(from currentColor calc(l + 0.1) c calc(h + 90));
            accent-color: color(from currentColor display-p3 calc(r * 0.5) g b);
            border-top-color: rgb(from currentColor calc(r + 2em / 1px) g b);
            border-bottom-color: hsl(from currentColor none calc(h + 50) 50);
        }",
        CapabilityMatrix::CURRENT,
    )
    .expect("direct blue sheet");
    let direct_blue = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&direct_blue_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve direct blue");

    assert_eq!(
        parent
            .compiled_current_color_expr(StandardProperty::BackgroundColor)
            .expect("bg ir")
            .eval(target_blue),
        Some(direct_blue.paint.background_color)
    );
    assert_eq!(
        parent
            .compiled_current_color_expr(StandardProperty::OutlineColor)
            .expect("outline ir")
            .eval(target_blue),
        Some(direct_blue.paint.outline_color)
    );
    assert_eq!(
        parent
            .compiled_current_color_expr(StandardProperty::CaretColor)
            .expect("caret ir")
            .eval(target_blue),
        direct_blue.paint.caret_color
    );
    assert_eq!(
        parent
            .compiled_current_color_expr(StandardProperty::AccentColor)
            .expect("accent ir")
            .eval(target_blue),
        direct_blue.paint.accent_color
    );
    // `2em / 1px` 在父元素 20px 字号处冻结为 40；子元素 100px 字号 + `color: black` 继承后应得 r=40（而非 200）。
    let child_sheet = CompiledSheet::parse_css(
        ".c { font-size: 100px; color: #000000; border-top-color: inherit; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("child sheet");
    let child_facts = Facts::standalone(NodeFacts::new("view").with_class("c"));
    let child = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&child_sheet],
            ..StyleLayers::EMPTY
        },
        &child_facts,
        &Inherited::from_parent(&parent),
        Some(&parent),
        &env,
    )
    .expect("resolve child");
    assert_eq!(child.paint.border_color.top, ColorRgba([40, 0, 0, 255]));

    // 2. 宽色域负通道叶子（`hsl(from red none -100 50)` / `hwb(from red none -100 0)`）在预编译与继承下永不被二次钳制。
    let wg_sheet = CompiledSheet::parse_css(
        ".x {
            color: #0000ff;
            caret-color: color-mix(in hsl, currentColor 50%, hsl(from red none -100 50));
            accent-color: color-mix(in hwb, currentColor 50%, hwb(from red none -100 0));
        }",
        CapabilityMatrix::CURRENT,
    )
    .expect("wide gamut sheet");
    let wg_parent = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&wg_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve wg parent");
    // blue hsl=[240,100,50] 与 [none,-100,50] 50/50 混合 -> s=0, l=50 -> `[128,128,128,255]`。
    assert_eq!(
        wg_parent.paint.caret_color,
        Some(ColorRgba([128, 128, 128, 255]))
    );
    assert_eq!(
        wg_parent
            .compiled_current_color_expr(StandardProperty::CaretColor)
            .expect("wg caret ir")
            .eval(ColorRgba([0, 0, 255, 255])),
        wg_parent.paint.caret_color
    );
    assert_eq!(
        wg_parent
            .compiled_current_color_expr(StandardProperty::AccentColor)
            .expect("wg accent ir")
            .eval(ColorRgba([0, 0, 255, 255])),
        wg_parent.paint.accent_color
    );
    let wg_child_sheet =
        CompiledSheet::parse_css(".c { color: #0000ff; }", CapabilityMatrix::CURRENT)
            .expect("wg child");
    let wg_child = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&wg_child_sheet],
            ..StyleLayers::EMPTY
        },
        &child_facts,
        &Inherited::from_parent(&wg_parent),
        Some(&wg_parent),
        &env,
    )
    .expect("resolve wg child");
    assert_eq!(wg_child.paint.caret_color, wg_parent.paint.caret_color);
    assert_eq!(wg_child.paint.accent_color, wg_parent.paint.accent_color);

    // 3. `InitialCurrentColorMask` 6 个属性在初始态与显式 `currentColor` 均返回 `Some(expr)`，覆写字面色后返回 `None`。
    let masked_props = [
        StandardProperty::BorderTopColor,
        StandardProperty::BorderRightColor,
        StandardProperty::BorderBottomColor,
        StandardProperty::BorderLeftColor,
        StandardProperty::OutlineColor,
        StandardProperty::TextDecorationColor,
    ];
    let init_st = Resolve::resolve_layers(
        &StyleLayers::EMPTY,
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("init style");
    for prop in masked_props {
        let expr = init_st
            .compiled_current_color_expr(prop)
            .unwrap_or_else(|| panic!("initial {prop:?} must expose compiled currentColor"));
        assert_eq!(expr.eval(target_blue), Some(target_blue));
    }
    let lit_sheet = CompiledSheet::parse_css(
        ".x { border-top-color: #ff0000; outline-color: currentColor; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("lit sheet");
    let lit_st = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&lit_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("lit style");
    assert!(
        lit_st
            .compiled_current_color_expr(StandardProperty::BorderTopColor)
            .is_none()
    );
    assert_eq!(
        lit_st
            .compiled_current_color_expr(StandardProperty::OutlineColor)
            .expect("explicit outline currentColor")
            .eval(target_blue),
        Some(target_blue)
    );

    // 4. `Environment::default_root_color` 解耦宿主默认前景色与 `system_colors`：
    //    自定义浅色前景色下子元素 `color-scheme: dark` 仍正确切到深色 `Canvas` / `CanvasText`。
    let custom_fg = ColorRgba([30, 40, 50, 255]);
    let mut custom_env = Environment::new();
    custom_env.default_root_color = Some(custom_fg);
    let root_facts = Facts::standalone(
        NodeFacts::new("view")
            .with_class("r")
            .with_states(super::PseudoStateFlags::ROOT),
    );
    let root_st = Resolve::resolve_layers(
        &StyleLayers::EMPTY,
        &root_facts,
        &Inherited::root(&custom_env),
        None,
        &custom_env,
    )
    .expect("custom root");
    assert_eq!(root_st.text.color, custom_fg);
    assert_eq!(root_st.paint.border_color.top, custom_fg);

    let dark_child_sheet = CompiledSheet::parse_css(
        ".c { color-scheme: dark; background-color: Canvas; color: CanvasText; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("dark child");
    let dark_child = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&dark_child_sheet],
            ..StyleLayers::EMPTY
        },
        &child_facts,
        &Inherited::from_parent(&root_st),
        Some(&root_st),
        &custom_env,
    )
    .expect("resolve dark child");
    assert_eq!(
        dark_child.paint.background_color,
        SystemColorPalette::dark().canvas
    );
    assert_eq!(
        dark_child.text.color,
        SystemColorPalette::dark().canvas_text
    );
}

#[test]
fn forced_colors_clears_stale_current_color_expr_and_preserves_direct_and_system_colors() {
    let env = Environment {
        forced_colors: ForcedColorsPref::Active,
        ..Environment::new()
    };
    let palette = SystemColorPalette::light();
    let facts = Facts::standalone(NodeFacts::new("view").with_class("x"));
    let child_facts = Facts::standalone(NodeFacts::new("view").with_class("c"));

    // 1. `forced-colors: active` + `forced-color-adjust: auto` 下 9 个被覆写颜色槽均解析为 `CanvasText`
    //    且清除陈旧作者复合 `currentColor` 模板，子元素关闭强制色彩后不会复活父级作者混合色。
    let all_forced_props = [
        StandardProperty::BorderTopColor,
        StandardProperty::BorderRightColor,
        StandardProperty::BorderBottomColor,
        StandardProperty::BorderLeftColor,
        StandardProperty::OutlineColor,
        StandardProperty::TextDecorationColor,
        StandardProperty::Fill,
        StandardProperty::Stroke,
        StandardProperty::CaretColor,
    ];
    let parent_sheet = CompiledSheet::parse_css(
        ".x {
            color: #ff0000;
            border-top-color: color-mix(in srgb, currentColor 50%, #0000ff);
            border-right-color: color-mix(in srgb, currentColor 50%, #0000ff);
            border-bottom-color: color-mix(in srgb, currentColor 50%, #0000ff);
            border-left-color: color-mix(in srgb, currentColor 50%, #0000ff);
            outline-color: color-mix(in srgb, currentColor 50%, #0000ff);
            text-decoration-color: color-mix(in srgb, currentColor 50%, #0000ff);
            fill: color-mix(in srgb, currentColor 50%, #0000ff);
            stroke: color-mix(in srgb, currentColor 50%, #0000ff);
            caret-color: color-mix(in srgb, currentColor 50%, #0000ff);
        }",
        CapabilityMatrix::CURRENT,
    )
    .expect("forced parent sheet");
    let parent = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&parent_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve forced parent");
    assert_eq!(parent.paint.border_color.top, palette.canvas_text);
    assert_eq!(parent.paint.border_color.right, palette.canvas_text);
    assert_eq!(parent.paint.border_color.bottom, palette.canvas_text);
    assert_eq!(parent.paint.border_color.left, palette.canvas_text);
    assert_eq!(parent.paint.outline_color, palette.canvas_text);
    assert_eq!(parent.text.text_decoration_color, palette.canvas_text);
    assert_eq!(parent.paint.fill, Some(palette.canvas_text));
    assert_eq!(parent.paint.stroke, Some(palette.canvas_text));
    assert_eq!(parent.paint.caret_color, Some(palette.canvas_text));
    for prop in all_forced_props {
        assert!(
            parent.compiled_current_color_expr(prop).is_none()
                && !parent.has_current_color_expr(prop),
            "forced-colors override must clear stale author currentColor expr on {prop:?}"
        );
    }

    let unforced_child_sheet = CompiledSheet::parse_css(
        ".c {
            forced-color-adjust: none;
            color: #00ff00;
            border-top-color: inherit;
            outline-color: inherit;
            text-decoration-color: inherit;
        }",
        CapabilityMatrix::CURRENT,
    )
    .expect("unforced child sheet");
    let unforced_child = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&unforced_child_sheet],
            ..StyleLayers::EMPTY
        },
        &child_facts,
        &Inherited::from_parent(&parent),
        Some(&parent),
        &env,
    )
    .expect("resolve unforced child");
    assert_eq!(unforced_child.paint.border_color.top, palette.canvas_text);
    assert_eq!(unforced_child.paint.outline_color, palette.canvas_text);
    assert_eq!(
        unforced_child.text.text_decoration_color,
        palette.canvas_text
    );
    assert_eq!(unforced_child.paint.fill, Some(palette.canvas_text));
    assert_eq!(unforced_child.paint.stroke, Some(palette.canvas_text));
    assert_eq!(unforced_child.paint.caret_color, Some(palette.canvas_text));

    // 2. 直接 `fill: currentColor` 与未声明边框的 `InitialCurrentColorMask` 在强制色彩下保持动态追踪；
    //    显式系统色 `border-top-color: LinkText` 同样保留系统色且可被子元素继承。
    let direct_sheet = CompiledSheet::parse_css(
        ".x { color: #ff0000; fill: currentColor; border-top-color: LinkText; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("direct sheet");
    let direct_parent = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&direct_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve direct parent");
    assert!(direct_parent.is_direct_current_color(StandardProperty::Fill));
    assert_eq!(direct_parent.paint.border_color.top, palette.link_text);
    assert_eq!(
        direct_parent
            .compiled_current_color_expr(StandardProperty::BorderRightColor)
            .expect("untouched border keeps initial currentColor mask")
            .eval(ColorRgba([10, 20, 30, 255])),
        Some(ColorRgba([10, 20, 30, 255]))
    );

    let link_child_sheet = CompiledSheet::parse_css(
        ".c { color: LinkText; border-top-color: inherit; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("link child sheet");
    let link_child = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&link_child_sheet],
            ..StyleLayers::EMPTY
        },
        &child_facts,
        &Inherited::from_parent(&direct_parent),
        Some(&direct_parent),
        &env,
    )
    .expect("resolve link child");
    assert_eq!(link_child.paint.fill, Some(palette.link_text));
    assert_eq!(link_child.paint.border_color.top, palette.link_text);
}

#[test]
fn compound_current_color_zero_parse_lossless_channels_and_all_properties() {
    let env_cur = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("view").with_class("p"));
    let child_facts = Facts::standalone(NodeFacts::new("view").with_class("c"));

    // 1. 复合属性 `text-shadow` / `box-shadow` / `background-image` 在继承链中零二次解析重求值，
    //    并完整保留负 `hsl`/`hwb` 相对色通道（不被钳制到 `0%`）：
    //    - `hsl(from #00ff00 h -100 l)` => `[255, 0, 255, 255]`（若钳制到 0% 会错误变成灰 `[128, 128, 128, 255]`）；
    //    - `color-mix(in hwb, hwb(from #00ff00 h -50 50) 50%, white)` => `[64, 191, 64, 255]`（若钳制到 0% 会错误变成 `[128, 191, 128, 255]`）。
    let cur_parent_sheet = CompiledSheet::parse_css(
        ".p {
            color: #ff0000;
            text-shadow:
                0 2px 0 hsl(from currentColor h -100 l),
                0 4px 0 color-mix(in hwb, hwb(from currentColor h -50 50) 50%, white);
            box-shadow: 0 2px 0 hsl(from currentColor h -100 l);
            background-image: linear-gradient(hsl(from currentColor h -100 l) 0% 50%, currentColor 50% 100%);
        }",
        CapabilityMatrix::CURRENT,
    )
    .expect("compound CURRENT parent");
    let cur_parent = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&cur_parent_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env_cur),
        None,
        &env_cur,
    )
    .expect("resolve compound CURRENT parent");
    let cur_child_sheet = CompiledSheet::parse_css(
        ".c {
            color: #00ff00;
            box-shadow: inherit;
            background-image: inherit;
        }",
        CapabilityMatrix::CURRENT,
    )
    .expect("compound CURRENT child");
    let cur_child = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&cur_child_sheet],
            ..StyleLayers::EMPTY
        },
        &child_facts,
        &Inherited::from_parent(&cur_parent),
        Some(&cur_parent),
        &env_cur,
    )
    .expect("resolve compound CURRENT child");

    let expected_magenta = ColorRgba([255, 0, 255, 255]);
    let expected_hwb_mix = ColorRgba([64, 191, 64, 255]);
    let ts = cur_child
        .paint
        .text_shadow
        .as_deref()
        .expect("child text-shadow");
    assert_eq!(ts.len(), 2);
    assert_eq!(ts[0].color, expected_magenta);
    assert_eq!(ts[1].color, expected_hwb_mix);

    let bs = cur_child
        .paint
        .box_shadow
        .as_deref()
        .expect("child box-shadow");
    assert_eq!(bs.len(), 1);
    assert_eq!(bs[0].color, expected_magenta);

    let bg_imgs = cur_child
        .paint
        .background_images_typed()
        .expect("child typed bg images");
    match &bg_imgs[0] {
        BackgroundImageLayer::LinearGradient { stops, .. } => {
            assert_eq!(stops.len(), 4);
            match stops[0] {
                GradientStopItem::ColorStop { color, .. } => {
                    assert_eq!(color.to_rgba8(), expected_magenta);
                }
                _ => panic!("expected first color stop"),
            }
            match stops[2] {
                GradientStopItem::ColorStop { color, .. } => {
                    assert_eq!(color.to_rgba8(), ColorRgba([0, 255, 0, 255]));
                }
                _ => panic!("expected third color stop"),
            }
        }
        other => panic!("expected LinearGradient, got {other:?}"),
    }

    // 2. 动态插值空间切换：父级全 sRGB 渐变默认 `Srgb`，子元素覆写 `color: oklch(...)` 并
    //    `background-image: inherit` 后自动切换到 `Oklab` 且首色标保留无损宽色域 `Oklch`。
    let space_parent_sheet = CompiledSheet::parse_css(
        ".p { color: #00ff00; background-image: linear-gradient(currentColor, red); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("space parent");
    let space_parent = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&space_parent_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env_cur),
        None,
        &env_cur,
    )
    .expect("resolve space parent");
    match &space_parent
        .paint
        .background_images_typed()
        .expect("parent bg")[0]
    {
        BackgroundImageLayer::LinearGradient { interpolation, .. } => {
            assert_eq!(interpolation.color_space, GradientColorSpace::Srgb);
        }
        other => panic!("expected parent LinearGradient, got {other:?}"),
    }
    let space_child_sheet = CompiledSheet::parse_css(
        ".c { color: oklch(0.7 0.2 140); background-image: inherit; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("space child");
    let space_child = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&space_child_sheet],
            ..StyleLayers::EMPTY
        },
        &child_facts,
        &Inherited::from_parent(&space_parent),
        Some(&space_parent),
        &env_cur,
    )
    .expect("resolve space child");
    match &space_child
        .paint
        .background_images_typed()
        .expect("child bg")[0]
    {
        BackgroundImageLayer::LinearGradient {
            interpolation,
            stops,
            ..
        } => {
            assert_eq!(interpolation.color_space, GradientColorSpace::Oklab);
            match stops[0] {
                GradientStopItem::ColorStop { color, .. } => {
                    assert!(
                        color.wide_components().is_some(),
                        "oklch currentColor stop must preserve lossless wide-gamut representation"
                    );
                }
                _ => panic!("expected color stop"),
            }
        }
        other => panic!("expected child LinearGradient, got {other:?}"),
    }

    // 3. 覆盖其余全部 7 类复合 `currentColor` 属性（`scrollbar-color`、`filter`、`backdrop-filter`、
    //    `fill`/`stroke` 的 `url() <fallback>`、`mask-image`、`list-style-image`、`content`）。
    let env_all = Environment {
        capability: CapabilityMatrix::FULL_CASCADE,
        ..Environment::new()
    };
    let all_parent_sheet = CompiledSheet::parse_css(
        ".p {
            color: #ff0000;
            scrollbar-color: hsl(from currentColor h -100 l) currentColor;
            filter: drop-shadow(0 2px 0 color-mix(in srgb, currentColor 50%, #0000ff));
            backdrop-filter: drop-shadow(0 4px 0 color-mix(in srgb, currentColor 50%, #0000ff));
            fill: url(#g) color-mix(in srgb, currentColor 50%, #0000ff);
            stroke: url(#g) color-mix(in srgb, currentColor 50%, #0000ff);
            mask-image: linear-gradient(currentColor, #0000ff);
            list-style-image: linear-gradient(currentColor, #0000ff);
            content: linear-gradient(currentColor, #0000ff);
        }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("all compound parent");
    let all_parent = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&all_parent_sheet],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Inherited::root(&env_all),
        None,
        &env_all,
    )
    .expect("resolve all compound parent");
    let all_child_sheet = CompiledSheet::parse_css(
        ".c {
            color: #00ff00;
            filter: inherit;
            backdrop-filter: inherit;
            mask-image: inherit;
            content: inherit;
        }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("all compound child");
    let all_child = Resolve::resolve_layers(
        &StyleLayers {
            utilities: &[&all_child_sheet],
            ..StyleLayers::EMPTY
        },
        &child_facts,
        &Inherited::from_parent(&all_parent),
        Some(&all_parent),
        &env_all,
    )
    .expect("resolve all compound child");

    assert_eq!(
        all_child.props.scrollbar_color,
        Some((expected_magenta, ColorRgba([0, 255, 0, 255])))
    );
    let filt = all_child
        .effects
        .as_deref()
        .and_then(|e| e.filter.as_deref())
        .expect("child filter");
    assert!(
        filt.contains("color(srgb 0 0.5 0.5)"),
        "inherited filter drop-shadow must re-evaluate with child green, got {filt}"
    );
    let bfilt = all_child
        .effects
        .as_deref()
        .and_then(|e| e.backdrop_filter.as_deref())
        .expect("child backdrop-filter");
    assert!(
        bfilt.contains("color(srgb 0 0.5 0.5)"),
        "inherited backdrop-filter drop-shadow must re-evaluate with child green, got {bfilt}"
    );
    let fill_txt =
        resolve_format::format_computed_property_default(StandardProperty::Fill, &all_child, None);
    assert!(
        fill_txt.contains("url(\"#g\")") && fill_txt.contains("color(srgb 0 0.5 0.5)"),
        "inherited fill url() fallback must re-evaluate with child green, got {fill_txt}"
    );
    let stroke_txt = resolve_format::format_computed_property_default(
        StandardProperty::Stroke,
        &all_child,
        None,
    );
    assert!(
        stroke_txt.contains("url(\"#g\")") && stroke_txt.contains("color(srgb 0 0.5 0.5)"),
        "inherited stroke url() fallback must re-evaluate with child green, got {stroke_txt}"
    );
    let mask_txt = resolve_format::format_computed_property_default(
        StandardProperty::MaskImage,
        &all_child,
        None,
    );
    assert!(
        mask_txt.contains("rgb(0, 255, 0)"),
        "inherited mask-image gradient must re-evaluate with child green, got {mask_txt}"
    );
    let list_img_txt = resolve_format::format_computed_property_default(
        StandardProperty::ListStyleImage,
        &all_child,
        None,
    );
    assert!(
        list_img_txt.contains("rgb(0, 255, 0)"),
        "inherited list-style-image gradient must re-evaluate with child green, got {list_img_txt}"
    );
    let content_txt = all_child.props.content.as_deref().expect("child content");
    assert!(
        content_txt.contains("rgb(0, 255, 0)"),
        "inherited content gradient must re-evaluate with child green, got {content_txt}"
    );
}

#[test]
fn compound_current_color_lazy_template_text_is_deferred_and_legacy_scrollbar_auto_lowers_to_auto()
{
    use super::resolve_current_color::CurrentColorTemplate;
    use zenui_css::value::CssValue;

    // 1. 复合 `currentColor` 模板在 `CURRENT` 热路径 resolve 后保持惰性未物化，仅在显式调用 CSSOM
    //    `current_color_expr(prop)` 时才构造模板字符串。
    let facts = Facts::standalone(NodeFacts::new("view").with_class("lazy"));
    let style = resolve_current(
        ".lazy {
            color: #ff0000;
            box-shadow: 0 2px 4px currentColor;
            text-shadow: 1px 1px currentColor;
            background-image: linear-gradient(currentColor, #0000ff);
        }",
        &facts,
        None,
    );
    for (prop, expected_substr) in [
        (StandardProperty::BoxShadow, "currentcolor 0px 2px 4px 0px"),
        (StandardProperty::TextShadow, "currentcolor 1px 1px 0px"),
        (
            StandardProperty::BackgroundImage,
            "linear-gradient(currentcolor, rgb(0, 0, 255))",
        ),
    ] {
        let tmpl = style
            .current_color_template(prop)
            .unwrap_or_else(|| panic!("expected compound template on {prop:?}"));
        let CurrentColorTemplate::Compound(compound) = tmpl else {
            panic!("expected Compound template on {prop:?}");
        };
        assert!(
            !compound.is_template_text_materialized(),
            "LazyTemplateText on {prop:?} must remain unmaterialized after CURRENT resolve"
        );
        let css = style
            .current_color_expr(prop)
            .unwrap_or_else(|| panic!("expected CSSOM expr on {prop:?}"));
        assert!(
            css.contains(expected_substr),
            "CSSOM template on {prop:?} must contain `{expected_substr}`, got `{css}`"
        );
        assert!(
            compound.is_template_text_materialized(),
            "LazyTemplateText on {prop:?} should materialize on CSSOM read"
        );
    }

    // 2. 旧通道 `ScrollbarWidth` 降级：0pt -> `none`，4pt（`thin`）-> `thin`，8pt（`default` / `auto`）-> `auto`。
    use crate::cascade::legacy_inline::lower_typed_inline_to_decls;
    use crate::{Property, StyleValue};
    for (pts, expected) in [(0, "none"), (4, "thin"), (8, "auto")] {
        let decls =
            lower_typed_inline_to_decls(Property::ScrollbarWidth, StyleValue::Points(pts), false)
                .expect("lower scrollbar-width");
        assert_eq!(decls.len(), 1);
        assert_eq!(
            decls[0].property,
            PropertyId::Standard(StandardProperty::ScrollbarWidth)
        );
        assert_eq!(
            decls[0].value.to_css_value(),
            CssValue::Ident(expected.to_owned()),
            "legacy ScrollbarWidth({pts}pt) must lower to `{expected}`"
        );
    }

    // 3. `CapabilityMatrix::CURRENT` 下 `content` 仅允许用于 `::before`/`::after` 规则，
    //    拒绝普通元素规则、混合选择器、`::placeholder`/`::selection` 与内联声明；`FULL_CASCADE` 仍放行。
    for bad_rule in [
        ".card { content: \"x\"; }",
        ".card::placeholder { content: \"x\"; }",
        ".card::selection { content: \"x\"; }",
        ".card, .badge::before { content: \"x\"; }",
    ] {
        assert!(
            CompiledSheet::parse_css(bad_rule, CapabilityMatrix::CURRENT).is_err(),
            "CURRENT must reject non-generated-pseudo content rule `{bad_rule}`"
        );
    }
    assert!(
        CapabilityMatrix::CURRENT
            .check_inline_style_css("content: 'replacement'")
            .is_err(),
        "CURRENT check_inline_style_css must reject inline content"
    );
    assert!(
        InlineDecl::parse_css("content: 'replacement'", CapabilityMatrix::CURRENT).is_err(),
        "CURRENT InlineDecl::parse_css must reject inline content"
    );
    for ok_rule in [
        ".card::before { content: \"x\"; }",
        ".card::after { content: none; }",
        ".card::before, .badge::after { content: var(--tw-content); }",
    ] {
        assert!(
            CompiledSheet::parse_css(ok_rule, CapabilityMatrix::CURRENT).is_ok(),
            "CURRENT must accept generated-pseudo content rule `{ok_rule}`"
        );
    }
    assert!(
        CompiledSheet::parse_css(".card { content: \"x\"; }", CapabilityMatrix::FULL_CASCADE)
            .is_ok()
            && InlineDecl::parse_css("content: 'x'", CapabilityMatrix::FULL_CASCADE).is_ok()
    );
}
