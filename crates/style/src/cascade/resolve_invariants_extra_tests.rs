//! 级联与求值不变量补充回归测试：延迟复合量纲、非有限 `calc()` 序列化、`currentColor`
//! 符号继承模板、CSS 初始值与 `CURRENT` 宽关键字门禁、`NaN` 有界钳制、旧类型化
//! `InlineDecl::new` 完整降级以及 `@container (orientation/aspect-ratio)` 查询。

use std::sync::Arc;

use crate::token::{ColorToken, RadiusValue, ShadowToken, SpacingToken, TokenId};
use crate::{
    BorderStyle, Color, ContainerType, Cursor, Display, ImageAlignX, ImageAlignY, Length,
    LoopAnimation, PaintTransform, Property, StyleValue, Transition,
};

use super::computed::{DisplayVal, FontStyleVal};
use super::facts::{
    ContainerTypeFact, ElementTree, ElementTreeError, Environment, Facts, NodeFacts, ResolveError,
    ThemeVars,
};
use super::resolve::ResolveTrace;
use super::sheet::{CompiledSheet, StyleLayers};
use super::types::{
    CascadeDirection, ColorSchemePref, FixedPx, GapVal, LengthPercentage, MAX_CSS_PX_VALUE,
    SizeValue,
};
use super::{CapabilityMatrix, Inherited, InlineDecl, Resolve};

fn resolve_doc(
    css: &str,
    facts: &Facts,
    inherited: &Inherited,
    parent: Option<&super::ComputedStyle>,
    env: &Environment,
) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, env.capability).expect("stylesheet should parse");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(&layers, facts, inherited, parent, env)
        .expect("resolve should succeed")
}

fn width_px(tr: &ResolveTrace, basis_px: f32) -> f32 {
    match tr.style.layout.width {
        SizeValue::Length(lp) => lp.resolve_px(basis_px),
        other => panic!("expected LengthPercentage width, got `{other:?}`"),
    }
}

#[test]
fn linear_compound_deferred_dimensions_and_math_round_trip() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --w1 { syntax: "<length-percentage>"; inherits: false; initial-value: 0px; }
        @property --w2 { syntax: "<length-percentage>"; inherits: false; initial-value: 0px; }
        @property --cx { syntax: "<length-percentage>"; inherits: false; initial-value: 0px; }
        @property --neg { syntax: "<length-percentage>"; inherits: false; initial-value: 0px; }
        @property --deg { syntax: "<length-percentage>"; inherits: false; initial-value: 0px; }
        .a {
            --w1: calc(((10px + 50%) * 10px) / min(10px, 50%));
            width: var(--w1);
        }
        .b {
            --w2: calc((((10px + 50%) * 2px) + (min(10px, 50%) * 2px)) / 2px);
            width: var(--w2);
        }
        .c {
            --cx: calc(((10px + 50%) * 2px) * 50% / (10px * 10px));
            width: var(--cx);
        }
        .d {
            --neg: calc(((10px + 50%) / (10px * 10px)) * (min(10px, 50%) * 10px));
            width: var(--neg);
        }
        .e {
            --deg: calc(((10px + 50%) * 2deg / 1px + min(10px, 50%) * 2deg / 1px) * 1px / 2deg);
            width: var(--deg);
        }
        .f {
            width: calc(abs((10px + 50%) * 1deg / 1px) / 1deg * 1px);
            height: calc(sign((10px + 50%) * 1deg / 1px) * 10px);
        }
    "#;
    let root = Inherited::root(&env);

    for (cls, prop_name, basis, expected) in [
        ("a", "--w1", 100.0_f32, 60.0_f32),
        ("b", "--w2", 100.0_f32, 70.0_f32),
        ("c", "--cx", 100.0_f32, 60.0_f32),
        ("c", "--cx", 200.0_f32, 220.0_f32),
        ("d", "--neg", 100.0_f32, 60.0_f32),
        ("e", "--deg", 100.0_f32, 70.0_f32),
    ] {
        let tr = resolve_doc(
            css,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &root,
            None,
            &env,
        );
        let serialized = tr.computed_value(prop_name);
        assert_ne!(
            serialized, "0px",
            "`.{cls}` `{prop_name}` should not fall back to initial-value"
        );
        assert!(
            CompiledSheet::parse_css(
                &format!(".check {{ width: {serialized}; }}"),
                CapabilityMatrix::FULL_CASCADE,
            )
            .is_ok(),
            "serialized `{prop_name}` (`{serialized}`) must be valid CSS"
        );
        assert!(
            !tr.properties["width"].invalid_at_computed_value_time,
            "`.{cls}` `width: var({prop_name})` must not trigger IACVT (serialized `{serialized}`)"
        );
        let got = width_px(&tr, basis);
        assert!(
            (got - expected).abs() < 1e-2,
            "`.{cls}` at basis={basis}: expected {expected}px, got {got}px (serialized `{serialized}`)"
        );
    }

    let tr_f = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("f")),
        &root,
        None,
        &env,
    );
    assert!((width_px(&tr_f, 100.0) - 60.0).abs() < 1e-2);
    let fh_px = match tr_f.style.layout.height {
        SizeValue::Length(lp) => lp.resolve_px(100.0),
        other => panic!("expected LengthPercentage height for `.f`, got `{other:?}`"),
    };
    assert!((fh_px - 10.0).abs() < 1e-2);
    assert!(
        CompiledSheet::parse_css(
            &format!(".check {{ height: {}; }}", tr_f.computed_value("height")),
            CapabilityMatrix::FULL_CASCADE,
        )
        .is_ok()
    );

    // 复合非终态量纲在 `abs`/`min`/`max`/`clamp` 内必须被拒绝。
    for bad in [
        "(width: calc(abs(10px * 10px) / 10px))",
        "(width: calc(abs((10px + 50%) * 2px) / 10px))",
        "(width: calc(min(10px * 10px, 20px * 20px) / 10px))",
        "(width: calc(max(10px * 10px, 20px * 20px) / 10px))",
        "(width: calc(clamp(10px * 10px, 15px * 15px, 20px * 20px) / 10px))",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "`@supports {bad}` must be false"
        );
    }
}

