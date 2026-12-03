//! 多行文本字段的挂载。
//!
//! 与单行字段共享值绑定、字段组合与输入回调；只把编辑器切换到多行模式
//! 并补上可见行数。行数为零没有可用高度，按组件挂载错误拒绝，而不是让
//! 渲染器静默回退到默认值。

use zenui_runtime::{MountError, MountPlan, MountResult, signal};

use super::{TextareaHandler, TextareaOptions, TextareaValue};
use crate::text_field::{TextInputMode, TextInputSpec, mount_text_input};

/// 挂载一个多行文本字段。
pub(crate) fn mount_textarea(
    name: &'static str,
    label: String,
    value: TextareaValue,
    on_input: TextareaHandler,
    options: TextareaOptions,
) -> MountResult<MountPlan> {
    let rows = options.rows_value();
    if rows == 0 {
        return Err(MountError::Component(name));
    }
    let (text, controlled) = match value {
        TextareaValue::Uncontrolled(text) => (signal(text), false),
        TextareaValue::Controlled(signal) => (signal, true),
    };
    mount_text_input(
        TextInputSpec {
            name,
            label,
            text,
            controlled,
            field_options: options.field_options().clone(),
            placeholder: options.placeholder_text().to_owned(),
            max_length: options.max_length_value(),
            mode: TextInputMode::Multiline { rows },
            extra_attrs: Vec::new(),
            decorate: None,
        },
        move |next| on_input.call(next),
    )
}
