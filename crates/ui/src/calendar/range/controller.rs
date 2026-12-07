//! `RangeCalendar` 的状态组合：月份、范围、活动日期、锚点与悬停预览。
//!
//! 日期运算全部来自行为层的 [`MonthGrid`] 与 [`DateRange`]；组件只把
//! 指针、键盘与辅助技术输入翻译成“移动活动日期”“提交端点”“预览范围”
//! 与“翻月提案”。范围提交前经 [`DateRange::new`] 有序化，显示与命中只
//! 读取同一份规范值；`min`/`max` 之外的选中高亮由交集体裁掉，不伪造状态。
//!
//! 第一次提交选中单日范围并记下锚点；第二次提交把锚点到目标的有序区间
//! 作为完整范围，然后清除锚点。悬停或键盘移动在锚点存在时只产生预览
//! 高亮，不写选择值。Escape 清除未完成的锚点，恢复已提交范围的显示。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};
use zenui_behavior::locale::calendar::{DateRange, MonthGrid, YearMonth};
use zenui_behavior::locale::{CivilDate, LocaleProvider, Weekday};
use zenui_behavior::roving::RovingDirection;
use zenui_runtime::{ElementRef, Key, Memo, Signal};
use zenui_view::{KeyEvent, Modifiers};

use super::super::controller::date_enabled;
use super::super::options::CalendarMonthHandler;
use super::options::DateRangeHandler;

/// 一个挂载范围日历的共享视图快照；渲染与焦点共用同一份配置。
#[derive(Clone)]
pub(crate) struct RangeCalendarView {
    pub(crate) locale: LocaleProvider,
    pub(crate) week_start: Weekday,
    pub(crate) direction: RovingDirection,
    pub(crate) month: Signal<YearMonth>,
    pub(crate) range: Memo<Option<DateRange>>,
    pub(crate) active: Signal<CivilDate>,
    pub(crate) anchor: Signal<Option<CivilDate>>,
    pub(crate) hover: Signal<Option<CivilDate>>,
    pub(crate) min: Option<CivilDate>,
    pub(crate) max: Option<CivilDate>,
    pub(crate) disabled: Option<Rc<dyn Fn(CivilDate) -> bool>>,
    pub(crate) today: Option<CivilDate>,
    pub(crate) cells: Vec<ElementRef>,
    pub(crate) grid: ElementRef,
}

impl RangeCalendarView {
    /// 端点是否可用：位于 `min`/`max` 内且未被禁用谓词拒绝。
    pub(crate) fn enabled(&self, date: CivilDate) -> bool {
        date_enabled(date, self.min, self.max, &self.disabled)
    }
}

/// 一个范围日历实例的共享控制器。
#[derive(Clone)]
pub(crate) struct RangeCalendarController {
    core: Rc<RefCell<RangeCalendarCore>>,
}

struct RangeCalendarCore {
    view: RangeCalendarView,
    month_controlled: bool,
    month_change: Option<CalendarMonthHandler>,
    range_controlled: bool,
    projection: Signal<Option<DateRange>>,
    on_change: DateRangeHandler,
}

impl RangeCalendarController {
    /// 构造控制器；信号与元素引用已在挂载期创建。
    pub(crate) fn new(
        view: RangeCalendarView,
        month_controlled: bool,
        month_change: Option<CalendarMonthHandler>,
        range_controlled: bool,
        projection: Signal<Option<DateRange>>,
        on_change: DateRangeHandler,
    ) -> Self {
        Self {
            core: Rc::new(RefCell::new(RangeCalendarCore {
                view,
                month_controlled,
                month_change,
                range_controlled,
                projection,
                on_change,
            })),
        }
    }

    pub(crate) fn view(&self) -> RangeCalendarView {
        self.core
            .try_borrow()
            .map(|core| core.view.clone())
            .unwrap_or_else(|_| {
                unreachable!("the range calendar view is not borrowed during render")
            })
    }

    fn with<R>(&self, run: impl FnOnce(&mut RangeCalendarCore) -> R) -> Option<R> {
        self.core
            .try_borrow_mut()
            .ok()
            .map(|mut core| run(&mut core))
    }

    /// 指针点击一个格子；空格子与禁用日期被忽略。
    pub(crate) fn click(&self, index: usize, source: Option<ChangeSource>) {
        self.with(|core| {
            if let Some(date) = core.date_at(index) {
                core.activate(date, source);
            }
        });
    }

    /// 指针进入一个格子：锚点存在时更新预览终点。
    pub(crate) fn hover_enter(&self, index: usize) {
        self.with(|core| {
            let Some(date) = core.date_at(index) else {
                return;
            };
            if core.view.anchor.get().is_none() {
                return;
            }
            if core.view.enabled(date) {
                core.view.hover.set(Some(date));
            } else {
                core.view.hover.set(None);
            }
        });
    }

    /// 指针离开格子：清除预览终点。
    pub(crate) fn hover_leave(&self) {
        self.with(|core| core.view.hover.set(None));
    }

