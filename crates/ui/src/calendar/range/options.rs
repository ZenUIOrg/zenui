//! `RangeCalendar` 的公开类型：范围值来源、回调与选项。
//!
//! 范围值在类型边界内始终有序：`DateRange` 的构造保证 `start <= end`，
//! 受控值只作为显示与提案的权威。`min`/`max`、禁用日期、月份来源与 locale
//! 名称沿用 [`Calendar`](crate::calendar::Calendar) 的同一组契约。

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeDetails;
use zenui_behavior::locale::calendar::DateRange;
use zenui_behavior::locale::{CivilDate, LocaleProvider, Weekday};
use zenui_behavior::roving::RovingDirection;
use zenui_runtime::{ElementRef, Signal};

use super::super::options::{CalendarMonth, CalendarMonthHandler};

/// 范围选中值的来源。
///
/// `Uncontrolled` 由组件持有初始值并提交后续手势；`Controlled` 的 signal
/// 是唯一权威，用户手势只经 `on_change` 提案。两份来源在显示前都经过
/// [`DateRange`] 的有序化。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum DateRangeValue {
    /// 组件持有初始范围；`None` 表示没有选择。
    Uncontrolled(Option<DateRange>),
    /// 父级 signal 拥有范围。
    Controlled(Signal<Option<DateRange>>),
}

impl From<Option<DateRange>> for DateRangeValue {
    fn from(value: Option<DateRange>) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<DateRange> for DateRangeValue {
    fn from(value: DateRange) -> Self {
        Self::Uncontrolled(Some(value))
    }
}

impl From<Signal<Option<DateRange>>> for DateRangeValue {
    fn from(value: Signal<Option<DateRange>>) -> Self {
        Self::Controlled(value)
    }
}

/// 范围变化回调：收到有序、可空的已提交范围或提案与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。
#[derive(Clone)]
pub struct DateRangeHandler(Rc<dyn Fn(Option<DateRange>, ChangeDetails)>);

impl DateRangeHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Option<DateRange>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub fn call(&self, range: Option<DateRange>, details: ChangeDetails) {
        (self.0)(range, details);
    }
}

impl<F: Fn(Option<DateRange>, ChangeDetails) + 'static> From<F> for DateRangeHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DateRangeHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DateRangeHandler")
    }
}

/// 范围日历选项：locale、周起始、月份来源、范围、禁用日期、今天与方向。
#[derive(Clone)]
pub struct RangeCalendarOptions {
    pub(crate) locale: LocaleProvider,
    pub(crate) week_start: Option<Weekday>,
    pub(crate) month: CalendarMonth,
    pub(crate) on_month_change: Option<CalendarMonthHandler>,
    pub(crate) min: Option<CivilDate>,
    pub(crate) max: Option<CivilDate>,
    pub(crate) disabled_dates: Option<Rc<dyn Fn(CivilDate) -> bool>>,
    pub(crate) today: Option<CivilDate>,
    pub(crate) direction: RovingDirection,
    /// 组件在挂载时写入网格根的引用；范围选择器用它作为弹层的初始焦点。
    pub(crate) grid_probe: Option<Rc<Cell<Option<ElementRef>>>>,
}

impl Default for RangeCalendarOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl RangeCalendarOptions {
    /// 默认：`en-US`、locale 周起始、非受控月份、无范围/禁用/今天、LTR。
    pub fn new() -> Self {
        Self {
            locale: LocaleProvider::default(),
            week_start: None,
            month: CalendarMonth::default(),
            on_month_change: None,
            min: None,
            max: None,
            disabled_dates: None,
            today: None,
            direction: RovingDirection::Ltr,
            grid_probe: None,
        }
    }

    /// 设置日期名称与默认日期模式使用的 locale provider。
    #[must_use]
    pub fn locale(mut self, locale: LocaleProvider) -> Self {
        self.locale = locale;
        self
    }

    /// 覆盖一周起始；未设置时使用 locale 表的值。
    #[must_use]
    pub const fn week_start(mut self, week_start: Weekday) -> Self {
        self.week_start = Some(week_start);
        self
    }

    /// 设置可见月份来源。
    #[must_use]
    pub fn month(mut self, month: impl Into<CalendarMonth>) -> Self {
        self.month = month.into();
        self
    }

    /// 设置受控月份的翻月提案回调。
    #[must_use]
    pub fn on_month_change(mut self, handler: impl Into<CalendarMonthHandler>) -> Self {
        self.on_month_change = Some(handler.into());
        self
    }

    /// 设置可选的最早日期（含）。
    #[must_use]
    pub const fn min(mut self, min: CivilDate) -> Self {
        self.min = Some(min);
        self
    }

    /// 设置可选的最晚日期（含）。
    #[must_use]
    pub const fn max(mut self, max: CivilDate) -> Self {
        self.max = Some(max);
        self
    }

    /// 设置额外禁用日期的纯谓词；端点不能被禁用日期选中。
    #[must_use]
    pub fn disabled_dates(mut self, predicate: impl Fn(CivilDate) -> bool + 'static) -> Self {
        self.disabled_dates = Some(Rc::new(predicate));
        self
    }

    /// 设置“今天”标记的日期；组件不读取系统时钟。
    #[must_use]
    pub const fn today(mut self, today: CivilDate) -> Self {
        self.today = Some(today);
        self
    }

    /// 设置逻辑方向；`Rtl` 交换左右方向键。
    #[must_use]
    pub const fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 发布网格根引用给同 crate 的范围选择器。
    #[allow(dead_code)]
    pub(crate) fn grid_probe(mut self, probe: Rc<Cell<Option<ElementRef>>>) -> Self {
        self.grid_probe = Some(probe);
        self
    }
}

impl fmt::Debug for RangeCalendarOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RangeCalendarOptions")
            .field("locale", &self.locale)
            .field("week_start", &self.week_start)
            .field("month", &self.month)
            .field("min", &self.min)
            .field("max", &self.max)
            .field("has_disabled_dates", &self.disabled_dates.is_some())
            .field("today", &self.today)
            .field("direction", &self.direction)
            .finish_non_exhaustive()
    }
}
