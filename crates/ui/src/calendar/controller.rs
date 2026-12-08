//! Calendar 的状态组合：月份/选中信号、C04 选择模型与 roving tab stop。
//!
//! 日期运算全部来自行为层的 [`MonthGrid`]；组件只把键盘/指针/辅助技术输入
//! 翻译成“移动活动日期”“提交选择”“翻月提案”，并把结果落到信号与元素
//! 引用。选择语义由 [`SelectionModel`] 拥有：单选、禁用项不可选、受控模式
//! 只产生提案。焦点是网格内唯一的 tab stop，跳过禁用日期与支持范围之外
//! 的日期；真实焦点落地仍走 `ElementRef::focus` 与运行时的焦点规则。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};
use zenui_behavior::locale::calendar::{MonthGrid, YearMonth};
use zenui_behavior::locale::{CivilDate, LocaleProvider, Weekday};
use zenui_behavior::roving::RovingDirection;
use zenui_behavior::selection::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionModel, SelectionOwnership,
};
use zenui_runtime::{ElementRef, Key, Signal};
use zenui_view::{KeyEvent, Modifiers};

use super::options::{CalendarHandler, CalendarMonthHandler};

/// 一个挂载日历的共享视图快照；渲染、句柄与焦点共用同一份配置。
#[derive(Clone)]
pub(crate) struct CalendarView {
    pub(crate) locale: LocaleProvider,
    pub(crate) week_start: Weekday,
    pub(crate) direction: RovingDirection,
    pub(crate) month: Signal<YearMonth>,
    pub(crate) selected: Signal<Option<CivilDate>>,
    pub(crate) active: Signal<CivilDate>,
    pub(crate) min: Option<CivilDate>,
    pub(crate) max: Option<CivilDate>,
    pub(crate) disabled: Option<Rc<dyn Fn(CivilDate) -> bool>>,
    pub(crate) today: Option<CivilDate>,
    pub(crate) cells: Vec<ElementRef>,
    pub(crate) grid: ElementRef,
}

/// 一个日历实例的共享控制器。
///
/// 句柄与视图持有同一份状态；所有方法都可以在事件处理器内调用。
#[derive(Clone)]
pub(crate) struct CalendarController {
    core: Rc<RefCell<CalendarCore>>,
}

pub(crate) struct CalendarCore {
    pub(crate) view: CalendarView,
    month_controlled: bool,
    month_change: Option<CalendarMonthHandler>,
    selected_controlled: bool,
    selection: SelectionModel<CivilDate>,
    on_change: CalendarHandler,
}

impl CalendarController {
    /// 构造控制器；信号与元素引用已在挂载期创建。
    pub(crate) fn new(
        view: CalendarView,
        month_controlled: bool,
        month_change: Option<CalendarMonthHandler>,
        selected_controlled: bool,
        on_change: CalendarHandler,
    ) -> Self {
        let initial_selected = view.selected.get();
        let ownership = if selected_controlled {
            SelectionOwnership::Controlled
        } else {
            SelectionOwnership::Uncontrolled
        };
        let mut selection = SelectionModel::with_ownership(SelectionMode::Single, ownership);
        let grid = MonthGrid::new(view.month.get(), view.week_start);
        selection.set_items(selection_items(&grid, &view));
        if initial_selected.is_some() {
            selection.set_selected(initial_selected);
        }
        let core = Rc::new(RefCell::new(CalendarCore {
            view,
            month_controlled,
            month_change,
            selected_controlled,
            selection,
            on_change,
        }));
        Self { core }
    }

    pub(crate) fn view(&self) -> CalendarView {
        self.core
            .try_borrow()
            .map(|core| core.view.clone())
            .unwrap_or_else(|_| unreachable!("the calendar view is not borrowed during render"))
    }

    fn with<R>(&self, run: impl FnOnce(&mut CalendarCore) -> R) -> Option<R> {
        self.core.try_borrow_mut().ok().map(|mut core| {
            core.sync_controlled();
            run(&mut core)
        })
    }

    /// 指针点击一个格子；空格子与禁用日期被忽略。
    pub(crate) fn click(&self, index: usize, source: Option<ChangeSource>) {
        let Some(date) = self.with(|core| core.date_at(index)).flatten() else {
            return;
        };
        let _ = self.activate(
            date,
            Modifiers::new(false, false, false, false),
            false,
            source,
        );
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
        let Some(date) = self.with(|core| core.date_at(index)).flatten() else {
            return;
        };
        let _ = self.activate(
            date,
            Modifiers::new(false, false, false, false),
            true,
            source,
        );
    }

