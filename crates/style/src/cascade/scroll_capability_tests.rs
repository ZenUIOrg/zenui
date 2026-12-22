//! 滚动行为、滚动吸附、滚动边距与滚动条样式扩展的级联、能力矩阵与动效回归测试。

use super::Resolve;
use super::animate::{
    AnimCategoryFlags, AnimatableProp, anim_category, apply_inherited_animation_deltas,
    interpolate_property_into, resync_animated_current_color,
};
use super::capability::{CapabilityMatrix, CapabilityStatus};
use super::computed::{
    ComputedStyle, Inherited, OverscrollVal, ScrollBehaviorVal, ScrollSnapAlignAxis,
    ScrollSnapAlignVal, ScrollSnapAxis, ScrollSnapStopVal, ScrollSnapStrictness, ScrollSnapTypeVal,
    ScrollbarGutterVal,
};
use super::facts::{Environment, Facts, NodeFacts};
use super::property::{PropertyId, StandardProperty};
use super::sheet::{CompiledSheet, StyleLayers};
use super::types::{
    CascadeDirection, ColorRgba, FixedPercent, FixedPx, ForcedColorsPref, LengthPercentage,
    LengthPercentageOrAuto,
};
use super::written::WrittenProperties;

fn resolve_css(css: &str, env: &Environment) -> ComputedStyle {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT)
        .unwrap_or_else(|e| panic!("CURRENT must accept `{css}`: {e}"));
    Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("x")),
        &Inherited::root(env),
        None,
        env,
    )
    .expect("resolve")
    .style
}

#[test]
fn scroll_extensions_zero_s06_deferred_and_fail_closed_validation() {
    // 1. 确认全矩阵已无任何 `Deferred("S06")` 残留，且 `ComputedStyle` 维持紧凑预算。
    assert!(std::mem::size_of::<ComputedStyle>() <= 1024);
    for prop in StandardProperty::ALL {
        let status = CapabilityMatrix::CURRENT.property_status(PropertyId::Standard(*prop));
        assert!(
            !matches!(status, CapabilityStatus::Deferred { step: "S06", .. }),
            "`{}` must no longer be Deferred(S06), got {status:?}",
            prop.css_name()
        );
    }

    // 2. 全部 33 项滚动扩展属性均被 CURRENT 放行并准确落盘强类型字段。
    let ok_css = ".x { \
        scroll-snap-type: y mandatory; \
        scroll-snap-align: start center; \
        scroll-snap-stop: always; \
        scroll-margin: 4px 8px 12px -6px; \
        scroll-padding: 10px 20% auto 5px; \
        scrollbar-color: rgb(255, 0, 0) rgb(0, 0, 255); \
        scrollbar-gutter: both-edges stable; \
        overscroll-behavior: contain none; \
        scroll-behavior: smooth; \
    }";
    let env = Environment::default();
    let st = resolve_css(ok_css, &env);
    assert_eq!(
        st.props.scroll_snap_type,
        ScrollSnapTypeVal {
            axis: ScrollSnapAxis::Y,
            strictness: ScrollSnapStrictness::Mandatory,
        }
    );
    assert_eq!(
        st.props.scroll_snap_align,
        ScrollSnapAlignVal {
            block: ScrollSnapAlignAxis::Start,
            inline: ScrollSnapAlignAxis::Center,
        }
    );
    assert_eq!(st.props.scroll_snap_stop, ScrollSnapStopVal::Always);
    assert_eq!(st.props.scroll_margin.top, FixedPx::from_px_i32(4));
    assert_eq!(st.props.scroll_margin.right, FixedPx::from_px_i32(8));
    assert_eq!(st.props.scroll_margin.bottom, FixedPx::from_px_i32(12));
    assert_eq!(st.props.scroll_margin.left, FixedPx::from_px_i32(-6));
    assert_eq!(
        st.props.scroll_padding.top,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(10)))
    );
    assert_eq!(
        st.props.scroll_padding.right,
        LengthPercentageOrAuto::Value(LengthPercentage::Percent(FixedPercent::from_f64_percent(
            20.0
        )))
    );
    assert_eq!(st.props.scroll_padding.bottom, LengthPercentageOrAuto::Auto);
    assert_eq!(
        st.props.scroll_padding.left,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(5)))
    );
    assert_eq!(
        st.props.scrollbar_color,
        Some((ColorRgba([255, 0, 0, 255]), ColorRgba([0, 0, 255, 255])))
    );
    assert_eq!(
        st.props.scrollbar_gutter,
        ScrollbarGutterVal::StableBothEdges
    );
    assert_eq!(st.layout.overscroll_x, OverscrollVal::Contain);
    assert_eq!(st.layout.overscroll_y, OverscrollVal::None);
    assert_eq!(st.props.scroll_behavior, ScrollBehaviorVal::Smooth);

    // 3. 非法值在 CURRENT 中闭默认拒绝为 Unsupported。
    for bad in [
        "scroll-snap-type: z",
        "scroll-snap-type: mandatory",
        "scroll-snap-align: top",
        "scroll-snap-stop: never",
        "scroll-margin: 10%",
        "scroll-margin-top: auto",
        "scroll-padding-top: -4px",
        "scrollbar-color: red",
        "scrollbar-gutter: both-edges",
        "scrollbar-gutter: auto var(--g)",
        "overscroll-behavior: block",
        "scroll-behavior: instant",
    ] {
        let err = CompiledSheet::parse_css(&format!(".x {{ {bad}; }}"), CapabilityMatrix::CURRENT)
            .expect_err(&format!("invalid `{bad}` must fail closed"));
        assert!(
            matches!(
                err,
                crate::cascade::SheetParseError::Capability(ref cap)
                    if matches!(cap.status, CapabilityStatus::Unsupported { .. })
            ),
            "invalid `{bad}` must fail with CapabilityStatus::Unsupported, got: {err:?}"
        );
    }
}

