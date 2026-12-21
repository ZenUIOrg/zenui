//! 纯旧 `StyleList` 通道到统一 [`MotionEngine`] 的轻量双向适配器。
//!
//! 仅在快照未启用新级联引擎（`!cascade.is_active()`）且元素声明了旧 `transition-*` 或
//! `animate-spin`/`animate-pulse` 时触发：把 `ResolvedStyle` 投影为 [`ComputedStyle`]
//! （含 [`MotionStyle`]），经由同一 [`super::motion_engine::MotionEngine`] 求值后再写回
//! `(ResolvedStyle, Option<CascadeTransform>)`，彻底消除双动画引擎与 sRGB/Oklab 分叉。

use std::sync::Arc;

use zenui_style::cascade::motion_ir::{
    AnimationDirectionVal, AnimationFillModeVal, AnimationIterationCountVal, AnimationNameVal,
    AnimationPlayStateVal, EasingFunction, MotionStyle, TransitionBehaviorVal, TransitionTarget,
};
use zenui_style::cascade::{
    BorderRadii, BoxEdges, BoxShadowLayer, ColorRgba, ComputedStyle, Effects, FixedFactor, FixedMs,
    FixedPx, LengthPercentage, StandardProperty, TransitionEasing, TransitionPropertyMask,
};
use zenui_style::{Color, LoopAnimation, PaintTransform};

use super::cascade_bridge_conv::{append_legacy_transform_ops, try_pack_legacy_transform};
use super::motion::CascadeTransform;
use super::style::{ResolvedStyle, Shadow};

/// 判断纯旧通道元素是否需要进入统一 `MotionEngine`（无过渡且无循环动画时零开销跳过）。
pub(super) fn legacy_needs_motion(resolved: ResolvedStyle) -> bool {
    resolved.transition().is_some_and(|tr| {
        tr.duration_millis() > 0 && tr.properties() != TransitionPropertyMask::NONE
    }) || resolved.animation().is_running()
}

fn color_to_rgba(c: Option<Color>) -> ColorRgba {
    match c {
        Some(Color::Literal(rgba)) => ColorRgba(rgba),
        _ => ColorRgba::TRANSPARENT,
    }
}

