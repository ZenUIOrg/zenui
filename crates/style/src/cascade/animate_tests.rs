//! S06 计算值插值与 `@keyframes` 时间线求值单元测试。

use std::sync::Arc;

use super::super::animate::{
    AnimCategoryFlags, AnimatableProp, apply_inherited_animation_deltas,
    can_interpolate_continuously, interpolate_color_oklab, interpolate_property_into,
    resync_animated_current_color,
};
use super::super::animate_keyframes::{CompiledKeyframeTimeline, evaluate_keyframe_timeline};
use super::super::capability::CapabilityMatrix;
use super::super::clip_path_ir::{ClipBasicShape, ClipGeometryBox, ClipPathVal};
use super::super::computed::{
    AlignVal, BoxShadowLayer, ComputedStyle, CustomPropValue, CustomProps, DisplayVal, Effects,
    FilterOp, GridTrackBreadth, GridTrackEntry, GridTrackSize, GridTracks, Inherited,
    RegisteredProps, Transform2dOp, VisibilityVal,
};
use super::super::facts::{Environment, Facts, NodeFacts};
use super::super::motion_ir::{
    AnimationDirectionVal, AnimationFillModeVal, AnimationIterationCountVal, AnimationPlayStateVal,
    EasingFunction, MotionFloat, ResolvedAnimationLayer, StepPosition,
};
use super::super::property::{CustomPropId, StandardProperty};
use super::super::sheet::{CompiledSheet, StyleLayers};
use super::super::types::{
    ColorRgba, FixedDeg, FixedFactor, FixedPercent, FixedPx, LengthPercentage, SizeValue,
};
use super::super::written::WrittenProperties;
use super::super::{Animate, Resolve};

#[test]
fn oklab_color_interpolation_differs_from_srgb_preserves_endpoints_and_transparent_powerless() {
    let red = ColorRgba::new(255, 0, 0, 255);
    let blue = ColorRgba::new(0, 0, 255, 255);

    assert_eq!(interpolate_color_oklab(red, blue, 0.0), red);
    assert_eq!(interpolate_color_oklab(red, blue, 1.0), blue);
    assert_eq!(interpolate_color_oklab(red, red, 0.37), red);

    let mid = interpolate_color_oklab(red, blue, 0.5);
    // Oklab 感知中点与 sRGB 算术中点 (128, 0, 128) 明显不同，并与 `color-mix(in oklab, red, blue)` 位级一致。
    assert_ne!(mid, ColorRgba::new(128, 0, 128, 255));
    assert!(
        mid.0[0] > 128 && mid.0[1] > 40 && mid.0[2] > 150 && mid.0[3] == 255,
        "unexpected Oklab midpoint: {mid:?}"
    );
    let mix_sheet = CompiledSheet::parse_css(
        ".mix { color: color-mix(in oklab, rgb(255, 0, 0), rgb(0, 0, 255)); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse color-mix");
    let mut mix_env = Environment::new();
    mix_env.capability = CapabilityMatrix::FULL_CASCADE;
    let mix_resolved = Resolve::resolve_layers(
        &StyleLayers {
            base: &[],
            components: &[&mix_sheet],
            utilities: &[],
            inline: &[],
        },
        &Facts::standalone(NodeFacts::new("div").with_class("mix")),
        &Inherited::default(),
        None,
        &mix_env,
    )
    .expect("resolve color-mix");
    assert_eq!(mid, mix_resolved.text.color);

    // 完全透明端点的 RGB 为无力通道，`transparent -> red` 中点必须是纯红半透明，绝不发黑发灰。
    let fade_in = interpolate_color_oklab(ColorRgba::TRANSPARENT, red, 0.5);
    assert_eq!(fade_in, ColorRgba::new(255, 0, 0, 128));
    let fade_out = interpolate_color_oklab(blue, ColorRgba::TRANSPARENT, 0.5);
    assert_eq!(fade_out, ColorRgba::new(0, 0, 255, 128));

    // 弹性曲线过冲 `t = 1.4` 触发色域映射并保持合法不透明字节。
    let overshoot = interpolate_color_oklab(red, blue, 1.4);
    assert_eq!(overshoot.0[3], 255);
}