#[test]
fn deferred_math_preserves_nan_infinity_and_large_intermediate_px() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --pnan { syntax: "<length-percentage>"; inherits: true; initial-value: 99px; }
        @property --pinf { syntax: "<length-percentage>"; inherits: true; initial-value: 99px; }
        @property --ninf { syntax: "<length-percentage>"; inherits: true; initial-value: 99px; }
        .nan-px {
            width: calc(min(50%, 10px) + (0px / 0));
            text-indent: calc(min(50%, 10px) + (0px / 0));
        }
        .big {
            width: calc(max(50%, 100000000px) / 1000000);
        }
        .nan-pct {
            --pnan: calc(min(50%, 10px) + (0% / 0));
            width: var(--pnan);
            --pinf: calc(min(50%, 10px) + (1px / 0));
            height: var(--pinf);
            --ninf: calc(min(50%, 10px) + (-1px / 0));
            min-width: var(--ninf);
        }
    "#;
    let root = Inherited::root(&env);

    let tr_nan = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("nan-px")),
        &root,
        None,
        &env,
    );
    assert!(
        width_px(&tr_nan, 200.0).abs() < 1e-3,
        "non-negative width with deferred NaN must clamp to 0px, got {}",
        width_px(&tr_nan, 200.0)
    );
    assert!(
        tr_nan.computed_value("text-indent").contains("NaN"),
        "deferred NaN serialization must preserve `NaN`, got `{}`",
        tr_nan.computed_value("text-indent")
    );

    let tr_big = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("big")),
        &root,
        None,
        &env,
    );
    let big_px = width_px(&tr_big, 200.0);
    assert!(
        (big_px - 100.0).abs() < 1e-2,
        "large intermediate px divided back down must yield 100px, got {big_px}px"
    );

    let tr_prop = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("nan-pct")),
        &root,
        None,
        &env,
    );
    assert!(
        tr_prop.computed_value("--pnan").contains("NaN"),
        "`--pnan` must preserve `NaN`, got `{}`",
        tr_prop.computed_value("--pnan")
    );
    assert!(
        width_px(&tr_prop, 200.0).abs() < 1e-3,
        "`width: var(--pnan)` must round-trip `NaN` to 0px, got {}",
        width_px(&tr_prop, 200.0)
    );
    assert!(
        tr_prop.computed_value("--pinf").contains("infinity"),
        "`--pinf` must preserve `infinity`, got `{}`",
        tr_prop.computed_value("--pinf")
    );
    let h_px = match tr_prop.style.layout.height {
        SizeValue::Length(lp) => lp.resolve_px(200.0),
        other => panic!("expected LengthPercentage height, got `{other:?}`"),
    };
    assert!(
        h_px >= (MAX_CSS_PX_VALUE as f32) - 1.0,
        "`height: var(--pinf)` must saturate to MAX_CSS_PX_VALUE, got {h_px}"
    );
    assert!(
        tr_prop.computed_value("--ninf").contains("-infinity"),
        "`--ninf` must preserve `-infinity`, got `{}`",
        tr_prop.computed_value("--ninf")
    );
    let mw_px = match tr_prop.style.layout.min_width {
        SizeValue::Length(lp) => lp.resolve_px(200.0),
        other => panic!("expected LengthPercentage min-width, got `{other:?}`"),
    };
    assert!(
        mw_px.abs() < 1e-3,
        "`min-width: var(--ninf)` must clamp to 0px, got {mw_px}"
    );
}

#[test]
fn relative_color_and_gradient_current_color_inheritance_templates() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --c { syntax: "<color>"; inherits: true; initial-value: black; }
        .p1 {
            font-size: 20px;
            color: rgb(200, 100, 100);
            border-top-color: rgb(from currentcolor calc(r * 1em / 80px) g b);
            outline-color: rgb(from currentcolor r g b / calc(1em / 40px));
            --c: rgb(from currentcolor calc(r * 1em / 80px) g b);
        }
        .c1 {
            font-size: 40px;
            color: rgb(200, 100, 100);
            border-top-color: inherit;
            outline-color: inherit;
            border-bottom-color: var(--c);
        }
        .p2 {
            color-scheme: light;
            color: rgb(255, 0, 0);
            border-top-color: rgb(from color-mix(in srgb, currentcolor 50%, Canvas) r g b);
        }
        .c2 {
            color-scheme: dark;
            color: rgb(0, 255, 0);
            border-top-color: inherit;
        }
        .gp-oklab {
            color: oklch(0.6 0.2 30);
            list-style-image: linear-gradient(in oklab, currentcolor, red);
            background-image: linear-gradient(in oklab, currentcolor, red);
        }
        .ch-oklab {
            color: rgb(0, 0, 255);
            background-image: inherit;
        }
        .gp-srgb {
            color: rgb(255, 0, 0);
            list-style-image: linear-gradient(in srgb, currentcolor, blue);
        }
        .ch-srgb {
            color: oklch(0.6 0.2 30);
        }
        .gp-plain {
            color: rgb(255, 0, 0);
            list-style-image: linear-gradient(currentcolor, blue);
        }
        .ch-plain {
            color: rgb(0, 128, 0);
        }
    "#;
    let root = Inherited::root(&env);

    let p1 = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("p1")),
        &root,
        None,
        &env,
    );
    let c1 = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("c1")),
        &Inherited::from_parent(&p1.style),
        Some(&p1.style),
        &env,
    );
    assert_eq!(
        p1.computed_value("border-top-color"),
        "color(srgb 0.196078 0.392157 0.392157)"
    );
    assert_eq!(
        c1.computed_value("border-top-color"),
        "color(srgb 0.196078 0.392157 0.392157)"
    );
    assert_eq!(
        c1.computed_value("border-bottom-color"),
        "color(srgb 0.196078 0.392157 0.392157)"
    );
    assert_eq!(
        p1.computed_value("outline-color"),
        "color(srgb 0.784314 0.392157 0.392157 / 0.5)"
    );
    assert_eq!(
        c1.computed_value("outline-color"),
        "color(srgb 0.784314 0.392157 0.392157 / 0.5)"
    );

    let p2 = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("p2")),
        &root,
        None,
        &env,
    );
    let c2 = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("c2")),
        &Inherited::from_parent(&p2.style),
        Some(&p2.style),
        &env,
    );
    assert_eq!(
        p2.computed_value("border-top-color"),
        "color(srgb 1 0.5 0.5)"
    );
    assert_eq!(
        c2.computed_value("border-top-color"),
        "color(srgb 0.5 1 0.5)"
    );

    let gp_ok = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("gp-oklab")),
        &root,
        None,
        &env,
    );
    let ch_ok = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("ch-oklab")),
        &Inherited::from_parent(&gp_ok.style),
        Some(&gp_ok.style),
        &env,
    );
    assert_eq!(
        ch_ok.computed_value("list-style-image"),
        "linear-gradient(in oklab, rgb(0, 0, 255), rgb(255, 0, 0))"
    );
    assert_eq!(
        ch_ok.computed_value("background-image"),
        "linear-gradient(in oklab, rgb(0, 0, 255), rgb(255, 0, 0))"
    );

    let gp_sr = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("gp-srgb")),
        &root,
        None,
        &env,
    );
    let ch_sr = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("ch-srgb")),
        &Inherited::from_parent(&gp_sr.style),
        Some(&gp_sr.style),
        &env,
    );
    assert_eq!(
        ch_sr.computed_value("list-style-image"),
        "linear-gradient(in srgb, oklch(0.6 0.2 30), rgb(0, 0, 255))"
    );

    let gp_pl = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("gp-plain")),
        &root,
        None,
        &env,
    );
    let ch_pl = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("ch-plain")),
        &Inherited::from_parent(&gp_pl.style),
        Some(&gp_pl.style),
        &env,
    );
    assert_eq!(
        ch_pl.computed_value("list-style-image"),
        "linear-gradient(rgb(0, 128, 0), rgb(0, 0, 255))"
    );
}

