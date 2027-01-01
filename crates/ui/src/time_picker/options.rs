//! `TimePicker` 的公开类型：值来源、回调与选项。
//!
//! 时间的 24 小时/12 小时显示与解析来自注入的 `LocaleProvider`：`en-US`
//! 显示 `h:mm AM/PM`，`zh-CN` 显示 `HH:mm`。规范 `HH:MM[:SS]`（24 小时、
//! ASCII 数字、两位时/分）是 locale 模式失败后的显式兜底；两种形式都不接受
//! 部分时间或尾随输入。

use std::fmt;
use std::rc::Rc;

use zenui_behavior::locale::{LocaleProvider, TimeOfDay};
use zenui_runtime::Signal;

use crate::field::FieldFlag;

/// 时间选择器的值来源。
///
/// `Uncontrolled` 由组件持有初始时间并提交后续编辑；`Controlled` 的 signal
/// 是唯一权威，用户手势只经 `on_change` 提案。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum TimePickerValue {
    /// 组件持有初始时间；`None` 表示没有选择。
    Uncontrolled(Option<TimeOfDay>),
    /// 父级 signal 拥有时间。
    Controlled(Signal<Option<TimeOfDay>>),
}

impl From<Option<TimeOfDay>> for TimePickerValue {
    fn from(value: Option<TimeOfDay>) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<TimeOfDay> for TimePickerValue {
    fn from(value: TimeOfDay) -> Self {
        Self::Uncontrolled(Some(value))
    }
}

impl From<Signal<Option<TimeOfDay>>> for TimePickerValue {
    fn from(value: Signal<Option<TimeOfDay>>) -> Self {
        Self::Controlled(value)
    }
}

/// 时间变化回调。
#[derive(Clone)]
pub struct TimePickerHandler(Rc<dyn Fn(Option<TimeOfDay>)>);

impl TimePickerHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Option<TimeOfDay>) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub fn call(&self, time: Option<TimeOfDay>) {
        (self.0)(time);
    }
}

impl<F: Fn(Option<TimeOfDay>) + 'static> From<F> for TimePickerHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for TimePickerHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TimePickerHandler")
    }
}

/// 时间选择器选项：locale、范围、步长、占位符与字段选项。
#[derive(Clone)]
pub struct TimePickerOptions {
    pub(crate) locale: LocaleProvider,
    pub(crate) min: Option<TimeOfDay>,
    pub(crate) max: Option<TimeOfDay>,
    pub(crate) step_minutes: u16,
    pub(crate) placeholder: String,
    pub(crate) parse_error: String,
    pub(crate) field: crate::field::FieldOptions,
}

impl Default for TimePickerOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl TimePickerOptions {
    /// 默认：`en-US`、无范围、步长 15 分钟、英文默认错误文本。
    pub fn new() -> Self {
        Self {
            locale: LocaleProvider::default(),
            min: None,
            max: None,
            step_minutes: 15,
            placeholder: String::new(),
            parse_error: String::from("Enter a time as HH:MM."),
            field: crate::field::FieldOptions::new(),
        }
    }

    /// 设置显示与解析使用的 locale provider。
    #[must_use]
    pub fn locale(mut self, locale: LocaleProvider) -> Self {
        self.locale = locale;
        self
    }

    /// 设置可选的最早时间（含）。
    #[must_use]
    pub const fn min(mut self, min: TimeOfDay) -> Self {
        self.min = Some(min);
        self
    }

    /// 设置可选的最晚时间（含）。
    #[must_use]
    pub const fn max(mut self, max: TimeOfDay) -> Self {
        self.max = Some(max);
        self
    }

    /// 设置 Up/Down 的调整步长（分钟）；0 在挂载期拒绝。
    #[must_use]
    pub const fn step_minutes(mut self, minutes: u16) -> Self {
        self.step_minutes = minutes;
        self
    }

    /// 设置输入为空时的占位文本。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// 替换解析失败时显示的默认错误文本；应用经 [`Self::error`] 设置的
    /// 文本优先。
    #[must_use]
    pub fn parse_error_text(mut self, text: impl Into<String>) -> Self {
        self.parse_error = text.into();
        self
    }

    /// 设置可见描述与 `described-by` 来源。
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.field = self.field.description(description);
        self
    }

    /// 设置无效时显示的错误文本；留空时使用 [`Self::parse_error_text`]。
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

    /// 设置应用校验结果；组件自己解析出的无效与它取并集。
    #[must_use]
    pub fn invalid(mut self, invalid: impl Into<FieldFlag>) -> Self {
        self.field = self.field.invalid(invalid);
        self
    }

    /// 设置只读事实；只读时不接受文本编辑与方向键调整。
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

    /// 在标签上声明 Alt 助记符；激活后聚焦输入。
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

    /// 把字段登记到父 [`Form`](crate::Form) 的字段句柄。
    #[must_use]
    pub fn form_field(mut self, field: crate::form_bridge::FormField) -> Self {
        self.field = self.field.form_field(field);
        self
    }
}

impl fmt::Debug for TimePickerOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimePickerOptions")
            .field("locale", &self.locale)
            .field("min", &self.min)
            .field("max", &self.max)
            .field("step_minutes", &self.step_minutes)
            .field("placeholder", &self.placeholder)
            .finish_non_exhaustive()
    }
}
