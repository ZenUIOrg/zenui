//! S06 动效 CSS 值求值器与 resolve / inherit / reset 接入钩子（motion_ir 内部子模块）。

use std::sync::Arc;

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::*;
use crate::cascade::calc_eval::{CalcContext, EvalQty, eval_css_qty};
use crate::cascade::computed::ComputedStyle;
use crate::cascade::computed_typed::{
    BuiltinAnimationVal, TransitionEasing, TransitionPropertyMask,
};
use crate::cascade::decl_validate_fn::is_valid_timing_fn;
use crate::cascade::facts::Environment;
use crate::cascade::property::{CustomPropId, StandardProperty};
use crate::cascade::resolve_apply_eval::{
    eval_animation_iteration_count, eval_time_seconds, format_animation_name,
    format_transition_property,
};
use crate::cascade::resolve_format::format_timing_fn;
use crate::cascade::resolve_format_fx::format_keyword_value;
use crate::cascade::shorthand::serialize_css_value_raw;
use crate::cascade::types::FixedMs;

// ============================================================================
// 单源 CSS 动效值解析与规范化
// ============================================================================

fn comma_slice(value: &CssValue) -> &[CssValue] {
    match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        CssValue::Empty => &[],
        other => std::slice::from_ref(other),
    }
}

fn space_slice(value: &CssValue) -> &[CssValue] {
    match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        CssValue::Empty => &[],
        other => std::slice::from_ref(other),
    }
}

fn eval_number(value: &CssValue, ctx: &CalcContext) -> Option<f64> {
    match value {
        CssValue::Number(n) if n.is_finite() => Some(*n),
        CssValue::Calc(_) => match eval_css_qty(value, ctx)? {
            EvalQty::Number(n) if n.is_finite() => Some(n),
            EvalQty::Number(n) if n.is_nan() => Some(0.0),
            _ => None,
        },
        _ => None,
    }
}

fn eval_percentage_01(value: &CssValue, ctx: &CalcContext) -> Option<f64> {
    match value {
        CssValue::Percentage(p) if p.is_finite() => Some(*p / 100.0),
        CssValue::Calc(_) => match eval_css_qty(value, ctx)? {
            EvalQty::Percent(p) if p.is_finite() => Some(p / 100.0),
            _ => None,
        },
        _ => None,
    }
}

/// 将单个时间函数 AST 求值为类型化 [`EasingFunction`]。
pub(crate) fn eval_easing_function_single(
    item: &CssValue,
    ctx: &CalcContext,
) -> Option<EasingFunction> {
    if let CssValue::Ident(kw) = item {
        return match kw.to_ascii_lowercase().as_str() {
            "linear" => Some(EasingFunction::LINEAR),
            "ease" => Some(EasingFunction::EASE),
            "ease-in" => Some(EasingFunction::EASE_IN),
            "ease-out" => Some(EasingFunction::EASE_OUT),
            "ease-in-out" => Some(EasingFunction::EASE_IN_OUT),
            "step-start" => Some(EasingFunction::STEP_START),
            "step-end" => Some(EasingFunction::STEP_END),
            _ => None,
        };
    }
    let CssValue::Function { name, args } = item else {
        return None;
    };
    match name.to_ascii_lowercase().as_str() {
        "cubic-bezier" => {
            if args.len() != 4 {
                return None;
            }
            let x1 = eval_number(&args[0], ctx)?;
            let y1 = eval_number(&args[1], ctx)?;
            let x2 = eval_number(&args[2], ctx)?;
            let y2 = eval_number(&args[3], ctx)?;
            if !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) {
                return None;
            }
            Some(EasingFunction::CubicBezier(TransitionEasing::from_f64(
                x1, y1, x2, y2,
            )))
        }
        "steps" => {
            let (count_v, pos) = match args.as_slice() {
                [count] => (count, StepPosition::JumpEnd),
                [count, jump] => {
                    let CssValue::Ident(kw) = jump else {
                        return None;
                    };
                    let pos = match kw.to_ascii_lowercase().as_str() {
                        "jump-start" | "start" => StepPosition::JumpStart,
                        "jump-end" | "end" => StepPosition::JumpEnd,
                        "jump-none" => StepPosition::JumpNone,
                        "jump-both" => StepPosition::JumpBoth,
                        _ => return None,
                    };
                    (count, pos)
                }
                _ => return None,
            };
            let min_n = if pos == StepPosition::JumpNone { 2 } else { 1 };
            let raw = eval_number(count_v, ctx)?;
            let rounded = raw.round();
            if !rounded.is_finite() || rounded < f64::from(min_n) {
                return None;
            }
            let count = (rounded.min(f64::from(u32::MAX)) as u32).max(min_n);
            Some(EasingFunction::Steps {
                count,
                position: pos,
            })
        }
        "linear" => eval_linear_easing_function(args, ctx),
        _ => None,
    }
}

