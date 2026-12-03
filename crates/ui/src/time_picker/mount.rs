//! `TimePicker` 的挂载：单行时间输入、严格解析与有界步进。
//!
//! 输入框复用单行编辑器与 C07 字段组合；组件持有草稿文本，只有提交
//! （Enter、失焦）才解析并写回时间。解析先走 locale 时间模式，失败后只
//! 接受规范 `HH:MM` 或 `HH:MM:SS`（24 小时、ASCII 数字、两位时/分）；
//! 失败、越界与部分输入都保留原文并进入无效状态，绝不截断、猜测或夹成
//! 另一个时间。
//!
//! Up/Down 按 [`TimePickerOptions::step_minutes`] 调整已提交时间：存在
//! `min`/`max` 时夹到边界（包括缺失一侧的日边界），两侧都未设置时按
//! 24 小时环绕；秒在未触边时保留。空值上的 Up 取 `min`（否则 00:00），
//! Down 取 `max`（否则 23:59）。Home/End 直接到 `min`/`max`。

use std::rc::Rc;

use zenui_behavior::locale::TimeOfDay;
use zenui_runtime::{
    BlurEvent, InputEvent, Key, KeyEvent, MountError, MountPlan, MountResult, Signal, memo, signal,
};
use zenui_view::{on_blur, on_input, on_keydown};

use super::options::{TimePickerHandler, TimePickerOptions, TimePickerValue};
use crate::field::FieldFlag;
use crate::field::mount::{FieldSpec, mount_field, require_label, text_input_plan};

/// 挂载时间选择器。
pub(crate) fn mount_time_picker(
    label: String,
    value: TimePickerValue,
    on_change: TimePickerHandler,
    options: TimePickerOptions,
) -> MountResult<MountPlan> {
    let name = "TimePicker";
    require_label(&label, name)?;
    let TimePickerOptions {
        locale,
        min,
        max,
        step_minutes,
        placeholder,
        parse_error,
        field,
    } = options;
    if step_minutes == 0 {
        return Err(MountError::Component(name));
    }
    if let (Some(min), Some(max)) = (min, max)
        && min > max
    {
        return Err(MountError::Component(name));
    }
    let (time, controlled): (Signal<Option<TimeOfDay>>, bool) = match value {
        TimePickerValue::Uncontrolled(time) => (signal(time), false),
        TimePickerValue::Controlled(signal) => (signal, true),
    };
    if let Some(initial) = time.get()
        && !within_bounds(initial, min, max)
    {
        return Err(MountError::Component(name));
    }
    let draft: Signal<Option<String>> = signal(None);
    let parse_failed = signal(false);
    let display_locale = locale.clone();
    // 草稿优先于已提交时间：受控时间被父级外部写入时无需额外事件就能
    // 更新编辑器；每次 input 都会改变 memo 输出，编辑器才能在同一 turn
    // 结算本地编辑。
    let display = memo(move || match draft.get() {
        Some(text) => text,
        None => time
            .get()
            .map(|time| display_locale.format_time(time))
            .unwrap_or_default(),
    });
    let filled = memo(move || !display.get().trim().is_empty());
    let app_invalid = field.invalid_flag().clone();
    let read_only = field.read_only_flag().clone();
    let disabled = field.disabled_flag().clone();
    let input_label = label.clone();
    let spec = FieldSpec::new(name, label, &field)
        .with_filled(FieldFlag::Memo(filled))
        .with_invalid(FieldFlag::Memo(memo(move || {
            app_invalid.value_or(false) || parse_failed.get()
        })))
        .with_error_fallback(parse_error);

    let commit: Rc<dyn Fn()> = {
        let provider = locale.clone();
        let handler = on_change.clone();
        let read_only = read_only.clone();
        let disabled = disabled.clone();
        Rc::new(move || {
            if read_only.value_or(false) || disabled.value_or(false) {
                return;
            }
            let text = display.get();
            let current = time.get();
            if text.trim().is_empty() {
                if current.is_some() {
                    if !controlled {
                        time.set(None);
                    }
                    handler.call(None);
                }
                draft.set(None);
                parse_failed.set(false);
                return;
            }
            let parsed = provider
                .parse_time(&text)
                .ok()
                .or_else(|| parse_canonical_time(text.trim()));
            let Some(parsed) = parsed.filter(|parsed| within_bounds(*parsed, min, max)) else {
                parse_failed.set(true);
                return;
            };
            if current != Some(parsed) {
                if !controlled {
                    time.set(Some(parsed));
                }
                handler.call(Some(parsed));
            }
            draft.set(None);
            parse_failed.set(false);
        })
    };

    let step: Rc<dyn Fn(bool)> = {
        let handler = on_change.clone();
        let read_only = read_only.clone();
        let disabled = disabled.clone();
        Rc::new(move |forward: bool| {
            if read_only.value_or(false) || disabled.value_or(false) {
                return;
            }
            let Some(next) = step_time(time.get(), forward, step_minutes, min, max) else {
                return;
            };
            if time.get() != Some(next) {
                if !controlled {
                    time.set(Some(next));
                }
                handler.call(Some(next));
            }
            draft.set(None);
            parse_failed.set(false);
        })
    };

    let keydown = {
        let commit = Rc::clone(&commit);
        let step = Rc::clone(&step);
        let read_only = read_only.clone();
        let disabled = disabled.clone();
        move |event: &mut KeyEvent| {
            let editable = !read_only.value_or(false) && !disabled.value_or(false);
            let jump_to = |next: TimeOfDay| {
                if time.get() != Some(next) {
                    if !controlled {
                        time.set(Some(next));
                    }
                    on_change.call(Some(next));
                }
                draft.set(None);
                parse_failed.set(false);
            };
            match event.key() {
                Key::Escape => {
                    if draft.get().is_some() || parse_failed.get() {
                        draft.set(None);
                        parse_failed.set(false);
                        event.consume();
                    }
                }
                Key::Enter => commit(),
                Key::ArrowUp if editable => {
                    step(true);
                    event.consume();
                }
                Key::ArrowDown if editable => {
                    step(false);
                    event.consume();
                }
                Key::Home if editable && min.is_some() => {
                    jump_to(min.expect("guarded by min.is_some()"));
                    event.consume();
                }
                Key::End if editable && max.is_some() => {
                    jump_to(max.expect("guarded by max.is_some()"));
                    event.consume();
                }
                _ => {}
            }
        }
    };
    let blur = {
        let commit = Rc::clone(&commit);
        let read_only = read_only.clone();
        let disabled = disabled.clone();
        move |_event: &mut BlurEvent| {
            if !read_only.value_or(false) && !disabled.value_or(false) {
                commit();
            }
        }
    };

    mount_field(spec, move |context| {
        let mut attrs = vec![
            zenui_view::semantic_label(zenui_runtime::Read::<String>::Static(input_label)),
            zenui_view::keyed_attr(
                "value",
                zenui_style::vocabulary::AttrKey::Value,
                zenui_runtime::Read::<String>::from(display),
            ),
        ];
        if !placeholder.is_empty() {
            attrs.push(zenui_view::keyed_attr(
                "placeholder",
                zenui_style::vocabulary::AttrKey::Placeholder,
                zenui_runtime::Read::<String>::Static(placeholder),
            ));
        }
        attrs.push(on_input(move |event: &mut InputEvent| {
            draft.set(Some(event.value().to_owned()));
            parse_failed.set(false);
        }));
        attrs.push(on_keydown(keydown));
        attrs.push(on_blur(blur));
        let input = text_input_plan(&context, attrs, Vec::new());
        Ok(MountPlan::new(vec![input]))
    })
}

