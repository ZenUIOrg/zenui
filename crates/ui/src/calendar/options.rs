//! Calendar 的公开类型：值来源、月份来源、回调与选项。
//!
//! 日历只拥有展示配置；选中值、可见月份与焦点分别由 C04 选择模型、组件
//! 的月份信号与 runtime 的 roving tab stop 承载。受控来源在事件边界读取，
//! 组件不保留第二份权威值。

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeDetails;
use zenui_behavior::locale::calendar::YearMonth;
use zenui_behavior::locale::{CivilDate, LocaleProvider, Weekday};
use zenui_behavior::roving::RovingDirection;
use zenui_runtime::{ElementRef, Signal};

/// 日历选中值的来源。
///
/// `Uncontrolled` 由组件持有初始值并提交后续选择；`Controlled` 的 signal
/// 是唯一权威，用户手势只经 `on_change` 提案，父级写回后视图收敛。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum CalendarValue {
    /// 组件持有初始选中日期。
    Uncontrolled(Option<CivilDate>),
    /// 父级 signal 拥有选中日期。
    Controlled(Signal<Option<CivilDate>>),
}

impl From<Option<CivilDate>> for CalendarValue {
    fn from(value: Option<CivilDate>) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<CivilDate> for CalendarValue {
    fn from(value: CivilDate) -> Self {
        Self::Uncontrolled(Some(value))
    }
}

impl From<Signal<Option<CivilDate>>> for CalendarValue {
    fn from(value: Signal<Option<CivilDate>>) -> Self {
        Self::Controlled(value)
    }
}

/// 可见月份的来源。
///
/// `Uncontrolled(None)` 从选中日期推导初始月；没有选中日期时用今天，再没有
/// 就用 1970 年 1 月。`Controlled` 的 signal 是权威，翻月手势只提案。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum CalendarMonth {
    /// 组件持有可见月份；`None` 表示按选中日期/今天推导。
    Uncontrolled(Option<YearMonth>),
    /// 父级 signal 拥有可见月份。
    Controlled(Signal<YearMonth>),
}

impl Default for CalendarMonth {
    fn default() -> Self {
        Self::Uncontrolled(None)
    }
}

impl From<YearMonth> for CalendarMonth {
    fn from(value: YearMonth) -> Self {
        Self::Uncontrolled(Some(value))
    }
}

impl From<Signal<YearMonth>> for CalendarMonth {
    fn from(value: Signal<YearMonth>) -> Self {
        Self::Controlled(value)
    }
}

/// 选中日期变化回调。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。回调必须可重复调用，
/// 且可以在回调内同步写入父级 signal。
#[derive(Clone)]
pub struct CalendarHandler(Rc<dyn Fn(Option<CivilDate>, ChangeDetails)>);

impl CalendarHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Option<CivilDate>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub fn call(&self, date: Option<CivilDate>, details: ChangeDetails) {
        (self.0)(date, details);
    }
}

impl<F: Fn(Option<CivilDate>, ChangeDetails) + 'static> From<F> for CalendarHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for CalendarHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CalendarHandler")
    }
}

/// 可见月份变化回调。
///
/// 在非受控翻月提交与受控翻月提案生效之前调用；调用 [`ChangeDetails::cancel`]
/// 在非受控模式下阻止翻月，在受控模式下撤回本次提案。
#[derive(Clone)]
pub struct CalendarMonthHandler(Rc<dyn Fn(YearMonth, ChangeDetails)>);

impl CalendarMonthHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(YearMonth, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次月份回调。
    pub fn call(&self, month: YearMonth, details: ChangeDetails) {
        (self.0)(month, details);
    }
}

impl<F: Fn(YearMonth, ChangeDetails) + 'static> From<F> for CalendarMonthHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for CalendarMonthHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CalendarMonthHandler")
    }
}

/// 日历选项：locale、周起始、月份来源、范围、禁用日期、今天标记与方向。
#[derive(Clone)]
pub struct CalendarOptions {
    pub(crate) locale: LocaleProvider,
    pub(crate) week_start: Option<Weekday>,
    pub(crate) month: CalendarMonth,
    pub(crate) on_month_change: Option<CalendarMonthHandler>,
    pub(crate) min: Option<CivilDate>,
    pub(crate) max: Option<CivilDate>,
    pub(crate) disabled_dates: Option<Rc<dyn Fn(CivilDate) -> bool>>,
    pub(crate) today: Option<CivilDate>,
    pub(crate) direction: RovingDirection,
    /// 组件在挂载时写入网格根的引用；日期选择器用它作为弹层的初始焦点。
    pub(crate) grid_probe: Option<Rc<Cell<Option<ElementRef>>>>,
}

impl Default for CalendarOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl CalendarOptions {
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

    /// 设置额外禁用日期的纯谓词。
    ///
    /// 谓词在每次渲染/导航时调用，必须无副作用；禁用日期不进入焦点，
    /// 也不能被指针、键盘或辅助技术选中。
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

    /// 设置逻辑方向；`Rtl` 交换左右方向键，布局镜像由场景方向决定。
    #[must_use]
    pub const fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 发布网格根引用给同 crate 的日期选择器。
    #[allow(dead_code)]
    pub(crate) fn grid_probe(mut self, probe: Rc<Cell<Option<ElementRef>>>) -> Self {
        self.grid_probe = Some(probe);
        self
    }
}

impl fmt::Debug for CalendarOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CalendarOptions")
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