#[test]
fn length_percentage_px_percent_mix_produces_inline_calc_and_grid_0fr_to_1fr() {
    let mut env = Environment::new();
    env.capability = CapabilityMatrix::FULL_CASCADE;
    let mut from = ComputedStyle::initial();
    from.layout.width = SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(40)));
    from.grid = Some(Arc::new(GridTracks {
        template_rows_typed: Some(Arc::from([GridTrackEntry::Single(GridTrackSize::Breadth(
            GridTrackBreadth::Fr(FixedFactor::ZERO),
        ))])),
        ..GridTracks::default()
    }));

    let mut to = ComputedStyle::initial();
    to.layout.width = SizeValue::Length(LengthPercentage::Percent(FixedPercent::HUNDRED));
    to.grid = Some(Arc::new(GridTracks {
        template_rows_typed: Some(Arc::from([GridTrackEntry::Single(GridTrackSize::Breadth(
            GridTrackBreadth::Fr(FixedFactor::ONE),
        ))])),
        ..GridTracks::default()
    }));

    let mid = Animate::interpolate_styles(&from, &to, 0.5, false, &env);
    assert_eq!(
        mid.layout.width,
        SizeValue::Length(LengthPercentage::Calc {
            percent: FixedPercent::from_f64_percent(50.0),
            px: FixedPx::from_px_i32(20),
        })
    );
    let rows = mid
        .grid
        .as_deref()
        .and_then(|g| g.template_rows_typed.as_deref())
        .expect("interpolated grid rows");
    assert_eq!(
        rows,
        &[GridTrackEntry::Single(GridTrackSize::Breadth(
            GridTrackBreadth::Fr(FixedFactor::from_f64(0.5))
        ))]
    );
}

#[test]
fn discrete_visibility_display_and_incompatible_pairs_follow_css_transitions_2() {
    let mut a = ComputedStyle::initial();
    a.layout.visibility = VisibilityVal::Visible;
    a.layout.display = DisplayVal::Flex;
    a.layout.justify_content = AlignVal::FlexStart;
    a.layout.width = SizeValue::Auto;

    let mut b = ComputedStyle::initial();
    b.layout.visibility = VisibilityVal::Hidden;
    b.layout.display = DisplayVal::None;
    b.layout.justify_content = AlignVal::FlexEnd;
    b.layout.width = SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(200)));

    // `visibility` 在 visible <-> hidden 间无需 `allow-discrete` 即可连续过渡，且全程保持可见至 `t == 1.0`。
    assert!(can_interpolate_continuously(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::Visibility)
    ));
    let mut dst = b.clone();
    assert!(interpolate_property_into(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::Visibility),
        0.99,
        false,
        &mut dst
    ));
    assert_eq!(dst.layout.visibility, VisibilityVal::Visible);
    interpolate_property_into(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::Visibility),
        1.0,
        false,
        &mut dst,
    );
    assert_eq!(dst.layout.visibility, VisibilityVal::Hidden);

    // `display: flex -> none` 在 `normal` 下不连续，在 `allow-discrete` 下全程保持 `flex` 直至 `t == 1.0`。
    assert!(!can_interpolate_continuously(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::Display)
    ));
    let mut dst_normal = b.clone();
    assert!(!interpolate_property_into(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::Display),
        0.5,
        false,
        &mut dst_normal
    ));
    assert_eq!(dst_normal.layout.display, DisplayVal::None);

    let mut dst_disc = b.clone();
    assert!(interpolate_property_into(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::Display),
        0.99,
        true,
        &mut dst_disc
    ));
    assert_eq!(dst_disc.layout.display, DisplayVal::Flex);
    interpolate_property_into(
        &b,
        &a,
        AnimatableProp::Standard(StandardProperty::Display),
        0.01,
        true,
        &mut dst_disc,
    );
    assert_eq!(dst_disc.layout.display, DisplayVal::Flex);

    // 普通离散关键字与 `auto <-> 200px` 在 50% 翻转。
    assert!(!can_interpolate_continuously(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::Width)
    ));
    let mut dst_kw = b.clone();
    interpolate_property_into(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::JustifyContent),
        0.49,
        true,
        &mut dst_kw,
    );
    assert_eq!(dst_kw.layout.justify_content, AlignVal::FlexStart);
    interpolate_property_into(
        &a,
        &b,
        AnimatableProp::Standard(StandardProperty::JustifyContent),
        0.5,
        true,
        &mut dst_kw,
    );
    assert_eq!(dst_kw.layout.justify_content, AlignVal::FlexEnd);
}