#[test]
fn initial_values_current_display_gate_nan_clamps_and_aspect_ratio() {
    let env = Environment::full_cascade();
    let root = Inherited::root(&env);
    let bare = Resolve::resolve_layers_with_trace(
        &StyleLayers::EMPTY,
        &Facts::standalone(NodeFacts::new("div")),
        &root,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(bare.style.layout.display, DisplayVal::Inline);
    assert_eq!(bare.style.layout.row_gap, GapVal::Normal);
    assert_eq!(bare.style.layout.column_gap, GapVal::Normal);
    assert_eq!(bare.computed_value("display"), "inline");
    assert_eq!(bare.computed_value("row-gap"), "normal");
    assert_eq!(bare.computed_value("column-gap"), "normal");
    assert_eq!(bare.computed_value("background-position-x"), "0%");
    assert_eq!(bare.computed_value("background-position-y"), "0%");
    assert_eq!(bare.computed_value("word-spacing"), "0px");

    let reset = resolve_doc(
        ".x { display: flex; row-gap: 8px; column-gap: 12px; background-position: 10px 20px; word-spacing: 4px; all: initial; }",
        &Facts::standalone(NodeFacts::new("div").with_class("x")),
        &root,
        None,
        &env,
    );
    assert_eq!(reset.style.layout.display, DisplayVal::Inline);
    assert_eq!(reset.computed_value("display"), "inline");
    assert_eq!(reset.computed_value("row-gap"), "normal");
    assert_eq!(reset.computed_value("column-gap"), "normal");
    assert_eq!(reset.computed_value("background-position-x"), "0%");
    assert_eq!(reset.computed_value("background-position-y"), "0%");
    assert_eq!(reset.computed_value("word-spacing"), "0px");

    // `CURRENT` 禁止 `display: initial` / `display: unset` 绕过 S01 `display` 门禁，同时保留 `inherit`。
    assert!(
        CompiledSheet::parse_css(".x { display: initial; }", CapabilityMatrix::CURRENT).is_err()
    );
    assert!(CompiledSheet::parse_css(".x { display: unset; }", CapabilityMatrix::CURRENT).is_err());
    assert!(
        CompiledSheet::parse_css(".x { display: inherit; }", CapabilityMatrix::CURRENT).is_ok()
    );

    // `font-style: oblique calc(NaN * 1deg)` 归零为 `normal`，`±infinity` 分别夹紧到 `±90deg`；
    // `conic-gradient(from calc(NaN * 1deg), ...)` 省略 `from 0deg`。
    let nan_css = r#"
        .nan { font-style: oblique calc(NaN * 1deg); background-image: conic-gradient(from calc(NaN * 1deg), red, blue); }
        .zdiv { font-style: oblique calc(0 / 0 * 1deg); }
        .pinf { font-style: oblique calc(infinity * 1deg); }
        .ninf { font-style: oblique calc(-infinity * 1deg); }
    "#;
    let tr_nan = resolve_doc(
        nan_css,
        &Facts::standalone(NodeFacts::new("div").with_class("nan")),
        &root,
        None,
        &env,
    );
    assert_eq!(tr_nan.style.text.font_style, FontStyleVal::Normal);
    assert_eq!(tr_nan.computed_value("font-style"), "normal");
    assert_eq!(
        tr_nan.computed_value("background-image"),
        "conic-gradient(rgb(255, 0, 0), rgb(0, 0, 255))"
    );
    let tr_zdiv = resolve_doc(
        nan_css,
        &Facts::standalone(NodeFacts::new("div").with_class("zdiv")),
        &root,
        None,
        &env,
    );
    assert_eq!(tr_zdiv.computed_value("font-style"), "normal");
    let tr_pinf = resolve_doc(
        nan_css,
        &Facts::standalone(NodeFacts::new("div").with_class("pinf")),
        &root,
        None,
        &env,
    );
    assert_eq!(tr_pinf.computed_value("font-style"), "oblique 90deg");
    let tr_ninf = resolve_doc(
        nan_css,
        &Facts::standalone(NodeFacts::new("div").with_class("ninf")),
        &root,
        None,
        &env,
    );
    assert_eq!(tr_ninf.computed_value("font-style"), "oblique -90deg");

    // `aspect-ratio` 禁止 `auto` 插入 `<ratio>` 内部。
    assert_eq!(
        CapabilityMatrix::FULL_CASCADE.evaluate_supports_css("(aspect-ratio: 16 auto / 9)"),
        Ok(false)
    );
    assert_eq!(
        CapabilityMatrix::FULL_CASCADE.evaluate_supports_css("(aspect-ratio: 16 / auto 9)"),
        Ok(false)
    );
    assert_eq!(
        CapabilityMatrix::FULL_CASCADE.evaluate_supports_css("(aspect-ratio: auto 16 / 9)"),
        Ok(true)
    );
    assert_eq!(
        CapabilityMatrix::FULL_CASCADE.evaluate_supports_css("(aspect-ratio: 16 / 9 auto)"),
        Ok(true)
    );
}

#[test]
fn legacy_typed_inline_decls_lower_honestly_without_silent_drops() {
    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("view"));
    let root = Inherited::root(&env);

    let inline = [
        InlineDecl::new(Property::PaddingTop, StyleValue::Points(8)),
        InlineDecl::new(
            Property::PaddingX,
            StyleValue::Token(TokenId::Spacing(SpacingToken::Step4)),
        ),
        InlineDecl::new(Property::Display, StyleValue::Display(Display::Flex)),
        InlineDecl::new(Property::FlexGrow, StyleValue::Grow),
        InlineDecl::new(Property::FlexShrink, StyleValue::Shrink),
        InlineDecl::new(Property::Width, StyleValue::Length(Length::percent(50.0))),
        InlineDecl::new(Property::Gap, StyleValue::Points(12)),
        InlineDecl::new(
            Property::BorderStyle,
            StyleValue::BorderStyle(BorderStyle::Solid),
        ),
        InlineDecl::new(Property::BorderWidth, StyleValue::Points(2)),
        InlineDecl::new(Property::Radius, StyleValue::Radius(RadiusValue::Full)),
        InlineDecl::new(
            Property::Background,
            StyleValue::Color(Color::Literal([10, 20, 30, 255])),
        ),
        InlineDecl::new(
            Property::TextColor,
            StyleValue::Color(Color::Token(ColorToken::Foreground)),
        ),
        InlineDecl::parse_css("object-position: left bottom", CapabilityMatrix::CURRENT)
            .unwrap()
            .remove(0),
        InlineDecl::new(
            Property::Cursor,
            StyleValue::Cursor(Cursor::ResizeHorizontal),
        ),
        InlineDecl::new(
            Property::Container,
            StyleValue::Container(ContainerType::InlineSize),
        ),
        InlineDecl::new(
            Property::Shadow,
            StyleValue::Token(TokenId::Shadow(ShadowToken::Small)),
        ),
        InlineDecl::new(
            Property::Transform,
            StyleValue::Transform(PaintTransform::rotate(45.0)),
        ),
        InlineDecl::new(
            Property::Transition,
            StyleValue::Transition(Transition::FAST),
        ),
        InlineDecl::new(
            Property::Animation,
            StyleValue::Animation(LoopAnimation::Spin),
        ),
    ];
    let layers = StyleLayers {
        inline: &inline,
        ..StyleLayers::EMPTY
    };
    let tr = Resolve::resolve_layers_with_trace(&layers, &facts, &root, None, &env).unwrap();
    assert_eq!(
        tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(8))
    );
    assert_eq!(
        tr.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    assert_eq!(
        tr.style.layout.padding.right,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    assert_eq!(tr.style.layout.display, DisplayVal::Flex);
    assert_eq!(tr.computed_value("flex-grow"), "1");
    assert_eq!(tr.computed_value("flex-shrink"), "0");
    assert_eq!(tr.computed_value("flex-basis"), "0px");
    assert_eq!(tr.computed_value("width"), "50%");
    assert_eq!(tr.computed_value("row-gap"), "12px");
    assert_eq!(tr.computed_value("column-gap"), "12px");
    assert_eq!(tr.computed_value("border-top-width"), "2px");
    assert_eq!(tr.computed_value("background-color"), "rgb(10, 20, 30)");
    assert_eq!(tr.computed_value("object-position"), "0% 100%");
    assert_eq!(tr.computed_value("cursor"), "col-resize");
    assert_eq!(tr.computed_value("container-type"), "inline-size");
    assert_ne!(tr.computed_value("box-shadow"), "none");
    assert_eq!(tr.computed_value("transition-duration"), "0.1s");
    assert_eq!(tr.computed_value("animation-name"), "spin");

    // `Color::Token` 降级为 `light-dark(...)`，在 `env == Light` 时也能自动跟随元素级 `color-scheme: dark`，
    // 且在 `color-scheme: light dark` 下随 `env.color_scheme` 切换。
    let dark_scheme_sheet = CompiledSheet::parse_css(
        ".dark-card { color-scheme: dark; } .auto-card { color-scheme: light dark; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let token_inline = [InlineDecl::new(
        Property::TextColor,
        StyleValue::Color(Color::Token(ColorToken::Foreground)),
    )];
    let light_full = Environment::full_cascade();
    let elem_dark_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&dark_scheme_sheet],
            inline: &token_inline,
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("dark-card")),
        &Inherited::root(&light_full),
        None,
        &light_full,
    )
    .unwrap();
    assert_ne!(
        elem_dark_tr.computed_value("color"),
        tr.computed_value("color"),
        "theme color token must obey element-level color-scheme: dark even when env is light"
    );

    let dark_env = Environment {
        color_scheme: ColorSchemePref::Dark,
        direction: CascadeDirection::Rtl,
        ..Environment::full_cascade()
    };
    let auto_dark_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&dark_scheme_sheet],
            inline: &token_inline,
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("auto-card")),
        &Inherited::root(&dark_env),
        None,
        &dark_env,
    )
    .unwrap();
    assert_eq!(
        auto_dark_tr.computed_value("color"),
        elem_dark_tr.computed_value("color"),
        "theme color token with color-scheme: light dark must switch to dark under dark env"
    );

    // `!important` 遗留 inline 声明压过普通 author 规则。
    let author = CompiledSheet::parse_css(
        ".box { padding-top: 24px !important; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let imp_inline =
        [InlineDecl::new(Property::PaddingTop, StyleValue::Points(6)).with_important(true)];
    let imp_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&author],
            inline: &imp_inline,
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("box")),
        &root,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(imp_tr.computed_value("padding-top"), "6px");

    // 无独立 CSS 属性对应项（`OutlineRadius` / `MirrorInRtl` / `ObjectPositionX` / `ObjectPositionY`）
    // 与类型不匹配声明均显式返回 `UnsupportedInlineDecl`，绝不静默丢弃或误覆盖 `transform` / `object-position`。
    for bad in [
        InlineDecl::new(Property::OutlineRadius, StyleValue::Points(4)),
        InlineDecl::new(Property::MirrorInRtl, StyleValue::MirrorInRtl),
        InlineDecl::new(
            Property::ObjectPositionX,
            StyleValue::ImageAlignX(ImageAlignX::Left),
        ),
        InlineDecl::new(
            Property::ObjectPositionY,
            StyleValue::ImageAlignY(ImageAlignY::End),
        ),
        InlineDecl::new(Property::PaddingTop, StyleValue::Row),
    ] {
        assert!(
            matches!(
                Resolve::resolve_layers(
                    &StyleLayers {
                        inline: &[bad],
                        ..StyleLayers::EMPTY
                    },
                    &facts,
                    &root,
                    None,
                    &env,
                ),
                Err(ResolveError::UnsupportedInlineDecl { .. })
            ),
            "unsupported legacy inline declaration must fail explicitly"
        );
    }
}