/// 将纯旧通道 `ResolvedStyle` 投影为供统一 `MotionEngine` 求值的 [`ComputedStyle`]。
pub(super) fn legacy_resolved_to_computed(
    resolved: ResolvedStyle,
    cascade_transform: Option<&CascadeTransform>,
) -> ComputedStyle {
    let mut style = ComputedStyle::initial();
    // 纯旧 `StyleList` 通道全部颜色均已解析为具体字面色，必须清除默认 `currentColor` 掩码，
    // 避免文本 `color` 过渡时 `resync_animated_current_color` 覆盖显式边框或轮廓色。
    for prop in [
        StandardProperty::BorderTopColor,
        StandardProperty::BorderRightColor,
        StandardProperty::BorderBottomColor,
        StandardProperty::BorderLeftColor,
        StandardProperty::OutlineColor,
        StandardProperty::TextDecorationColor,
    ] {
        style.clear_current_color_expr(prop);
    }
    style.paint.background_color = color_to_rgba(resolved.background());
    style.text.color = color_to_rgba(resolved.text_color());
    let bc = color_to_rgba(resolved.border_color());
    style.paint.border_color = BoxEdges::all(bc);
    style.paint.outline_color = color_to_rgba(resolved.outline_color());
    style.paint.opacity = FixedFactor::from_f64(f64::from(resolved.opacity()));

    let rad_lp = if let Some(lp) = resolved.radius_lp() {
        lp
    } else if resolved.is_radius_full() {
        LengthPercentage::Px(FixedPx::from_px_i32(9999))
    } else {
        LengthPercentage::Px(FixedPx::from_f64_px(f64::from(resolved.radius())))
    };
    style.paint.border_radius = BorderRadii {
        top_left: rad_lp,
        top_right: rad_lp,
        bottom_right: rad_lp,
        bottom_left: rad_lp,
    };

    if let Some(sh) = resolved.shadow() {
        style.paint.box_shadow = Some(Arc::from([BoxShadowLayer {
            inset: false,
            offset_x: FixedPx::from_f64_px(f64::from(sh.offset_x())),
            offset_y: FixedPx::from_f64_px(f64::from(sh.offset_y())),
            blur_radius: FixedPx::from_f64_px(f64::from(sh.blur())),
            spread_radius: FixedPx::from_f64_px(f64::from(sh.spread())),
            color: ColorRgba(sh.color()),
        }]));
    }

    let mut eff = Effects::default();
    if let Some(ops) = cascade_transform.and_then(CascadeTransform::ops) {
        eff.transform_ops = Some(Arc::from(ops));
    } else if resolved.has_declared_transform() || !resolved.transform().is_identity() {
        let mut ops = Vec::new();
        append_legacy_transform_ops(
            resolved.transform(),
            resolved.has_declared_transform(),
            &mut ops,
        );
        if !ops.is_empty() {
            eff.transform_ops = Some(Arc::from(ops));
        }
    }

    let mut motion = MotionStyle::default();
    if let Some(tr) = resolved.transition()
        && tr.duration_millis() > 0
        && tr.properties() != TransitionPropertyMask::NONE
    {
        let mask = tr.properties();
        let targets = if mask == TransitionPropertyMask::ALL {
            vec![TransitionTarget::All]
        } else {
            let mut v = Vec::new();
            for (bit, prop) in [
                (TransitionPropertyMask::COLOR, StandardProperty::Color),
                (
                    TransitionPropertyMask::BACKGROUND_COLOR,
                    StandardProperty::BackgroundColor,
                ),
                (
                    TransitionPropertyMask::BORDER_COLOR,
                    StandardProperty::BorderColor,
                ),
                (
                    TransitionPropertyMask::OUTLINE_COLOR,
                    StandardProperty::OutlineColor,
                ),
                (TransitionPropertyMask::OPACITY, StandardProperty::Opacity),
                (
                    TransitionPropertyMask::BORDER_RADIUS,
                    StandardProperty::BorderRadius,
                ),
                (
                    TransitionPropertyMask::BOX_SHADOW,
                    StandardProperty::BoxShadow,
                ),
                (
                    TransitionPropertyMask::TRANSFORM,
                    StandardProperty::Transform,
                ),
            ] {
                if mask.contains(bit) {
                    v.push(TransitionTarget::Standard(prop));
                }
            }
            if v.is_empty() {
                vec![TransitionTarget::None]
            } else {
                v
            }
        };
        motion.transition_properties = Some(Arc::from(targets));
        motion.transition_durations = Some(Arc::from([FixedMs::from_f64_ms(f64::from(
            tr.duration_millis(),
        ))]));
        motion.transition_easings = Some(Arc::from([EasingFunction::CubicBezier(
            tr.to_exact_easing(),
        )]));
        motion.transition_delays = Some(Arc::from([FixedMs::ZERO]));
        motion.transition_behaviors = Some(Arc::from([TransitionBehaviorVal::Normal]));
    }

    if resolved.animation().is_running() {
        let (name, default_dur, default_ease) = match resolved.animation() {
            LoopAnimation::Spin => ("spin", 1000u32, TransitionEasing::LINEAR),
            LoopAnimation::Pulse => ("pulse", 1600u32, TransitionEasing::EASE_IN_OUT),
            LoopAnimation::None => unreachable!(),
        };
        let dur = resolved.loop_period_ms().unwrap_or(default_dur);
        let ease = resolved.loop_easing().unwrap_or(default_ease);
        motion.animation_names = Some(Arc::from([AnimationNameVal::Named(Arc::from(name))]));
        motion.animation_durations = Some(Arc::from([FixedMs::from_f64_ms(f64::from(dur))]));
        motion.animation_easings = Some(Arc::from([EasingFunction::CubicBezier(ease)]));
        motion.animation_delays = Some(Arc::from([FixedMs::ZERO]));
        motion.animation_iteration_counts = Some(Arc::from([AnimationIterationCountVal::Infinite]));
        motion.animation_directions = Some(Arc::from([AnimationDirectionVal::Normal]));
        motion.animation_fill_modes = Some(Arc::from([AnimationFillModeVal::None]));
        motion.animation_play_states = Some(Arc::from([AnimationPlayStateVal::Running]));
    }

    if !motion.is_default() {
        eff.motion = Some(Arc::new(motion));
    }
    if eff != Effects::default() {
        style.effects = Some(Arc::new(eff));
    }
    style
}

