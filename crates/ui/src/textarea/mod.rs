//! `Textarea`：基于 B23 多行编辑器的多行文本输入。
//!
//! 组件只组合运行时已有的 `text-input`：caret/selection、撤销历史、组合
//! 输入、词级导航、指针选择与内建编辑菜单都由编辑器拥有，组件不复制任何
//! 编辑状态。多行模式由 `multiline` 与 `rows` 数据属性声明，内部滚动、
//! 视觉行导航与 UIA Scroll 由同一份已提交场景派生。
//!
//! - 值可以是组件持有的初始文本，或应用 `Signal<String>`。本地编辑每次
//!   恰好派发一次 `on_input`；受控绑定按 ADR-0019 的 origin/revision 契约
//!   结算，组件不保留第二份权威值。
//! - Enter 在多行编辑器里是一次本地编辑：插入 `\n` 并派发 `on_input`，
//!   绝不提交最近的表单；提交改由 `type="submit"` 按钮或字段的
//!   [`TextareaOptions::on_submit`] 表单入口触发。
//! - `max_length` 只限制本地编辑、粘贴与组合提交的增长；裁剪停在 grapheme
//!   边界，不会拆开代理对、组合字符或 ZWJ emoji。
//! - 没有密码模式：多行密钥输入应使用单行的
//!   [`PasswordInput`](crate::PasswordInput)；`Textarea` 不会把明文暴露给
//!   额外路径，也不提供掩码显示。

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

pub(crate) use mount::mount_textarea;

/// 多行文本值来源。
///
/// `Uncontrolled` 由组件持有本地文本并以该值初始化；`Controlled` 的
/// signal 是唯一权威，组件只在 `on_input` 中通知提案，不写外部值。
/// 可编辑值不接受 `Memo`：相等写入无法结算编辑器的本地编辑，因此这里
/// 只提供初始文本或 `Signal<String>`，不引入第二种权威。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum TextareaValue {
    /// 组件内部持有初始文本。
    Uncontrolled(String),
    /// 外部 signal 是值权威。
    Controlled(Signal<String>),
}

impl From<String> for TextareaValue {
    fn from(value: String) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<&'static str> for TextareaValue {
    fn from(value: &'static str) -> Self {
        Self::Uncontrolled(value.to_owned())
    }
}

impl From<Once<String>> for TextareaValue {
    fn from(value: Once<String>) -> Self {
        Self::Uncontrolled(value.into_inner())
    }
}

impl From<Signal<String>> for TextareaValue {
    fn from(value: Signal<String>) -> Self {
        Self::Controlled(value)
    }
}

/// 多行文本的变化回调：接收整段新文本。
///
/// 每次本地编辑恰好调用一次；受控模式下它只接收提案，应用决定是否写入
/// 自己的 signal。换行是值的一部分，不额外拆分回调。
#[derive(Clone)]
pub struct TextareaHandler(Rc<dyn Fn(String)>);

impl TextareaHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(String) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, value: String) {
        (self.0)(value);
    }
}

impl<F: Fn(String) + 'static> From<F> for TextareaHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for TextareaHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TextareaHandler")
    }
}

/// 多行文本字段的共享选项。
///
/// 描述、错误文本、required/invalid/read-only/disabled、助记符与提交入口
/// 来自 [`FieldOptions`]；这里增加占位文本、可见行数与本地编辑长度上限。
#[derive(Clone)]
pub struct TextareaOptions {
    field: FieldOptions,
    placeholder: String,
    rows: u16,
    max_length: Option<usize>,
}

impl Default for TextareaOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl TextareaOptions {
    /// 没有占位文本、长度上限与字段约束的选项；默认三行可见高度。
    pub fn new() -> Self {
        Self {
            field: FieldOptions::new(),
            placeholder: String::new(),
            rows: 3,
            max_length: None,
        }
    }

    /// 设置值空时显示的占位文本；空字符串等同没有占位。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// 设置没有显式高度时的可见行数；默认 3，`0` 在挂载期拒绝。
    ///
    /// 行数只决定默认高度；父级固定高度的盒子仍可通过 flex 拉伸输入。
    #[must_use]
    pub const fn rows(mut self, rows: u16) -> Self {
        self.rows = rows;
        self
    }

    /// 设置单次本地编辑后的最大字符数；`0` 允许删除但不接受插入。
    ///
    /// 上限只限制本地编辑、粘贴与组合提交的增长；应用写 signal 的外部
    /// 替换与历史恢复不受限制。裁剪停在 grapheme 边界，不会把组合字符或
    /// ZWJ emoji 拆成半个字形。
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
    ///
    /// 多行 Enter 永远不提交，因此提交需要 `type="submit"` 按钮或直接
    /// 派发表单提交；接受时调用一次回调。
    #[must_use]
    pub fn on_submit(mut self, handler: impl Fn() + 'static) -> Self {
        self.field = self.field.on_submit(handler);
        self
    }

    /// 把字段登记到父 [`Form`](crate::Form) 的字段句柄。
    ///
    /// 多行字段在父表单里的 Enter 策略是“忽略”：Enter 仍插入换行。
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

    pub(crate) const fn rows_value(&self) -> u16 {
        self.rows
    }

    pub(crate) const fn max_length_value(&self) -> Option<usize> {
        self.max_length
    }
}

impl fmt::Debug for TextareaOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TextareaOptions")
            .field("field", &self.field)
            .field("placeholder", &self.placeholder)
            .field("rows", &self.rows)
            .field("max_length", &self.max_length)
            .finish()
    }
}

/// 多行文本字段。
///
/// 值来自 [`TextareaValue`]：裸文本是组件持有的初始值，`Signal<String>` 是
/// 受控权威。每次本地编辑派发一次 `on_input`；caret、selection、撤销/重做、
/// IME 组合、词级导航、双击/三击选择与内建编辑菜单都由运行时多行编辑器
/// 提供。字段关系与状态来自 [`FieldOptions`]；无效时挂载错误实时区域。
///
/// 多行编辑器拥有自己的垂直滚动容器：高度默认取行数（默认 3），显式高度
/// 或父级拉伸可覆盖；Home/End 按视觉行、Ctrl+Home/End 落到文档端点，
/// Up/Down 与 PageUp/PageDown 保持视觉列并显露 caret。Enter 插入换行、
/// 不提交表单。组件不提供用户拖拽调整大小，也不提供密码模式。
#[component(root = ::zenui_runtime)]
pub fn Textarea(
    label: impl Into<String>,
    value: TextareaValue,
    on_input: TextareaHandler,
    options: TextareaOptions,
) -> MountResult<MountPlan> {
    mount_textarea("Textarea", label.into(), value, on_input, options)
}
