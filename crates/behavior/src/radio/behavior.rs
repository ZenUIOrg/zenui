//! 单选组行为定义：组合 roving 导航与单选模型。

use zenui_runtime::{RovingMemory, Typeahead};
use zenui_view::Key;

use crate::kernel::{Behavior, ChangeReason, Command, Transition};
use crate::roving::{RovingBehavior, RovingConfig, RovingEvent, RovingItem, RovingState};
use crate::selection::{SelectionEvent, SelectionItem, SelectionMode, SelectionModel};

use super::{RadioConfig, RadioEvent, RadioState};

type RadioTransition<T> = Transition<RadioState<T>, Command<T>, RadioEvent<T>>;

/// 单选组行为。
///
/// 定义持有配置与初始成员；实例状态由
/// [`BehaviorHost`](crate::kernel::BehaviorHost) 持有。导航事件委托给
/// [`RovingBehavior`](crate::roving::RovingBehavior)，选择事件委托给单选
/// [`SelectionModel`](crate::selection::SelectionModel)。
///
/// 命令只有两类：[`Command::Focus`](crate::kernel::Command::Focus) 携带新
/// 活动成员的目标，[`Command::Select`](crate::kernel::Command::Select) 携带
/// 被选择成员的目标与下标。受控模式下 `Select` 是提案；同一个未确认提案
/// 不会重复产生命令。
pub struct RadioBehavior<T> {
    config: RadioConfig,
    items: Vec<RovingItem<T>>,
}

impl<T> RadioBehavior<T> {
    /// 用配置与初始成员构造行为；初始没有选中项。
    ///
    /// 成员顺序就是逻辑顺序；受控父级可以在启动后立即派发
    /// [`SetSelected`](RadioEvent::SetSelected) 同步初始选择。
    pub fn new(config: RadioConfig, items: impl IntoIterator<Item = RovingItem<T>>) -> Self {
        Self {
            config,
            items: items.into_iter().collect(),
        }
    }

    /// 行为配置。
    pub const fn config(&self) -> &RadioConfig {
        &self.config
    }

    fn roving_config(&self) -> RovingConfig {
        RovingConfig {
            axis: self.config.axis,
            direction: self.config.direction,
            wrap: self.config.wrap,
            memory: RovingMemory::Remembered,
            preferred: None,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
        }
    }

    fn roving(&self) -> RovingBehavior<T> {
        // 过渡只读取行为配置与传入状态；空列表避免复制成员元数据。
        RovingBehavior::new(self.roving_config(), Vec::new())
    }

    fn controlled(&self) -> bool {
        self.config.selection.is_controlled()
    }
}

impl<T: Clone + PartialEq + 'static> Behavior for RadioBehavior<T> {
    type State = RadioState<T>;
    type Event = RadioEvent<T>;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        let roving = RovingBehavior::new(self.roving_config(), self.items.clone()).initial();
        let mut selection =
            SelectionModel::with_ownership(SelectionMode::Single, self.config.selection);
        selection.set_items(
            self.items
                .iter()
                .enumerate()
                .map(|(index, item)| SelectionItem::with_disabled(index, item.is_disabled())),
        );
        RadioState {
            roving,
            selection,
            pending: None,
            enabled: self.config.enabled,
            read_only: self.config.read_only,
        }
    }

    fn transition(&self, state: &Self::State, event: Self::Event) -> RadioTransition<T> {
        match event {
            RadioEvent::Key(key) => self.key(state, key),
            RadioEvent::Focus(index) => self.focus(state, index),
            RadioEvent::FocusLost => {
                let (roving, commands) = self.roving_event(state, RovingEvent::FocusLost);
                let mut next = state.clone();
                if let Some(roving) = roving {
                    next.roving = roving;
                }
                finish(state, next, commands)
            }
            RadioEvent::Select(index) => self.select(state, index),
            RadioEvent::SetSelected(selected) => self.set_selected(state, selected),
            RadioEvent::SetEnabled(enabled) => {
                if enabled == state.is_enabled() {
                    return Transition::stay();
                }
                let mut next = state.clone();
                next.enabled = enabled;
                Transition::to(next)
            }
            RadioEvent::SetReadOnly(read_only) => {
                if read_only == state.is_read_only() {
                    return Transition::stay();
                }
                let mut next = state.clone();
                next.read_only = read_only;
                Transition::to(next)
            }
            RadioEvent::ItemsChanged(items) => self.items_changed(state, items),
        }
    }
}