#[test]
fn container_orientation_and_aspect_ratio_queries_match_size_containers() {
    let env = Environment::full_cascade();
    let css = r#"
        @container (orientation: portrait) { .x { color: rgb(1, 2, 3); } }
        @container (orientation: landscape) { .x { background-color: rgb(4, 5, 6); } }
        @container (aspect-ratio > 1) { .x { outline-color: rgb(7, 8, 9); } }
        @container (min-aspect-ratio: 3 / 2) { .x { z-index: 15; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    // 1. `Size` 容器（100x300 -> portrait, aspect-ratio = 1/3 <= 1）。
    let mut tree_p = ElementTree::new();
    let mut p_node = NodeFacts::new("div");
    p_node.container_type = ContainerTypeFact::Size;
    p_node.container_size = Some((FixedPx::from_px_i32(100), FixedPx::from_px_i32(300)));
    let parent_p = tree_p.add_node(None, p_node).unwrap();
    let child_p = tree_p
        .add_node(Some(parent_p), NodeFacts::new("div").with_class("x"))
        .unwrap();
    let tr_p = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::new(tree_p), child_p),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_p.computed_value("color"), "rgb(1, 2, 3)");
    assert_eq!(tr_p.computed_value("background-color"), "rgba(0, 0, 0, 0)");
    assert_eq!(tr_p.computed_value("outline-color"), "rgb(1, 2, 3)");
    assert_eq!(tr_p.computed_value("z-index"), "auto");

    // 2. `Size` 容器（300x200 -> landscape, aspect-ratio = 3/2 > 1 且 >= 3/2）。
    let mut tree_l = ElementTree::new();
    let mut l_node = NodeFacts::new("div");
    l_node.container_type = ContainerTypeFact::Size;
    l_node.container_size = Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200)));
    let parent_l = tree_l.add_node(None, l_node).unwrap();
    let child_l = tree_l
        .add_node(Some(parent_l), NodeFacts::new("div").with_class("x"))
        .unwrap();
    let tr_l = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::new(tree_l), child_l),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_l.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(tr_l.computed_value("background-color"), "rgb(4, 5, 6)");
    assert_eq!(tr_l.computed_value("outline-color"), "rgb(7, 8, 9)");
    assert_eq!(tr_l.computed_value("z-index"), "15");

    // 3. `InlineSize` 容器不能响应 `orientation` / `aspect-ratio`。
    let mut tree_i = ElementTree::new();
    let mut i_node = NodeFacts::new("div");
    i_node.container_type = ContainerTypeFact::InlineSize;
    i_node.container_size = Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200)));
    let parent_i = tree_i.add_node(None, i_node).unwrap();
    let child_i = tree_i
        .add_node(Some(parent_i), NodeFacts::new("div").with_class("x"))
        .unwrap();
    let tr_i = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::new(tree_i), child_i),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_i.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(tr_i.computed_value("background-color"), "rgba(0, 0, 0, 0)");
    assert_eq!(tr_i.computed_value("z-index"), "auto");

    // 4. `CURRENT` 剖面拒绝 `orientation` / `aspect-ratio` 容器查询。
    assert!(CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).is_err());
}

