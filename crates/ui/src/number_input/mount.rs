//! 数值输入的挂载：文本策略、提交/步进与字段组合。
//!
//! 编辑框绑定组件自己的文本 signal，输入只是结算本地文本；数值只在提交
//! （Enter、失焦、步进键）时写回。非法文本保留在编辑框中并进入无效状态，
//! 不会被截断、取前缀或静默改成边界值。合法值按 `min`/`max` 夹取后格式
//! 化回编辑框；值实际变化才调用应用回调。

use std::rc::Rc;

use zenui_runtime::{MountError, MountPlan, MountResult, Read, memo, signal};
use zenui_style::vocabulary::AttrKey;
use zenui_view::{
    BlurEvent, InputEvent, Key, KeyEvent, keyed_attr, on_blur, on_input as on_input_attr,
    on_keydown,
};

use super::policy::{NumberParse, NumberPolicy};
use super::{NumberInputHandler, NumberInputInitial, NumberInputOptions};
use crate::field::FieldFlag;
use crate::field::mount::{FieldSpec, mount_field, require_label, text_input_plan};

/// 挂载数值输入。
pub(crate) fn mount_number_input(
    label: String,
    value: NumberInputInitial,
    on_change: NumberInputHandler,
    options: NumberInputOptions,
) -> MountResult<MountPlan> {
    let name = "NumberInput";
    require_label(&label, name)?;
    let min = options.min_value();
    let max = options.max_value();
    validate_bounds(min, max, name)?;
    let step = options.step_value();
    if !step.is_finite() || step <= 0.0 {
        return Err(MountError::Component(name));
    }
    let initial = value.value();
    if let Some(initial) = initial
        && (!initial.is_finite() || !in_bounds(initial, min, max))
    {
        return Err(MountError::Component(name));
    }
    let page_steps = options.page_steps_value();
    let policy = match options.locale_value() {
        Some(provider) => NumberPolicy::Locale(provider.clone()),
        None => NumberPolicy::Canonical,
    };
    let initial_text = initial
        .map(|value| policy.format(value))
        .unwrap_or_default();
    let text = signal(initial_text);
    let numeric = signal(initial);
    let numeric_invalid = {
        let policy = policy.clone();
        memo(move || {
            let raw = text.get();
            if raw.trim().is_empty() {
                return false;
            }
            match policy.parse(&raw) {
                NumberParse::Value(value) => !in_bounds(value, min, max),
                NumberParse::Empty => false,
                NumberParse::Invalid => true,
            }
        })
    };
    let reported = options.field_options().invalid_flag().clone();
    let invalid = FieldFlag::Memo(memo(move || {
        reported.value_or(false) || numeric_invalid.get()
    }));
    let filled = FieldFlag::Memo(memo(move || !text.get().trim().is_empty()));
    let spec = FieldSpec::new(name, label, options.field_options())
        .with_filled(filled)
        .with_invalid(invalid);
    let placeholder = options.placeholder_text().to_owned();
    let max_length = options.max_length_value();
    let read_only = options.field_options().read_only_flag().clone();
    let disabled = options.field_options().disabled_flag().clone();

    let commit: Rc<dyn Fn()> = {
        let policy = policy.clone();
        let handler = on_change.clone();
        Rc::new(move || {
            let raw = text.get();
            match policy.parse(&raw) {
                NumberParse::Empty => {
                    if !raw.trim().is_empty() {
                        text.set(String::new());
                    }
                    if numeric.get().is_some() {
                        numeric.set(None);
                        handler.call(None);
                    }
                }
                NumberParse::Value(value) => {
                    let clamped = clamp(value, min, max);
                    let canonical = policy.format(clamped);
                    if text.get() != canonical {
                        text.set(canonical);
                    }
                    if numeric.get() != Some(clamped) {
                        numeric.set(Some(clamped));
                        handler.call(Some(clamped));
                    }
                }
                NumberParse::Invalid => {}
            }
        })
    };
    let step_by: Rc<dyn Fn(f64)> = {
        let policy = policy.clone();
        let handler = on_change.clone();
        Rc::new(move |delta: f64| {
            let base = match policy.parse(&text.get()) {
                NumberParse::Value(value) => value,
                NumberParse::Empty | NumberParse::Invalid => numeric.get().unwrap_or(0.0),
            };
            let stepped = quantize_to_step(base + delta, step);
            let candidate = clamp(stepped, min, max);
            // 无界轴溢出（例如 f64::MAX 再加一个步长）不产生非有限文本，
            // 这一步按无变化处理。
            if !candidate.is_finite() {
                return;
            }
            let canonical = policy.format(candidate);
            if text.get() != canonical {
                text.set(canonical);
            }
            if numeric.get() != Some(candidate) {
                numeric.set(Some(candidate));
                handler.call(Some(candidate));
            }
        })
    };

    let keydown_commit = Rc::clone(&commit);
    let keydown_step = Rc::clone(&step_by);
    let blur_commit = commit;
    mount_field(spec, move |context| {
        let mut attrs = Vec::with_capacity(8);
        attrs.push(keyed_attr(
            "value",
            AttrKey::Value,
            Read::<String>::from(text),
        ));
        if !placeholder.is_empty() {
            attrs.push(keyed_attr(
                "placeholder",
                AttrKey::Placeholder,
                Read::<String>::Static(placeholder),
            ));
        }
        if let Some(max_length) = max_length {
            attrs.push(keyed_attr("max-length", AttrKey::MaxLength, max_length));
        }
        attrs.push(on_input_attr(move |event: &mut InputEvent| {
            // 本地编辑结算到组件绑定；数值仍在提交时才写回。
            text.set(event.value().to_owned());
        }));
        {
            let read_only = read_only.clone();
            let disabled = disabled.clone();
            let commit = Rc::clone(&keydown_commit);
            let step_by = Rc::clone(&keydown_step);
            attrs.push(on_keydown(move |event: &mut KeyEvent| {
                if read_only.value_or(true) || disabled.value_or(true) {
                    return;
                }
                match event.key() {
                    Key::Enter => {
                        // 不消费：Enter 仍由最近的表单按运行时默认提交。
                        commit();
                    }
                    Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown => {
                        let modifiers = event.modifiers();
                        if modifiers.control()
                            || modifiers.alt()
                            || modifiers.meta()
                            || modifiers.shift()
                        {
                            return;
                        }
                        let delta = match event.key() {
                            Key::ArrowUp => step,
                            Key::ArrowDown => -step,
                            Key::PageUp => {
                                if page_steps == 0 {
                                    return;
                                }
                                step * f64::from(page_steps)
                            }
                            Key::PageDown => {
                                if page_steps == 0 {
                                    return;
                                }
                                -step * f64::from(page_steps)
                            }
                            _ => return,
                        };
                        step_by(delta);
                        event.consume();
                    }
                    _ => {}
                }
            }));
        }
        {
            let read_only = read_only.clone();
            let disabled = disabled.clone();
            attrs.push(on_blur(move |_event: &mut BlurEvent| {
                // 禁用是编辑门：字段在编辑中被禁用时，失焦不把未提交
                // 文本写回模型。
                if !read_only.value_or(true) && !disabled.value_or(true) {
                    blur_commit();
                }
            }));
        }
        Ok(MountPlan::new(vec![text_input_plan(
            &context,
            attrs,
            Vec::new(),
        )]))
    })
}