impl<T: Clone + PartialEq + 'static> RadioBehavior<T> {
    fn roving_event(
        &self,
        state: &RadioState<T>,
        event: RovingEvent<T>,
    ) -> (Option<RovingState<T>>, Vec<Command<T>>) {
        let (next, commands, _) = self.roving().transition(&state.roving, event).into_parts();
        (next, commands)
    }

    fn key(&self, state: &RadioState<T>, key: Key) -> RadioTransition<T> {
        if !state.is_enabled() {
            return Transition::stay();
        }
        if matches!(key, Key::Space | Key::Enter) {
            if !state.can_change_selection() {
                return Transition::stay();
            }
            let index = state
                .active()
                .filter(|index| state.selectable(*index))
                .or_else(|| state.tab_stop());
            let Some(index) = index else {
                return Transition::stay();
            };
            let mut next = state.clone();
            let mut commands = Vec::new();
            let (roving, _) = self.roving_event(state, RovingEvent::Focus(index));
            if let Some(roving) = roving {
                next.roving = roving;
            }
            self.select_index(&mut next, index, &mut commands, ChangeReason::ItemPress);
            return finish(state, next, commands);
        }
        let previous = state.active();
        let (roving, mut commands) = self.roving_event(state, RovingEvent::Key(key));
        let mut next = state.clone();
        if let Some(roving) = roving {
            next.roving = roving;
        }
        if next.active() != previous
            && state.can_change_selection()
            && let Some(index) = next.active()
            && next.selectable(index)
        {
            self.select_index(
                &mut next,
                index,
                &mut commands,
                ChangeReason::ListNavigation,
            );
        }
        finish(state, next, commands)
    }

    fn focus(&self, state: &RadioState<T>, index: usize) -> RadioTransition<T> {
        let (roving, commands) = self.roving_event(state, RovingEvent::Focus(index));
        let mut next = state.clone();
        if let Some(roving) = roving {
            next.roving = roving;
        }
        finish(state, next, commands)
    }

    fn select(&self, state: &RadioState<T>, index: usize) -> RadioTransition<T> {
        if !state.is_enabled() || !state.can_change_selection() || !state.selectable(index) {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut commands = Vec::new();
        let (roving, _) = self.roving_event(state, RovingEvent::Focus(index));
        if let Some(roving) = roving {
            next.roving = roving;
        }
        self.select_index(&mut next, index, &mut commands, ChangeReason::ItemPress);
        finish(state, next, commands)
    }

    fn set_selected(&self, state: &RadioState<T>, selected: Option<usize>) -> RadioTransition<T> {
        let mut next = state.clone();
        next.pending = None;
        match selected {
            Some(index) => {
                next.selection.set_selected([index]);
                // tab stop 跟随权威选择；焦点不移动，因此不产生命令。
                let (roving, _) = self.roving_event(state, RovingEvent::Focus(index));
                if let Some(roving) = roving {
                    next.roving = roving;
                }
            }
            None => {
                next.selection.set_selected(std::iter::empty::<usize>());
            }
        }
        finish(state, next, Vec::new())
    }

    fn items_changed(
        &self,
        state: &RadioState<T>,
        items: Vec<RovingItem<T>>,
    ) -> RadioTransition<T> {
        let mut next = state.clone();
        let (roving, _) = self.roving_event(state, RovingEvent::ItemsChanged(items));
        if let Some(roving) = roving {
            next.roving = roving;
        }
        next.selection.set_items(
            next.roving
                .items()
                .iter()
                .enumerate()
                .map(|(index, item)| SelectionItem::with_disabled(index, item.is_disabled())),
        );
        next.pending = next.pending.filter(|index| *index < next.len());
        Transition::to(next)
    }

    /// 选择 `index` 并处理受控提案。
    ///
    /// 非受控模式直接提交；受控模式只在提案与已提交值不同且不同于已登记
    /// 提案时产生一条 `Select`。提案回到父级已提交值时清除待同步标记，
    /// 不产生命令。
    fn select_index(
        &self,
        next: &mut RadioState<T>,
        index: usize,
        commands: &mut Vec<Command<T>>,
        reason: ChangeReason,
    ) {
        let committed = next.selection.selected().first().copied();
        let update = next.selection.apply(SelectionEvent::Replace(index));
        let proposed = update.selection().first().copied();
        if self.controlled() {
            match proposed {
                Some(proposed) if Some(proposed) == committed => {
                    next.pending = None;
                }
                Some(proposed) if next.pending != Some(proposed) => {
                    next.pending = Some(proposed);
                    let target = next.roving.items()[proposed].target().clone();
                    commands.push(Command::Select {
                        target,
                        index: proposed,
                        reason,
                    });
                }
                _ => {}
            }
        } else if update.selection_changed() {
            let target = next.roving.items()[index].target().clone();
            commands.push(Command::Select {
                target,
                index,
                reason,
            });
        }
    }
}

/// 状态变化与命令的组合结果；只有命令时保持状态。
fn finish<T: PartialEq>(
    state: &RadioState<T>,
    next: RadioState<T>,
    commands: Vec<Command<T>>,
) -> RadioTransition<T> {
    if next != *state {
        Transition::to(next).with_commands(commands)
    } else if commands.is_empty() {
        Transition::stay()
    } else {
        Transition::stay().with_commands(commands)
    }
}