#[test]
fn outline_style_hidden_rejected_in_supports_literal_and_var() {
    let env = Environment::full_cascade();
    let root = Inherited::root(&env);
    let box_facts = Facts::standalone(NodeFacts::new("div").with_class("box"));

    // `@supports` 精确区分 `outline-style`（允许 `auto`、禁止 `hidden`）与 `border-*-style`（允许 `hidden`、禁止 `auto`）。
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(outline-style: hidden)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(outline: 4px hidden blue)")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(outline-style: auto)")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(outline: 4px auto blue)")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(border-top-style: hidden)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(border-top-style: auto)")
            .unwrap()
    );

    // 字面量非法声明在解析/校验期丢弃，不覆盖先前合法声明。
    let tr_lit = resolve_doc(
        ".box { outline-style: solid; outline-style: hidden; }",
        &box_facts,
        &root,
        None,
        &env,
    );
    assert_eq!(tr_lit.computed_value("outline-style"), "solid");

    let tr_sh = resolve_doc(
        ".box { outline: 2px solid red; outline: 4px hidden blue; }",
        &box_facts,
        &root,
        None,
        &env,
    );
    assert_eq!(tr_sh.computed_value("outline-style"), "solid");
    assert_eq!(tr_sh.computed_value("outline-width"), "2px");
    assert_eq!(tr_sh.computed_value("outline-color"), "rgb(255, 0, 0)");

    // 经 `var()` 注入 `hidden` 触发计算值阶段失效（IACVT -> `none`）。
    let tr_var = resolve_doc(
        ".box { --s: hidden; outline-style: solid; outline-style: var(--s); }",
        &box_facts,
        &root,
        None,
        &env,
    );
    assert_eq!(tr_var.computed_value("outline-style"), "none");
    assert!(tr_var.properties["outline-style"].invalid_at_computed_value_time);

    let tr_sh_var = resolve_doc(
        ".box { --o: 4px hidden blue; outline: 2px solid red; outline: var(--o); }",
        &box_facts,
        &root,
        None,
        &env,
    );
    assert_eq!(tr_sh_var.computed_value("outline-style"), "none");
    assert!(tr_sh_var.properties["outline-style"].invalid_at_computed_value_time);
}

