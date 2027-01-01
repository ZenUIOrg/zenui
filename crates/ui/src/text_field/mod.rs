//! `TextField` 与 `PasswordInput`：基于 B23 编辑器内核的单行输入。
//!
//! 两个组件只组合运行时已有的 `text-input`：caret/selection、撤销历史、
//! 组合输入、词级导航、指针选择与内建编辑菜单都由编辑器拥有，组件不复制
//! 任何编辑状态。字段语义、错误实时区域与可选提交来自 C07 的字段组合。
//!
//! - `TextField` 的值可以是组件持有的初始文本，或应用 `Signal<String>`。
//!   本地编辑每次恰好派发一次 `on_input`；受控绑定按 ADR-0019 的
//!   origin/revision 契约结算，组件不保留第二份权威值。
//! - `PasswordInput` 只增加密码模式：显示与辅助功能文本逐字符掩码，
//!   UIA 暴露 IsPassword 且不返回明文，复制/剪切不写剪贴板。值本身仍是
//!   明文，应用回调收到明文。

mod mount;

use std::fmt;
use std::rc::Rc;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Once, Signal};

use crate::field::{FieldFlag, FieldOptions};
use crate::form_bridge::FormField;

#[allow(unused_imports)]
pub(crate) use mount::{
    ControlDecorator, TextInputMode, TextInputSpec, mount_text_field, mount_text_input,
};

/// 单行文本值来源。
///
/// `Uncontrolled` 由组件持有本地文本并以该值初始化；`Controlled` 的
/// signal 是唯一权威，组件只在 `on_input` 中通知提案，不写外部值。
/// 可编辑值不接受 `Memo`：相等写入无法结算编辑器的本地编辑，因此这里
/// 只提供初始文本或 `Signal<String>`，不引入第二种权威。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum TextFieldValue {
    /// 组件内部持有初始文本。
    Uncontrolled(String),
    /// 外部 signal 是值权威。
    Controlled(Signal<String>),
}

impl From<String> for TextFieldValue {
    fn from(value: String) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<&'static str> for TextFieldValue {
    fn from(value: &'static str) -> Self {
        Self::Uncontrolled(value.to_owned())
    }
}

impl From<Once<String>> for TextFieldValue {
    fn from(value: Once<String>) -> Self {
        Self::Uncontrolled(value.into_inner())
    }
}

impl From<Signal<String>> for TextFieldValue {
    fn from(value: Signal<String>) -> Self {
        Self::Controlled(value)
    }
}

/// 单行文本的变化回调：接收整段新文本。
///
/// 每次本地编辑恰好调用一次；受控模式下它只接收提案，应用决定是否写入
/// 自己的 signal。
#[derive(Clone)]
pub struct TextFieldHandler(Rc<dyn Fn(String)>);

impl TextFieldHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(String) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, value: String) {
        (self.0)(value);
    }
}

impl<F: Fn(String) + 'static> From<F> for TextFieldHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for TextFieldHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TextFieldHandler")
    }
}

/// 文本字段的共享选项。
///
/// 描述、错误文本、required/invalid/read-only/disabled、助记符与提交入口
/// 来自 [`FieldOptions`]；这里增加占位文本与本地编辑长度上限。
#[derive(Clone)]
pub struct TextFieldOptions {
    field: FieldOptions,
    placeholder: String,
    max_length: Option<usize>,
}

impl Default for TextFieldOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl TextFieldOptions {
    /// 没有占位文本、长度上限与字段约束的选项。
    pub fn new() -> Self {
        Self {
            field: FieldOptions::new(),
            placeholder: String::new(),
            max_length: None,
        }
    }

    /// 设置值空时显示的占位文本；空字符串等同没有占位。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// 设置单次本地编辑后的最大字符数；`0` 允许删除但不接受插入。
    ///
    /// 上限只限制本地编辑、粘贴与组合提交；程序化整体替换与历史恢复不受
    /// 限制（与 `max-length` 数据属性一致）。
    #[must_use]
    pub const fn max_length(mut self, max_length: usize) -> Self {
        self.max_length = Some(max_length);
        self
    }