/// 文本是否在闭区间内；省略的边界不设限。
fn within_bounds(time: TimeOfDay, min: Option<TimeOfDay>, max: Option<TimeOfDay>) -> bool {
    min.is_none_or(|min| time >= min) && max.is_none_or(|max| time <= max)
}

/// 严格的规范时间：`HH:MM` 或 `HH:MM:SS`，24 小时、ASCII、两位字段。
fn parse_canonical_time(text: &str) -> Option<TimeOfDay> {
    let bytes = text.as_bytes();
    if !matches!(bytes.len(), 5 | 8) || bytes[2] != b':' {
        return None;
    }
    if bytes.len() == 8 && bytes[5] != b':' {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| {
        (bytes[range.clone()].iter().all(u8::is_ascii_digit)).then(|| {
            range.clone().fold(0u32, |value, index| {
                value * 10 + u32::from(bytes[index] - b'0')
            })
        })
    };
    let hour = digits(0..2)?;
    let minute = digits(3..5)?;
    let second = if bytes.len() == 8 { digits(6..8)? } else { 0 };
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    TimeOfDay::new(hour as u8, minute as u8, second as u8).ok()
}

/// 一步调整；`forward` 为 Up。
///
/// 有任一边界时夹到 `[min, max]`（缺失一侧取日边界），无边界时按 24 小时
/// 环绕。空值直接落到 `min`/`max` 或日边界。
fn step_time(
    current: Option<TimeOfDay>,
    forward: bool,
    step_minutes: u16,
    min: Option<TimeOfDay>,
    max: Option<TimeOfDay>,
) -> Option<TimeOfDay> {
    let step = i64::from(step_minutes) * 60;
    let Some(current) = current else {
        return Some(if forward {
            min.unwrap_or_else(zero_time)
        } else {
            max.unwrap_or_else(last_minute)
        });
    };
    let candidate =
        i64::from(current.seconds_since_midnight()) + if forward { step } else { -step };
    let bounded = min.is_some() || max.is_some();
    let seconds = if bounded {
        let lower = i64::from(min.unwrap_or_else(zero_time).seconds_since_midnight());
        let upper = i64::from(max.unwrap_or_else(end_of_day).seconds_since_midnight());
        candidate.clamp(lower, upper)
    } else {
        candidate.rem_euclid(86_400)
    };
    let seconds = u32::try_from(seconds).ok()?;
    TimeOfDay::new(
        (seconds / 3_600) as u8,
        ((seconds % 3_600) / 60) as u8,
        (seconds % 60) as u8,
    )
    .ok()
}

fn zero_time() -> TimeOfDay {
    TimeOfDay::new(0, 0, 0).expect("midnight is a valid time")
}

fn last_minute() -> TimeOfDay {
    TimeOfDay::new(23, 59, 0).expect("23:59 is a valid time")
}

fn end_of_day() -> TimeOfDay {
    TimeOfDay::new(23, 59, 59).expect("23:59:59 is a valid time")
}

#[cfg(test)]
mod tests {
    use zenui_behavior::locale::TimeOfDay;

    use super::{
        end_of_day, last_minute, parse_canonical_time, step_time, within_bounds, zero_time,
    };

    fn time(hour: u8, minute: u8, second: u8) -> TimeOfDay {
        TimeOfDay::new(hour, minute, second).expect("test time")
    }

    #[test]
    fn canonical_time_requires_exact_two_digit_fields() {
        assert_eq!(parse_canonical_time("00:00"), Some(time(0, 0, 0)));
        assert_eq!(parse_canonical_time("23:59"), Some(time(23, 59, 0)));
        assert_eq!(parse_canonical_time("09:05:07"), Some(time(9, 5, 7)));
        for text in [
            "9:05",
            "09:5",
            "24:00",
            "23:60",
            "23:59:60",
            "1:05",
            "09-05",
            "09:05x",
            " 09:05",
            "٠٩:٠٥",
            "09:05:7",
        ] {
            assert_eq!(
                parse_canonical_time(text),
                None,
                "`{text}` must be rejected"
            );
        }
    }

    #[test]
    fn steps_clamp_to_bounds_and_wrap_only_without_bounds() {
        let min = Some(time(9, 0, 0));
        let max = Some(time(17, 0, 0));
        assert_eq!(
            step_time(Some(time(16, 50, 30)), true, 15, min, max),
            Some(time(17, 0, 0)),
            "a step past the upper bound lands on the bound"
        );
        assert_eq!(
            step_time(Some(time(9, 5, 5)), false, 15, min, max),
            Some(time(9, 0, 0))
        );
        assert_eq!(
            step_time(Some(time(12, 0, 0)), true, 15, min, max),
            Some(time(12, 15, 0)),
            "seconds are preserved inside the bounds"
        );
        assert_eq!(
            step_time(Some(time(0, 0, 0)), false, 15, None, None),
            Some(time(23, 45, 0)),
            "without bounds the step wraps around midnight"
        );
        assert_eq!(
            step_time(Some(time(23, 50, 0)), true, 15, None, None),
            Some(time(0, 5, 0))
        );
        assert_eq!(
            step_time(None, true, 15, min, max),
            Some(time(9, 0, 0)),
            "up from empty starts at the lower bound"
        );
        assert_eq!(
            step_time(None, false, 15, min, max),
            Some(time(17, 0, 0)),
            "down from empty starts at the upper bound"
        );
        assert_eq!(step_time(None, true, 15, None, None), Some(zero_time()));
        assert_eq!(step_time(None, false, 15, None, None), Some(last_minute()));
        assert_eq!(
            step_time(Some(time(10, 0, 0)), true, 1, Some(time(9, 0, 0)), None),
            Some(time(10, 1, 0))
        );
        assert_eq!(
            step_time(Some(time(23, 58, 0)), true, 5, Some(time(9, 0, 0)), None),
            Some(end_of_day()),
            "a single lower bound still caps at the end of day"
        );
    }

    #[test]
    fn bounds_are_inclusive_on_both_ends() {
        let min = Some(time(9, 0, 0));
        let max = Some(time(17, 0, 0));
        assert!(within_bounds(time(9, 0, 0), min, max));
        assert!(within_bounds(time(17, 0, 0), min, max));
        assert!(!within_bounds(time(8, 59, 59), min, max));
        assert!(!within_bounds(time(17, 0, 1), min, max));
        assert!(within_bounds(time(3, 0, 0), None, None));
    }
}