#[test]
fn percentage_mixing_math_across_line_height_font_size_stroke_width_and_deferred_lp() {
    let env = Environment::full_cascade();
    let root = Inherited::root(&env);
    let box_facts = Facts::standalone(NodeFacts::new("div").with_class("box"));

    // 1. `line-height` / `font-size` / `stroke-width` / 延迟 `<length-percentage>` 均通过 `@supports`。
    for cond in [
        "(line-height: calc((10px + 20%) / 1px))",
        "(line-height: calc(50% / 10px))",
        "(line-height: round((10px + 20%) / 1px))",
        "(line-height: sign(20% - 10px))",
        "(line-height: sin((10px + 20%) / 1px))",
        "(font-size: calc(10px + sin((10px + 20%) / 1px) * 10px))",
        "(width: calc(10px + sin((10px + 20%) / 1px) * 10px))",
        "(padding-top: calc(10px + pow((10px + 20%) / 10px, 2) * 1px))",
        "(width: calc(10px + sqrt((10px + 20%) / 10px) * 10px))",
        "(width: calc(10px + exp(sign(20% - 10px)) * 10px))",
        "(width: calc(10px + log((10px + 20%) / 10px, 10) * 10px))",
        "(width: calc(10px + (asin(sign(20% - 10px)) / 1deg) * 1px))",
        "(stroke-width: calc((10px + 20%) / 1px))",
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(cond)
                .unwrap(),
            "`{cond}` must be accepted"
        );
    }

    // 2. 反向守卫：纯 `<length>` / `<number>|<percentage>` 冲突 / `z-index` / `font-size` 无单位标量保持拒绝。
    for bad in [
        "(border-top-width: calc((10px + 20%) / 1px * 1px))",
        "(outline-offset: calc(10px * (50% / 1%)))",
        "(opacity: calc(50% + 0.5))",
        "(z-index: calc(50% / 10px))",
        "(z-index: calc(50% / 1%))",
        "(font-size: calc((10px + 20%) / 1px))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(bad)
                .unwrap(),
            "`{bad}` must be rejected"
        );
    }

    // 3. `line-height` 与 `font-size` 字面量与 `var()` 双路径均不发生假 IACVT，求值精确。
    let lh_cases = [
        ("calc((10px + 20%) / 1px)", 20.0_f64, 14.0_f64),
        ("calc(50% / 10px)", 20.0_f64, 1.0_f64),
        ("round((10px + 20%) / 1px)", 20.0_f64, 14.0_f64),
        ("sign(20% - 10px)", 100.0_f64, 1.0_f64),
        ("sin((10px + 20%) / 1px)", 20.0_f64, 14.0_f64.sin()),
    ];
    for (expr, fs, expected_num) in lh_cases {
        let lit_css = format!(".box {{ font-size: {fs}px; line-height: {expr}; }}");
        let var_css =
            format!(".box {{ font-size: {fs}px; --lh: {expr}; line-height: var(--lh); }}");
        for css in [lit_css, var_css] {
            let tr = resolve_doc(&css, &box_facts, &root, None, &env);
            assert!(
                !tr.properties["line-height"].invalid_at_computed_value_time,
                "`{css}` must not trigger IACVT"
            );
            let expected_px = expected_num.max(0.0) * fs;
            let got_px: f64 = tr
                .computed_value("line-height")
                .trim_end_matches("px")
                .parse()
                .expect("numeric px line-height");
            assert!(
                (got_px - expected_px).abs() < 0.05,
                "`{css}`: expected {expected_px}px, got {got_px}px"
            );
        }
    }

    let fs_lit = resolve_doc(
        ".box { font-size: calc(10px + sin((10px + 20%) / 1px) * 10px); }",
        &box_facts,
        &root,
        None,
        &env,
    );
    let fs_var = resolve_doc(
        ".box { --fs: calc(10px + sin((10px + 20%) / 1px) * 10px); font-size: var(--fs); }",
        &box_facts,
        &root,
        None,
        &env,
    );
    assert!(!fs_lit.properties["font-size"].invalid_at_computed_value_time);
    assert!(!fs_var.properties["font-size"].invalid_at_computed_value_time);
    let expected_fs = 10.0 + (10.0 + 0.2 * 16.0_f64).sin() * 10.0;
    assert!((fs_lit.style.text.font_size.to_f64_px() - expected_fs).abs() < 0.05);
    assert_eq!(
        fs_lit.computed_value("font-size"),
        fs_var.computed_value("font-size")
    );

    // 4. 延迟 `<length-percentage>`（`width`、`padding-top`）与 `stroke-width` 完整求值且序列化合法。
    let tr_def = resolve_doc(
        r#"
        .box {
            width: calc(10px + sin((10px + 20%) / 1px) * 10px);
            height: calc(10px + (asin(sign(20% - 10px)) / 1deg) * 1px);
            min-width: calc(10px + pow((10px + 20%) / 10px, 2) * 1px);
            max-width: calc(10px + sqrt((10px + 20%) / 10px) * 10px);
            padding-top: calc(10px + exp(sign(20% - 10px)) * 10px);
            padding-bottom: calc(10px + log((10px + 20%) / 10px, 10) * 10px);
            stroke-width: calc((10px + 20%) / 1px);
        }
        "#,
        &box_facts,
        &root,
        None,
        &env,
    );
    let basis = 200.0_f32;
    let w_expected = (10.0 + 50.0_f64.sin() * 10.0) as f32;
    assert!((width_px(&tr_def, basis) - w_expected).abs() < 0.05);
    let h_px = match tr_def.style.layout.height {
        SizeValue::Length(lp) => lp.resolve_px(basis),
        other => panic!("expected LengthPercentage height, got `{other:?}`"),
    };
    assert!((h_px - 100.0).abs() < 0.05);
    let min_w = match tr_def.style.layout.min_width {
        SizeValue::Length(lp) => lp.resolve_px(basis),
        other => panic!("expected LengthPercentage min-width, got `{other:?}`"),
    };
    assert!((min_w - 35.0).abs() < 0.05);
    let max_w = match tr_def.style.layout.max_width {
        SizeValue::Length(lp) => lp.resolve_px(basis),
        other => panic!("expected LengthPercentage max-width, got `{other:?}`"),
    };
    assert!((max_w - (10.0 + 5.0_f32.sqrt() * 10.0)).abs() < 0.05);
    assert!(
        (tr_def.style.layout.padding.top.resolve_px(basis) - (10.0 + 1.0_f32.exp() * 10.0)).abs()
            < 0.05
    );
    assert!(
        (tr_def.style.layout.padding.bottom.resolve_px(basis) - (10.0 + 5.0_f32.log10() * 10.0))
            .abs()
            < 0.05
    );
    assert!((tr_def.style.paint.stroke_width.resolve_px(basis) - 50.0).abs() < 0.05);
    // 延迟 `asin` 序列化为有效 CSS（可重新解析并通过校验）。
    let h_css = tr_def.computed_value("height");
    assert!(
        CompiledSheet::parse_css(
            &format!(".check {{ height: {h_css}; }}"),
            CapabilityMatrix::FULL_CASCADE,
        )
        .is_ok(),
        "serialized deferred trig height `{h_css}` must be valid CSS"
    );

    // 5. 经 `var()` 注入 `z-index: calc(50% / 1%)` 触发 IACVT。
    let tr_bad_z = resolve_doc(
        ".box { --z: calc(50% / 1%); z-index: 5; z-index: var(--z); }",
        &box_facts,
        &root,
        None,
        &env,
    );
    assert_eq!(tr_bad_z.computed_value("z-index"), "auto");
    assert!(tr_bad_z.properties["z-index"].invalid_at_computed_value_time);
}

