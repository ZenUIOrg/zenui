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
    RegisteredProps, Transform2dOp, VisibilityVal, ZIndexVal,
};
use super::super::facts::{Environment, Facts, NodeFacts};
use super::super::motion_ir::{
    AnimationDirectionVal, AnimationFillModeVal, AnimationIterationCountVal, AnimationPlayStateVal,
    EasingFunction, LinearEasingStop, MotionFloat, ResolvedAnimationLayer, StepPosition,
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

#[test]
fn extreme_integer_spans_step_stop_boundaries_unequal_transforms_and_inherited_current_color() {
    let env = Environment::new();

    // 1. `z-index` 与 `order` 极端跨度（`i32::MIN..=i32::MAX`）不得有符号减法溢出。
    let mut from_int = ComputedStyle::default();
    from_int.layout.z_index = ZIndexVal::Integer(i32::MIN);
    from_int.layout.order = i32::MIN;
    let mut to_int = ComputedStyle::default();
    to_int.layout.z_index = ZIndexVal::Integer(i32::MAX);
    to_int.layout.order = i32::MAX;
    let mid_int = Animate::interpolate_styles(&from_int, &to_int, 0.5, false, &env);
    assert!(
        matches!(mid_int.layout.z_index, ZIndexVal::Integer(z) if z.abs() <= 1),
        "z-index midpoint must not overflow, got {:?}",
        mid_int.layout.z_index
    );
    assert!(
        mid_int.layout.order.abs() <= 1,
        "order midpoint must not overflow, got {}",
        mid_int.layout.order
    );

    // 2. `@keyframes` 精确停点（0%/50%/100%）须按 `s0_easing.sample(local_p, before_flag)` 求值：
    //    覆盖 `step-start`、`steps(4, jump-start)`、`linear(0.3 0%, 0.7 100%)` 与 `reverse + forwards` 的 `before_flag`。
    let kf_sheet = CompiledSheet::parse_css(
        "@keyframes step-kf { from { opacity: 0; } to { opacity: 1; } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse step-kf");
    let base = ComputedStyle::default();
    let tl = CompiledKeyframeTimeline::compile(&kf_sheet.keyframes()[0], &base, &env);

    let step_start_layer = ResolvedAnimationLayer {
        name: Arc::from("step-kf"),
        duration_ms: 1000,
        easing: EasingFunction::Steps {
            count: 1,
            position: StepPosition::JumpStart,
        },
        delay_ms: 0,
        iteration_count: AnimationIterationCountVal::Finite(MotionFloat::from_f64(1.0)),
        direction: AnimationDirectionVal::Normal,
        fill_mode: AnimationFillModeVal::Both,
        play_state: AnimationPlayStateVal::Running,
    };
    let mut out = base.clone();
    let _ = evaluate_keyframe_timeline(&tl, &base, &step_start_layer, 0.0, &env, &mut out);
    assert!(
        (out.paint.opacity.to_f64() - 1.0).abs() < 1e-4,
        "step-start at active t=0 must jump to 1.0, got {}",
        out.paint.opacity.to_f64()
    );

    let lin_layer = ResolvedAnimationLayer {
        easing: EasingFunction::Linear(Arc::from([
            LinearEasingStop {
                value: MotionFloat::from_f64(0.3),
                progress: MotionFloat::from_f64(0.0),
            },
            LinearEasingStop {
                value: MotionFloat::from_f64(0.7),
                progress: MotionFloat::from_f64(1.0),
            },
        ])),
        ..step_start_layer.clone()
    };
    let mut out0 = base.clone();
    let _ = evaluate_keyframe_timeline(&tl, &base, &lin_layer, 0.0, &env, &mut out0);
    assert!((out0.paint.opacity.to_f64() - 0.3).abs() < 1e-4);
    let mut out1 = base.clone();
    let _ = evaluate_keyframe_timeline(&tl, &base, &lin_layer, 1000.0, &env, &mut out1);
    assert!((out1.paint.opacity.to_f64() - 0.7).abs() < 1e-4);

    // `direction: reverse; fill-mode: forwards` 结束后 `before_flag == true`，`steps(4, jump-end)` 在 0% 侧保持 0。
    let rev_layer = ResolvedAnimationLayer {
        easing: EasingFunction::Steps {
            count: 4,
            position: StepPosition::JumpStart,
        },
        direction: AnimationDirectionVal::Reverse,
        fill_mode: AnimationFillModeVal::Forwards,
        ..step_start_layer
    };
    let mut out_rev = base.clone();
    let _ = evaluate_keyframe_timeline(&tl, &base, &rev_layer, 1500.0, &env, &mut out_rev);
    assert!(
        out_rev.paint.opacity.to_f64() < 1e-4,
        "reverse forwards after-phase before_flag=true must yield 0.0 on jump-start, got {}",
        out_rev.paint.opacity.to_f64()
    );

    // 3. 不等长共享前缀变换列表：`translateX(0%) -> translateX(50%) rotate(90deg)` 须补齐单位算子连续插值。
    let tr_sheet = CompiledSheet::parse_css(
        ".a { transform: translateX(0%); } .b { transform: translateX(50%) rotate(90deg); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse tr");
    let tr_layers = StyleLayers {
        components: &[&tr_sheet],
        ..StyleLayers::EMPTY
    };
    let tr_a = Resolve::resolve_layers(
        &tr_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("a")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("a");
    let tr_b = Resolve::resolve_layers(
        &tr_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("b")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("b");
    let tr_mid = Animate::interpolate_styles(&tr_a, &tr_b, 0.5, false, &env);
    let ops = tr_mid
        .effects
        .as_deref()
        .and_then(|e| e.transform_ops.as_deref())
        .expect("interpolated transform ops");
    assert_eq!(ops.len(), 2, "padded prefix transform list must keep 2 ops");
    assert!(matches!(
        ops[0],
        Transform2dOp::Translate(LengthPercentage::Percent(p), _) if (p.to_f64_percent() - 25.0).abs() < 1e-3
    ));
    assert!(matches!(
        ops[1],
        Transform2dOp::Rotate(deg) if (deg.to_f64_deg() - 45.0).abs() < 1e-3
    ));

    // 4. 显式 `color: inherit` / `unset` 与 `border-color: currentColor` 须随父动画重算。
    let inherit_sheet = CompiledSheet::parse_css(
        ".p1 { color: rgb(255, 0, 0); } \
         .p2 { color: rgb(0, 0, 255); } \
         .c { color: inherit; border-top: 2px solid currentColor; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse inherit");
    let inherit_layers = StyleLayers {
        components: &[&inherit_sheet],
        ..StyleLayers::EMPTY
    };
    let p_target = Resolve::resolve_layers(
        &inherit_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("p2")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("p2");
    let p_anim = Resolve::resolve_layers(
        &inherit_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("p1")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("p1");
    let child_out = Resolve::resolve_layers_with_written(
        &inherit_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("c")),
        &Inherited::from_parent(&p_target),
        Some(&p_target),
        &env,
    )
    .expect("child");
    assert!(
        child_out
            .inherited_forwarded
            .contains(StandardProperty::Color),
        "`color: inherit` must be recorded in inherited_forwarded"
    );
    let effective_written = child_out
        .written_explicit
        .without(child_out.inherited_forwarded);
    let mut child_anim = child_out.style.clone();
    let _ = apply_inherited_animation_deltas(
        &p_target,
        &p_anim,
        effective_written,
        &mut child_anim,
        &env,
    );
    assert_eq!(child_anim.text.color, ColorRgba([255, 0, 0, 255]));
    assert_eq!(
        child_anim.paint.border_color.top,
        ColorRgba([255, 0, 0, 255]),
        "explicit `border-top: 2px solid currentColor` must resync with parent's animated color"
    );
}

#[test]
fn current_color_marker_sync_in_keyframes_and_child_color_override_isolation() {
    let env = Environment::new();
    let sheet = CompiledSheet::parse_css(
        "@keyframes deco-red-green { \
            from { text-decoration-color: rgb(255, 0, 0); } \
            to { text-decoration-color: rgb(0, 255, 0); } \
         } \
         .host { \
            color: rgb(0, 0, 255); \
            text-decoration-line: underline; \
            animation: deco-red-green 200ms linear; \
         } \
         .p-a { color: rgb(255, 0, 0); fill: color-mix(in srgb, currentColor 50%, rgb(255, 255, 255)); } \
         .p-b { color: rgb(0, 0, 255); fill: color-mix(in srgb, currentColor 50%, rgb(255, 255, 255)); } \
         .child-override { color: rgb(255, 255, 0); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse sheet");
    let layers = StyleLayers {
        components: &[&sheet],
        ..StyleLayers::EMPTY
    };

    // 1. Keyframe 显式字面颜色停点必须清除 `base_style` 上默认的 `text-decoration-color: currentColor` 标记。
    let host = Resolve::resolve_layers(
        &layers,
        &Facts::standalone(NodeFacts::new("view").with_class("host")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("host");
    assert!(
        host.is_direct_current_color(StandardProperty::TextDecorationColor),
        "base_style must start with initial currentColor on text-decoration-color"
    );
    let kf = &sheet.keyframes()[0];
    let tl = CompiledKeyframeTimeline::compile(kf, &host, &env);
    let layer = host
        .effects
        .as_deref()
        .and_then(|e| e.motion.as_deref())
        .expect("motion")
        .resolved_animations()[0]
        .clone();
    let mut at_zero = host.clone();
    evaluate_keyframe_timeline(&tl, &host, &layer, 0.0, &env, &mut at_zero);
    assert_eq!(
        at_zero.text.text_decoration_color,
        ColorRgba([255, 0, 0, 255])
    );
    assert!(
        !at_zero.has_current_color_expr(StandardProperty::TextDecorationColor),
        "literal keyframe stop must clear symbolic currentColor marker at t=0"
    );
    let mut at_mid = host.clone();
    evaluate_keyframe_timeline(&tl, &host, &layer, 100.0, &env, &mut at_mid);
    assert!(
        !at_mid.has_current_color_expr(StandardProperty::TextDecorationColor),
        "interpolated keyframe midpoint must not retain symbolic currentColor marker"
    );

    // 2. 父元素仅动画 `color` 并携带继承的 `fill: color-mix(..., currentColor, ...)`；
    //    子节点覆写 `color: yellow` 时不得把父动画色覆盖到子节点的 `fill` 上。
    let p_target = Resolve::resolve_layers(
        &layers,
        &Facts::standalone(NodeFacts::new("view").with_class("p-b")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("p_b");
    let p_anim = Resolve::resolve_layers(
        &layers,
        &Facts::standalone(NodeFacts::new("view").with_class("p-a")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("p_a");
    let child_out = Resolve::resolve_layers_with_written(
        &layers,
        &Facts::standalone(NodeFacts::new("view").with_class("child-override")),
        &Inherited::from_parent(&p_target),
        Some(&p_target),
        &env,
    )
    .expect("child");
    let expected_fill = child_out.style.paint.fill;
    assert_eq!(
        expected_fill,
        Some(ColorRgba([255, 255, 128, 255])),
        "child fill must evaluate color-mix against child's own yellow color"
    );
    let mut child_anim = child_out.style.clone();
    let effective_written = child_out
        .written_explicit
        .without(child_out.inherited_forwarded);
    let _ = apply_inherited_animation_deltas(
        &p_target,
        &p_anim,
        effective_written,
        &mut child_anim,
        &env,
    );
    assert_eq!(
        child_anim.paint.fill, expected_fill,
        "child with overridden `color` must not inherit parent's resynced currentColor RGBA"
    );

    // 3. 父元素在两个不同 `currentColor` 模板之间切换继承 `text-shadow` 且子节点覆写 `color: yellow` 时，
    //    子节点继承新模板后必须立刻按自身 `yellow` 重算阴影色，而非残留父颜色。
    let ts_sheet = CompiledSheet::parse_css(
        ".pt1 { color: rgb(255, 0, 0); text-shadow: 0px 1px 0px currentColor; } \
         .pt2 { color: rgb(255, 0, 0); text-shadow: 0px 4px 0px currentColor; } \
         .ct { color: rgb(255, 255, 0); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse ts");
    let ts_layers = StyleLayers {
        components: &[&ts_sheet],
        ..StyleLayers::EMPTY
    };
    let pt_tgt = Resolve::resolve_layers(
        &ts_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("pt2")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("pt2");
    let pt_anim = Resolve::resolve_layers(
        &ts_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("pt1")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("pt1");
    let ct_out = Resolve::resolve_layers_with_written(
        &ts_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("ct")),
        &Inherited::from_parent(&pt_tgt),
        Some(&pt_tgt),
        &env,
    )
    .expect("ct");
    let mut ct_anim = ct_out.style.clone();
    let _ = apply_inherited_animation_deltas(
        &pt_tgt,
        &pt_anim,
        ct_out.written_explicit.without(ct_out.inherited_forwarded),
        &mut ct_anim,
        &env,
    );
    let ts_layers_out = ct_anim.paint.text_shadow.as_deref().expect("text shadow");
    assert_eq!(ts_layers_out[0].offset_y, FixedPx::from_px_i32(1));
    assert_eq!(
        ts_layers_out[0].color,
        ColorRgba([255, 255, 0, 255]),
        "inherited text-shadow switching currentColor templates must evaluate against child's own yellow color"
    );
}

#[test]
fn border_style_width_zeroing_across_interpolate_and_keyframes() {
    use super::super::animate_keyframes::{CompiledKeyframeTimeline, evaluate_keyframe_timeline};
    use super::super::motion_ir::{
        AnimationDirectionVal, AnimationFillModeVal, AnimationIterationCountVal,
        AnimationPlayStateVal, EasingFunction, MotionFloat, ResolvedAnimationLayer,
    };
    use super::super::sheet::CompiledSheet;
    use super::super::{
        BorderStyleVal, CapabilityMatrix, Facts, Inherited, NodeFacts, Resolve, StyleLayers,
    };

    let env = Environment::default();
    let sheet = CompiledSheet::parse_css(
        ".solid4 { border-style: none; border-top-width: 4px; border-top-style: solid; } \
         .none4 { border-style: none; border-top-width: 4px; border-top-style: none; } \
         .none6 { border-style: none; border-top-width: 6px; border-top-style: none; } \
         @keyframes stop-zero { from { border-top-style: none; border-top-width: 8px; } to { border-top-style: none; border-top-width: 8px; } } \
         @keyframes show-border { from { border-top-style: none; } to { border-top-style: solid; } } \
         @keyframes grow-under-none { from { border-top-width: 2px; } to { border-top-width: 10px; } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse border sheet");
    let layers = StyleLayers {
        components: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let resolve_cls = |cls: &str| {
        Resolve::resolve_layers(
            &layers,
            &Facts::standalone(NodeFacts::new("view").with_class(cls)),
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect(cls)
    };
    let solid4 = resolve_cls("solid4");
    let none4 = resolve_cls("none4");
    let none6 = resolve_cls("none6");

    // 1. `Animate::interpolate_styles` (`solid, 4px -> none, 0px`, `allow_discrete = true`):
    //    t=0.25 仍为 solid 且连续插值为 3px；t=0.75 翻转为 none，必须强制归零为 0px（不得残留 1px）。
    let mid25 = Animate::interpolate_styles(&solid4, &none4, 0.25, true, &env);
    assert_eq!(mid25.paint.border_style.top, BorderStyleVal::Solid);
    assert!((mid25.layout.border_width.top.to_f64_px() - 3.0).abs() < 0.05);
    let mid75 = Animate::interpolate_styles(&solid4, &none4, 0.75, true, &env);
    assert_eq!(mid75.paint.border_style.top, BorderStyleVal::None);
    assert_eq!(
        mid75.layout.border_width.top,
        FixedPx::ZERO,
        "interpolate_styles at t=0.75 with border-top-style: none must zero width"
    );

    let layer_for = |name: &str| ResolvedAnimationLayer {
        name: Arc::from(name),
        duration_ms: 200,
        delay_ms: 0,
        easing: EasingFunction::LINEAR,
        iteration_count: AnimationIterationCountVal::Finite(MotionFloat::from_f64(1.0)),
        direction: AnimationDirectionVal::Normal,
        fill_mode: AnimationFillModeVal::Forwards,
        play_state: AnimationPlayStateVal::Running,
    };
    let find_kf = |name: &str| {
        sheet
            .keyframes()
            .iter()
            .find(|k| k.name == name)
            .expect(name)
    };

    // 2. `@keyframes` 停点同时写 `border-top-style: none; border-top-width: 8px;` 编译态与求值态均须为 0px。
    let kf_zero = find_kf("stop-zero");
    let tl_zero = CompiledKeyframeTimeline::compile(kf_zero, &solid4, &env);
    assert!(
        tl_zero
            .stops
            .iter()
            .all(|s| s.style.layout.border_width.top == FixedPx::ZERO),
        "compiled keyframe stops with border-top-style: none must zero border-top-width"
    );
    let mut dst_zero = solid4.clone();
    let _ = evaluate_keyframe_timeline(
        &tl_zero,
        &solid4,
        &layer_for("stop-zero"),
        100.0,
        &env,
        &mut dst_zero,
    );
    assert_eq!(dst_zero.layout.border_width.top, FixedPx::ZERO);

    // 3. 基线 `border-top-style: none; border-top-width: 6px;` 上关键帧切换为 `solid`，
    //    `to` 停点编译与 t=75% 求值必须恢复 6px，t=25% 保持 0px。
    let kf_show = find_kf("show-border");
    let tl_show = CompiledKeyframeTimeline::compile(kf_show, &none6, &env);
    assert_eq!(
        tl_show.stops.last().unwrap().style.layout.border_width.top,
        FixedPx::from_px_i32(6)
    );
    let mut dst_show25 = none6.clone();
    let _ = evaluate_keyframe_timeline(
        &tl_show,
        &none6,
        &layer_for("show-border"),
        50.0,
        &env,
        &mut dst_show25,
    );
    assert_eq!(dst_show25.layout.border_width.top, FixedPx::ZERO);
    let mut dst_show75 = none6.clone();
    let _ = evaluate_keyframe_timeline(
        &tl_show,
        &none6,
        &layer_for("show-border"),
        150.0,
        &env,
        &mut dst_show75,
    );
    assert_eq!(dst_show75.layout.border_width.top, FixedPx::from_px_i32(6));

    // 4. 基线 `border-top-style: none` 上关键帧动画 `border-top-width: 2px -> 10px`，求值仍须归零。
    let kf_grow = find_kf("grow-under-none");
    let tl_grow = CompiledKeyframeTimeline::compile(kf_grow, &none4, &env);
    let mut dst_grow = none4.clone();
    let _ = evaluate_keyframe_timeline(
        &tl_grow,
        &none4,
        &layer_for("grow-under-none"),
        100.0,
        &env,
        &mut dst_grow,
    );
    assert_eq!(dst_grow.layout.border_width.top, FixedPx::ZERO);

    // 5. 多层 `@keyframes` 叠加（`evaluate_keyframe_timeline_layer` + 终态统一重同步）：
    //    后层无关 `opacity` 动画不得清掉前层 `border-top-width`；跨层 `border-top-style: solid` 可激活
    //    基线 `none` 上仅声明 `border-top-width` 的前层关键帧。
    use super::super::animate_keyframes::evaluate_keyframe_timeline_layer;
    use super::resync_animated_border_widths;
    let stack_sheet = CompiledSheet::parse_css(
        "@keyframes widen-s { from { border-top-width: 12px; } to { border-top-width: 20px; } } \
         @keyframes fade-s { from { opacity: 0.2; } to { opacity: 1; } } \
         @keyframes show-s { from { border-top-style: solid; } to { border-top-style: solid; } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("stack sheet");
    let find_stack = |name: &str| {
        stack_sheet
            .keyframes()
            .iter()
            .find(|k| k.name == name)
            .expect(name)
    };
    let tl_widen = CompiledKeyframeTimeline::compile(find_stack("widen-s"), &solid4, &env);
    let tl_fade = CompiledKeyframeTimeline::compile(find_stack("fade-s"), &solid4, &env);
    let mut dst_stack = solid4.clone();
    let r0 = evaluate_keyframe_timeline_layer(
        &tl_widen,
        &solid4,
        &layer_for("widen-s"),
        100.0,
        &mut dst_stack,
    );
    let r1 = evaluate_keyframe_timeline_layer(
        &tl_fade,
        &solid4,
        &layer_for("fade-s"),
        100.0,
        &mut dst_stack,
    );
    resync_animated_border_widths(&mut dst_stack, &solid4, r0.written.union(r1.written));
    assert!(
        (dst_stack.layout.border_width.top.to_f64_px() - 16.0).abs() < 0.1,
        "trailing opacity keyframe layer must not clobber earlier border-top-width layer"
    );

    let tl_widen_none = CompiledKeyframeTimeline::compile(find_stack("widen-s"), &none4, &env);
    let tl_show_s = CompiledKeyframeTimeline::compile(find_stack("show-s"), &none4, &env);
    let mut dst_cross = none4.clone();
    let rc0 = evaluate_keyframe_timeline_layer(
        &tl_widen_none,
        &none4,
        &layer_for("widen-s"),
        100.0,
        &mut dst_cross,
    );
    let rc1 = evaluate_keyframe_timeline_layer(
        &tl_show_s,
        &none4,
        &layer_for("show-s"),
        100.0,
        &mut dst_cross,
    );
    resync_animated_border_widths(&mut dst_cross, &none4, rc0.written.union(rc1.written));
    assert_eq!(dst_cross.paint.border_style.top, BorderStyleVal::Solid);
    assert!(
        (dst_cross.layout.border_width.top.to_f64_px() - 16.0).abs() < 0.1,
        "width-only keyframes compiled on none base must preserve width when another layer restores solid"
    );

    // 低层显式写入 border-top-color + 高层仅动画 color：累计掩码下的统一 currentColor 重同步
    // 必须更新其他未声明边（如 border-right-color）但绝不覆盖低层显式声明的 border-top-color。
    let col_sheet = CompiledSheet::parse_css(
        r"
        @keyframes btop-green {
            from { border-top-color: rgb(0, 255, 0); }
            to { border-top-color: rgb(0, 255, 0); }
        }
        @keyframes col-red {
            from { color: rgb(255, 0, 0); }
            to { color: rgb(255, 0, 0); }
        }
        ",
        CapabilityMatrix::CURRENT,
    )
    .expect("col stack sheet");
    let find_col = |name: &str| {
        col_sheet
            .keyframes()
            .iter()
            .find(|k| k.name == name)
            .expect("kf")
    };
    let tl_btop = CompiledKeyframeTimeline::compile(find_col("btop-green"), &solid4, &env);
    let tl_col = CompiledKeyframeTimeline::compile(find_col("col-red"), &solid4, &env);
    let mut dst_col = solid4.clone();
    let rm0 = evaluate_keyframe_timeline_layer(
        &tl_btop,
        &solid4,
        &layer_for("btop-green"),
        100.0,
        &mut dst_col,
    );
    let rm1 = evaluate_keyframe_timeline_layer(
        &tl_col,
        &solid4,
        &layer_for("col-red"),
        100.0,
        &mut dst_col,
    );
    let col_written = rm0.written.union(rm1.written);
    resync_animated_current_color(&mut dst_col, &env, col_written);
    assert_eq!(
        dst_col.paint.border_color.top,
        ColorRgba::new(0, 255, 0, 255),
        "upper color keyframe layer must not clobber lower layer explicit border-top-color"
    );
    assert_eq!(
        dst_col.paint.border_color.right,
        ColorRgba::new(255, 0, 0, 255),
        "unwritten currentColor border sides must follow upper color keyframe layer"
    );
}

#[test]
fn transform_none_to_rotate_follows_css_transforms_at_t0_and_interpolates_across_wrap() {
    use super::super::sheet::CompiledSheet;
    use super::super::{CapabilityMatrix, Facts, Inherited, NodeFacts, Resolve, StyleLayers};

    let env = Environment::default();
    let sheet = CompiledSheet::parse_css(
        "@keyframes spin { to { transform: rotate(360deg); } } .s { animation: spin 1s linear infinite; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse spin");
    let layers = StyleLayers {
        components: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let base = Resolve::resolve_layers(
        &layers,
        &Facts::standalone(NodeFacts::new("view").with_class("s")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve base");
    let tl = CompiledKeyframeTimeline::compile(&sheet.keyframes()[0], &base, &env);
    let layer = base
        .effects
        .as_deref()
        .and_then(|e| e.motion.as_deref())
        .expect("motion")
        .resolved_animations()[0]
        .clone();
    // CSS Transforms 1：精确 `t == 0.0`（`0ms`/`1000ms`）保持 `transform: none` 以释放 OOF 包含块；
    // 任意 `(0, 1)` 进度（含跨周期 `1008ms`）持续插值产出非空 `Rotate(...)` 算子列表。
    for elapsed_ms in [0.0_f64, 1000.0_f64] {
        let mut out = base.clone();
        evaluate_keyframe_timeline(&tl, &base, &layer, elapsed_ms, &env, &mut out);
        assert_eq!(
            out.effects
                .as_deref()
                .and_then(|e| e.transform_ops.as_deref()),
            None,
            "elapsed={elapsed_ms}ms must evaluate to transform: none per CSS Transforms 1"
        );
    }
    for elapsed_ms in [16.0_f64, 992.0_f64, 1008.0_f64] {
        let mut out = base.clone();
        evaluate_keyframe_timeline(&tl, &base, &layer, elapsed_ms, &env, &mut out);
        assert!(
            matches!(
                out.effects
                    .as_deref()
                    .and_then(|e| e.transform_ops.as_deref()),
                Some([Transform2dOp::Rotate(_)])
            ),
            "elapsed={elapsed_ms}ms must interpolate active Rotate op"
        );
    }
}