    /// 设置可见描述与 `described-by` 来源。
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.field = self.field.description(description);
        self
    }

    /// 设置无效时显示的错误文本。
    #[must_use]
    pub fn error(mut self, error: impl Into<String>) -> Self {
        self.field = self.field.error(error);
        self
    }

    /// 设置必填事实。
    #[must_use]
    pub fn required(mut self, required: impl Into<FieldFlag>) -> Self {
        self.field = self.field.required(required);
        self
    }

    /// 设置应用校验结果。
    #[must_use]
    pub fn invalid(mut self, invalid: impl Into<FieldFlag>) -> Self {
        self.field = self.field.invalid(invalid);
        self
    }

    /// 设置只读事实。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<FieldFlag>) -> Self {
        self.field = self.field.read_only(read_only);
        self
    }

    /// 设置禁用事实。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<FieldFlag>) -> Self {
        self.field = self.field.disabled(disabled);
        self
    }

    /// 声明 Alt 助记符；标签文本承载助记符并聚焦控件。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.field = self.field.access_key(key);
        self
    }

    /// 设置错误实时区域的播报优先级。
    #[must_use]
    pub fn error_politeness(mut self, politeness: zenui_behavior::field::FieldPoliteness) -> Self {
        self.field = self.field.error_politeness(politeness);
        self
    }

    /// 设置单字段提交入口；设置后组件创建 `form`。
    #[must_use]
    pub fn on_submit(mut self, handler: impl Fn() + 'static) -> Self {
        self.field = self.field.on_submit(handler);
        self
    }

    /// 把字段登记到父 [`Form`](crate::Form) 的字段句柄。
    #[must_use]
    pub fn form_field(mut self, field: FormField) -> Self {
        self.field = self.field.form_field(field);
        self
    }

    pub(crate) fn field_options(&self) -> &FieldOptions {
        &self.field
    }

    pub(crate) fn placeholder_text(&self) -> &str {
        &self.placeholder
    }

    pub(crate) const fn max_length_value(&self) -> Option<usize> {
        self.max_length
    }
}

impl fmt::Debug for TextFieldOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TextFieldOptions")
            .field("field", &self.field)
            .field("placeholder", &self.placeholder)
            .field("max_length", &self.max_length)
            .finish()
    }
}

/// 单行文本字段。
///
/// 值来自 [`TextFieldValue`]：裸文本是组件持有的初始值，`Signal<String>` 是
/// 受控权威。每次本地编辑派发一次 `on_input`；caret、selection、撤销/重做、
/// IME 组合、词级导航、双击/三击选择与内建编辑菜单都由运行时编辑器提供。
/// 字段关系与状态来自 [`FieldOptions`]；无效时挂载错误实时区域。
#[component(root = ::zenui_runtime)]
pub fn TextField(
    label: impl Into<String>,
    value: TextFieldValue,
    on_input: TextFieldHandler,
    options: TextFieldOptions,
) -> MountResult<MountPlan> {
    mount_text_field("TextField", label.into(), value, on_input, options, false)
}

/// 密码字段。
///
/// 与 [`TextField`] 共享编辑器、值模型与字段组合，只把控件切换到密码模式：
/// 显示与辅助功能文本逐字符掩码为 `•`，UIA 暴露 IsPassword 且不返回明文，
/// 复制与剪切不写剪贴板。`on_input` 收到的是明文值；明文不进入辅助功能树
/// 或内建菜单的复制路径。
#[component(root = ::zenui_runtime)]
pub fn PasswordInput(
    label: impl Into<String>,
    value: TextFieldValue,
    on_input: TextFieldHandler,
    options: TextFieldOptions,
) -> MountResult<MountPlan> {
    mount_text_field(
        "PasswordInput",
        label.into(),
        value,
        on_input,
        options,
        true,
    )
}