#[test]
fn post_var_capability_matrix_current_enforces_iacvt_without_blocking_valid_s01() {
    let mut theme = ThemeVars::new();
    theme.insert("--spacing", "0.25rem").unwrap();
    theme.insert("--color-red-500", "rgb(239, 68, 68)").unwrap();
    theme
        .insert("--animate-spin", "spin 1s linear infinite")
        .unwrap();
    theme
        .insert(
            "--animate-pulse",
            "pulse 2s cubic-bezier(0.4, 0, 0.6, 1) infinite",
        )
        .unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::new()
    };
    let root = Inherited::root(&env);
    let box_facts = Facts::standalone(NodeFacts::new("div").with_class("box"));

    // 1. 简写经 `var()` 偷渡非 S01 能力 -> 全部分量原子 IACVT。
    for (css, check_prop) in [
        (
            ".box { --b: 1px dashed red; border: 2px solid green; border: var(--b); }",
            "border-top-style",
        ),
        (
            ".box { --s: dashed; border-style: solid; border-style: var(--s); }",
            "border-top-style",
        ),
        (
            ".box { --s: solid none; border-style: solid; border-style: var(--s); }",
            "border-bottom-style",
        ),
        (
            ".box { --c: red blue; border-color: green; border-color: var(--c); }",
            "border-top-color",
        ),
        (
            ".box { --r: 8px / 4px; border-radius: 2px; border-radius: var(--r); }",
            "border-top-left-radius",
        ),
        (
            ".box { --o: 2px dotted blue; outline: 1px solid red; outline: var(--o); }",
            "outline-style",
        ),
        (
            ".box { --o: auto; outline: 1px solid red; outline: var(--o); }",
            "outline-style",
        ),
        (
            ".box { --bg: linear-gradient(red, blue); background: green; background: var(--bg); }",
            "background-image",
        ),
        (
            ".box { --animate-spin: bounce 1s infinite; animation: var(--animate-spin); }",
            "animation-name",
        ),
        (
            ".box { --animate-spin: spin 1s steps(4) infinite; animation: var(--animate-spin); }",
            "animation-timing-function",
        ),
        (
            ".box { --animate-spin: spin 1s linear 2; animation: var(--animate-spin); }",
            "animation-iteration-count",
        ),
        (
            ".box { --animate-spin: spin 1s 200ms linear infinite; animation: var(--animate-spin); }",
            "animation-delay",
        ),
        (
            ".box { --tr: opacity 150ms steps(4); transition: var(--tr); }",
            "transition-timing-function",
        ),
        (
            ".box { --tr: width 150ms ease; transition: var(--tr); }",
            "transition-property",
        ),
    ] {
        let tr = resolve_doc(css, &box_facts, &root, None, &env);
        assert!(
            tr.properties[check_prop].invalid_at_computed_value_time,
            "CURRENT must mark smuggled shorthand `{css}` as IACVT on `{check_prop}` (got `{}`)",
            tr.computed_value(check_prop)
        );
    }

    // 2. 长手经 `var()` 偷渡非 S01 值 -> IACVT。
    for (css, check_prop) in [
        (
            ".box { --d: inline-flex; display: flex; display: var(--d); }",
            "display",
        ),
        (
            ".box { --d: inline; display: flex; display: var(--d); }",
            "display",
        ),
        (
            ".box { --d: initial; display: flex; display: var(--d); }",
            "display",
        ),
        (
            ".box { --d: unset; display: flex; display: var(--d); }",
            "display",
        ),
        (
            ".box { --p: sticky; position: relative; position: var(--p); }",
            "position",
        ),
        (
            ".box { --s: dotted; outline-style: solid; outline-style: var(--s); }",
            "outline-style",
        ),
        (
            ".box { --w: 10cqw; width: 100px; width: var(--w); }",
            "width",
        ),
        (
            ".box { --sh: 1px 1px red, 2px 2px blue; box-shadow: var(--sh); }",
            "box-shadow",
        ),
        (
            ".box { --t: skewX(10deg); transform: var(--t); }",
            "transform",
        ),
    ] {
        let tr = resolve_doc(css, &box_facts, &root, None, &env);
        assert!(
            tr.properties[check_prop].invalid_at_computed_value_time,
            "CURRENT must mark smuggled longhand `{css}` as IACVT on `{check_prop}` (got `{}`)",
            tr.computed_value(check_prop)
        );
    }

    // 3. 合法 S01 `var()` 与 Tailwind 常用组合在 `CURRENT` 下继续全部通过。
    let tr_ok = resolve_doc(
        r#"
        .box {
            --b: 1px solid rgb(255, 0, 0);
            --tw-border-style: solid;
            --tw-outline-style: solid;
            --d: flex;
            border: var(--b);
            border-style: var(--tw-border-style);
            outline-style: var(--tw-outline-style);
            animation: var(--animate-spin);
            padding-top: calc(var(--spacing) * 4);
            background-color: color-mix(in oklab, var(--color-red-500) 50%, transparent);
            display: var(--d);
        }
        "#,
        &box_facts,
        &root,
        None,
        &env,
    );
    for prop in [
        "border-top-style",
        "outline-style",
        "animation-name",
        "padding-top",
        "background-color",
        "display",
    ] {
        assert!(
            !tr_ok.properties[prop].invalid_at_computed_value_time,
            "valid S01 var() `{prop}` must not trigger IACVT"
        );
    }
    assert_eq!(tr_ok.computed_value("border-top-style"), "solid");
    assert_eq!(tr_ok.computed_value("outline-style"), "solid");
    assert_eq!(tr_ok.computed_value("animation-name"), "spin");
    assert_eq!(tr_ok.computed_value("padding-top"), "16px");
    assert_eq!(tr_ok.computed_value("display"), "flex");

    let tr_pulse = resolve_doc(
        ".box { animation: var(--animate-pulse); }",
        &box_facts,
        &root,
        None,
        &env,
    );
    assert!(!tr_pulse.properties["animation-name"].invalid_at_computed_value_time);
    assert_eq!(tr_pulse.computed_value("animation-name"), "pulse");
}