/// 按 CSS Easing Level 2 规范归一化 `linear(...)` 停点表（展平双百分比、单调夹取与均匀补齐缺省进度）。
fn eval_linear_easing_function(args: &[CssValue], ctx: &CalcContext) -> Option<EasingFunction> {
    if args.len() < 2 {
        return None;
    }
    let mut raw_stops: Vec<(f64, Option<f64>)> = Vec::with_capacity(args.len() * 2);
    for arg in args {
        let parts = space_slice(arg);
        match parts {
            [v] => {
                raw_stops.push((eval_number(v, ctx)?, None));
            }
            [a, b] => {
                if let (Some(val), Some(p)) = (eval_number(a, ctx), eval_percentage_01(b, ctx)) {
                    raw_stops.push((val, Some(p)));
                } else if let (Some(p), Some(val)) =
                    (eval_percentage_01(a, ctx), eval_number(b, ctx))
                {
                    raw_stops.push((val, Some(p)));
                } else {
                    return None;
                }
            }
            [a, b, c] => {
                if let (Some(val), Some(p1), Some(p2)) = (
                    eval_number(a, ctx),
                    eval_percentage_01(b, ctx),
                    eval_percentage_01(c, ctx),
                ) {
                    raw_stops.push((val, Some(p1)));
                    raw_stops.push((val, Some(p2)));
                } else if let (Some(p1), Some(p2), Some(val)) = (
                    eval_percentage_01(a, ctx),
                    eval_percentage_01(b, ctx),
                    eval_number(c, ctx),
                ) {
                    raw_stops.push((val, Some(p1)));
                    raw_stops.push((val, Some(p2)));
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if raw_stops.len() < 2 {
        return None;
    }
    if raw_stops[0].1.is_none() {
        raw_stops[0].1 = Some(0.0);
    }
    let last_idx = raw_stops.len() - 1;
    if raw_stops[last_idx].1.is_none() {
        raw_stops[last_idx].1 = Some(1.0);
    }
    // 单调非递减修正。
    let mut largest = f64::NEG_INFINITY;
    for (_, p) in &mut raw_stops {
        if let Some(val) = p {
            if *val < largest {
                *val = largest;
            } else {
                largest = *val;
            }
        }
    }
    // 线性补齐缺省输入进度区间。
    let mut i = 0;
    while i < raw_stops.len() {
        if raw_stops[i].1.is_some() {
            i += 1;
            continue;
        }
        let run_start = i;
        while i < raw_stops.len() && raw_stops[i].1.is_none() {
            i += 1;
        }
        let prev_idx = run_start - 1;
        let next_idx = i;
        let p0 = raw_stops[prev_idx].1?;
        let p1 = raw_stops[next_idx].1?;
        let span = (next_idx - prev_idx) as f64;
        for (offset, slot) in raw_stops[run_start..next_idx].iter_mut().enumerate() {
            let step = (offset + 1) as f64;
            slot.1 = Some(p0 + (p1 - p0) * (step / span));
        }
    }
    let normalized: Vec<LinearEasingStop> = raw_stops
        .into_iter()
        .map(|(v, p)| LinearEasingStop {
            value: MotionFloat::from_f64(v),
            progress: MotionFloat::from_f64(p.unwrap_or(0.0)),
        })
        .collect();
    Some(EasingFunction::Linear(Arc::from(normalized)))
}

/// 求值逗号分隔的缓动函数列表。
pub(crate) fn eval_easing_function_list(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<Vec<EasingFunction>> {
    let items = comma_slice(value);
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| eval_easing_function_single(item, ctx))
        .collect()
}

/// 求值逗号分隔的时间列表（毫秒定点列表），与 [`eval_time_seconds`] 语义一致。
pub(crate) fn eval_time_list_ms(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
    allow_auto: bool,
) -> Option<Vec<FixedMs>> {
    let layers = comma_slice(value);
    if layers.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(layers.len());
    for layer in layers {
        if allow_auto && matches!(layer, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
            out.push(FixedMs::ZERO);
            continue;
        }
        let is_calc = matches!(layer, CssValue::Calc(_));
        let EvalQty::Ms(raw_ms) = eval_css_qty(layer, ctx)? else {
            return None;
        };
        let literal_non_finite =
            matches!(layer, CssValue::Dimension { value, .. } if !value.is_finite());
        if !is_calc && (literal_non_finite || raw_ms.is_nan() || (non_negative && raw_ms < 0.0)) {
            return None;
        }
        let ms_f = if raw_ms.is_nan() || (non_negative && raw_ms < 0.0) {
            0.0
        } else {
            raw_ms
        };
        out.push(FixedMs::from_f64_ms(ms_f));
    }
    Some(out)
}

fn extract_ident(v: &CssValue) -> Option<String> {
    match v {
        CssValue::Ident(s) => Some(s.clone()),
        CssValue::Color(c) => c.ident_text().map(str::to_owned),
        _ => None,
    }
}

/// 求值 `transition-property` 多层目标列表。
pub(crate) fn eval_transition_targets(value: &CssValue) -> Option<Vec<TransitionTarget>> {
    let items = comma_slice(value);
    if items.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let name = extract_ident(item)?;
        if name.starts_with("--") {
            if name == "--" {
                out.push(TransitionTarget::Unknown(Arc::from("--")));
                continue;
            }
            let id = CustomPropId::try_intern(&name).ok()?;
            out.push(TransitionTarget::Custom(id));
            continue;
        }
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "none" => out.push(TransitionTarget::None),
            "all" => out.push(TransitionTarget::All),
            _ => match StandardProperty::from_css_name(&lower) {
                Some(std_prop) => out.push(TransitionTarget::Standard(std_prop)),
                None => out.push(TransitionTarget::Unknown(Arc::from(lower.as_str()))),
            },
        }
    }
    Some(out)
}

/// 求值 `transition-behavior` 多层列表。
pub(crate) fn eval_transition_behaviors(value: &CssValue) -> Option<Vec<TransitionBehaviorVal>> {
    let items = comma_slice(value);
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| {
            let CssValue::Ident(kw) = item else {
                return None;
            };
            match kw.to_ascii_lowercase().as_str() {
                "normal" => Some(TransitionBehaviorVal::Normal),
                "allow-discrete" => Some(TransitionBehaviorVal::AllowDiscrete),
                _ => None,
            }
        })
        .collect()
}

/// 求值 `animation-name` 多层列表。
pub(crate) fn eval_animation_names(value: &CssValue) -> Option<Vec<AnimationNameVal>> {
    let items = comma_slice(value);
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| match item {
            CssValue::Ident(s) if s.eq_ignore_ascii_case("none") => Some(AnimationNameVal::None),
            CssValue::Ident(s) => Some(AnimationNameVal::Named(Arc::from(s.as_str()))),
            CssValue::String(s) if !s.is_empty() => {
                Some(AnimationNameVal::Named(Arc::from(s.as_str())))
            }
            CssValue::Color(c) => c
                .ident_text()
                .map(|s| AnimationNameVal::Named(Arc::from(s))),
            _ => None,
        })
        .collect()
}

