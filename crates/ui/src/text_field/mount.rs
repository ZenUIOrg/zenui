//! 单行文本与密码字段的挂载。
//!
//! 值绑定、编辑器配置与输入回调都落在同一个 `text-input` 叶子；字段关系、
//! 状态与错误区域由 [`crate::field::mount`] 组装。非受控模式把本地编辑
//! 结算到组件自己的 signal，再通知应用；受控模式只把整段新文本交给应用，
//! 外部 signal 的刷新由运行时按 origin/revision 契约完成。

use zenui_runtime::{MountPlan, MountResult, Read, memo, signal};
use zenui_style::vocabulary::AttrKey;
use zenui_view::{InputEvent, keyed_attr, on_input as on_input_attr};

use super::{TextFieldHandler, TextFieldOptions, TextFieldValue};
use crate::field::FieldFlag;
use crate::field::mount::{FieldSpec, mount_field, require_label, text_input_plan};

/// 挂载一个文本字段；`password` 只切换编辑器的密码模式。
pub(crate) fn mount_text_field(
    name: &'static str,
    label: String,
    value: TextFieldValue,
    on_input: TextFieldHandler,
    options: TextFieldOptions,
    password: bool,
) -> MountResult<MountPlan> {
    require_label(&label, name)?;
    let (text, controlled) = match value {
        TextFieldValue::Uncontrolled(text) => (signal(text), false),
        TextFieldValue::Controlled(signal) => (signal, true),
    };
    // 必填的空值判定只看文本是否为空；空白文本仍算已填写。
    let filled = memo(move || !text.get().is_empty());
    let spec =
        FieldSpec::new(name, label, options.field_options()).with_filled(FieldFlag::Memo(filled));
    let placeholder = options.placeholder_text().to_owned();
    let max_length = options.max_length_value();
    mount_field(spec, move |context| {
        let mut attrs = Vec::with_capacity(6);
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
        if password {
            attrs.push(keyed_attr(
                "password",
                AttrKey::Password,
                Read::<bool>::Static(true),
            ));
        }
        attrs.push(on_input_attr(move |event: &mut InputEvent| {
            let next = event.value().to_owned();
            if !controlled {
                // 非受控编辑把整段新文本结算到组件自己的绑定；受控模式
                // 由应用在回调里写外部 signal，组件不写第二份权威。
                text.set(next.clone());
            }
            on_input.call(next);
        }));
        Ok(MountPlan::new(vec![text_input_plan(
            &context,
            attrs,
            Vec::new(),
        )]))
    })
}
