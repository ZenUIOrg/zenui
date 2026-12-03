//! `DateRangePicker` 的公开选项。
//!
//! 范围值、打开值与回调复用 `Calendar`/`DatePicker` 的既有类型：范围端点
//! 有序，打开值由弹层栈拥有。文本策略与 `DatePicker` 相同：locale 日期
//! 模式优先，规范 ISO 兜底，失败时保留原文并进入无错误状态，绝不夹取。

use std::fmt;
use std::rc::Rc;

use zenui_behavior::locale::{CivilDate, LocaleProvider, Weekday};
use zenui_behavior::roving::RovingDirection;
use zenui_style::vocabulary::{PlacementAlign, PlacementSide};

use crate::date_picker::{DatePickerOpen, DatePickerOpenChange};
use crate::field::FieldFlag;

/// 日期范围选择器的选项。
#[derive(Clone)]
pub struct DateRangePickerOptions {
    pub(crate) locale: LocaleProvider,
    pub(crate) week_start: Option<Weekday>,
    pub(crate) min: Option<CivilDate>,
    pub(crate) max: Option<CivilDate>,
    pub(crate) disabled_dates: Option<Rc<dyn Fn(CivilDate) -> bool>>,
    pub(crate) today: Option<CivilDate>,
    pub(crate) direction: RovingDirection,
    pub(crate) open: DatePickerOpen,
    pub(crate) on_open_change: Option<DatePickerOpenChange>,
    pub(crate) start_label: String,
    pub(crate) end_label: String,
    pub(crate) placeholder: String,
    pub(crate) trigger_label: String,
    pub(crate) popup_label: String,
    pub(crate) parse_error: String,
    pub(crate) description: String,
    pub(crate) side: PlacementSide,
    pub(crate) align: PlacementAlign,
    pub(crate) read_only: FieldFlag,
    pub(crate) disabled: FieldFlag,
}

impl Default for DateRangePickerOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl DateRangePickerOptions {
    /// 默认：关闭、`en-US`、无范围/禁用/今天、LTR、底部左对齐弹层、
    /// 英文默认标签与错误文本。
    pub fn new() -> Self {
        Self {
            locale: LocaleProvider::default(),
            week_start: None,
            min: None,
            max: None,
            disabled_dates: None,
            today: None,
            direction: RovingDirection::Ltr,
            open: DatePickerOpen::default(),
            on_open_change: None,
            start_label: String::from("Start date"),
            end_label: String::from("End date"),
            placeholder: String::new(),
            trigger_label: String::from("Open range calendar"),
            popup_label: String::from("Choose a date range"),
            parse_error: String::from("Enter each date as YYYY-MM-DD."),
            description: String::new(),
            side: PlacementSide::Bottom,
            align: PlacementAlign::Start,
            read_only: FieldFlag::from(false),
            disabled: FieldFlag::from(false),
        }
    }

    /// 设置显示与解析使用的 locale provider。
    #[must_use]
    pub fn locale(mut self, locale: LocaleProvider) -> Self {
        self.locale = locale;
        self
    }

    /// 覆盖日历的一周起始；未设置时使用 locale 表。
    #[must_use]
    pub const fn week_start(mut self, week_start: Weekday) -> Self {
        self.week_start = Some(week_start);
        self
    }

    /// 设置可选的最早日期（含）；输入与日历端点都受它约束。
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

    /// 设置额外禁用日期的纯谓词；被拒绝的端点不能被输入或日历选择。
    #[must_use]
    pub fn disabled_dates(mut self, predicate: impl Fn(CivilDate) -> bool + 'static) -> Self {
        self.disabled_dates = Some(Rc::new(predicate));
        self
    }

    /// 设置日历的“今天”标记；组件不读取系统时钟。
    #[must_use]
    pub const fn today(mut self, today: CivilDate) -> Self {
        self.today = Some(today);
        self
    }

    /// 设置日历键盘方向；`Rtl` 交换左右键。
    #[must_use]
    pub const fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 设置打开值来源。
    #[must_use]
    pub fn open(mut self, open: impl Into<DatePickerOpen>) -> Self {
        self.open = open.into();
        self
    }

    /// 设置打开值变化回调；受控模式接收提案与生命周期关闭。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<DatePickerOpenChange>) -> Self {
        self.on_open_change = Some(handler.into());
        self
    }

    /// 设置起始输入框的可访问名称。
    #[must_use]
    pub fn start_label(mut self, label: impl Into<String>) -> Self {
        self.start_label = label.into();
        self
    }

    /// 设置结束输入框的可访问名称。
    #[must_use]
    pub fn end_label(mut self, label: impl Into<String>) -> Self {
        self.end_label = label.into();
        self
    }

    /// 设置两个输入框为空时的占位文本。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// 设置日历触发按钮的可访问名称。
    #[must_use]
    pub fn trigger_label(mut self, label: impl Into<String>) -> Self {
        self.trigger_label = label.into();
        self
    }

    /// 设置日历弹层的可访问名称。
    #[must_use]
    pub fn popup_label(mut self, label: impl Into<String>) -> Self {
        self.popup_label = label.into();
        self
    }

    /// 替换解析失败时显示的默认错误文本。
    #[must_use]
    pub fn parse_error_text(mut self, text: impl Into<String>) -> Self {
        self.parse_error = text.into();
        self
    }

    /// 设置可见描述文本。
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// 设置弹层在主轴的哪一侧；范围选择器默认在输入下方。
    #[must_use]
    pub const fn side(mut self, side: PlacementSide) -> Self {
        self.side = side;
        self
    }

    /// 设置弹层在交叉轴的对齐。
    #[must_use]
    pub const fn align(mut self, align: PlacementAlign) -> Self {
        self.align = align;
        self
    }

    /// 设置只读事实；只读时不接受文本编辑，也不打开日历。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<FieldFlag>) -> Self {
        self.read_only = read_only.into();
        self
    }

    /// 设置禁用事实；禁用时不接受输入、触发按钮与辅助技术打开。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<FieldFlag>) -> Self {
        self.disabled = disabled.into();
        self
    }
}

impl fmt::Debug for DateRangePickerOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DateRangePickerOptions")
            .field("locale", &self.locale)
            .field("week_start", &self.week_start)
            .field("min", &self.min)
            .field("max", &self.max)
            .field("has_disabled_dates", &self.disabled_dates.is_some())
            .field("today", &self.today)
            .field("direction", &self.direction)
            .field("open", &self.open)
            .field("start_label", &self.start_label)
            .field("end_label", &self.end_label)
            .field("placeholder", &self.placeholder)
            .field("trigger_label", &self.trigger_label)
            .field("popup_label", &self.popup_label)
            .field("description", &self.description)
            .field("side", &self.side)
            .field("align", &self.align)
            .finish_non_exhaustive()
    }
}