/// 求值 `animation-iteration-count` 多层列表。
pub(crate) fn eval_animation_iteration_counts(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<Vec<AnimationIterationCountVal>> {
    let items = comma_slice(value);
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| {
            if matches!(item, CssValue::Ident(s) if s.eq_ignore_ascii_case("infinite")) {
                return Some(AnimationIterationCountVal::Infinite);
            }
            let n = eval_number(item, ctx)?;
            if n < 0.0 && !matches!(item, CssValue::Calc(_)) {
                return None;
            }
            Some(AnimationIterationCountVal::Finite(MotionFloat::from_f64(
                n.max(0.0),
            )))
        })
        .collect()
}

/// 求值 `animation-direction` 多层列表。
pub(crate) fn eval_animation_directions(value: &CssValue) -> Option<Vec<AnimationDirectionVal>> {
    let items = comma_slice(value);
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| {
            let CssValue::Ident(kw) = item else {
                return None;
            };
            match kw.to_ascii_lowercase().as_str() {
                "normal" => Some(AnimationDirectionVal::Normal),
                "reverse" => Some(AnimationDirectionVal::Reverse),
                "alternate" => Some(AnimationDirectionVal::Alternate),
                "alternate-reverse" => Some(AnimationDirectionVal::AlternateReverse),
                _ => None,
            }
        })
        .collect()
}

