//! `Calendar`：六周月历网格、键盘导航与 UIA Grid/Selection 投影。
//!
//! 组件把行为层的纯日期模型（`zenui_behavior::locale::calendar`）渲染成
//! 42 个日期格子：可见月之外的相邻日期也在网格中，因此键盘移动连续；边界
//! 年份之外的位置是空位。选择由 C04 选择模型拥有（单选、禁用项不可选、
//! 受控模式只提案），焦点是网格内唯一的 roving tab stop，真实焦点落地仍
//! 走运行时的焦点与禁用规则；组件不复制这些状态机。
//!
//! - 方向键按日/周移动，RTL 只交换左右；Home/End 到可见月首尾；PageUp/
//!   PageDown 翻月，Shift 翻年，日期越界时夹到目标月最后一天。禁用日期按
//!   移动方向跳过，不会被聚焦或选中。
//! - 选中日期、可见月份都可非受控或受控；受控来源是唯一权威，用户手势只
//!   经 `on_change` / `on_month_change` 提案。
//! - 今天标记、周起始、locale 名称与数字字形都是显式输入；组件不读取系统
//!   时钟或系统 locale。
//! - 辅助功能结构是 `table > row > cell`：UIA 得到 Grid/Table 行列计数、
//!   DataItem 与 Selection/SelectionItem；列头是表内的 `columnheader` 行。

pub(crate) mod controller;
mod options;
mod range;
mod render;

#[cfg(test)]
mod tests;

pub use options::{
    CalendarHandler, CalendarMonth, CalendarMonthHandler, CalendarOptions, CalendarValue,
};
#[allow(unused_imports)]
pub(crate) use range::mount_range_calendar;
pub use range::{DateRangeHandler, DateRangeValue, RangeCalendar, RangeCalendarOptions};

use zenui_behavior::locale::calendar::{MonthGrid, YearMonth};
use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
use zenui_runtime::Signal;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountError, MountPlan, MountResult, element_ref, signal};

use controller::{CalendarController, CalendarView};

/// 六周月历。
///
/// 单元格是 `cell` 角色并声明 `selected`，因此辅助技术看到 Grid/Table 与
/// SelectionItem；网格根是唯一的可聚焦入口，活动格子是唯一的 tab stop。
///
/// ```rust,ignore
/// use zenui::ui::behavior::locale::CivilDate;
/// use zenui::ui::{Calendar, CalendarOptions, CalendarValue};
///
/// view! {
///     <Calendar
///         selected={CalendarValue::Uncontrolled(Some(
///             CivilDate::from_ymd(2026, 3, 14).expect("date"),
///         ))}
///         on_change={|date: Option<CivilDate>, _details| println!("{date:?}")}
///         options={CalendarOptions::new()
///             .locale(LocaleProvider::for_tag("zh-CN")?)
///             .today(CivilDate::from_ymd(2026, 3, 14).expect("date"))}
///     />
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn Calendar(
    selected: impl Into<CalendarValue>,
    on_change: impl Into<CalendarHandler>,
    options: CalendarOptions,
) -> MountResult<MountPlan> {
    mount_calendar(selected.into(), on_change.into(), options)
}

pub(crate) fn mount_calendar(
    selected: CalendarValue,
    on_change: CalendarHandler,
    options: CalendarOptions,
) -> MountResult<MountPlan> {
    let CalendarOptions {
        locale,
        week_start,
        month,
        on_month_change,
        min,
        max,
        disabled_dates,
        today,
        direction,
        grid_probe,
    } = options;
    if let (Some(min), Some(max)) = (min, max)
        && min > max
    {
        return Err(MountError::Component("Calendar"));
    }
    let (selected_signal, selected_controlled) = match selected {
        CalendarValue::Uncontrolled(date) => (signal(date), false),
        CalendarValue::Controlled(signal) => (signal, true),
    };
    let week_start = week_start.unwrap_or_else(|| locale.first_day_of_week());
    let initial_selected = selected_signal.get();
    let fallback_month = initial_selected
        .or(today)
        .map(YearMonth::from_date)
        .unwrap_or_else(|| {
            YearMonth::from_ym(1970, 1).expect("1970-01 is inside the supported year range")
        });
    let (month_signal, month_controlled): (Signal<YearMonth>, bool) = match month {
        CalendarMonth::Uncontrolled(Some(month)) => (signal(month), false),
        CalendarMonth::Uncontrolled(None) => (signal(fallback_month), false),
        CalendarMonth::Controlled(signal) => (signal, true),
    };
    let initial_active = initial_selected
        .or(today)
        .unwrap_or_else(|| month_signal.get().first_day());
    let cells = (0..MonthGrid::CELLS).map(|_| element_ref()).collect();
    let grid = element_ref();
    if let Some(probe) = grid_probe {
        probe.set(Some(grid));
    }
    let view = CalendarView {
        locale,
        week_start,
        direction,
        month: month_signal,
        selected: selected_signal,
        active: signal(initial_active),
        min,
        max,
        disabled: disabled_dates,
        today,
        cells,
        grid,
    };
    let controller = CalendarController::new(
        view,
        month_controlled,
        on_month_change,
        selected_controlled,
        on_change,
    );
    Ok(MountPlan::new(vec![render::root(&controller)]))
}