#[test]
fn complex_transform_qr_filter_shadow_clip_path_and_registered_custom_prop() {
    let mut env = Environment::new();
    env.capability = CapabilityMatrix::FULL_CASCADE;
    let prop_id = CustomPropId::try_intern("--anim-progress").expect("intern");

    let mut from = ComputedStyle::initial();
    from.paint.box_shadow = Some(Arc::from([BoxShadowLayer {
        inset: false,
        offset_x: FixedPx::ZERO,
        offset_y: FixedPx::from_px_i32(2),
        blur_radius: FixedPx::from_px_i32(4),
        spread_radius: FixedPx::ZERO,
        color: ColorRgba::new(0, 0, 0, 100),
    }]));
    from.effects = Some(Arc::new(Effects {
        transform_ops: Some(Arc::from([Transform2dOp::Translate(
            LengthPercentage::Px(FixedPx::ZERO),
            LengthPercentage::Px(FixedPx::ZERO),
        )])),
        filter_ops: Some(Arc::from([FilterOp::Blur(FixedPx::from_px_i32(2))])),
        clip_path_val: Some(Arc::new(ClipPathVal {
            reference_box: ClipGeometryBox::BorderBox,
            shape: Some(ClipBasicShape::Inset {
                top: LengthPercentage::Px(FixedPx::ZERO),
                right: LengthPercentage::Px(FixedPx::ZERO),
                bottom: LengthPercentage::Px(FixedPx::ZERO),
                left: LengthPercentage::Px(FixedPx::ZERO),
                round: None,
            }),
        })),
        ..Effects::default()
    }));
    let mut from_slots = RegisteredProps::default();
    from_slots
        .values
        .insert(prop_id, CustomPropValue::Valid("0px".to_owned()));
    from.slots = Some(Arc::new(from_slots));

    let mut to = ComputedStyle::initial();
    to.paint.box_shadow = None;
    to.effects = Some(Arc::new(Effects {
        // 不同算子类型（Translate -> Rotate）触发 CSS Transforms 1 2D QR 矩阵分解插值。
        transform_ops: Some(Arc::from([Transform2dOp::Rotate(FixedDeg::from_f64_deg(
            90.0,
        ))])),
        filter_ops: Some(Arc::from([
            FilterOp::Blur(FixedPx::from_px_i32(10)),
            FilterOp::Opacity(FixedFactor::from_f64(0.5)),
        ])),
        clip_path_val: Some(Arc::new(ClipPathVal {
            reference_box: ClipGeometryBox::BorderBox,
            shape: Some(ClipBasicShape::Inset {
                top: LengthPercentage::Px(FixedPx::from_px_i32(20)),
                right: LengthPercentage::Px(FixedPx::from_px_i32(20)),
                bottom: LengthPercentage::Px(FixedPx::from_px_i32(20)),
                left: LengthPercentage::Px(FixedPx::from_px_i32(20)),
                round: None,
            }),
        })),
        ..Effects::default()
    }));
    let mut to_slots = RegisteredProps::default();
    to_slots
        .values
        .insert(prop_id, CustomPropValue::Valid("100px".to_owned()));
    to.slots = Some(Arc::new(to_slots));

    let mid = Animate::interpolate_styles(&from, &to, 0.5, false, &env);
    let shadow = mid.paint.box_shadow.as_deref().expect("mid shadow");
    assert_eq!(shadow[0].offset_y, FixedPx::from_px_i32(1));
    assert_eq!(shadow[0].blur_radius, FixedPx::from_px_i32(2));
    assert_eq!(shadow[0].color.alpha(), 50);

    let eff = mid.effects.as_deref().expect("mid effects");
    let ops = eff.transform_ops.as_deref().expect("qr matrix");
    assert_eq!(ops.len(), 1);
    match ops[0] {
        Transform2dOp::Matrix { a, b, .. } => {
            // 45deg 旋转的 cos/sin 均约为 sqrt(2)/2 ≈ 0.7071。
            assert!((a.to_f64() - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-3);
            assert!((b.to_f64() - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-3);
        }
        other => panic!("expected QR decomposed Matrix, got {other:?}"),
    }

    let filters = eff.filter_ops.as_deref().expect("mid filters");
    assert_eq!(filters[0], FilterOp::Blur(FixedPx::from_px_i32(6)));
    assert_eq!(filters[1], FilterOp::Opacity(FixedFactor::from_f64(0.75)));

    let cp = eff.clip_path_val.as_deref().expect("mid clip-path");
    assert_eq!(
        cp.shape,
        Some(ClipBasicShape::Inset {
            top: LengthPercentage::Px(FixedPx::from_px_i32(10)),
            right: LengthPercentage::Px(FixedPx::from_px_i32(10)),
            bottom: LengthPercentage::Px(FixedPx::from_px_i32(10)),
            left: LengthPercentage::Px(FixedPx::from_px_i32(10)),
            round: None,
        })
    );
    assert_eq!(
        mid.slots.as_deref().and_then(|s| s.values.get(&prop_id)),
        Some(&CustomPropValue::Valid("50px".to_owned()))
    );
}

#[test]
fn current_color_resync_and_inherited_animation_delta_propagation() {
    let mut env = Environment::new();
    env.capability = CapabilityMatrix::FULL_CASCADE;
    let mut parent_target = ComputedStyle::initial();
    parent_target.text.color = ColorRgba::new(0, 0, 255, 255);
    parent_target.text.font_size = FixedPx::from_px_i32(24);

    let mut parent_anim = parent_target.clone();
    parent_anim.text.color = ColorRgba::new(255, 0, 0, 255);
    parent_anim.text.font_size = FixedPx::from_px_i32(20);

    // 子元素未显式设置 `color`，但显式覆写了 `font-size`，且 `border-left-color` 依赖初始 `currentColor`。
    let mut child = ComputedStyle::initial();
    child.text.color = parent_target.text.color;
    child.text.font_size = FixedPx::from_px_i32(14);
    child.paint.border_color.left = parent_target.text.color;
    let mut explicit = WrittenProperties::EMPTY;
    explicit.insert(StandardProperty::FontSize);

    let flags =
        apply_inherited_animation_deltas(&parent_target, &parent_anim, explicit, &mut child, &env);
    assert!(flags.contains(AnimCategoryFlags::PAINT));
    assert!(flags.contains(AnimCategoryFlags::AFFECTS_CURRENT_COLOR));
    assert_eq!(child.text.color, ColorRgba::new(255, 0, 0, 255));
    assert_eq!(
        child.paint.border_color.left,
        ColorRgba::new(255, 0, 0, 255)
    );
    // 显式覆写的 `font-size` 不受父级动画覆盖。
    assert_eq!(child.text.font_size, FixedPx::from_px_i32(14));

    // `resync_animated_current_color` 跳过独立动画中的 `border-top-color`。
    let mut explicit_anim = WrittenProperties::EMPTY;
    explicit_anim.insert(StandardProperty::BorderTopColor);
    child.paint.border_color.top = ColorRgba::new(0, 255, 0, 255);
    child.text.color = ColorRgba::new(10, 20, 30, 255);
    resync_animated_current_color(&mut child, &env, explicit_anim);
    assert_eq!(child.paint.border_color.top, ColorRgba::new(0, 255, 0, 255));
    assert_eq!(
        child.paint.border_color.right,
        ColorRgba::new(10, 20, 30, 255)
    );
}

#[test]
fn keyframes_var_substitution_per_stop_easing_direction_and_fill_modes() {
    let sheet = CompiledSheet::parse_css(
        r#"
            @keyframes enter-slide {
                from {
                    opacity: var(--enter-opacity, 0);
                    transform: translateY(-20px);
                    animation-timing-function: linear;
                }
                50% {
                    opacity: 0.5;
                    transform: translateY(-10px);
                    animation-timing-function: steps(2, jump-end);
                }
                to {
                    opacity: 1;
                    transform: translateY(0px);
                    opacity: 0 !important;
                }
            }
            "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse keyframes");
    let kf = sheet.keyframes().first().expect("keyframes def");

    let mut env = Environment::new();
    env.capability = CapabilityMatrix::FULL_CASCADE;
    let var_id = CustomPropId::try_intern("--enter-opacity").expect("intern var");
    let mut base = ComputedStyle::initial();
    let mut custom = CustomProps::default();
    custom
        .values
        .insert(var_id, CustomPropValue::Valid("0.1".to_owned()));
    base.custom = Some(Arc::new(custom));

    let timeline = CompiledKeyframeTimeline::compile(kf, &base, &env);
    assert_eq!(timeline.stops.len(), 3);
    assert!(
        timeline
            .animated_standard
            .contains(StandardProperty::Opacity)
    );
    assert!(
        timeline
            .animated_standard
            .contains(StandardProperty::Transform)
    );

    let layer = ResolvedAnimationLayer {
        name: Arc::from("enter-slide"),
        duration_ms: 1000,
        easing: EasingFunction::LINEAR,
        delay_ms: 200,
        iteration_count: AnimationIterationCountVal::Finite(MotionFloat::from_f64(1.0)),
        direction: AnimationDirectionVal::Normal,
        fill_mode: AnimationFillModeVal::Both,
        play_state: AnimationPlayStateVal::Running,
    };

    // 1. 延迟前 `fill-mode: both` 应用 `0%` 停点（读取 `--enter-opacity: 0.1`）。
    let mut out = base.clone();
    let r_before = evaluate_keyframe_timeline(&timeline, &base, &layer, 100.0, &env, &mut out);
    assert!(r_before.active && r_before.applied && !r_before.finished);
    assert!((out.paint.opacity.to_f64() - 0.1).abs() < 1e-4);

    // 2. 第一段中点（elapsed = 450ms -> active = 250ms -> p = 0.25 -> local = 0.5, linear）。
    let mut out = base.clone();
    let r_mid1 = evaluate_keyframe_timeline(&timeline, &base, &layer, 450.0, &env, &mut out);
    assert!(r_mid1.active && r_mid1.applied);
    assert!((out.paint.opacity.to_f64() - 0.3).abs() < 1e-4);

    // 3. 第二段使用 `50%` 停点覆写的 `steps(2, jump-end)`：active = 600ms -> p = 0.6 -> local = 0.2 -> step 0 -> opacity 0.5。
    let mut out = base.clone();
    let _ = evaluate_keyframe_timeline(&timeline, &base, &layer, 800.0, &env, &mut out);
    assert!((out.paint.opacity.to_f64() - 0.5).abs() < 1e-4);
    // active = 800ms -> p = 0.8 -> local = 0.6 -> step 1/2 = 0.5 -> opacity 0.75。
    let mut out = base.clone();
    let _ = evaluate_keyframe_timeline(&timeline, &base, &layer, 1000.0, &env, &mut out);
    assert!((out.paint.opacity.to_f64() - 0.75).abs() < 1e-4);

    // 4. 结束后 `fill-mode: both` 冻结在 `to` 停点，且 `!important` 声明被规范忽略（opacity == 1.0）。
    let mut out = base.clone();
    let r_after = evaluate_keyframe_timeline(&timeline, &base, &layer, 1500.0, &env, &mut out);
    assert!(!r_after.active && r_after.applied && r_after.finished);
    assert_eq!(out.paint.opacity, FixedFactor::ONE);

    // 5. `alternate` 第 2 轮反向播放（1500ms 处为第 2 轮中点，向后回到 50%）。
    let mut alt_layer = layer.clone();
    alt_layer.delay_ms = 0;
    alt_layer.iteration_count = AnimationIterationCountVal::Finite(MotionFloat::from_f64(2.0));
    alt_layer.direction = AnimationDirectionVal::Alternate;
    alt_layer.easing = EasingFunction::Steps {
        count: 4,
        position: StepPosition::JumpEnd,
    };
    let mut out = base.clone();
    let r_alt = evaluate_keyframe_timeline(&timeline, &base, &alt_layer, 1750.0, &env, &mut out);
    assert!(r_alt.active && r_alt.applied);
    // iter 1 reversed: raw_p = 0.75 -> directed_p = 0.25 -> linear 0.1..0.5 中点 = 0.3。
    assert!((out.paint.opacity.to_f64() - 0.3).abs() < 1e-4);

    // 6. `Resolve` 与 `StyleLayers` 集成：确保隐式 `0%` 停点取自元素解析后的 `base_style`。
    let s2 = CompiledSheet::parse_css(
        "@keyframes pulse-half { 50% { opacity: 0.5; } } .box { opacity: 0.8; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse");
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let resolved = Resolve::resolve_layers(
        &StyleLayers {
            base: &[],
            components: &[&s2],
            utilities: &[],
            inline: &[],
        },
        &facts,
        &Inherited::default(),
        None,
        &env,
    )
    .expect("resolve");
    let tl2 = CompiledKeyframeTimeline::compile(&s2.keyframes()[0], &resolved, &env);
    let mut out2 = resolved.clone();
    let simple_layer = ResolvedAnimationLayer {
        name: Arc::from("pulse-half"),
        duration_ms: 1000,
        easing: EasingFunction::LINEAR,
        delay_ms: 0,
        iteration_count: AnimationIterationCountVal::Infinite,
        direction: AnimationDirectionVal::Normal,
        fill_mode: AnimationFillModeVal::None,
        play_state: AnimationPlayStateVal::Running,
    };
    let _ = evaluate_keyframe_timeline(&tl2, &resolved, &simple_layer, 250.0, &env, &mut out2);
    // 0% 隐式取自 base (0.8)，50% 为 0.5，25% 处应为 0.65。
    assert!((out2.paint.opacity.to_f64() - 0.65).abs() < 1e-4);
}
