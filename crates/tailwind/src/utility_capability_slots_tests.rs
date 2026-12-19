use std::sync::Arc;

use zenui_style::cascade::{
    BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer, BackgroundSizeLayer,
    CapabilityMatrix, CapabilityStatus, ContentVal, Environment, Facts, GradientColorSpace,
    GradientHueDirection, Inherited, LinearGradientDirection, NodeFacts, PseudoElementMask,
    Resolve, StyleLayers, Transform2dOp,
};

use super::{
    AtRuleVariantSource, format_arbitrary_at_rule_qe, format_data_or_aria_attr_selector,
    lower_variant_at_rule, normalize_supports_condition_operators, quote_attr_value,
    split_at_rule_qe, toggle_not_at_rule_prelude,
};
use crate::compile_util::ThemeLookup;
use crate::order::{Variant, VariantModifier, VariantRegistry, VariantValue, VariantValueKind};
use crate::utility::DesignSystem;
use crate::utility_capability::VariantThresholdLookup;

#[test]
fn quotes_data_and_aria_attribute_selectors_matching_tailwind_qi() {
    assert_eq!(quote_attr_value("open"), "open");
    assert_eq!(quote_attr_value("step=1"), r#"step="1""#);
    assert_eq!(
        quote_attr_value("state=hello world"),
        r#"state="hello world""#
    );
    assert_eq!(quote_attr_value("foo=123 i"), r#"foo="123" i"#);
    assert_eq!(quote_attr_value("foo=123 S"), r#"foo="123" S"#);
    assert_eq!(quote_attr_value("foo=bar x"), r#"foo="bar x""#);
    assert_eq!(quote_attr_value("foo=bar=baz"), r#"foo="bar=baz""#);
    assert_eq!(quote_attr_value("foo="), r#"foo="""#);
    assert_eq!(quote_attr_value("foo~=bar baz"), r#"foo~="bar baz""#);
    assert_eq!(quote_attr_value(r#"foo="bar" i"#), r#"foo="bar" i"#);

    assert_eq!(
        format_data_or_aria_attr_selector(
            "aria",
            &VariantValue {
                value: "checked".to_owned(),
                kind: VariantValueKind::Named,
            },
        ),
        r#"[aria-checked="true"]"#
    );
    assert_eq!(
        format_data_or_aria_attr_selector(
            "aria",
            &VariantValue {
                value: "checked".to_owned(),
                kind: VariantValueKind::Arbitrary,
            },
        ),
        "[aria-checked]"
    );
    assert_eq!(
        format_data_or_aria_attr_selector(
            "aria",
            &VariantValue {
                value: "valuenow=50".to_owned(),
                kind: VariantValueKind::Arbitrary,
            },
        ),
        r#"[aria-valuenow="50"]"#
    );
}

/// 以下用例直接作用于候选解码后的原始 `supports-[...]` 文本（其中 `\_` 已解码为字面 `_`）。
#[test]
fn normalizes_supports_operators_without_breaking_escapes_quotes_or_semicolons() {
    assert_eq!(
        normalize_supports_condition_operators(r"selector(.a\()and(display:flex)"),
        r"selector(.a\() and (display:flex)"
    );
    assert_eq!(
        normalize_supports_condition_operators(r"(--x:foo\ and(1))"),
        r"(--x:foo\ and(1))"
    );
    assert_eq!(
        normalize_supports_condition_operators(r"(--x:foo\(and(1))"),
        r"(--x:foo\(and(1))"
    );
    assert_eq!(
        normalize_supports_condition_operators(r"(--x:foo\ selector(and(1)))"),
        r"(--x:foo\ selector( and (1)))"
    );
    assert_eq!(
        normalize_supports_condition_operators("(--x:foo_selector(and(1)))"),
        "(--x:foo_selector( and (1)))"
    );
    assert_eq!(
        normalize_supports_condition_operators("(--x:a;and(1))"),
        "(--x:a;and(1))"
    );
    assert_eq!(
        normalize_supports_condition_operators(r#"(--x:""and(1))"#),
        r#"(--x:""and(1))"#
    );
    assert_eq!(
        normalize_supports_condition_operators("(--x:/*and(1)*/1)"),
        "(--x:/*and(1)*/1)"
    );
    // 裸 `\r` 不是 `Y()` 分隔符；`/* selector(*/...` 在 `Y()` 中形成被跳过的 `selector` 子树。
    assert_eq!(
        normalize_supports_condition_operators("(display:flex)\rand(color:red)"),
        "(display:flex)\rand(color:red)"
    );
    assert_eq!(
        normalize_supports_condition_operators("(display:flex)\ror(color:red)"),
        "(display:flex)\ror(color:red)"
    );
    assert_eq!(
        normalize_supports_condition_operators("(\rnot(display:flex))"),
        "(\rnot(display:flex))"
    );
    assert_eq!(
        normalize_supports_condition_operators(
            "((display:flex) /* selector(*/and(color:red)/*)*/)"
        ),
        "((display:flex) /* selector(*/and(color:red)/*)*/)"
    );
    assert_eq!(
        normalize_supports_condition_operators("((display:flex) /* and(color:red) */)"),
        "((display:flex) /*  and (color:red) */)"
    );
    assert_eq!(
        normalize_supports_condition_operators("(display:flex)\r\nand(color:red)"),
        "(display:flex)\n and (color:red)"
    );
    assert_eq!(
        normalize_supports_condition_operators("not(not(display:flex))"),
        " not ( not (display:flex))"
    );
}

#[test]
fn splits_and_formats_arbitrary_at_rules_matching_tailwind_qe() {
    assert_eq!(
        format_arbitrary_at_rule_qe("@media\u{00A0}(width>=1px)").as_deref(),
        Some("@media (width>=1px)")
    );
    assert_eq!(
        format_arbitrary_at_rule_qe("@media \u{FEFF}(width>=1px)").as_deref(),
        Some("@media (width>=1px)")
    );
    assert_eq!(
        format_arbitrary_at_rule_qe("@media\u{0085}(width>=1px)").as_deref(),
        Some("@media\u{0085} (width>=1px)")
    );
    assert_eq!(
        format_arbitrary_at_rule_qe("@starting-style\u{00A0}").as_deref(),
        Some("@starting-style")
    );
    assert_eq!(
        format_arbitrary_at_rule_qe("@supports/*x*/(display:flex)").as_deref(),
        Some("@supports/*x*/ (display:flex)")
    );
    // 非 ASCII 字符在 UTF-16 偏移 5 之前时仍按码元数推进，避免 UTF-8 字节误切。
    assert_eq!(
        split_at_rule_qe("@éé(x)"),
        Some(("@éé(x)", "", "@éé(x)".len()))
    );
    assert_eq!(
        split_at_rule_qe("@éééé(x)"),
        Some(("@éééé", "(x)", "@éééé".len()))
    );
}

#[test]
fn toggles_not_at_rule_preludes_with_js_trim_and_value_ast() {
    assert_eq!(
        toggle_not_at_rule_prelude("media", "\u{00A0}not (width>=1px)", 1),
        "(width>=1px)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("media", "\u{FEFF}not (width>=1px)", 1),
        "(width>=1px)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("media", "\u{0085}not (width>=1px)", 1),
        "not \u{0085}not (width>=1px)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("supports", "\u{FEFF}not (display:flex)", 1),
        "(display:flex)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("container", "\u{00A0}not (width>=1px)", 1),
        "(width>=1px)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("container", "\u{FEFF}not (width>=1px)", 1),
        "(width>=1px)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("container", "\u{0085}(width>=1px)", 1),
        "not \u{0085}(width>=1px)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("container", "card\x0C(width>=1px)", 1),
        "not card\x0C(width>=1px)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("container", "card\t(width>=1px)", 1),
        "card not\t(width>=1px)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("container", "card not (width>=1px)", 1),
        "card (width>=1px)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("container", "card (width>=1px)", 1),
        "card not (width>=1px)"
    );
    // 分支 1/5 保留原始前导非 ASCII 空白，与 Tailwind `not ${m}` 对齐。
    assert_eq!(
        toggle_not_at_rule_prelude(
            "container",
            "\u{00A0}--theme(--missing) (width >= 28rem)",
            1
        ),
        "not \u{00A0}--theme(--missing) (width >= 28rem)"
    );
    assert_eq!(
        toggle_not_at_rule_prelude("container", "\u{00A0}card/*x*/ (width >= 28rem)", 1),
        "not \u{00A0}card/*x*/ (width >= 28rem)"
    );
}

#[test]
fn lowers_variant_at_rules_in_tailwind_not_before_theme_order() {
    let reg = VariantRegistry::new();
    let theme =
        ThemeLookup::from_default_with_overrides(&[("--mq", "(width >= 1px)"), ("--name", "card")]);
    let lookup = VariantThresholdLookup::Registry(&reg);

    // 1. 字节 0 非 `@` 的任意变体不作为 at-rule 下沉。
    let non_at = Variant::Arbitrary {
        selector: " @media (width>=1px) /*&*/".to_owned(),
        relative: false,
    };
    assert_eq!(
        lower_variant_at_rule(&non_at, lookup, Some(&theme)),
        Ok(None)
    );

    // 2. `Qe()` 裁剪 `\u{00A0}` 后执行 `Me()` 展开。
    let nbsp_mq = Variant::Arbitrary {
        selector: "@media \u{00A0}--theme(--mq)".to_owned(),
        relative: false,
    };
    let lowered_mq = lower_variant_at_rule(&nbsp_mq, lookup, Some(&theme))
        .unwrap()
        .unwrap();
    assert_eq!(lowered_mq.source, AtRuleVariantSource::Arbitrary);
    assert_eq!(lowered_mq.params, "(width >= 1px)");

    // 3. `not` 先于 `Me()` 执行：`not-supports-[--theme(--missing, not (display:flex))]` -> `not not (display:flex)`。
    let not_sup = Variant::Compound {
        root: "not".to_owned(),
        modifier: None,
        variant: Arc::new(Variant::Functional {
            root: "supports".to_owned(),
            value: Some(VariantValue {
                kind: VariantValueKind::Arbitrary,
                value: "--theme(--missing, not (display:flex))".to_owned(),
            }),
            modifier: None,
        }),
    };
    let lowered_sup = lower_variant_at_rule(&not_sup, lookup, Some(&theme))
        .unwrap()
        .unwrap();
    assert_eq!(lowered_sup.params, "not not (display:flex)");

    // 4. `not-@md/[--theme(--name)]` 先取反为 `not --theme(--name) (width >= 28rem)`，再展开为 `not card (width >= 28rem)`。
    let not_container = Variant::Compound {
        root: "not".to_owned(),
        modifier: None,
        variant: Arc::new(Variant::Functional {
            root: "@".to_owned(),
            value: Some(VariantValue {
                kind: VariantValueKind::Named,
                value: "md".to_owned(),
            }),
            modifier: Some(VariantModifier {
                value: "--theme(--name)".to_owned(),
                arbitrary: true,
            }),
        }),
    };
    let lowered_cq = lower_variant_at_rule(&not_container, lookup, Some(&theme))
        .unwrap()
        .unwrap();
    assert_eq!(lowered_cq.source, AtRuleVariantSource::ContainerFunctional);
    assert_eq!(lowered_cq.params, "not card (width >= 28rem)");
}

#[test]
fn s03_tailwind_paint_and_pseudo_utilities_lower_resolve_and_fail_closed() {
    let mut ds = DesignSystem::new();
    let env = Environment::new();

    // 1. 全套 S03 Tailwind 工具类通过 CURRENT 门禁并下沉。
    let s03_classes = [
        "shadow-sm",
        "shadow-red-500/50",
        "inset-shadow-sm",
        "ring-2",
        "ring-offset-2",
        "ring-inset",
        "bg-linear-to-r",
        "from-red-500",
        "via-blue-500",
        "to-green-500",
        "bg-radial",
        "bg-conic-45",
        "bg-linear-[45deg,red,blue]",
        "bg-no-repeat",
        "bg-cover",
        "bg-center",
        "bg-clip-text",
        "bg-origin-content",
        "skew-x-6",
        "skew-y-12",
        "origin-top-left",
        "divide-x",
        "divide-x-reverse",
        "border-t-2",
        "border-t-red-500",
        "border-dashed",
        "outline-dotted",
        "rounded-tl-lg",
        "text-shadow-sm",
        "decoration-wavy",
        "decoration-red-500",
        "decoration-2",
        "underline-offset-4",
        "overline",
        "italic",
        "font-stretch-condensed",
        "tabular-nums",
        "line-clamp-2",
        "caret-blue-500",
        "accent-blue-500",
        "fill-red-500",
        "stroke-blue-500",
        "before:content-['hi']",
        "after:bg-red-500",
        "placeholder:text-gray-400",
        "selection:bg-blue-500",
    ];
    for cls in s03_classes {
        assert!(
            ds.compile_checked(cls, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("S03 class `{cls}` failed CURRENT: {e}"))
                .is_some(),
            "`{cls}` should compile under CURRENT"
        );
    }

    // 2. 端到端下沉与求值：`bg-linear-to-r from-red-500 to-blue-500`、`skew-x-6`、伪元素掩码与后代传播。
    let grad_lowered = ds
        .lower_candidates_checked(
            &[
                "bg-linear-to-r",
                "from-red-500",
                "to-blue-500",
                "bg-no-repeat",
                "bg-cover",
                "skew-x-6",
                "before:content-['hi']",
                "selection:bg-blue-500",
            ],
            CapabilityMatrix::CURRENT,
        )
        .expect("S03 gradient + transform + pseudo lower");
    assert!(
        grad_lowered
            .sheet
            .pseudo_element_mask()
            .contains(PseudoElementMask::BEFORE)
    );
    assert!(
        grad_lowered
            .sheet
            .pseudo_element_mask()
            .contains(PseudoElementMask::SELECTION)
    );
    assert!(
        grad_lowered
            .sheet
            .descendant_pseudo_element_mask()
            .contains(PseudoElementMask::SELECTION)
    );

    let facts = Facts::standalone(
        NodeFacts::new("view")
            .with_class("bg-linear-to-r")
            .with_class("from-red-500")
            .with_class("to-blue-500")
            .with_class("bg-no-repeat")
            .with_class("bg-cover")
            .with_class("skew-x-6")
            .with_class("before:content-['hi']"),
    );
    let layers = StyleLayers {
        utilities: &[&grad_lowered.sheet],
        ..StyleLayers::EMPTY
    };
    let resolved =
        Resolve::resolve_layers(&layers, &facts, &Inherited::root(&env), None, &env).unwrap();
    let imgs = resolved
        .paint
        .background_images_typed()
        .expect("typed linear-gradient from Tailwind bg-linear-to-r");
    assert_eq!(imgs.len(), 1);
    match &imgs[0] {
        BackgroundImageLayer::LinearGradient {
            repeating,
            direction,
            interpolation,
            stops,
        } => {
            assert!(!repeating);
            assert_eq!(*direction, LinearGradientDirection::ToRight);
            assert_eq!(interpolation.color_space, GradientColorSpace::Oklab);
            assert_eq!(interpolation.hue_direction, GradientHueDirection::Shorter);
            assert!(stops.len() >= 2);
        }
        other => panic!("expected LinearGradient, got {other:?}"),
    }
    assert_eq!(
        resolved.paint.background_sizes_typed(),
        Some([BackgroundSizeLayer::Cover].as_slice())
    );
    assert_eq!(
        resolved.paint.background_repeats_typed(),
        None,
        "single-layer no-repeat collapses into scalar PaintStyle.background_repeat"
    );
    assert_eq!(
        BackgroundRepeatLayer::from_scalar(resolved.paint.background_repeat),
        BackgroundRepeatLayer::both(BackgroundRepeatAxis::NoRepeat)
    );
    let ops = resolved
        .effects
        .as_deref()
        .and_then(|e| e.transform_ops.as_deref())
        .expect("skew-x-6 produces typed Transform2dOp::Skew");
    assert!(matches!(ops, [Transform2dOp::Skew(_, _)]));

    let before_facts =
        facts.with_pseudo_element(Some(zenui_style::cascade::CascadePseudoElement::Before));
    let before_style = Resolve::resolve_layers(
        &layers,
        &before_facts,
        &Inherited::from_parent(&resolved),
        Some(&resolved),
        &env,
    )
    .unwrap();
    assert_eq!(
        before_style.props.content_val,
        ContentVal::Text("hi".into())
    );

    // 3. 闭默认拒绝：非法阴影色回退、`url()`、非法 `--tw-*` 槽位与 3D 变换。
    for ok_shadow in [
        "text-shadow-sm",
        "text-shadow-[0_2px_4px_#ff0000]",
        "text-shadow-[0_2px_4px_#ff0000]/50",
    ] {
        assert!(
            ds.compile_checked(ok_shadow, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|err| panic!("`{ok_shadow}` must pass CURRENT: {err:?}"))
                .is_some()
        );
    }
    for bad in [
        "shadow-[0_0_2px_boguscolor]",
        "inset-shadow-[0_0_2px_boguscolor]",
        "text-shadow-[0_2px_4px_boguscolor]",
        "text-shadow-[0_2px_4px_boguscolor]/50",
        "bg-[url(https://example.com/a.png)]",
        "[--tw-ring-inset:bogus]",
        "[--tw-gradient-position:bogus_dir]",
        "bg-linear-[url(https://example.com/a.png),var(--x)]",
        "bg-linear-[var(--x,url(https://example.com/a.png))]",
        "bg-linear-[bogus,var(--x)]",
        "[--tw-gradient-position:bogus_var(--x)]",
        "[--tw-gradient-stops:url(https://example.com/a.png)]",
        "[--tw-gradient-position:calc(var(--x,url(https://example.com/a.png)))]",
        "[--tw-gradient-stops:color-mix(in_srgb,var(--x,url(https://example.com/a.png)),red)]",
        "[--tw-gradient-via-stops:bogus_tokens]",
        "[--tw-gradient-stops:var(--tw-gradient-via-stops,bogus_tokens)]",
        "[--tw-skew-x:rotateX(45deg)]",
        "[--tw-content:counter(x)]",
        "content-['x']",
        "placeholder:content-['x']",
        "rotate-x-45",
    ] {
        let err = ds
            .compile_checked(bad, CapabilityMatrix::CURRENT)
            .expect_err(&format!("`{bad}` must fail CURRENT"));
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{bad}` expected Unsupported, got {:?}",
            err.status
        );
    }
    for ok_pseudo_content in ["before:content-['x']", "after:content-['y']"] {
        assert!(
            ds.compile_checked(ok_pseudo_content, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{ok_pseudo_content}` must pass CURRENT: {e:?}"))
                .is_some()
        );
    }
}
