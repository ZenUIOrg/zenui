//! `NumberInput`：带边界、步进与 locale 数字格式的单行数值输入。
//!
//! 组件复用 B23 的单行编辑器与 C07 的字段组合，只额外拥有数字文本策略：
//!
//! - 默认值是 locale 无关的规范十进制（ASCII 数字、`.` 小数点、无分组）；
//!   显式提供 [`LocaleProvider`](zenui_behavior::locale::LocaleProvider) 时
//!   显示与解析使用该 locale 的数字字形与分隔符。
//! - 输入过程中的非法文本不会写回数值，也不会被截断成别的前缀；字段进入
//!   无效状态，错误文本由应用经字段选项提供。
//! - 提交发生在 Enter、失焦与步进键：解析成功的值按 `min`/`max` 夹取后
//!   格式化回编辑框，并按“值实际变化才回调”的规则通知应用；空文本把值
//!   清为 `None`。非法文本在提交时不产生回调，文本保留给用户修正。
//! - `ArrowUp`/`ArrowDown` 按 `step` 步进，`PageUp`/`PageDown` 按
//!   `page_steps` 个步长；带 Ctrl/Alt/Meta/Shift 的按键不步进。
//!
//! 数值模型是 `f64`，组件不保存第二份列表或字典。当前没有受控数值绑定：
//! 应用通过初始值与 `on_change` 同步自己的模型；程序化替换文本请使用
//! `text-input` 或后续受控入口。

mod mount;
mod policy;

use std::fmt;
use std::rc::Rc;

use zenui_behavior::locale::LocaleProvider;
use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Once};

use crate::field::{FieldFlag, FieldOptions};
use crate::form_bridge::FormField;

pub(crate) use mount::mount_number_input;

/// 提交后的数值变化回调。
///
/// 只在提交成功且数值实际变化时调用一次；`None` 表示空文本清除了值。
/// 非法文本、被夹取到同一数值的提交与未改变的步进都不回调。
#[derive(Clone)]
pub struct NumberInputHandler(Rc<dyn Fn(Option<f64>)>);

impl NumberInputHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Option<f64>) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, value: Option<f64>) {
        (self.0)(value);
    }
}

impl<F: Fn(Option<f64>) + 'static> From<F> for NumberInputHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for NumberInputHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NumberInputHandler")
    }
}

/// 数值输入的共享选项。
///
/// 字段语义来自 [`FieldOptions`]；`min`/`max` 是闭区间边界，`step` 是
/// 步进键与规范格式化的步长事实，`page_steps` 决定 Page 键一次走几个步长。
/// `locale` 未设置时使用规范十进制；设置后显示与解析都走该 locale。
#[derive(Clone)]
pub struct NumberInputOptions {
    field: FieldOptions,
    placeholder: String,
    max_length: Option<usize>,
    min: Option<f64>,
    max: Option<f64>,
    step: f64,
    page_steps: u32,
    locale: Option<LocaleProvider>,
}

impl Default for NumberInputOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl NumberInputOptions {
    /// 默认选项：无边界、步长 1、Page 键 10 步、规范十进制。
    pub fn new() -> Self {
        Self {
            field: FieldOptions::new(),
            placeholder: String::new(),
            max_length: None,
            min: None,
            max: None,
            step: 1.0,
            page_steps: 10,
            locale: None,
        }
    }

    /// 设置值空时显示的占位文本。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// 设置本地编辑的最大字符数。
    #[must_use]
    pub const fn max_length(mut self, max_length: usize) -> Self {
        self.max_length = Some(max_length);
        self
    }

    /// 设置闭区间下界；提交与步进都夹取到该值。
    #[must_use]
    pub const fn min(mut self, min: f64) -> Self {
        self.min = Some(min);
        self
    }

    /// 设置闭区间上界；提交与步进都夹取到该值。
    #[must_use]
    pub const fn max(mut self, max: f64) -> Self {
        self.max = Some(max);
        self
    }