    /// 焦点进入一个格子（指针、Tab 或程序化聚焦）：记忆活动日期。
    pub(crate) fn remember(&self, index: usize) {
        self.with(|core| {
            if let Some(date) = core.date_at(index) {
                core.view.active.set(date);
            }
        });
    }

    /// 辅助技术的 SelectionItem 选中动作。
    pub(crate) fn change(&self, index: usize, source: Option<ChangeSource>) {
        self.with(|core| {
            if let Some(date) = core.date_at(index) {
                core.activate(date, source);
            }
        });
    }

    /// 翻月按钮：更新活动日期，但不把焦点从按钮移走。
    pub(crate) fn page_by_button(&self, months: i64, source: Option<ChangeSource>) {
        let reason = if months < 0 {
            ChangeReason::PreviousPress
        } else {
            ChangeReason::NextPress
        };
        self.with(|core| core.page(months, false, reason, source));
    }

    /// 网格键盘：方向键、Home/End、PageUp/PageDown、激活键与 Escape。
    pub(crate) fn keydown(&self, event: &mut KeyEvent) -> bool {
        let key = event.key();
        let modifiers = event.modifiers();
        if modifiers.control() || modifiers.alt() || modifiers.meta() {
            return false;
        }
        self.with(|core| match key {
            Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
            | Key::Enter
            | Key::Space => {
                core.key(key, modifiers);
                true
            }
            Key::Escape => core.cancel(),
            _ => false,
        })
        .unwrap_or(false)
    }
}

impl std::fmt::Debug for RangeCalendarController {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RangeCalendarController")
    }
}

impl RangeCalendarCore {
    fn grid(&self) -> MonthGrid {
        MonthGrid::new(self.view.month.get(), self.view.week_start)
    }

    fn date_at(&self, index: usize) -> Option<CivilDate> {
        self.grid().cells().get(index).copied().flatten()
    }

    /// 当前应获得 tab stop 的日期；解析顺序与 `Calendar` 一致。
    fn effective_active(&self) -> Option<CivilDate> {
        let grid = self.grid();
        let usable = |date: CivilDate| grid.index_of(date).is_some() && self.view.enabled(date);
        let active = self.view.active.get();
        if usable(active) {
            return Some(active);
        }
        if let Some(start) = self
            .view
            .range
            .get()
            .map(DateRange::start)
            .filter(|date| usable(*date))
        {
            return Some(start);
        }
        if let Some(today) = self.view.today.filter(|date| usable(*date)) {
            return Some(today);
        }
        grid.cells()
            .into_iter()
            .flatten()
            .find(|date| self.view.enabled(*date))
    }

    fn focus_date(&self, date: CivilDate) {
        if let Some(index) = self.grid().index_of(date)
            && let Some(cell) = self.view.cells.get(index)
        {
            let _ = cell.focus();
        }
    }

    /// 把可见月份切到 `target`；先通知 `on_month_change` 并检查取消，返回最终是否切换。
    fn set_month(
        &mut self,
        target: YearMonth,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        if target == self.view.month.get() {
            return true;
        }
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        if let Some(handler) = &self.month_change {
            handler.call(target, details.clone());
        }
        if details.is_canceled() {
            return self.month_controlled && self.view.month.get() == target;
        }
        if self.month_controlled {
            self.view.month.get() == target
        } else {
            self.view.month.set(target);
            true
        }
    }

