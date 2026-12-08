//! `DateRangePicker`：两个日期输入框与一个范围日历弹层的组合控件。
//!
//! 范围值复用 [`DateRangeValue`](crate::calendar::DateRangeValue)：端点始终
//! 有序，受控 signal 是唯一权威。文本输入按 locale 日期模式解析，失败时
//! 接受规范 `YYYY-MM-DD`；两个端点必须同时有效，反向输入按较早/较晚端点
//! 排序后回显。打开状态、外点/Escape 关闭与关闭后的焦点恢复由 C05 弹层栈
//! 拥有；范围日历的两次提交都在同一弹层内完成。
//!
//! ```rust,ignore
//! use zenui::ui::behavior::locale::CivilDate;
//! use zenui::ui::behavior::locale::calendar::DateRange;
//! use zenui::ui::{DateRangePicker, DateRangePickerOptions};
//!
//! let start = CivilDate::from_ymd(2026, 3, 1).expect("date");
//! let end = CivilDate::from_ymd(2026, 3, 14).expect("date");
//! view! {
//!     <DateRangePicker
//!         label="Report period"
//!         range={DateRange::new(start, end)}
//!         on_change={|range: Option<DateRange>, _details| println!("{range:?}")}
//!         options={DateRangePickerOptions::new().today(start)}
//!     />
//! }
//! ```

mod mount;
mod options;

#[cfg(test)]
mod tests;

pub use options::DateRangePickerOptions;

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use crate::calendar::{DateRangeHandler, DateRangeValue};

/// 日期范围选择器：起始与结束两个日期输入、一个日历触发按钮与锚定弹层。
///
/// ```rust,ignore
/// use zenui::ui::behavior::locale::calendar::DateRange;
/// use zenui::ui::{DateRangePicker, DateRangePickerOptions};
///
/// view! {
///     <DateRangePicker
///         label="Report period"
///         range={Option::<DateRange>::None}
///         on_change={|range: Option<DateRange>, _details| println!("{range:?}")}
///         options={DateRangePickerOptions::new()}
///     />
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn DateRangePicker(
    label: impl Into<String>,
    range: impl Into<DateRangeValue>,
    on_change: impl Into<DateRangeHandler>,
    options: DateRangePickerOptions,
) -> MountResult<MountPlan> {
    mount::mount_date_range_picker(label.into(), range.into(), on_change.into(), options)
}