#[test]
fn exact_media_range_comparison_preserves_sub_micro_inequalities() {
    let env = Environment {
        viewport_width: FixedPx::from_px_i32(100),
        ..Environment::full_cascade()
    };
    let root = Inherited::root(&env);
    let box_facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let tr = resolve_doc(
        r#"
        @media (width < 100.0000001px) { .box { color: rgb(1, 2, 3); } }
        @media (width > 99.9999999px) { .box { background-color: rgb(4, 5, 6); } }
        "#,
        &box_facts,
        &root,
        None,
        &env,
    );
    assert_eq!(tr.computed_value("color"), "rgb(1, 2, 3)");
    assert_eq!(tr.computed_value("background-color"), "rgb(4, 5, 6)");
}

#[test]
fn element_tree_add_node_returns_err_on_out_of_bounds_parent_and_resolve_never_panics() {
    let mut other_tree = ElementTree::new();
    let _first = other_tree.add_node(None, NodeFacts::new("div")).unwrap();
    let second = other_tree.add_node(None, NodeFacts::new("div")).unwrap();

    let mut target_tree = ElementTree::new();
    let err = target_tree
        .add_node(Some(second), NodeFacts::new("span"))
        .unwrap_err();
    assert_eq!(
        err,
        ElementTreeError::ParentOutOfBounds {
            parent: second,
            len: 0,
        }
    );
    assert!(target_tree.is_empty());

    // 越界 `NodeId` 传入 `Facts::in_tree` 时，解析器必须安全返回默认样式且绝不 panic。
    let env = Environment::full_cascade();
    let sheet = CompiledSheet::parse_css(
        r#"
        div > span:has(.a) { color: red; }
        @container (width > 10px) { .x { padding-top: 8px; } }
        .x { content: attr(data-v, "fb"); }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let facts = Facts::in_tree(Arc::new(target_tree), second);
    let tr =
        Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(&env), None, &env)
            .unwrap();
    assert_eq!(tr.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(tr.computed_value("padding-top"), "0px");
}

#[test]
fn dos_hardening_deep_layer_and_long_custom_prop_chains() {
    let env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let inherited = Inherited::root(&env);
    // 1. 迭代 `@layer` 排名表处理 50,000 段点分层不栈溢出，同时解析器在超过字节上限时显式拒绝，
    // 而上限以内的深层点分 `@layer`（500 段，999 字节）正常解析求值。
    let deep_50k_layer = std::iter::repeat_n("a", 50_000)
        .collect::<Vec<_>>()
        .join(".");
    let rank_table =
        super::sheet::LayerRankTable::from_layer_order(std::slice::from_ref(&deep_50k_layer));
    assert_eq!(
        rank_table.rank_for(Some(&deep_50k_layer), super::Importance::Normal),
        0
    );
    let oversized_css = format!("@layer {deep_50k_layer} {{ .box {{ width: 12px; }} }}");
    assert!(
        CompiledSheet::parse_css(&oversized_css, env.capability).is_err(),
        "layer qualified name above MAX_LAYER_NAME_BYTES must be rejected at parse time"
    );
    let bounded_deep_layer = std::iter::repeat_n("a", 500).collect::<Vec<_>>().join(".");
    let css_layer = format!("@layer {bounded_deep_layer} {{ .box {{ width: 12px; }} }}");
    let tr_layer = resolve_doc(&css_layer, &facts, &inherited, None, &env);
    assert_eq!(
        tr_layer.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(12)))
    );

    // 2. 2,000 跳线性自定义属性链在 O(V + E) 工作表下线性完成（且不受深度截断误伤正常长链或下游重算）。
    let mut decls = String::from(".box { --p2000: 16px; ");
    for i in (0..2000).rev() {
        decls.push_str(&format!("--p{i}: var(--p{}); ", i + 1));
    }
    decls.push_str("width: var(--p0); }");
    let tr_chain = resolve_doc(&decls, &facts, &inherited, None, &env);
    assert_eq!(
        tr_chain.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(16)))
    );

    // 3. 含延迟字体相对根的下游长链经 `re_reduce_dirty_set` 单遍反向邻接 BFS 线性收敛。
    let mut em_css = String::from(
        "@property --root-em { syntax: \"<length>\"; inherits: false; initial-value: 0px; }\n\
         .box { font-size: 20px; --root-em: 2em; --d0: var(--root-em); ",
    );
    for i in 1..400 {
        em_css.push_str(&format!("--d{i}: var(--d{}); ", i - 1));
    }
    em_css.push_str("width: var(--d399); }");
    let tr_em_chain = resolve_doc(&em_css, &facts, &inherited, None, &env);
    assert_eq!(
        tr_em_chain.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(40)))
    );
}