/// 求值 `animation-fill-mode` 多层列表。
pub(crate) fn eval_animation_fill_modes(value: &CssValue) -> Option<Vec<AnimationFillModeVal>> {
    let items = comma_slice(value);
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| {
            let CssValue::Ident(kw) = item else {
                return None;
            };
            match kw.to_ascii_lowercase().as_str() {
                "none" => Some(AnimationFillModeVal::None),
                "forwards" => Some(AnimationFillModeVal::Forwards),
                "backwards" => Some(AnimationFillModeVal::Backwards),
                "both" => Some(AnimationFillModeVal::Both),
                _ => None,
            }
        })
        .collect()
}

/// 求值 `animation-play-state` 多层列表。
pub(crate) fn eval_animation_play_states(value: &CssValue) -> Option<Vec<AnimationPlayStateVal>> {
    let items = comma_slice(value);
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .map(|item| {
            let CssValue::Ident(kw) = item else {
                return None;
            };
            match kw.to_ascii_lowercase().as_str() {
                "running" => Some(AnimationPlayStateVal::Running),
                "paused" => Some(AnimationPlayStateVal::Paused),
                _ => None,
            }
        })
        .collect()
}

// ============================================================================
// Resolve / Inherit / Reset 统一接入钩子（保持 Effects::motion 规范折叠）
// ============================================================================

fn set_motion_opt<T: PartialEq>(
    style: &mut ComputedStyle,
    val: Option<Arc<[T]>>,
    set: impl FnOnce(&mut MotionStyle, Option<Arc<[T]>>),
) {
    if val.is_none()
        && style
            .effects
            .as_deref()
            .and_then(|e| e.motion.as_deref())
            .is_none()
    {
        return;
    }
    let eff = Arc::make_mut(style.effects.get_or_insert_with(Default::default));
    let motion = Arc::make_mut(eff.motion.get_or_insert_with(Default::default));
    set(motion, val);
    if motion.is_default() {
        eff.motion = None;
    }
}

fn opt_slice_unless<T: PartialEq>(list: Vec<T>, default_single: &T) -> Option<Arc<[T]>> {
    if list.len() == 1 && list[0] == *default_single {
        None
    } else {
        Some(Arc::from(list))
    }
}

