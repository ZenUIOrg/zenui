//! `will-change`、`contain` 与 `all` 简写的能力矩阵、紧凑 IR、CSSOM 与 `CURRENT` 零静默降级回归测试。

use super::Resolve;
use super::animate_keyframes::CompiledKeyframeTimeline;
use super::capability::{CapabilityError, CapabilityMatrix, CapabilityStatus};
use super::capability_props::standard_property_status;
use super::computed::{
    ComputedStyle, ContainFlags, CursorVal, DisplayVal, Inherited, WillChangeFlags,
};
use super::facts::{Environment, Facts, NodeFacts, ResolveError};
use super::property::{PropertyId, StandardProperty};
use super::sheet::{CompiledSheet, StyleLayers};
use super::shorthand::shorthand_targets_for;
use super::types::{CascadeDirection, ColorRgba, FixedPx, LengthPercentage};

fn resolve_current(
    base: Option<&CompiledSheet>,
    utilities: &[&CompiledSheet],
    inherited: &Inherited,
    parent: Option<&ComputedStyle>,
) -> Result<super::resolve::ResolveTrace, ResolveError> {
    let env = Environment::new();
    let base_arr;
    let base_slice: &[&CompiledSheet] = match base {
        Some(b) => {
            base_arr = [b];
            &base_arr
        }
        None => &[],
    };
    Resolve::resolve_layers_with_trace(
        &StyleLayers {
            base: base_slice,
            utilities,
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("box")),
        inherited,
        parent,
        &env,
    )
}

#[test]
fn zero_deferred_properties_remain_in_current_capability_matrix() {
    let deferred: Vec<&'static str> = StandardProperty::ALL
        .iter()
        .copied()
        .filter(|&p| {
            matches!(
                CapabilityMatrix::CURRENT.property_status(PropertyId::Standard(p)),
                CapabilityStatus::Deferred { .. }
            )
        })
        .map(StandardProperty::css_name)
        .collect();
    assert!(
        deferred.is_empty(),
        "expected zero Deferred properties in CapabilityMatrix::CURRENT, remaining: {deferred:?}"
    );
    assert_eq!(std::mem::size_of::<ContainFlags>(), 1);
    assert_eq!(std::mem::size_of::<WillChangeFlags>(), 1);
    assert!(
        std::mem::size_of::<ComputedStyle>() <= 1024,
        "ComputedStyle exceeded 1024 B budget: {} B",
        std::mem::size_of::<ComputedStyle>()
    );
}