    /// 预提交范围：有序化、与当前显示比较，先运行回调并检查取消，再写投影。
    ///
    /// 返回 `None` 表示本次提交被取消；`Some(changed)` 表示允许继续。
    fn commit(
        &mut self,
        range: Option<DateRange>,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> Option<bool> {
        let range = range.map(|range| DateRange::new(range.start(), range.end()));
        if range == self.view.range.get() {
            return Some(false);
        }
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        self.on_change.call(range, details.clone());
        if details.is_canceled() {
            return None;
        }
        if !self.range_controlled {
            self.projection.set(range);
        }
        Some(true)
    }

    /// 一次端点提交：第一次点击设置单日范围与锚点，第二次完成区间。
    fn activate(&mut self, date: CivilDate, source: Option<ChangeSource>) {
        if !self.view.enabled(date) {
            return;
        }
        if let Some(start) = self.view.anchor.get() {
            let range = DateRange::new(start, date);
            if self
                .commit(Some(range), ChangeReason::ItemPress, source)
                .is_none()
            {
                return;
            }
            self.view.anchor.set(None);
            self.view.hover.set(None);
        } else {
            if self
                .commit(
                    Some(DateRange::single(date)),
                    ChangeReason::ItemPress,
                    source,
                )
                .is_none()
            {
                return;
            }
            self.view.anchor.set(Some(date));
        }
        self.view.active.set(date);
        let month = YearMonth::from_date(date);
        if month != self.view.month.get() {
            self.set_month(month, ChangeReason::ItemPress, source);
        }
        self.focus_date(date);
    }

    /// Escape：只有未完成的锚点被取消；已提交范围保持不变。
    fn cancel(&mut self) -> bool {
        if self.view.anchor.get().is_none() {
            return false;
        }
        self.view.anchor.set(None);
        self.view.hover.set(None);
        true
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let source = Some(ChangeSource::Keyboard);
        match key {
            Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => {
                if let Some(delta) = arrow_delta(self.view.direction, key) {
                    self.move_by(delta, source);
                }
            }
            Key::Home => self.month_edge(false),
            Key::End => self.month_edge(true),
            Key::PageUp => self.page(
                if modifiers.shift() { -12 } else { -1 },
                true,
                ChangeReason::ListNavigation,
                source,
            ),
            Key::PageDown => self.page(
                if modifiers.shift() { 12 } else { 1 },
                true,
                ChangeReason::ListNavigation,
                source,
            ),
            Key::Enter | Key::Space => {
                if let Some(date) = self.effective_active() {
                    self.activate(date, source);
                }
            }
            _ => {}
        }
    }

    /// 沿网格方向移动；禁用日期按同一方向跳过。
    fn move_by(&mut self, delta: i64, source: Option<ChangeSource>) {
        let Some(current) = self.effective_active() else {
            return;
        };
        let mut candidate = current;
        let mut target = None;
        for _ in 0..366 {
            let Some(next) = candidate.checked_add_days(delta) else {
                break;
            };
            candidate = next;
            if self.view.enabled(candidate) {
                target = Some(candidate);
                break;
            }
        }
        let Some(target) = target else {
            return;
        };
        let month = YearMonth::from_date(target);
        if month != self.view.month.get()
            && !self.set_month(month, ChangeReason::ListNavigation, source)
        {
            return;
        }
        self.view.active.set(target);
        self.focus_date(target);
    }

    /// 翻月/翻年：保留“同一个日”，越界时夹到目标月的最后一天。
    fn page(
        &mut self,
        months: i64,
        move_focus: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) {
        let Some(target_month) = self.view.month.get().checked_add_months(months) else {
            return;
        };
        let preferred = self.effective_active().map_or(1, |date| date.day());
        let Some(target) = nearest_enabled_day(
            target_month,
            preferred,
            self.view.min,
            self.view.max,
            &self.view.disabled,
        ) else {
            return;
        };
        if !self.set_month(target_month, reason, source) {
            return;
        }
        self.view.active.set(target);
        if move_focus {
            self.focus_date(target);
        }
    }

    /// Home/End：可见月的第一天/最后一天，跳过边界上的禁用日期。
    fn month_edge(&mut self, last: bool) {
        let month = self.view.month.get();
        let mut day = if last { month.days() } else { 1 };
        loop {
            let date = CivilDate::new(month.year(), month.month(), day)
                .expect("the day stays inside the visible month");
            if self.view.enabled(date) {
                self.view.active.set(date);
                self.focus_date(date);
                return;
            }
            if last {
                if day == 1 {
                    return;
                }
                day -= 1;
            } else {
                if day == month.days() {
                    return;
                }
                day += 1;
            }
        }
    }
}

/// 目标月中离 `preferred` 最近的可用日期；距离相同取较小日。
fn nearest_enabled_day(
    month: YearMonth,
    preferred: u8,
    min: Option<CivilDate>,
    max: Option<CivilDate>,
    disabled: &Option<Rc<dyn Fn(CivilDate) -> bool>>,
) -> Option<CivilDate> {
    let mut best: Option<(u16, u8, CivilDate)> = None;
    for day in 1..=month.days() {
        let date = CivilDate::new(month.year(), month.month(), day)
            .expect("the day stays inside the month");
        if !date_enabled(date, min, max, disabled) {
            continue;
        }
        let distance = u16::from(day.abs_diff(preferred));
        let candidate = (distance, day, date);
        if best.is_none_or(|best| candidate < best) {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, date)| date)
}

/// 逻辑键到日偏移；RTL 只交换左右。
fn arrow_delta(direction: RovingDirection, key: Key) -> Option<i64> {
    let forward = if direction == RovingDirection::Ltr {
        1
    } else {
        -1
    };
    match key {
        Key::ArrowLeft => Some(-forward),
        Key::ArrowRight => Some(forward),
        Key::ArrowUp => Some(-7),
        Key::ArrowDown => Some(7),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::arrow_delta;
    use zenui_behavior::roving::RovingDirection;
    use zenui_view::Key;

    #[test]
    fn rtl_swaps_only_the_horizontal_arrows() {
        assert_eq!(arrow_delta(RovingDirection::Ltr, Key::ArrowLeft), Some(-1));
        assert_eq!(arrow_delta(RovingDirection::Ltr, Key::ArrowRight), Some(1));
        assert_eq!(arrow_delta(RovingDirection::Rtl, Key::ArrowLeft), Some(1));
        assert_eq!(arrow_delta(RovingDirection::Rtl, Key::ArrowRight), Some(-1));
        for direction in [RovingDirection::Ltr, RovingDirection::Rtl] {
            assert_eq!(arrow_delta(direction, Key::ArrowUp), Some(-7));
            assert_eq!(arrow_delta(direction, Key::ArrowDown), Some(7));
        }
    }
}