fn validate_bounds(min: Option<f64>, max: Option<f64>, name: &'static str) -> MountResult<()> {
    for bound in [min, max].into_iter().flatten() {
        if !bound.is_finite() {
            return Err(MountError::Component(name));
        }
    }
    if let (Some(min), Some(max)) = (min, max)
        && min > max
    {
        return Err(MountError::Component(name));
    }
    Ok(())
}

fn in_bounds(value: f64, min: Option<f64>, max: Option<f64>) -> bool {
    min.is_none_or(|min| value >= min) && max.is_none_or(|max| value <= max)
}

fn clamp(value: f64, min: Option<f64>, max: Option<f64>) -> f64 {
    let value = min.map_or(value, |min| value.max(min));
    max.map_or(value, |max| value.min(max))
}

/// 把步进结果量化到步长的十进制精度，避免 `0.2 + 0.1` 这类二进制噪声
/// 进入规范文本。步长不是有限十进制（或超出 15 位）时保留原值。
fn quantize_to_step(value: f64, step: f64) -> f64 {
    let Some(scale) = step_scale(step) else {
        return value;
    };
    let scaled = value * scale;
    if !scaled.is_finite() {
        return value;
    }
    scaled.round() / scale
}

/// 使 `step * scale` 成为整数的十进制倍率；最多 15 位小数。
fn step_scale(step: f64) -> Option<f64> {
    let mut scale = 1.0;
    for _ in 0..=15 {
        let scaled = step * scale;
        if !scaled.is_finite() {
            return None;
        }
        if (scaled - scaled.round()).abs() <= 1e-9 * scaled.abs().max(1.0) {
            return Some(scale);
        }
        scale *= 10.0;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{NumberInputOptions, clamp, in_bounds, quantize_to_step};

    #[test]
    fn bounds_are_closed_and_optional() {
        assert!(in_bounds(1.0, Some(1.0), Some(2.0)));
        assert!(in_bounds(2.0, Some(1.0), Some(2.0)));
        assert!(!in_bounds(0.5, Some(1.0), None));
        assert!(!in_bounds(2.5, None, Some(2.0)));
        assert!(in_bounds(f64::MAX, None, None));
    }

    #[test]
    fn defaults_match_the_documented_options() {
        let options = NumberInputOptions::default();
        assert_eq!(options.step_value(), 1.0);
        assert_eq!(options.page_steps_value(), 10);
        assert_eq!(options.min_value(), None);
        assert_eq!(options.max_value(), None);
        // 独立字段的默认值状态是“已填写”：未提供值状态的控件不会因为
        // `Default` 与 `new` 不一致而在必填字段上出现假错误。
        let field = crate::field::FieldOptions::default();
        assert!(field.filled_flag().value_or(false));
    }

    #[test]
    fn steppers_quantize_to_the_step_precision() {
        assert_eq!(quantize_to_step(0.2 + 0.1, 0.1), 0.3);
        assert_eq!(quantize_to_step(0.25 + 0.25, 0.25), 0.5);
        assert_eq!(quantize_to_step(0.1 + 0.2, 1.0), 0.0);
        assert_eq!(quantize_to_step(7.0, 1.0), 7.0);
        assert_eq!(quantize_to_step(1e-7 + 1e-7, 1e-7), 2e-7);
        // 非有限步长与溢出倍率保留原值，绝不制造非有限结果。
        assert_eq!(quantize_to_step(1.0, f64::NAN), 1.0);
        assert_eq!(quantize_to_step(f64::MAX, 0.1), f64::MAX);
    }

    #[test]
    fn clamp_uses_both_bounds() {
        assert_eq!(clamp(-1.0, Some(0.0), Some(10.0)), 0.0);
        assert_eq!(clamp(12.0, Some(0.0), Some(10.0)), 10.0);
        assert_eq!(clamp(5.0, None, None), 5.0);
    }
}
