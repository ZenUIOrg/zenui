//! `RangeCalendar`：一段有序日期区间的六周网格、预览与 UIA Grid/Selection。
//!
//! 组件把行为层的 [`MonthGrid`](zenui_behavior::locale::calendar::MonthGrid)
//! 与 [`DateRange`](zenui_behavior::locale::calendar::DateRange) 渲染成 42 个
//! 日期格子。范围在类型边界内始终有序：第一次提交选中单日区间并记下锚点，
//! 第二次提交完成锚点到目标的有序区间；锚点存在时，悬停或键盘移动只更新
//! 预览高亮，不写选择值。`min`/`max` 与禁用谓词约束端点；范围可以跨过
//! 中间被禁用的日期，显示高亮按 `min`/`max` 的交集裁剪。
//!
//! - 网格结构、键盘矩阵、RTL 与翻月策略与 `Calendar` 相同；Escape 取消
//!   未完成的锚点，不改变已提交范围。
//! - 选中值可非受控或受控；受控来源是唯一权威，手势只经 `on_change` 提案。
//! - 辅助功能结构是 `table > row > cell`：UIA 得到 Grid/Table、DataItem 与
//!   Selection/SelectionItem；预览单元格发布 `highlighted`，不进入选择。

mod controller;
mod options;
mod render;

#[cfg(test)]
mod tests;

pub use options::{DateRangeHandler, DateRangeValue, RangeCalendarOptions};

use zenui_behavior::locale::calendar::{DateRange, YearMonth};
use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountError, MountPlan, MountResult, element_ref, memo, signal};

use super::options::CalendarMonth;
use controller::{RangeCalendarController, RangeCalendarView};

/// 六周范围日历。
///
/// ```rust,ignore
/// use zenui::ui::behavior::locale::calendar::DateRange;
/// use zenui::ui::behavior::locale::CivilDate;
/// use zenui::ui::{RangeCalendar, RangeCalendarOptions};
///
/// let start = CivilDate::from_ymd(2026, 3, 1).expect("date");
/// let end = CivilDate::from_ymd(2026, 3, 14).expect("date");
/// view! {
///     <RangeCalendar
///         range={DateRange::new(start, end)}
///         on_change={|range: Option<DateRange>, _details| println!("{range:?}")}
///         options={RangeCalendarOptions::new().today(start)}
///     />
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn RangeCalendar(
    range: impl Into<DateRangeValue>,
    on_change: impl Into<DateRangeHandler>,
    options: RangeCalendarOptions,
) -> MountResult<MountPlan> {
    mount_range_calendar(range.into(), on_change.into(), options)
}

pub(crate) fn mount_range_calendar(
    range: DateRangeValue,
    on_change: DateRangeHandler,
    options: RangeCalendarOptions,
) -> MountResult<MountPlan> {
    let name = "RangeCalendar";
    let RangeCalendarOptions {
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
        return Err(MountError::Component(name));
    }
    let (range_signal, range_controlled) = match range {
        DateRangeValue::Uncontrolled(range) => {
            // 未受控初值在挂载期有序化并裁剪到边界；完全落在边界外的范围
            // 变成“没有选择”，不保留一个不可见的选中态。
            (
                signal(range.and_then(|range| range.clamped_to(min, max))),
                false,
            )
        }
        DateRangeValue::Controlled(signal) => (signal, true),
    };
    let initial_range = range_signal.get();
    let week_start = week_start.unwrap_or_else(|| locale.first_day_of_week());
    let fallback_month = initial_range
        .map(|range| range.start())
        .or(today)
        .map(YearMonth::from_date)
        .unwrap_or_else(|| {
            YearMonth::from_ym(1970, 1).expect("1970-01 is inside the supported year range")
        });
    let (month_signal, month_controlled) = match month {
        CalendarMonth::Uncontrolled(Some(month)) => (signal(month), false),
        CalendarMonth::Uncontrolled(None) => (signal(fallback_month), false),
        CalendarMonth::Controlled(signal) => (signal, true),
    };
    let initial_active = initial_range
        .map(|range| range.start())
        .or(today)
        .unwrap_or_else(|| month_signal.get().first_day());
    let display_range = memo(move || {
        range_signal
            .get()
            .map(|range| DateRange::new(range.start(), range.end()))
    });
    let cells = (0..zenui_behavior::locale::calendar::MonthGrid::CELLS)
        .map(|_| element_ref())
        .collect();
    let grid = element_ref();
    if let Some(probe) = grid_probe {
        probe.set(Some(grid));
    }
    let view = RangeCalendarView {
        locale,
        week_start,
        direction,
        month: month_signal,
        range: display_range,
        active: signal(initial_active),
        anchor: signal(None),
        hover: signal(None),
        min,
        max,
        disabled: disabled_dates,
        today,
        cells,
        grid,
    };
    let controller = RangeCalendarController::new(
        view,
        month_controlled,
        on_month_change,
        range_controlled,
        range_signal,
        on_change,
    );
    Ok(MountPlan::new(vec![render::root(&controller)]))
}