    /// 翻月按钮：更新活动日期，但不把焦点从按钮移走。
    pub(crate) fn page_by_button(&self, months: i64, source: Option<ChangeSource>) {
        let reason = if months < 0 {
            ChangeReason::PreviousPress
        } else {
            ChangeReason::NextPress
        };
        self.page(months, false, reason, source);
    }

    /// 网格键盘：方向键、Home/End、PageUp/PageDown 与激活键。
    pub(crate) fn keydown(&self, event: &mut KeyEvent) -> bool {
        let key = event.key();
        let modifiers = event.modifiers();
        if modifiers.control() || modifiers.alt() || modifiers.meta() {
            return false;
        }
        let source = Some(ChangeSource::Keyboard);
        match key {
            Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => {
                if let Some(Some(delta)) = self.with(|core| arrow_delta(core.view.direction, key)) {
                    self.move_by(delta, source);
                }
                true
            }
            Key::Home => {
                self.with(|core| core.month_edge(false));
                true
            }
            Key::End => {
                self.with(|core| core.month_edge(true));
                true
            }
            Key::PageUp => {
                self.page(
                    if modifiers.shift() { -12 } else { -1 },
                    true,
                    ChangeReason::ListNavigation,
                    source,
                );
                true
            }
            Key::PageDown => {
                self.page(
                    if modifiers.shift() { 12 } else { 1 },
                    true,
                    ChangeReason::ListNavigation,
                    source,
                );
                true
            }
            Key::Enter | Key::Space => {
                if let Some(Some(date)) = self.with(|core| core.effective_active()) {
                    let _ = self.activate(date, modifiers, true, source);
                }
                true
            }
            _ => false,
        }
    }

    /// 把可见月份切到 `target`；在无核心借用下先通知 `on_month_change` 并检查取消，返回最终是否切换。
    fn set_month(
        &self,
        target: YearMonth,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        let Some(handler) = self.core.try_borrow().ok().and_then(|core| {
            if target == core.view.month.get() {
                None
            } else {
                Some(core.month_change.clone())
            }
        }) else {
            return self
                .core
                .try_borrow()
                .is_ok_and(|core| target == core.view.month.get());
        };
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        if let Some(handler) = handler {
            handler.call(target, details.clone());
        }
        self.core
            .try_borrow_mut()
            .map(|core| {
                if details.is_canceled() {
                    return core.month_controlled && core.view.month.get() == target;
                }
                if core.month_controlled {
                    core.view.month.get() == target
                } else {
                    core.view.month.set(target);
                    true
                }
            })
            .unwrap_or(false)
    }

    /// 沿网格方向移动；禁用日期按同一方向跳过。
    fn move_by(&self, delta: i64, source: Option<ChangeSource>) {
        let Some(Some((target, month_changed))) = self.with(|core| {
            let target = core.next_enabled_by(delta)?;
            let month = YearMonth::from_date(target);
            Some((target, (month != core.view.month.get()).then_some(month)))
        }) else {
            return;
        };
        if let Some(month) = month_changed
            && !self.set_month(month, ChangeReason::ListNavigation, source)
        {
            return;
        }
        if let Ok(core) = self.core.try_borrow() {
            core.view.active.set(target);
            core.focus_date(target);
        }
    }

    /// 翻月/翻年：保留“同一个日”，越界时夹到目标月的最后一天。
    fn page(
        &self,
        months: i64,
        move_focus: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) {
        let Some(Some((target_month, target))) = self.with(|core| {
            let target_month = core.view.month.get().checked_add_months(months)?;
            let preferred = core.effective_active().map_or(1, |date| date.day());
            let target = nearest_enabled_day(
                target_month,
                preferred,
                core.view.min,
                core.view.max,
                &core.view.disabled,
            )?;
            Some((target_month, target))
        }) else {
            return;
        };
        if !self.set_month(target_month, reason, source) {
            return;
        }
        if let Ok(core) = self.core.try_borrow() {
            core.view.active.set(target);
            if move_focus {
                core.focus_date(target);
            }
        }
    }

