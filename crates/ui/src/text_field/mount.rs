//! 单行、密码与多行文本输入的共用挂载。
//!
//! 值绑定、编辑器配置与输入回调都落在同一个 `text-input` 叶子；字段关系、
//! 状态与错误区域由 [`crate::field::mount`] 组装。非受控模式把本地编辑
//! 结算到组件自己的 signal，再通知应用；受控模式只把整段新文本交给应用，
//! 外部 signal 的刷新由运行时按 origin/revision 契约完成。
//!
//! 三个变体只通过 [`TextInputMode`] 区分：单行、密码与多行（行数）。多行
//! 模式增加 `multiline` 与 `rows` 数据属性，Enter、视觉行导航、内部滚动与
//! UIA Scroll 都由运行时和场景按这两个属性接管，组件不复制编辑器状态。

use zenui_behavior::field::EnterPolicy;
use zenui_runtime::{MountPlan, MountResult, Read, Signal, memo, signal};
use zenui_style::vocabulary::AttrKey;
use zenui_view::{Attr, InputEvent, PlanNode, keyed_attr, on_input as on_input_attr};

use super::{TextFieldHandler, TextFieldOptions, TextFieldValue};
use crate::field::FieldContext;
use crate::field::FieldFlag;
use crate::field::FieldOptions;
use crate::field::mount::{FieldSpec, mount_field, require_label, text_input_plan};

/// 文本输入的编辑器变体。
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextInputMode {
    /// 单行文本。
    SingleLine,
    /// 单行密码：显示与辅助功能文本逐字符掩码。
    Password,
    /// 多行文本：允许换行、拥有内部滚动容器，高度默认取 `rows` 行。
    Multiline { rows: u16 },
}

/// 组合控件在文本输入之外补充的控件装饰。
///
/// 闭包拿到已构建的输入节点与字段上下文，返回最终控件节点；搜索输入用它
/// 把清除动作放进同一个字段控制区，而不复制值绑定与编辑器装配。闭包只在
/// 挂载期运行一次，因此 `FnOnce` 足够。
pub(crate) type ControlDecorator = Box<dyn FnOnce(PlanNode, FieldContext) -> MountResult<PlanNode>>;

/// 一次文本输入挂载的输入；由各组件从公开选项构造。
pub(crate) struct TextInputSpec {
    /// 组件名；挂载错误的标签。
    pub(crate) name: &'static str,
    /// 可见标签；已由组件拼好。
    pub(crate) label: String,
    /// 值绑定；非受控时是组件自己的 signal。
    pub(crate) text: Signal<String>,
    /// `text` 是否来自应用 signal。
    pub(crate) controlled: bool,
    /// 字段关系与状态配置。
    pub(crate) field_options: FieldOptions,
    /// 值空时显示的占位文本。
    pub(crate) placeholder: String,
    /// 本地编辑的最大字符数。
    pub(crate) max_length: Option<usize>,
    /// 单行、密码或多行编辑器。
    pub(crate) mode: TextInputMode,
    /// 搜索等组合控件追加在文本输入上的语义或数据属性。
    pub(crate) extra_attrs: Vec<Attr>,
    /// 把文本输入包装成最终控件节点；没有装饰时控件就是输入本身。
    pub(crate) decorate: Option<ControlDecorator>,
}

/// 挂载一个文本输入；调用方负责把公开选项拆成字段与编辑器输入。
pub(crate) fn mount_text_input(
    spec: TextInputSpec,
    on_input: impl Fn(String) + 'static,
) -> MountResult<MountPlan> {
    let TextInputSpec {
        name,
        label,
        text,
        controlled,
        field_options,
        placeholder,
        max_length,
        mode,
        extra_attrs,
        decorate,
    } = spec;
    require_label(&label, name)?;
    // 必填的空值判定只看文本是否为空；空白文本仍算已填写。多行值里的
    // 换行也是内容，不做额外归一。
    let filled = memo(move || !text.get().is_empty());
    let mut spec = FieldSpec::new(name, label, &field_options).with_filled(FieldFlag::Memo(filled));
    if matches!(mode, TextInputMode::Multiline { .. }) {
        // 多行 Enter 是编辑器自己的换行，不进入表单提交；策略随登记进入
        // 父表单，但提交本身仍只由运行时的唯一 `<form>` 路径触发。
        spec = spec.with_enter_policy(EnterPolicy::Ignore);
    }
    mount_field(spec, move |context| {
        let mut attrs = extra_attrs;
        attrs.reserve(7);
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
        match mode {
            TextInputMode::SingleLine => {}
            TextInputMode::Password => attrs.push(keyed_attr(
                "password",
                AttrKey::Password,
                Read::<bool>::Static(true),
            )),
            TextInputMode::Multiline { rows } => {
                attrs.push(keyed_attr(
                    "multiline",
                    AttrKey::Multiline,
                    Read::<bool>::Static(true),
                ));
                // 渲染器按 `rows` 决定没有显式高度时的高度；零行在组件
                // 挂载期已被拒绝，这里只做无损转换。
                attrs.push(keyed_attr("rows", AttrKey::Rows, usize::from(rows)));
            }
        }
        attrs.push(on_input_attr(move |event: &mut InputEvent| {
            let next = event.value().to_owned();
            if !controlled {
                // 非受控编辑把整段新文本结算到组件自己的绑定；受控模式
                // 由应用在回调里写外部 signal，组件不写第二份权威。
                text.set(next.clone());
            }
            on_input(next);
        }));
        let input = text_input_plan(&context, attrs, Vec::new());
        let control = match decorate {
            Some(decorate) => decorate(input, context)?,
            None => input,
        };
        Ok(MountPlan::new(vec![control]))
    })
}

/// 挂载一个单行文本或密码字段；`password` 只切换编辑器的密码模式。
pub(crate) fn mount_text_field(
    name: &'static str,
    label: String,
    value: TextFieldValue,
    on_input: TextFieldHandler,
    options: TextFieldOptions,
    password: bool,
) -> MountResult<MountPlan> {
    let (text, controlled) = match value {
        TextFieldValue::Uncontrolled(text) => (signal(text), false),
        TextFieldValue::Controlled(signal) => (signal, true),
    };
    let mode = if password {
        TextInputMode::Password
    } else {
        TextInputMode::SingleLine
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
            mode,
            extra_attrs: Vec::new(),
            decorate: None,
        },
        move |next| on_input.call(next),
    )
}
