//! `DatePicker`：日期文本输入与日历弹层的组合控件。
//!
//! 输入框复用单行编辑器与 C07 字段组合；日历面板复用 [`crate::calendar`]
//! 的六周网格与选择/焦点模型。打开状态、外点/Escape 关闭与关闭后的焦点
//! 恢复由 C05 弹层栈拥有；组件只把触发按钮、输入框与日历面板接到同一个
//! `PopoverController` 上，不实现第二套 dismiss 路径。
//!
//! - 日期可非受控或受控；受控 signal 是唯一权威，输入与日历手势只提案。
//! - 文本按 locale 日期模式解析，失败时接受规范 `YYYY-MM-DD`；其它文本
//!   保留原文并让字段进入无效状态，不截断、猜测或夹取。
//! - 提交发生在 Enter、失焦、日历按钮与 Alt+Down；Escape 在弹层打开时
//!   关闭弹层，否则还原已提交日期的文本。`min`/`max`/禁用日期同时约束
//!   输入与日历选择。
//! - 触发按钮声明 `expanded` 与到弹层的 `controls` 关系，因此 UIA 暴露
//!   ExpandCollapse；输入框暴露 Value，日历网格暴露 Grid/Selection。

mod mount;
mod options;
pub(crate) mod policy;

#[cfg(test)]
mod tests;

pub use options::{
    DatePickerHandler, DatePickerOpen, DatePickerOpenChange, DatePickerOptions, DatePickerValue,
};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

/// 日期选择器：一个日期输入框、一个日历触发按钮与锚定的日历弹层。
///
/// ```rust,ignore
/// use zenui::ui::behavior::locale::{CivilDate, Locale, LocaleProvider};
/// use zenui::ui::{DatePicker, DatePickerOptions};
///
/// view! {
///     <DatePicker
///         label="Release date"
///         date={Option::<CivilDate>::None}
///         on_change={|date: Option<CivilDate>, _details| println!("{date:?}")}
///         options={DatePickerOptions::new()
///             .locale(LocaleProvider::new(Locale::EnUs))
///             .today(CivilDate::from_ymd(2026, 3, 14).expect("date"))}
///     />
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn DatePicker(
    label: impl Into<String>,
    date: impl Into<DatePickerValue>,
    on_change: impl Into<DatePickerHandler>,
    options: DatePickerOptions,
) -> MountResult<MountPlan> {
    mount::mount_date_picker(label.into(), date.into(), on_change.into(), options)
}