    /// 选中一个日期：C04 模型预演单选/禁用，在无核心借用下先运行回调并检查取消，再提交。
    fn activate(
        &self,
        date: CivilDate,
        modifiers: Modifiers,
        keyboard: bool,
        source: Option<ChangeSource>,
    ) -> bool {
        enum Plan {
            Abort,
            Unchanged {
                month_changed: Option<YearMonth>,
            },
            Propose {
                proposed: Option<CivilDate>,
                next: SelectionModel<CivilDate>,
                on_change: CalendarHandler,
            },
        }
        let Some(plan) = self.with(|core| {
            if !core.enabled(date) {
                return Plan::Abort;
            }
            core.rebuild_items();
            let event = if keyboard {
                SelectionEvent::Keyboard {
                    key: date,
                    modifiers,
                }
            } else {
                SelectionEvent::Pointer {
                    key: date,
                    modifiers,
                }
            };
            let mut next = core.selection.clone();
            let update = next.apply(event);
            if update.selection_changed() {
                Plan::Propose {
                    proposed: update.selection().first().copied(),
                    next,
                    on_change: core.on_change.clone(),
                }
            } else {
                core.selection = next;
                core.view.active.set(date);
                let month = YearMonth::from_date(date);
                Plan::Unchanged {
                    month_changed: (month != core.view.month.get()).then_some(month),
                }
            }
        }) else {
            return false;
        };
        let (changed, month_changed) = match plan {
            Plan::Abort => return false,
            Plan::Unchanged { month_changed } => (false, month_changed),
            Plan::Propose {
                proposed,
                next,
                on_change,
            } => {
                let reason = ChangeReason::ItemPress;
                let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
                on_change.call(proposed, details.clone());
                let Some(committed) = self.core.try_borrow_mut().ok().and_then(|mut core| {
                    if details.is_canceled() {
                        if core.selected_controlled {
                            core.sync_controlled();
                        }
                        return None;
                    }
                    core.selection = next;
                    if core.selected_controlled {
                        core.sync_controlled();
                    } else {
                        core.view.selected.set(proposed);
                    }
                    core.view.active.set(date);
                    let month = YearMonth::from_date(date);
                    Some((month != core.view.month.get()).then_some(month))
                }) else {
                    return false;
                };
                (true, committed)
            }
        };
        if let Some(month) = month_changed {
            self.set_month(month, ChangeReason::ItemPress, source);
        }
        if let Ok(core) = self.core.try_borrow() {
            core.focus_date(date);
        }
        changed
    }
}

impl std::fmt::Debug for CalendarController {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CalendarController")
    }
}

impl CalendarCore {
    fn sync_controlled(&mut self) {
        self.rebuild_items();
        if !self.selected_controlled {
            return;
        }
        let desired = self.view.selected.get();
        if self.selection.selected().first().copied() != desired {
            self.selection.set_selected(desired);
        }
    }

    fn grid(&self) -> MonthGrid {
        MonthGrid::new(self.view.month.get(), self.view.week_start)
    }

    fn date_at(&self, index: usize) -> Option<CivilDate> {
        self.grid().cells().get(index).copied().flatten()
    }

    fn enabled(&self, date: CivilDate) -> bool {
        date_enabled(date, self.view.min, self.view.max, &self.view.disabled)
    }

    fn rebuild_items(&mut self) {
        let items = selection_items(&self.grid(), &self.view);
        self.selection.set_items(items);
    }

    /// 当前应获得 tab stop 的日期。
    ///
    /// 记住的活动日期不在网格内（受控月份被父级改到别处）或不可用时，依次
    /// 退回选中日期、今天、网格中第一个可用日期；全部不可用时为 `None`。
    /// 这与 C03 的 tab stop 解析同构（记住项 → 首选 → 第一个启用项）；
    /// 网格用日期而不是一维下标保存位置，因为翻月会重排 42 格。
    fn effective_active(&self) -> Option<CivilDate> {
        resolve_effective_active(
            self.grid(),
            self.view.active.get(),
            self.view.selected.get(),
            self.view.today,
            self.view.min,
            self.view.max,
            &self.view.disabled,
        )
    }

    fn focus_date(&self, date: CivilDate) {
        if let Some(index) = self.grid().index_of(date)
            && let Some(cell) = self.view.cells.get(index)
        {
            let _ = cell.focus();
        }
    }