#[test]
fn contain_flags_parsing_canonical_cssom_var_composition_and_validation() {
    let cases: &[(&str, ContainFlags, &str)] = &[
        ("none", ContainFlags::NONE, "none"),
        ("strict", ContainFlags::STRICT, "strict"),
        ("content", ContainFlags::CONTENT, "content"),
        ("size", ContainFlags::SIZE, "size"),
        ("inline-size", ContainFlags::INLINE_SIZE, "inline-size"),
        ("layout", ContainFlags::LAYOUT, "layout"),
        ("style", ContainFlags::STYLE, "style"),
        ("paint", ContainFlags::PAINT, "paint"),
        (
            "paint layout",
            ContainFlags::LAYOUT.union(ContainFlags::PAINT),
            "layout paint",
        ),
        (
            "style inline-size paint",
            ContainFlags::INLINE_SIZE
                .union(ContainFlags::STYLE)
                .union(ContainFlags::PAINT),
            "inline-size style paint",
        ),
        ("paint style layout", ContainFlags::CONTENT, "content"),
        ("paint style layout size", ContainFlags::STRICT, "strict"),
    ];
    for &(val, expected_flags, expected_css) in cases {
        let sheet = CompiledSheet::parse_css(
            &format!(".box {{ contain: {val}; }}"),
            CapabilityMatrix::CURRENT,
        )
        .unwrap_or_else(|e| panic!("expected `contain: {val}` to pass CURRENT: {e}"));
        let tr = resolve_current(None, &[&sheet], &Inherited::default(), None).unwrap();
        assert_eq!(tr.style.props.contain, expected_flags, "value `{val}`");
        assert_eq!(tr.computed_value("contain"), expected_css, "value `{val}`");
    }

    // Tailwind 4 多槽位 `var()` 组合：部分槽位空退、部分命中与全空 IACVT 回退 `none`。
    let tw_combo = CompiledSheet::parse_css(
        ".box { --tw-contain-layout: layout; --tw-contain-paint: paint; contain: var(--tw-contain-size, ) var(--tw-contain-layout, ) var(--tw-contain-paint, ) var(--tw-contain-style, ); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("Tailwind var() contain combo must pass CURRENT");
    let tr_combo = resolve_current(None, &[&tw_combo], &Inherited::default(), None).unwrap();
    assert_eq!(
        tr_combo.style.props.contain,
        ContainFlags::LAYOUT.union(ContainFlags::PAINT)
    );
    assert_eq!(tr_combo.computed_value("contain"), "layout paint");

    let tw_all_empty = CompiledSheet::parse_css(
        ".box { contain: var(--tw-contain-size, ) var(--tw-contain-layout, ) var(--tw-contain-paint, ) var(--tw-contain-style, ); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("all-empty Tailwind var() contain parses validly");
    let tr_empty = resolve_current(None, &[&tw_all_empty], &Inherited::default(), None).unwrap();
    assert_eq!(tr_empty.style.props.contain, ContainFlags::NONE);
    assert_eq!(tr_empty.computed_value("contain"), "none");

    // 显式 inherit / initial / unset。
    let child_inherit =
        CompiledSheet::parse_css(".box { contain: inherit; }", CapabilityMatrix::CURRENT).unwrap();
    let tr_inherited = resolve_current(
        None,
        &[&child_inherit],
        &Inherited::from_parent(&tr_combo.style),
        Some(&tr_combo.style),
    )
    .unwrap();
    assert_eq!(
        tr_inherited.style.props.contain,
        ContainFlags::LAYOUT.union(ContainFlags::PAINT)
    );
    assert_eq!(tr_inherited.computed_value("contain"), "layout paint");

    let child_reset = CompiledSheet::parse_css(
        ".box { contain: strict; contain: initial; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let tr_reset = resolve_current(None, &[&child_reset], &Inherited::default(), None).unwrap();
    assert_eq!(tr_reset.style.props.contain, ContainFlags::NONE);

    // 冲突/非法 `contain` 值在 CURRENT 解析期显式拒绝，并在 `var()` 代换失败时触发 IACVT。
    for bad in [
        "size inline-size",
        "layout layout",
        "strict layout",
        "none paint",
        "content style",
        "layout, paint",
        "bogus",
        "10px",
        "layout layout var(--x, )",
        "strict paint var(--x, )",
        "bogus var(--x, )",
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css("contain", bad)
                .is_err(),
            "expected CURRENT to reject `contain: {bad}`"
        );
    }

    let iacvt_sheet = CompiledSheet::parse_css(
        ".box { --c: size inline-size; contain: layout; contain: var(--c); }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let tr_iacvt = resolve_current(None, &[&iacvt_sheet], &Inherited::default(), None).unwrap();
    assert_eq!(tr_iacvt.style.props.contain, ContainFlags::NONE);
    assert!(tr_iacvt.properties["contain"].invalid_at_computed_value_time);
}

#[test]
fn will_change_flags_side_effects_inherit_reset_and_validation() {
    let cases: &[(&str, WillChangeFlags, &str)] = &[
        ("auto", WillChangeFlags::EMPTY, "auto"),
        ("scroll-position", WillChangeFlags::EMPTY, "scroll-position"),
        ("contents", WillChangeFlags::EMPTY, "contents"),
        ("color", WillChangeFlags::EMPTY, "color"),
        (
            "opacity",
            WillChangeFlags::CREATES_STACKING_CONTEXT
                .union(WillChangeFlags::IS_BACKDROP_ROOT)
                .union(WillChangeFlags::HINTS_OPACITY),
            "opacity",
        ),
        (
            "OPACITY",
            WillChangeFlags::CREATES_STACKING_CONTEXT
                .union(WillChangeFlags::IS_BACKDROP_ROOT)
                .union(WillChangeFlags::HINTS_OPACITY),
            "OPACITY",
        ),
        (
            "transform",
            WillChangeFlags::CREATES_STACKING_CONTEXT
                .union(WillChangeFlags::ESTABLISHES_FIXED_CB)
                .union(WillChangeFlags::HINTS_TRANSFORM),
            "transform",
        ),
        (
            "translate",
            WillChangeFlags::CREATES_STACKING_CONTEXT
                .union(WillChangeFlags::ESTABLISHES_FIXED_CB)
                .union(WillChangeFlags::HINTS_TRANSFORM),
            "translate",
        ),
        (
            "filter",
            WillChangeFlags::CREATES_STACKING_CONTEXT
                .union(WillChangeFlags::ESTABLISHES_FIXED_CB)
                .union(WillChangeFlags::IS_BACKDROP_ROOT),
            "filter",
        ),
        (
            "backdrop-filter",
            WillChangeFlags::CREATES_STACKING_CONTEXT
                .union(WillChangeFlags::ESTABLISHES_FIXED_CB)
                .union(WillChangeFlags::IS_BACKDROP_ROOT),
            "backdrop-filter",
        ),
        (
            "mask-image",
            WillChangeFlags::CREATES_STACKING_CONTEXT.union(WillChangeFlags::IS_BACKDROP_ROOT),
            "mask-image",
        ),
        (
            "clip-path",
            WillChangeFlags::CREATES_STACKING_CONTEXT.union(WillChangeFlags::IS_BACKDROP_ROOT),
            "clip-path",
        ),
        (
            "mix-blend-mode",
            WillChangeFlags::CREATES_STACKING_CONTEXT.union(WillChangeFlags::IS_BACKDROP_ROOT),
            "mix-blend-mode",
        ),
        (
            "contain",
            WillChangeFlags::CREATES_STACKING_CONTEXT.union(WillChangeFlags::ESTABLISHES_FIXED_CB),
            "contain",
        ),
        (
            "z-index",
            WillChangeFlags::CREATES_STACKING_CONTEXT,
            "z-index",
        ),
        (
            "isolation",
            WillChangeFlags::CREATES_STACKING_CONTEXT,
            "isolation",
        ),
        (
            "transform, opacity",
            WillChangeFlags::CREATES_STACKING_CONTEXT
                .union(WillChangeFlags::ESTABLISHES_FIXED_CB)
                .union(WillChangeFlags::IS_BACKDROP_ROOT)
                .union(WillChangeFlags::HINTS_TRANSFORM)
                .union(WillChangeFlags::HINTS_OPACITY),
            "transform, opacity",
        ),
    ];

    for &(val, expected_flags, expected_css) in cases {
        let sheet = CompiledSheet::parse_css(
            &format!(".box {{ will-change: {val}; }}"),
            CapabilityMatrix::CURRENT,
        )
        .unwrap_or_else(|e| panic!("expected `will-change: {val}` to pass CURRENT: {e}"));
        let tr = resolve_current(None, &[&sheet], &Inherited::default(), None).unwrap();
        let got_flags = tr
            .style
            .effects
            .as_deref()
            .map_or(WillChangeFlags::EMPTY, |e| e.will_change_flags);
        assert_eq!(got_flags, expected_flags, "value `{val}`");
        assert_eq!(
            tr.computed_value("will-change"),
            expected_css,
            "value `{val}`"
        );
        if val == "auto" {
            assert!(
                tr.style.effects.is_none(),
                "`auto` must collapse Effects to None"
            );
        }
    }

    // 显式 inherit 同时复制文本与位标志；initial 清空两者并折叠 `effects`。
    let parent_sheet = CompiledSheet::parse_css(
        ".box { will-change: transform, opacity; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let p_tr = resolve_current(None, &[&parent_sheet], &Inherited::default(), None).unwrap();
    let inherited_sheet =
        CompiledSheet::parse_css(".box { will-change: inherit; }", CapabilityMatrix::CURRENT)
            .unwrap();
    let c_tr = resolve_current(
        None,
        &[&inherited_sheet],
        &Inherited::from_parent(&p_tr.style),
        Some(&p_tr.style),
    )
    .unwrap();
    assert_eq!(c_tr.computed_value("will-change"), "transform, opacity");
    let c_flags = c_tr.style.effects.as_deref().unwrap().will_change_flags;
    assert!(c_flags.hints_opacity() && c_flags.hints_transform() && c_flags.is_backdrop_root());
    let pos_flags = WillChangeFlags::from_property_name("position");
    assert!(
        pos_flags.creates_stacking_context()
            && pos_flags.establishes_abs_cb()
            && !pos_flags.establishes_fixed_cb()
            && !pos_flags.is_backdrop_root()
    );

    let reset_sheet = CompiledSheet::parse_css(
        ".box { will-change: opacity; will-change: initial; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let r_tr = resolve_current(None, &[&reset_sheet], &Inherited::default(), None).unwrap();
    assert!(r_tr.style.effects.is_none());
    assert_eq!(r_tr.computed_value("will-change"), "auto");

    // 排除关键字、未知属性、未支持属性（如 `perspective`/`table-layout`）、空格分隔与超长列表均拒绝。
    let too_many = std::iter::repeat_n("opacity", 65)
        .collect::<Vec<_>>()
        .join(", ");
    for bad in [
        "none",
        "all",
        "will-change",
        "default",
        "transform, auto",
        "transform, initial",
        "transform opacity",
        "perspective",
        "table-layout",
        "unknown-prop",
        "--custom-prop",
        too_many.as_str(),
    ] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css("will-change", bad)
                .is_err(),
            "expected CURRENT to reject `will-change: {bad}`"
        );
    }

    // `var()` 代换为非法/未支持属性名时触发 IACVT，同时清零 `will_change_flags`。
    let bad_var = CompiledSheet::parse_css(
        ".box { --wc: perspective; will-change: opacity; will-change: var(--wc); }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let bv_tr = resolve_current(None, &[&bad_var], &Inherited::default(), None).unwrap();
    assert!(bv_tr.style.effects.is_none());
    assert!(bv_tr.properties["will-change"].invalid_at_computed_value_time);
}

#[test]
fn will_change_and_contain_are_non_animatable_in_keyframes() {
    let sheet = CompiledSheet::parse_css(
        r#"
            @keyframes k {
                from {
                    animation-timing-function: linear;
                    opacity: 0.2;
                    will-change: opacity;
                    contain: strict;
                    all: initial;
                }
                50% {
                    opacity: 0.5;
                    all: var(--r, unset);
                }
                to {
                    opacity: 0.8;
                    will-change: transform;
                    contain: layout;
                    all: unset;
                }
            }
            .box {
                --r: initial;
                display: flex;
                cursor: pointer;
                padding: 12px;
                color: rgb(180, 20, 30);
                opacity: 1;
                contain: paint;
                will-change: scroll-position;
            }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .expect("keyframes with non-animatable properties parse validly");
    let tr = resolve_current(None, &[&sheet], &Inherited::default(), None).unwrap();
    let env = Environment::new();
    let kf = sheet
        .keyframes()
        .iter()
        .find(|k| k.name == "k")
        .expect("keyframe k");
    let timeline = CompiledKeyframeTimeline::compile(kf, &tr.style, &env);
    assert!(
        timeline
            .animated_standard
            .contains(StandardProperty::Opacity)
    );
    for forbidden in [
        StandardProperty::WillChange,
        StandardProperty::Contain,
        StandardProperty::Display,
        StandardProperty::Cursor,
        StandardProperty::PaddingTop,
        StandardProperty::Color,
        StandardProperty::FontSize,
    ] {
        assert!(
            !timeline.animated_standard.contains(forbidden),
            "keyframe must not animate {forbidden:?} via all/will-change/contain"
        );
    }
    assert_eq!(timeline.stops.len(), 3);
    assert_eq!(
        timeline.stops[0].timing_override,
        Some(super::motion_ir::EasingFunction::LINEAR),
        "all: initial inside @keyframes must not overwrite animation-timing-function"
    );
    for stop in &timeline.stops {
        assert_eq!(stop.style.layout.display, DisplayVal::Flex);
        assert_eq!(stop.style.props.cursor, CursorVal::Pointer);
        assert_eq!(
            stop.style.layout.padding.top,
            LengthPercentage::Px(FixedPx::from_px_i32(12))
        );
        assert_eq!(stop.style.props.contain, ContainFlags::PAINT);
        assert_eq!(
            stop.style
                .effects
                .as_deref()
                .and_then(|e| e.will_change.as_deref()),
            Some("scroll-position")
        );
    }
}

#[test]
fn all_shorthand_current_expansion_preserves_direction_and_custom_props_with_zero_silent_drops() {
    // 1. `CURRENT` 展开目标严格限于受支持物理长手且排除 `direction`。
    let targets = shorthand_targets_for(
        StandardProperty::All,
        CascadeDirection::Ltr,
        CapabilityMatrix::CURRENT,
    );
    assert!(!targets.contains(&StandardProperty::Direction));
    assert!(targets.contains(&StandardProperty::Display));
    assert!(targets.contains(&StandardProperty::Cursor));
    assert!(targets.contains(&StandardProperty::Contain));
    assert!(targets.contains(&StandardProperty::WillChange));
    assert!(!targets.contains(&StandardProperty::TableLayout));
    assert!(!targets.contains(&StandardProperty::Perspective));
    for p in &targets {
        assert!(
            standard_property_status(*p).is_supported(),
            "CURRENT `all` expanded to non-supported property {}",
            p.css_name()
        );
    }

    // 2. 非全局关键字值在解析期被显式拒绝。
    for bad in ["none", "auto", "block", "0", "red"] {
        assert!(
            CapabilityMatrix::CURRENT
                .check_declaration_css("all", bad)
                .is_err(),
            "expected `all: {bad}` to fail CURRENT parse"
        );
    }

    // 3. 构造含自定义属性、方向、颜色、内边距、隔离与合成提示的父级样式。
    let parent_sheet = CompiledSheet::parse_css(
        ".box { --brand: rgb(10, 20, 30); direction: rtl; display: flex; cursor: pointer; color: rgb(200, 10, 10); padding: 14px; contain: layout paint; will-change: opacity; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let parent_tr = resolve_current(None, &[&parent_sheet], &Inherited::default(), None).unwrap();
    let parent_inherited = Inherited::from_parent(&parent_tr.style);

    // 4. `all: initial; display: block; cursor: default;` 重置全部普通属性（含继承色、contain、will-change），
    //    同时保留 `direction` 与自定义属性 `--*`。
    let initial_ok = CompiledSheet::parse_css(
        ".box { --local: 42px; direction: rtl; padding: 20px; color: rgb(1, 2, 3); contain: strict; will-change: transform; all: initial; display: block; cursor: default; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let tr_init = resolve_current(
        None,
        &[&initial_ok],
        &parent_inherited,
        Some(&parent_tr.style),
    )
    .expect("all: initial with display/cursor override must succeed");
    assert_eq!(tr_init.style.layout.display, DisplayVal::Block);
    assert_eq!(tr_init.style.props.cursor, CursorVal::Default);
    assert_eq!(tr_init.style.props.direction, CascadeDirection::Rtl);
    assert_eq!(
        tr_init.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert_eq!(tr_init.style.text.color, ColorRgba::BLACK);
    assert_eq!(tr_init.style.props.contain, ContainFlags::NONE);
    assert!(tr_init.style.effects.is_none());
    assert_eq!(tr_init.computed_value("--local"), "42px");
    assert_eq!(tr_init.computed_value("--brand"), "rgb(10, 20, 30)");

    // 5. 未覆写 `display` 或 `cursor` 的 `all: initial` 必须闭默认报错（零静默落入 inline / auto）。
    let initial_no_display =
        CompiledSheet::parse_css(".box { all: initial; }", CapabilityMatrix::CURRENT).unwrap();
    let err_disp = resolve_current(
        None,
        &[&initial_no_display],
        &parent_inherited,
        Some(&parent_tr.style),
    )
    .expect_err("all: initial without display override must fail closed");
    assert!(
        matches!(err_disp, ResolveError::Capability(CapabilityError { ref target, .. }) if target == "display: initial"),
        "got {err_disp:?}"
    );

    let initial_no_cursor = CompiledSheet::parse_css(
        ".box { all: initial; display: block; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let err_cur = resolve_current(
        None,
        &[&initial_no_cursor],
        &parent_inherited,
        Some(&parent_tr.style),
    )
    .expect_err("all: initial without cursor override must fail closed");
    assert!(
        matches!(err_cur, ResolveError::Capability(CapabilityError { ref target, .. }) if target == "cursor: initial"),
        "got {err_cur:?}"
    );

    // 6. `all: unset; display: flex;` 继承父级 `cursor: pointer` 与 `color`，重置非继承属性。
    let unset_ok = CompiledSheet::parse_css(
        ".box { padding: 30px; contain: strict; all: unset; display: flex; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let tr_unset = resolve_current(
        None,
        &[&unset_ok],
        &parent_inherited,
        Some(&parent_tr.style),
    )
    .expect("all: unset with valid parent cursor + display override must succeed");
    assert_eq!(tr_unset.style.layout.display, DisplayVal::Flex);
    assert_eq!(tr_unset.style.props.cursor, CursorVal::Pointer);
    assert_eq!(tr_unset.style.text.color, ColorRgba::new(200, 10, 10, 255));
    assert_eq!(
        tr_unset.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert_eq!(tr_unset.style.props.contain, ContainFlags::NONE);

    // 无合法父级 cursor 时 `all: unset; display: flex;` 同样闭默认报错。
    let err_unset_root = resolve_current(None, &[&unset_ok], &Inherited::default(), None)
        .expect_err("all: unset at root without cursor override must fail closed");
    assert!(
        matches!(err_unset_root, ResolveError::Capability(CapabilityError { ref target, .. }) if target == "cursor: unset"),
        "got {err_unset_root:?}"
    );

    // 7. `all: inherit` 继承父级全部受支持属性（含非继承 `padding`/`contain`/`will-change`），保留自身 `direction`。
    let inherit_ok = CompiledSheet::parse_css(
        ".box { direction: ltr; all: inherit; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let tr_inherited = resolve_current(
        None,
        &[&inherit_ok],
        &parent_inherited,
        Some(&parent_tr.style),
    )
    .expect("all: inherit from valid parent must succeed");
    assert_eq!(tr_inherited.style.layout.display, DisplayVal::Flex);
    assert_eq!(tr_inherited.style.props.cursor, CursorVal::Pointer);
    assert_eq!(tr_inherited.style.props.direction, CascadeDirection::Ltr);
    assert_eq!(
        tr_inherited.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(14))
    );
    assert_eq!(
        tr_inherited.style.props.contain,
        ContainFlags::LAYOUT.union(ContainFlags::PAINT)
    );
    assert!(
        tr_inherited
            .style
            .effects
            .as_deref()
            .is_some_and(|e| e.will_change_flags.hints_opacity())
    );

    // 8. `all: revert-layer` 回退到低原点（Base）样式，不越界报错；`all: var(--r)` 经代换遵守同样契约。
    let base_sheet = CompiledSheet::parse_css(
        ".box { display: grid; cursor: text; padding: 6px; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let util_revert = CompiledSheet::parse_css(
        ".box { padding: 40px; all: revert-layer; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let tr_rev = resolve_current(
        Some(&base_sheet),
        &[&util_revert],
        &Inherited::default(),
        None,
    )
    .expect("all: revert-layer falling back to base sheet must succeed");
    assert_eq!(tr_rev.style.layout.display, DisplayVal::Grid);
    assert_eq!(tr_rev.style.props.cursor, CursorVal::Text);
    assert_eq!(
        tr_rev.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(6))
    );

    let var_initial_ok = CompiledSheet::parse_css(
        ".box { padding: 18px; all: var(--missing, initial); display: block; cursor: default; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let tr_var = resolve_current(
        None,
        &[&var_initial_ok],
        &parent_inherited,
        Some(&parent_tr.style),
    )
    .expect("all: var(--missing, initial) with overrides must succeed");
    assert_eq!(
        tr_var.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert_eq!(tr_var.style.text.color, ColorRgba::BLACK);

    let var_initial_no_disp = CompiledSheet::parse_css(
        ".box { all: var(--missing, initial); }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let var_err = resolve_current(
        None,
        &[&var_initial_no_disp],
        &parent_inherited,
        Some(&parent_tr.style),
    )
    .expect_err("all: var(--missing, initial) without display override must fail closed");
    assert!(
        matches!(var_err, ResolveError::Capability(CapabilityError { ref target, .. }) if target == "display: initial"),
        "got {var_err:?}"
    );

    // 9. `@supports` 诚实反映 `will-change` / `contain` / `all` 能力边界。
    assert_eq!(
        CapabilityMatrix::CURRENT.evaluate_supports_css("(will-change: transform)"),
        Ok(true)
    );
    assert_eq!(
        CapabilityMatrix::CURRENT.evaluate_supports_css("(will-change: none)"),
        Ok(false)
    );
    assert_eq!(
        CapabilityMatrix::CURRENT.evaluate_supports_css("(contain: layout paint)"),
        Ok(true)
    );
    assert_eq!(
        CapabilityMatrix::CURRENT.evaluate_supports_css("(contain: size inline-size)"),
        Ok(false)
    );
    assert_eq!(
        CapabilityMatrix::CURRENT.evaluate_supports_css("(all: unset)"),
        Ok(true)
    );
    assert_eq!(
        CapabilityMatrix::CURRENT.evaluate_supports_css("(all: none)"),
        Ok(false)
    );
}

#[test]
fn all_var_cache_invalidates_across_deferred_custom_property_cycle_break() {
    // Pass 5a（`forced-color-adjust` / `color-scheme`）在 `font-size` 延迟循环破环前已求值 `all: var(--kw)`；
    // 破环后 `--wrap` 变为 guaranteed-invalid 使 `--kw` 转为 `initial` / `inherit`，缓存必须随
    // `CustomResolver::revision` 自动失效，绝不向 Phase 6a/6b 返回过期 `None`。
    let parent_sheet = CompiledSheet::parse_css(
        ".box { display: block; cursor: pointer; color: rgb(200, 0, 0); padding-top: 20px; }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let parent_tr = resolve_current(None, &[&parent_sheet], &Inherited::default(), None).unwrap();
    let parent_inherited = Inherited::from_parent(&parent_tr.style);

    let init_sheet = CompiledSheet::parse_css(
        r#"
            @property --em { syntax: "<length>"; inherits: false; initial-value: 10px; }
            .box {
                --em: 2em;
                --wrap: var(--em);
                all: var(--wrap, initial);
                display: block;
                cursor: default;
                font-size: var(--wrap);
            }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let tr_init = resolve_current(
        None,
        &[&init_sheet],
        &parent_inherited,
        Some(&parent_tr.style),
    )
    .expect("all: var(--wrap, initial) after cycle break with overrides must succeed");
    assert_eq!(
        tr_init.style.text.color,
        ColorRgba::BLACK,
        "stale cache must not turn `all: var(--wrap, initial)` into IACVT inheriting parent red"
    );

    let inherit_sheet = CompiledSheet::parse_css(
        r#"
            @property --em { syntax: "<length>"; inherits: false; initial-value: 10px; }
            .box {
                --em: 2em;
                --wrap: var(--em);
                all: var(--wrap, inherit);
                display: block;
                cursor: default;
                font-size: var(--wrap);
            }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let tr_inherited = resolve_current(
        None,
        &[&inherit_sheet],
        &parent_inherited,
        Some(&parent_tr.style),
    )
    .expect("all: var(--wrap, inherit) after cycle break must succeed");
    assert_eq!(
        tr_inherited.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(20)),
        "stale cache must not drop inherited padding-top after cycle break"
    );

    // 未覆写 `display` 时，破环后 `all: var(--wrap, initial)` 落入 `initial` 必须触发闭默认 `display: initial` 错误。
    let fail_closed_sheet = CompiledSheet::parse_css(
        r#"
            @property --em { syntax: "<length>"; inherits: false; initial-value: 10px; }
            .box {
                --em: 2em;
                --wrap: var(--em);
                all: var(--wrap, initial);
                font-size: var(--wrap);
            }
        "#,
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let err = resolve_current(
        None,
        &[&fail_closed_sheet],
        &parent_inherited,
        Some(&parent_tr.style),
    )
    .expect_err("un-overridden all: var(--wrap, initial) after cycle break must fail closed");
    assert!(
        matches!(err, ResolveError::Capability(CapabilityError { ref target, .. }) if target == "display: initial"),
        "expected display: initial capability error, got {err:?}"
    );
}