    /// 设置步进大小；必须是有限正数。默认 1。
    #[must_use]
    pub const fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    /// 设置 PageUp/PageDown 的步数；`0` 让 Page 键不步进。默认 10。
    #[must_use]
    pub const fn page_steps(mut self, page_steps: u32) -> Self {
        self.page_steps = page_steps;
        self
    }

    /// 设置显示与解析使用的 locale provider。
    ///
    /// 未设置时使用规范十进制。provider 的小数分隔符、分组与数字字形参与
    /// 解析；小数位上限在组件内部放宽到 `f64` 往返范围，避免回写时舍入。
    #[must_use]
    pub fn locale(mut self, locale: LocaleProvider) -> Self {
        self.locale = Some(locale);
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

    /// 设置应用校验结果；组件自己解析出的无效与它取并集。
    #[must_use]
    pub fn invalid(mut self, invalid: impl Into<FieldFlag>) -> Self {
        self.field = self.field.invalid(invalid);
        self
    }

    /// 设置只读事实；只读时提交与步进都不写值。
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

    pub(crate) const fn min_value(&self) -> Option<f64> {
        self.min
    }

    pub(crate) const fn max_value(&self) -> Option<f64> {
        self.max
    }

    pub(crate) const fn step_value(&self) -> f64 {
        self.step
    }

    pub(crate) const fn page_steps_value(&self) -> u32 {
        self.page_steps
    }

    pub(crate) fn locale_value(&self) -> Option<&LocaleProvider> {
        self.locale.as_ref()
    }
}

impl fmt::Debug for NumberInputOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NumberInputOptions")
            .field("field", &self.field)
            .field("placeholder", &self.placeholder)
            .field("max_length", &self.max_length)
            .field("min", &self.min)
            .field("max", &self.max)
            .field("step", &self.step)
            .field("page_steps", &self.page_steps)
            .field("locale", &self.locale)
            .finish()
    }
}

impl From<Once<f64>> for NumberInputInitial {
    fn from(value: Once<f64>) -> Self {
        Self(Some(value.into_inner()))
    }
}

/// 数值输入的初始值。
///
/// 组件以该值初始化数值与文本；之后的权威是组件自己提交的值，经
/// `on_change` 通知应用。`None` 表示空输入。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NumberInputInitial(Option<f64>);

impl NumberInputInitial {
    /// 空初始值。
    pub const fn none() -> Self {
        Self(None)
    }

    /// 带初始数值；必须是有限数且在配置的边界内。
    pub const fn new(value: f64) -> Self {
        Self(Some(value))
    }

    /// 当前初始数值。
    pub const fn value(self) -> Option<f64> {
        self.0
    }
}

impl From<f64> for NumberInputInitial {
    fn from(value: f64) -> Self {
        Self::new(value)
    }
}

impl From<Option<f64>> for NumberInputInitial {
    fn from(value: Option<f64>) -> Self {
        Self(value)
    }
}

/// 数值输入。
///
/// `value` 是初始数值（`None` 为空），必须是有限数且落在 `min`/`max` 内；
/// `on_change` 在 Enter、失焦或步进键提交且数值实际变化时调用。输入使用
/// 单行编辑器，因此词级导航、撤销/重做、IME 组合与内建编辑菜单与
/// [`TextField`](crate::TextField) 相同。
///
/// UIA 暴露 Edit 控制类型的 ValuePattern/TextPattern，值就是编辑框中的
/// 文本；文本输入的 Value/TextPattern 是唯一值面，因此不提供 RangeValue，
/// 边界与步长是组件的提交策略而不是第二个 UIA 值入口。
#[component(root = ::zenui_runtime)]
pub fn NumberInput(
    label: impl Into<String>,
    value: NumberInputInitial,
    on_change: NumberInputHandler,
    options: NumberInputOptions,
) -> MountResult<MountPlan> {
    mount_number_input(label.into(), value, on_change, options)
}