/// 统一求值 13 个 `transition-*` / `animation-*` 物理长手并写入 `Effects` 与 `Effects::motion`。
///
/// 返回 `Some(css_text)` 表示已处理；返回 `None` 表示非动效属性（交由主分发继续）或值非法需忽略。
pub(crate) fn apply_motion_longhand(
    prop: StandardProperty,
    value: &CssValue,
    style: &mut ComputedStyle,
    calc_ctx: &CalcContext,
    env: &Environment,
) -> Option<Option<String>> {
    use StandardProperty as P;
    match prop {
        P::TransitionDuration | P::TransitionDelay | P::AnimationDuration | P::AnimationDelay => {
            let non_neg = matches!(prop, P::TransitionDuration | P::AnimationDuration);
            let allow_auto = prop == P::AnimationDuration;
            let Some((ms, txt)) = eval_time_seconds(value, calc_ctx, non_neg, allow_auto) else {
                return Some(None);
            };
            let list = eval_time_list_ms(value, calc_ctx, non_neg, allow_auto)?;
            let stored = opt_slice_unless(list, &FixedMs::ZERO);
            match prop {
                P::TransitionDuration => {
                    set_eff_scalar(style, ms, |e, x| e.transition_duration = x);
                    set_motion_opt(style, stored, |m, x| m.transition_durations = x);
                }
                P::TransitionDelay => {
                    set_eff_scalar(style, ms, |e, x| e.transition_delay = x);
                    set_motion_opt(style, stored, |m, x| m.transition_delays = x);
                }
                P::AnimationDuration => {
                    let is_current = env.capability.profile()
                        == crate::cascade::capability::CapabilityProfile::Current;
                    if txt == "auto" {
                        set_eff_scalar(style, FixedMs::ZERO, |e, x| e.animation_duration = x);
                        set_motion_opt(style, None, |m, x| m.animation_durations = x);
                        if let Some(c) = style.cssom.as_deref_mut() {
                            c.animation_duration_explicit = false;
                            c.animation_duration_unresolved = None;
                        }
                    } else {
                        set_eff_scalar(style, ms, |e, x| e.animation_duration = x);
                        set_motion_opt(style, stored, |m, x| m.animation_durations = x);
                        if !is_current {
                            let c = style.cssom_mut();
                            c.animation_duration_explicit = true;
                            c.animation_duration_unresolved = txt
                                .split(", ")
                                .any(|part| part == "auto")
                                .then(|| Arc::from(txt.as_str()));
                        }
                    }
                }
                P::AnimationDelay => {
                    set_eff_scalar(style, ms, |e, x| e.animation_delay = x);
                    set_motion_opt(style, stored, |m, x| m.animation_delays = x);
                }
                _ => {}
            }
            Some(Some(txt))
        }
        P::TransitionProperty => {
            if !crate::cascade::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Some(None);
            }
            let txt = format_transition_property(value);
            let mask = crate::cascade::computed_typed::eval_transition_property_mask(value);
            let targets = eval_transition_targets(value)
                .and_then(|l| opt_slice_unless(l, &TransitionTarget::All));
            set_eff_str(style, &txt, "all", |e, x| e.transition_property = x);
            set_eff_scalar(style, mask, |e, x| e.transition_property_mask = x);
            set_motion_opt(style, targets, |m, x| m.transition_properties = x);
            Some(Some(txt))
        }
        P::TransitionBehavior => {
            if !crate::cascade::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Some(None);
            }
            let txt = format_keyword_value(value);
            let list = eval_transition_behaviors(value)
                .and_then(|l| opt_slice_unless(l, &TransitionBehaviorVal::Normal));
            set_motion_opt(style, list, |m, x| m.transition_behaviors = x);
            Some(Some(txt))
        }
        P::TransitionTimingFunction | P::AnimationTimingFunction => {
            if !is_valid_timing_fn(value) {
                return Some(None);
            }
            let txt = format_timing_fn(value, calc_ctx);
            let easing =
                crate::cascade::computed_typed::eval_transition_easing_typed(value, calc_ctx)
                    .filter(|e| *e != TransitionEasing::EASE);
            let list = eval_easing_function_list(value, calc_ctx)
                .and_then(|l| opt_slice_unless(l, &EasingFunction::EASE));
            if prop == P::TransitionTimingFunction {
                set_eff_str(style, &txt, "ease", |e, x| e.transition_timing_function = x);
                set_eff_opt(style, easing, |e, x| e.transition_easing = x);
                set_motion_opt(style, list, |m, x| m.transition_easings = x);
            } else {
                set_eff_str(style, &txt, "ease", |e, x| e.animation_timing_function = x);
                set_eff_opt(style, easing, |e, x| e.animation_easing = x);
                set_motion_opt(style, list, |m, x| m.animation_easings = x);
            }
            Some(Some(txt))
        }
        P::AnimationName => {
            if !crate::cascade::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Some(None);
            }
            let txt = format_animation_name(value);
            let builtin = crate::cascade::computed_typed::eval_builtin_animation_name(value);
            let list = eval_animation_names(value)
                .and_then(|l| opt_slice_unless(l, &AnimationNameVal::None));
            set_eff_str(style, &txt, "none", |e, x| e.animation_name = x);
            set_eff_scalar(style, builtin, |e, x| e.builtin_animation = x);
            set_motion_opt(style, list, |m, x| m.animation_names = x);
            Some(Some(txt))
        }
        P::AnimationIterationCount => {
            let Some(txt) = eval_animation_iteration_count(value, calc_ctx) else {
                return Some(None);
            };
            let list = eval_animation_iteration_counts(value, calc_ctx)
                .and_then(|l| opt_slice_unless(l, &AnimationIterationCountVal::default()));
            set_eff_str(style, &txt, "1", |e, x| e.animation_iteration_count = x);
            set_motion_opt(style, list, |m, x| m.animation_iteration_counts = x);
            Some(Some(txt))
        }
        P::AnimationDirection => {
            if !crate::cascade::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Some(None);
            }
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            let list = eval_animation_directions(value)
                .and_then(|l| opt_slice_unless(l, &AnimationDirectionVal::Normal));
            set_eff_str(style, &txt, "normal", |e, x| e.animation_direction = x);
            set_motion_opt(style, list, |m, x| m.animation_directions = x);
            Some(Some(txt))
        }
        P::AnimationFillMode => {
            if !crate::cascade::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Some(None);
            }
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            let list = eval_animation_fill_modes(value)
                .and_then(|l| opt_slice_unless(l, &AnimationFillModeVal::None));
            set_eff_str(style, &txt, "none", |e, x| e.animation_fill_mode = x);
            set_motion_opt(style, list, |m, x| m.animation_fill_modes = x);
            Some(Some(txt))
        }
        P::AnimationPlayState => {
            if !crate::cascade::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Some(None);
            }
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            let list = eval_animation_play_states(value)
                .and_then(|l| opt_slice_unless(l, &AnimationPlayStateVal::Running));
            set_eff_str(style, &txt, "running", |e, x| e.animation_play_state = x);
            set_motion_opt(style, list, |m, x| m.animation_play_states = x);
            Some(Some(txt))
        }
        _ => None,
    }
}