#[test]
fn scroll_extensions_logical_rtl_inherit_forced_colors_and_animation() {
    let env = Environment::default();
    let rtl_css = ".x { \
        direction: rtl; \
        scroll-margin-inline: 10px 20px; \
        scroll-padding-inline-start: 15px; \
        scroll-padding-block-end: 25px; \
        overscroll-behavior-inline: contain; \
        overscroll-behavior-block: none; \
    }";
    let rtl = resolve_css(rtl_css, &env);
    assert_eq!(rtl.props.direction, CascadeDirection::Rtl);
    // RTL: inline-start = right, inline-end = left
    assert_eq!(rtl.props.scroll_margin.right, FixedPx::from_px_i32(10));
    assert_eq!(rtl.props.scroll_margin.left, FixedPx::from_px_i32(20));
    assert_eq!(
        rtl.props.scroll_padding.right,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(15)))
    );
    assert_eq!(
        rtl.props.scroll_padding.bottom,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(25)))
    );
    assert_eq!(rtl.layout.overscroll_x, OverscrollVal::Contain);
    assert_eq!(rtl.layout.overscroll_y, OverscrollVal::None);

    // 显式 `inherit` 与 `scrollbar-color` 默认继承及 `forced-colors` 覆写。
    let sheet = CompiledSheet::parse_css(
        ".p { \
            color: rgb(255, 0, 0); \
            scrollbar-color: currentColor rgb(0, 255, 0); \
            scroll-snap-type: x mandatory; \
            scroll-snap-stop: always; \
            scrollbar-gutter: stable; \
            scroll-behavior: smooth; \
        } \
        .c { \
            color: rgb(0, 0, 255); \
            scroll-snap-type: inherit; \
            scroll-snap-stop: inherit; \
            scrollbar-gutter: inherit; \
            scroll-behavior: inherit; \
        }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse");
    let parent_res = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("p")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("parent");
    let child_inherited = Inherited::from_parent(&parent_res.style);
    let child_res = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("c")),
        &child_inherited,
        Some(&parent_res.style),
        &env,
    )
    .expect("child");
    assert_eq!(
        child_res.style.props.scroll_snap_type.axis,
        ScrollSnapAxis::X
    );
    assert_eq!(
        child_res.style.props.scroll_snap_stop,
        ScrollSnapStopVal::Always
    );
    assert_eq!(
        child_res.style.props.scrollbar_gutter,
        ScrollbarGutterVal::Stable
    );
    assert_eq!(
        child_res.style.props.scroll_behavior,
        ScrollBehaviorVal::Smooth
    );
    // CSS Color 4：`currentColor` 作为关键字继承，在子元素上按子元素自身 `color: rgb(0, 0, 255)` 解析。
    assert_eq!(
        child_res.style.props.scrollbar_color,
        Some((ColorRgba([0, 0, 255, 255]), ColorRgba([0, 255, 0, 255])))
    );

    // `forced-colors: active` 将 `scrollbar-color` 重置为 `auto`（`None`）。
    let fc_env = Environment {
        forced_colors: ForcedColorsPref::Active,
        ..Environment::default()
    };
    let fc_st = resolve_css(
        ".x { scrollbar-color: rgb(255, 0, 0) rgb(0, 0, 255); }",
        &fc_env,
    );
    assert_eq!(fc_st.props.scrollbar_color, None);
    let fc_opt_out = resolve_css(
        ".x { forced-color-adjust: none; scrollbar-color: rgb(255, 0, 0) rgb(0, 0, 255); }",
        &fc_env,
    );
    assert_eq!(
        fc_opt_out.props.scrollbar_color,
        Some((ColorRgba([255, 0, 0, 255]), ColorRgba([0, 0, 255, 255])))
    );

    // 动效连续插值：`scroll-margin-top`、`scroll-padding-top`、`scrollbar-color` 与 `color` 联动重同步。
    let a = resolve_css(
        ".x { scroll-margin-top: -10px; scroll-padding-top: 0px; scrollbar-color: rgb(255, 0, 0) rgb(0, 0, 0); }",
        &env,
    );
    let b = resolve_css(
        ".x { scroll-margin-top: 30px; scroll-padding-top: 40px; scrollbar-color: rgb(0, 0, 255) rgb(255, 255, 255); }",
        &env,
    );
    let mut mid = a.clone();
    assert!(interpolate_property_into(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::ScrollMarginTop),
        0.5,
        false,
        &mut mid,
    ));
    assert_eq!(mid.props.scroll_margin.top, FixedPx::from_px_i32(10));
    assert!(interpolate_property_into(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::ScrollPaddingTop),
        0.5,
        false,
        &mut mid,
    ));
    assert_eq!(
        mid.props.scroll_padding.top,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(20)))
    );
    assert!(interpolate_property_into(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::ScrollbarColor),
        0.5,
        false,
        &mut mid,
    ));
    let (thumb_mid, track_mid) = mid
        .props
        .scrollbar_color
        .expect("interpolated scrollbar color");
    assert_ne!(thumb_mid, ColorRgba([255, 0, 0, 255]));
    assert_ne!(thumb_mid, ColorRgba([0, 0, 255, 255]));
    assert!(track_mid.0[0] > 50 && track_mid.0[0] < 220);

    // `color` 动画带动 `scrollbar-color: currentColor ...` 重同步，且继承传播至子元素。
    let mut cc_style = resolve_css(
        ".x { color: rgb(255, 0, 0); scrollbar-color: currentColor rgb(0, 0, 0); }",
        &env,
    );
    let cc_orig = cc_style.clone();
    cc_style.text.color = ColorRgba([0, 255, 0, 255]);
    resync_animated_current_color(&mut cc_style, &env, WrittenProperties::EMPTY);
    assert_eq!(
        cc_style.props.scrollbar_color,
        Some((ColorRgba([0, 255, 0, 255]), ColorRgba([0, 0, 0, 255])))
    );
    let mut child_dst = cc_orig.clone();
    let delta_flags = apply_inherited_animation_deltas(
        &cc_orig,
        &cc_style,
        WrittenProperties::EMPTY,
        &mut child_dst,
        &env,
    );
    assert!(delta_flags.contains(AnimCategoryFlags::PAINT));
    assert_eq!(
        child_dst.props.scrollbar_color,
        Some((ColorRgba([0, 255, 0, 255]), ColorRgba([0, 0, 0, 255])))
    );
    assert!(
        anim_category(AnimatableProp::Standard(StandardProperty::ScrollbarGutter))
            .contains(AnimCategoryFlags::LAYOUT)
    );
}
