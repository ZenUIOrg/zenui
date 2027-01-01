//! DatePicker 的公开类型：值来源、打开来源、回调与选项。

use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeDetails;
use zenui_behavior::locale::{CivilDate, LocaleProvider, Weekday};
use zenui_behavior::roving::RovingDirection;
use zenui_runtime::Signal;
use zenui_style::vocabulary::{PlacementAlign, PlacementSide};

use crate::field::{FieldFlag, FieldOptions};

/// 日期选择器的选中值来源。
///
/// `Uncontrolled` 由组件持有初始日期并提交后续编辑；`Controlled` 的 signal
/// 是唯一权威，输入与日历选择只经 `on_change` 提案。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum DatePickerValue {
    /// 组件持有初始日期。
    Uncontrolled(Option<CivilDate>),
    /// 父级 signal 拥有日期。
    Controlled(Signal<Option<CivilDate>>),
}

impl From<Option<CivilDate>> for DatePickerValue {
    fn from(value: Option<CivilDate>) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<CivilDate> for DatePickerValue {
    fn from(value: CivilDate) -> Self {
        Self::Uncontrolled(Some(value))
    }
}

impl From<Signal<Option<CivilDate>>> for DatePickerValue {
    fn from(value: Signal<Option<CivilDate>>) -> Self {
        Self::Controlled(value)
    }
}

/// 日期变化回调。
///
/// 无论受控还是非受控都在提交前调用；回调调用 [`ChangeDetails::cancel`]
/// 在非受控模式阻止本次提交，在受控模式阻止本次提案。
#[derive(Clone)]
pub struct DatePickerHandler(Rc<dyn Fn(Option<CivilDate>, ChangeDetails)>);

impl DatePickerHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Option<CivilDate>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub fn call(&self, date: Option<CivilDate>, details: ChangeDetails) {
        (self.0)(date, details);
    }
}

impl<F: Fn(Option<CivilDate>, ChangeDetails) + 'static> From<F> for DatePickerHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DatePickerHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DatePickerHandler")
    }
}

/// 打开值来源。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum DatePickerOpen {
    /// 组件持有初始打开值。
    Uncontrolled(bool),
    /// 父级 signal 拥有打开值；用户意图只提案。
    Controlled(Signal<bool>),
}

impl Default for DatePickerOpen {
    fn default() -> Self {
        Self::Uncontrolled(false)
    }
}

impl From<bool> for DatePickerOpen {
    fn from(value: bool) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<Signal<bool>> for DatePickerOpen {
    fn from(value: Signal<bool>) -> Self {
        Self::Controlled(value)
    }
}

/// 打开值变化回调：先于提交或记录提案调用，接收 `(open, details)`。
///
/// 回调调用 [`ChangeDetails::cancel`] 在非受控模式下阻止本次提交，在受控模式下
/// 撤回本次提案（父级直接写入外部 signal 仍会收敛）；生命周期强制关闭不可取消。
#[derive(Clone)]
pub struct DatePickerOpenChange(Rc<dyn Fn(bool, ChangeDetails)>);

impl DatePickerOpenChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次打开值回调。
    pub fn call(&self, open: bool, details: ChangeDetails) {
        (self.0)(open, details);
    }
}

impl<F: Fn(bool, ChangeDetails) + 'static> From<F> for DatePickerOpenChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DatePickerOpenChange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DatePickerOpenChange")
    }
}

/// 日期选择器选项：placeholder、日历配置、打开来源与弹层放置。
#[derive(Clone)]
pub struct DatePickerOptions {
    pub(crate) field: FieldOptions,
    pub(crate) locale: LocaleProvider,
    pub(crate) week_start: Option<Weekday>,
    pub(crate) min: Option<CivilDate>,
    pub(crate) max: Option<CivilDate>,
    pub(crate) disabled_dates: Option<Rc<dyn Fn(CivilDate) -> bool>>,
    pub(crate) today: Option<CivilDate>,
    pub(crate) direction: RovingDirection,
    pub(crate) open: DatePickerOpen,
    pub(crate) on_open_change: Option<DatePickerOpenChange>,
    pub(crate) placeholder: String,
    pub(crate) trigger_label: String,
    pub(crate) popup_label: String,
    pub(crate) parse_error: String,
    pub(crate) side: PlacementSide,
    pub(crate) align: PlacementAlign,
}

impl Default for DatePickerOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl DatePickerOptions {
    /// 默认：关闭、`en-US`、无范围/禁用/今天、LTR、底部左对齐弹层、
    /// 英文默认标签与错误文本。
    pub fn new() -> Self {
        Self {
            field: FieldOptions::new(),
            locale: LocaleProvider::default(),
            week_start: None,
            min: None,
            max: None,
            disabled_dates: None,
            today: None,
            direction: RovingDirection::Ltr,
            open: DatePickerOpen::default(),
            on_open_change: None,
            placeholder: String::new(),
            trigger_label: String::from("Open calendar"),
            popup_label: String::from("Choose a date"),
            parse_error: String::from("Enter a date as YYYY-MM-DD."),
            side: PlacementSide::Bottom,
            align: PlacementAlign::Start,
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

    /// 设置可选的最早日期（含）；输入与日历选择都受它约束。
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

    /// 设置额外禁用日期的纯谓词；输入与日历选择都拒绝被禁用的日期。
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

    /// 设置打开值变化回调。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<DatePickerOpenChange>) -> Self {
        self.on_open_change = Some(handler.into());
        self
    }

    /// 设置输入为空时的占位文本。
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

    /// 替换解析失败时显示的默认错误文本；应用经 [`Self::error`] 设置的
    /// 文本优先。
    #[must_use]
    pub fn parse_error_text(mut self, text: impl Into<String>) -> Self {
        self.parse_error = text.into();
        self
    }

    /// 设置弹层在主轴的哪一侧；日期选择器默认在输入下方。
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

    /// 设置只读事实；只读时不接受文本编辑，也不打开日历。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<FieldFlag>) -> Self {
        self.field = self.field.read_only(read_only);
        self
    }

    /// 设置禁用事实；禁用时不接受输入、触发按钮与辅助技术打开。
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

impl fmt::Debug for DatePickerOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DatePickerOptions")
            .field("locale", &self.locale)
            .field("week_start", &self.week_start)
            .field("min", &self.min)
            .field("max", &self.max)
            .field("has_disabled_dates", &self.disabled_dates.is_some())
            .field("today", &self.today)
            .field("direction", &self.direction)
            .field("open", &self.open)
            .field("placeholder", &self.placeholder)
            .field("trigger_label", &self.trigger_label)
            .field("popup_label", &self.popup_label)
            .field("side", &self.side)
            .field("align", &self.align)
            .finish_non_exhaustive()
    }
}