/// 复制父级单个动效属性（供 `inherit` 处理调用）；若非动效属性返回 `false`。
pub(crate) fn inherit_motion_longhand(
    prop: StandardProperty,
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    is_current: bool,
) -> bool {
    use StandardProperty as P;
    let p_eff = parent.effects.as_deref();
    let p_mot = p_eff.and_then(|e| e.motion.as_deref());
    match prop {
        P::TransitionProperty => {
            set_eff_opt(
                style,
                p_eff.and_then(|e| e.transition_property.clone()),
                |e, v| e.transition_property = v,
            );
            set_eff_scalar(
                style,
                p_eff.map_or(TransitionPropertyMask::ALL, |e| e.transition_property_mask),
                |e, v| e.transition_property_mask = v,
            );
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.transition_properties.clone()),
                |m, v| m.transition_properties = v,
            );
        }
        P::TransitionDuration => {
            set_eff_scalar(
                style,
                p_eff.map_or(FixedMs::ZERO, |e| e.transition_duration),
                |e, v| e.transition_duration = v,
            );
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.transition_durations.clone()),
                |m, v| m.transition_durations = v,
            );
        }
        P::TransitionTimingFunction => {
            set_eff_opt(
                style,
                p_eff.and_then(|e| e.transition_timing_function.clone()),
                |e, v| e.transition_timing_function = v,
            );
            set_eff_opt(style, p_eff.and_then(|e| e.transition_easing), |e, v| {
                e.transition_easing = v
            });
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.transition_easings.clone()),
                |m, v| m.transition_easings = v,
            );
        }
        P::TransitionDelay => {
            set_eff_scalar(
                style,
                p_eff.map_or(FixedMs::ZERO, |e| e.transition_delay),
                |e, v| e.transition_delay = v,
            );
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.transition_delays.clone()),
                |m, v| m.transition_delays = v,
            );
        }
        P::TransitionBehavior => {
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.transition_behaviors.clone()),
                |m, v| m.transition_behaviors = v,
            );
        }
        P::AnimationName => {
            set_eff_opt(
                style,
                p_eff.and_then(|e| e.animation_name.clone()),
                |e, v| e.animation_name = v,
            );
            set_eff_scalar(
                style,
                p_eff.map_or(BuiltinAnimationVal::None, |e| e.builtin_animation),
                |e, v| e.builtin_animation = v,
            );
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.animation_names.clone()),
                |m, v| m.animation_names = v,
            );
        }
        P::AnimationDuration => {
            set_eff_scalar(
                style,
                p_eff.map_or(FixedMs::ZERO, |e| e.animation_duration),
                |e, v| e.animation_duration = v,
            );
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.animation_durations.clone()),
                |m, v| m.animation_durations = v,
            );
            if !is_current {
                let p_exp = parent
                    .cssom()
                    .is_some_and(|c| c.animation_duration_explicit);
                let p_unres = parent
                    .cssom()
                    .and_then(|c| c.animation_duration_unresolved.clone());
                if p_exp || p_unres.is_some() || style.cssom.is_some() {
                    let c = style.cssom_mut();
                    c.animation_duration_explicit = p_exp;
                    c.animation_duration_unresolved = p_unres.clone();
                }
                if let Some(raw) = &p_unres {
                    style.set_text_override(P::AnimationDuration, Arc::clone(raw));
                }
            }
        }
        P::AnimationTimingFunction => {
            set_eff_opt(
                style,
                p_eff.and_then(|e| e.animation_timing_function.clone()),
                |e, v| e.animation_timing_function = v,
            );
            set_eff_opt(style, p_eff.and_then(|e| e.animation_easing), |e, v| {
                e.animation_easing = v
            });
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.animation_easings.clone()),
                |m, v| m.animation_easings = v,
            );
        }
        P::AnimationDelay => {
            set_eff_scalar(
                style,
                p_eff.map_or(FixedMs::ZERO, |e| e.animation_delay),
                |e, v| e.animation_delay = v,
            );
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.animation_delays.clone()),
                |m, v| m.animation_delays = v,
            );
        }
        P::AnimationIterationCount => {
            set_eff_opt(
                style,
                p_eff.and_then(|e| e.animation_iteration_count.clone()),
                |e, v| e.animation_iteration_count = v,
            );
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.animation_iteration_counts.clone()),
                |m, v| m.animation_iteration_counts = v,
            );
        }
        P::AnimationDirection => {
            set_eff_opt(
                style,
                p_eff.and_then(|e| e.animation_direction.clone()),
                |e, v| e.animation_direction = v,
            );
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.animation_directions.clone()),
                |m, v| m.animation_directions = v,
            );
        }
        P::AnimationFillMode => {
            set_eff_opt(
                style,
                p_eff.and_then(|e| e.animation_fill_mode.clone()),
                |e, v| e.animation_fill_mode = v,
            );
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.animation_fill_modes.clone()),
                |m, v| m.animation_fill_modes = v,
            );
        }
        P::AnimationPlayState => {
            set_eff_opt(
                style,
                p_eff.and_then(|e| e.animation_play_state.clone()),
                |e, v| e.animation_play_state = v,
            );
            set_motion_opt(
                style,
                p_mot.and_then(|m| m.animation_play_states.clone()),
                |m, v| m.animation_play_states = v,
            );
        }
        _ => return false,
    }
    true
}