/// 将统一 `MotionEngine` 输出的动画态 [`ComputedStyle`] 写回纯旧通道 `(ResolvedStyle, Option<CascadeTransform>)`。
pub(super) fn apply_legacy_animated_computed(
    mut base: ResolvedStyle,
    base_tr: Option<&CascadeTransform>,
    target_c: &ComputedStyle,
    anim_c: &ComputedStyle,
) -> (ResolvedStyle, Option<CascadeTransform>) {
    if anim_c.paint.background_color != target_c.paint.background_color
        && base.background().is_some()
    {
        base.background = Some(Color::Literal(anim_c.paint.background_color.to_array()));
    }
    if anim_c.text.color != target_c.text.color && base.text_color().is_some() {
        base.text_color = Some(Color::Literal(anim_c.text.color.to_array()));
    }
    if anim_c.paint.border_color.top != target_c.paint.border_color.top
        && base.border_color().is_some()
    {
        base.border_color = Some(Color::Literal(anim_c.paint.border_color.top.to_array()));
    }
    if anim_c.paint.outline_color != target_c.paint.outline_color && base.outline_color().is_some()
    {
        base.outline_color = Some(Color::Literal(anim_c.paint.outline_color.to_array()));
    }
    if anim_c.paint.opacity != target_c.paint.opacity {
        base.opacity = anim_c.paint.opacity.to_f32().clamp(0.0, 1.0);
    }
    if anim_c.paint.border_radius.top_left != target_c.paint.border_radius.top_left {
        match anim_c.paint.border_radius.top_left {
            LengthPercentage::Px(px) => {
                base.radius = px.to_f32_px().max(0.0);
                base.radius_full = false;
                base.radius_lp = None;
            }
            other => {
                base.radius_lp = Some(other);
                base.radius_full = false;
            }
        }
    }
    if anim_c.paint.box_shadow != target_c.paint.box_shadow {
        base.shadow = anim_c
            .paint
            .box_shadow
            .as_deref()
            .and_then(|list| list.first())
            .map(|sh| {
                Shadow::new(
                    sh.offset_x.to_f32_px(),
                    sh.offset_y.to_f32_px(),
                    sh.blur_radius.to_f32_px(),
                    sh.spread_radius.to_f32_px(),
                    sh.color.to_array(),
                )
            });
    }
    let mut cascade_tr = base_tr.cloned();
    let target_ops = target_c
        .effects
        .as_deref()
        .and_then(|e| e.transform_ops.as_deref());
    let anim_ops = anim_c
        .effects
        .as_deref()
        .and_then(|e| e.transform_ops.as_deref());
    if anim_ops != target_ops {
        match anim_ops {
            Some(ops) if !ops.is_empty() => {
                base.transform = try_pack_legacy_transform(ops).unwrap_or(PaintTransform::IDENTITY);
                base.has_declared_transform = true;
                cascade_tr = Some(CascadeTransform::new(Arc::from(ops)));
            }
            _ => {
                base.transform = PaintTransform::IDENTITY;
                base.has_declared_transform = false;
                cascade_tr = None;
            }
        }
    }
    (base, cascade_tr)
}