    fn next_enabled_by(&self, delta: i64) -> Option<CivilDate> {
        let mut candidate = self.effective_active()?;
        // 网格最多 42 格；按步长连续扫描一年足以跨过任意连续禁用段。
        for _ in 0..366 {
            candidate = candidate.checked_add_days(delta)?;
            if self.enabled(candidate) {
                return Some(candidate);
            }
        }
        None
    }

    /// Home/End：可见月的第一天/最后一天，跳过边界上的禁用日期。
    fn month_edge(&mut self, last: bool) {
        let month = self.view.month.get();
        let mut day = if last { month.days() } else { 1 };
        loop {
            let date = CivilDate::new(month.year(), month.month(), day)
                .expect("the day stays inside the visible month");
            if self.enabled(date) {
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

/// 日期是否可选：在 min/max 闭区间内且谓词不拒绝。
pub(crate) fn date_enabled(
    date: CivilDate,
    min: Option<CivilDate>,
    max: Option<CivilDate>,
    disabled: &Option<Rc<dyn Fn(CivilDate) -> bool>>,
) -> bool {
    min.is_none_or(|min| date >= min)
        && max.is_none_or(|max| date <= max)
        && !disabled.as_ref().is_some_and(|predicate| predicate(date))
}

/// 当前网格里至少有一个可选日期。
pub(crate) fn month_has_enabled(
    month: YearMonth,
    min: Option<CivilDate>,
    max: Option<CivilDate>,
    disabled: &Option<Rc<dyn Fn(CivilDate) -> bool>>,
) -> bool {
    (1..=month.days()).any(|day| {
        let date = CivilDate::new(month.year(), month.month(), day)
            .expect("the day stays inside the month");
        date_enabled(date, min, max, disabled)
    })
}

fn selection_items(grid: &MonthGrid, view: &CalendarView) -> Vec<SelectionItem<CivilDate>> {
    grid.cells()
        .into_iter()
        .flatten()
        .map(|date| {
            SelectionItem::with_disabled(
                date,
                !date_enabled(date, view.min, view.max, &view.disabled),
            )
        })
        .collect()
}

fn resolve_effective_active(
    grid: MonthGrid,
    active: CivilDate,
    selected: Option<CivilDate>,
    today: Option<CivilDate>,
    min: Option<CivilDate>,
    max: Option<CivilDate>,
    disabled: &Option<Rc<dyn Fn(CivilDate) -> bool>>,
) -> Option<CivilDate> {
    let usable =
        |date: CivilDate| grid.index_of(date).is_some() && date_enabled(date, min, max, disabled);
    if usable(active) {
        return Some(active);
    }
    if let Some(selected) = selected.filter(|date| usable(*date)) {
        return Some(selected);
    }
    if let Some(today) = today.filter(|date| usable(*date)) {
        return Some(today);
    }
    grid.cells()
        .into_iter()
        .flatten()
        .find(|date| date_enabled(*date, min, max, disabled))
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
    use super::{arrow_delta, nearest_enabled_day};
    use zenui_behavior::locale::CivilDate;
    use zenui_behavior::locale::calendar::YearMonth;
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
            assert_eq!(arrow_delta(direction, Key::Home), None);
        }
    }

    #[test]
    fn nearest_enabled_day_prefers_distance_then_earlier_day() {
        let month = YearMonth::from_ym(2026, 3).expect("month");
        let disabled = Some(std::rc::Rc::new(|date: CivilDate| {
            date == CivilDate::from_ymd(2026, 3, 14).expect("date")
        }) as std::rc::Rc<dyn Fn(CivilDate) -> bool>);
        let nearest = nearest_enabled_day(month, 14, None, None, &disabled).expect("a date");
        assert_eq!(nearest, CivilDate::from_ymd(2026, 3, 13).expect("date"));
        assert_eq!(
            nearest_enabled_day(month, 1, None, None, &None),
            Some(CivilDate::from_ymd(2026, 3, 1).expect("date"))
        );
        assert_eq!(
            nearest_enabled_day(
                month,
                1,
                Some(CivilDate::from_ymd(2026, 3, 10).expect("date")),
                None,
                &None
            ),
            Some(CivilDate::from_ymd(2026, 3, 10).expect("date"))
        );
        let all_disabled =
            Some(std::rc::Rc::new(|_: CivilDate| true) as std::rc::Rc<dyn Fn(CivilDate) -> bool>);
        assert_eq!(
            nearest_enabled_day(month, 1, None, None, &all_disabled),
            None
        );
    }
}