/// 将单个动效属性重置为 CSS 初始值（供 `initial` / `unset` / `revert` 调用）；非动效属性返回 `false`。
pub(crate) fn reset_motion_longhand(prop: StandardProperty, style: &mut ComputedStyle) -> bool {
    use StandardProperty as P;
    match prop {
        P::TransitionProperty => {
            if let Some(ref mut e) = style.effects {
                let e = Arc::make_mut(e);
                e.transition_property = None;
                e.transition_property_mask = Default::default();
            }
            set_motion_opt(style, None, |m, v| m.transition_properties = v);
        }
        P::TransitionDuration => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).transition_duration = Default::default();
            }
            set_motion_opt(style, None, |m, v| m.transition_durations = v);
        }
        P::TransitionTimingFunction => {
            if let Some(ref mut e) = style.effects {
                let e = Arc::make_mut(e);
                e.transition_timing_function = None;
                e.transition_easing = None;
            }
            set_motion_opt(style, None, |m, v| m.transition_easings = v);
        }
        P::TransitionDelay => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).transition_delay = Default::default();
            }
            set_motion_opt(style, None, |m, v| m.transition_delays = v);
        }
        P::TransitionBehavior => {
            set_motion_opt(style, None, |m, v| m.transition_behaviors = v);
        }
        P::AnimationName => {
            if let Some(ref mut e) = style.effects {
                let e = Arc::make_mut(e);
                e.animation_name = None;
                e.builtin_animation = Default::default();
            }
            set_motion_opt(style, None, |m, v| m.animation_names = v);
        }
        P::AnimationDuration => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_duration = Default::default();
            }
            set_motion_opt(style, None, |m, v| m.animation_durations = v);
            if let Some(c) = style.cssom.as_deref_mut() {
                c.animation_duration_explicit = false;
                c.animation_duration_unresolved = None;
            }
        }
        P::AnimationTimingFunction => {
            if let Some(ref mut e) = style.effects {
                let e = Arc::make_mut(e);
                e.animation_timing_function = None;
                e.animation_easing = None;
            }
            set_motion_opt(style, None, |m, v| m.animation_easings = v);
        }
        P::AnimationDelay => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_delay = Default::default();
            }
            set_motion_opt(style, None, |m, v| m.animation_delays = v);
        }
        P::AnimationIterationCount => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_iteration_count = None;
            }
            set_motion_opt(style, None, |m, v| m.animation_iteration_counts = v);
        }
        P::AnimationDirection => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_direction = None;
            }
            set_motion_opt(style, None, |m, v| m.animation_directions = v);
        }
        P::AnimationFillMode => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_fill_mode = None;
            }
            set_motion_opt(style, None, |m, v| m.animation_fill_modes = v);
        }
        P::AnimationPlayState => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_play_state = None;
            }
            set_motion_opt(style, None, |m, v| m.animation_play_states = v);
        }
        _ => return false,
    }
    true
}

fn set_eff_scalar<T: Default + PartialEq>(
    style: &mut ComputedStyle,
    val: T,
    set: impl FnOnce(&mut crate::cascade::computed_extras::Effects, T),
) {
    if style.effects.is_none() && val == T::default() {
        return;
    }
    let eff = Arc::make_mut(style.effects.get_or_insert_with(Default::default));
    set(eff, val);
}

fn set_eff_opt<T>(
    style: &mut ComputedStyle,
    val: Option<T>,
    set: impl FnOnce(&mut crate::cascade::computed_extras::Effects, Option<T>),
) {
    if style.effects.is_none() && val.is_none() {
        return;
    }
    let eff = Arc::make_mut(style.effects.get_or_insert_with(Default::default));
    set(eff, val);
}

fn set_eff_str(
    style: &mut ComputedStyle,
    val: &str,
    default_str: &str,
    set: impl FnOnce(&mut crate::cascade::computed_extras::Effects, Option<Arc<str>>),
) {
    let stored = (val != default_str).then(|| Arc::from(val));
    set_eff_opt(style, stored, set);
}
