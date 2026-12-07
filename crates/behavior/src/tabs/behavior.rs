//! tabs 行为定义：组合 roving 导航与单选模型。

use zenui_runtime::RovingMemory;
use zenui_view::Key;

use crate::kernel::{Behavior, ChangeReason, Command, Transition};
use crate::roving::{
    RovingAxis, RovingBehavior, RovingConfig, RovingEvent, RovingItem, RovingState,
};
use crate::selection::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionModel, SelectionOwnership,
};

use super::{TabActivation, TabsConfig, TabsEvent, TabsState};

type TabsTransition<T> = Transition<TabsState<T>, Command<T>, TabsEvent<T>>;

/// 选项卡行为。
///
/// 定义持有配置与初始 tab 列表；实例状态由
/// [`BehaviorHost`](crate::kernel::BehaviorHost) 持有。行为在状态里组合一个
/// roving 状态与一个单选模型：导航事件委托给
/// [`RovingBehavior`](crate::roving::RovingBehavior)，选择事件委托给
/// [`SelectionModel`](crate::selection::SelectionModel)。
///
/// 命令只有两类：[`Command::Focus`](crate::kernel::Command::Focus) 携带新
/// 活动 tab 的目标，[`Command::Select`](crate::kernel::Command::Select) 携带
/// 被选择 tab 的目标与下标。受控选择模式下 `Select` 是提案，适配器把它交给
/// 父级；非受控模式下它伴随已提交的选择状态。
pub struct TabsBehavior<T> {
    config: TabsConfig,
    items: Vec<RovingItem<T>>,
}

impl<T: Clone + 'static> TabsBehavior<T> {
    /// 用配置与初始 tab 列表构造行为；初始没有选中项，tab stop 由记忆
    /// 策略解析到第一个启用 tab。
    ///
    /// 受控父级可以在启动后立即派发
    /// [`SetSelected`](TabsEvent::SetSelected) 同步初始选择。
    pub fn new(config: TabsConfig, items: impl IntoIterator<Item = RovingItem<T>>) -> Self {
        Self {
            config,
            items: items.into_iter().collect(),
        }
    }

    /// 行为配置。
    pub const fn config(&self) -> &TabsConfig {
        &self.config
    }

    fn roving_config(&self) -> RovingConfig {
        RovingConfig {
            axis: RovingAxis::Horizontal,
            direction: self.config.direction,
            wrap: self.config.wrap,
            memory: RovingMemory::Remembered,
            preferred: None,
            typeahead_timeout: self.config.typeahead_timeout,
        }
    }

    fn roving(&self) -> RovingBehavior<T> {
        // 过渡只读取行为配置与传入状态，定义里的成员列表不参与；空列表
        // 避免复制 tab 元数据。
        RovingBehavior::new(self.roving_config(), Vec::new())
    }

    fn controlled(&self) -> bool {
        self.config.selection == SelectionOwnership::Controlled
    }

    fn automatic(&self) -> bool {
        self.config.activation == TabActivation::Automatic
    }

    /// 在选择模型上选择 `index`。
    ///
    /// 返回行为自己的公开状态是否改变：受控模式下提案不改变已提交值，
    /// 因此不改变状态，但仍产生 `Select` 命令。
    fn select_index(
        &self,
        next: &mut TabsState<T>,
        index: usize,
        commands: &mut Vec<Command<T>>,
        reason: ChangeReason,
    ) -> bool
    where
        T: Clone,
    {
        let update = next.selection.apply(SelectionEvent::Replace(index));
        if update.selection_changed() {
            let target = next.roving.items()[index].target().clone();
            commands.push(Command::Select {
                target,
                index,
                reason,
            });
        }
        !self.controlled() && update.changed()
    }

    fn roving_event(
        &self,
        state: &TabsState<T>,
        event: RovingEvent<T>,
    ) -> (Option<RovingState<T>>, Vec<Command<T>>)
    where
        T: Clone,
    {
        let transition = self.roving().transition(&state.roving, event);
        let (next, commands, _timers) = transition.into_parts();
        (next, commands)
    }

    /// 把导航结果合并进状态，并在自动激活模式下把选择跟随到新活动 tab。
    fn navigation(&self, state: &TabsState<T>, event: RovingEvent<T>) -> TabsTransition<T>
    where
        T: Clone,
    {
        let previous = state.active();
        let (roving, mut commands) = self.roving_event(state, event);
        let mut next = state.clone();
        let mut changed = roving.is_some();
        if let Some(roving) = roving {
            next.roving = roving;
        }
        let active = next.roving.active();
        if self.automatic()
            && active != previous
            && let Some(index) = active
            && index < next.roving.len()
        {
            changed |= self.select_index(
                &mut next,
                index,
                &mut commands,
                ChangeReason::ListNavigation,
            );
        }
        finish(next, changed, commands)
    }

    fn activate(&self, state: &TabsState<T>) -> TabsTransition<T>
    where
        T: Clone,
    {
        let index = state
            .active()
            .filter(|index| state.item(*index).is_some_and(|tab| !tab.is_disabled()))
            .or_else(|| state.tab_stop());
        let Some(index) = index else {
            return Transition::stay();
        };
        let mut next = state.clone();
        let mut commands = Vec::new();
        let changed = self.select_index(&mut next, index, &mut commands, ChangeReason::ItemPress);
        finish(next, changed, commands)
    }
}

/// 状态变化与命令的组合结果；只有命令时保持状态。
fn finish<T: Clone>(
    next: TabsState<T>,
    changed: bool,
    commands: Vec<Command<T>>,
) -> TabsTransition<T> {
    if changed {
        Transition::to(next).with_commands(commands)
    } else if commands.is_empty() {
        Transition::stay()
    } else {
        Transition::stay().with_commands(commands)
    }
}

impl<T: Clone + 'static> Behavior for TabsBehavior<T> {
    type State = TabsState<T>;
    type Event = TabsEvent<T>;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        let roving = RovingBehavior::new(self.roving_config(), self.items.clone()).initial();
        let mut selection =
            SelectionModel::with_ownership(SelectionMode::Single, self.config.selection);
        selection.set_items(
            self.items
                .iter()
                .enumerate()
                .map(|(index, tab)| SelectionItem::with_disabled(index, tab.is_disabled())),
        );
        TabsState { roving, selection }
    }

    fn transition(&self, state: &Self::State, event: Self::Event) -> TabsTransition<T> {
        match event {
            TabsEvent::Key(key) => match key {
                Key::Enter | Key::Space => self.activate(state),
                _ => self.navigation(state, RovingEvent::Key(key)),
            },
            TabsEvent::Text { text, now } => {
                self.navigation(state, RovingEvent::Text { text, now })
            }
            TabsEvent::Focus(index) => {
                let (roving, mut commands) = self.roving_event(state, RovingEvent::Focus(index));
                let mut next = state.clone();
                let mut changed = roving.is_some();
                if let Some(roving) = roving {
                    next.roving = roving;
                }
                if self.automatic() && index < next.roving.len() {
                    // 外部焦点是事实：即使 roving 已记住同一下标，也补一次
                    // 选择，修复受控父级同步后焦点与选择短暂不一致的情况。
                    changed |=
                        self.select_index(&mut next, index, &mut commands, ChangeReason::FocusIn);
                }
                finish(next, changed, commands)
            }
            TabsEvent::SyncFocus(index) => {
                let (roving, _) = self.roving_event(state, RovingEvent::Focus(index));
                let mut next = state.clone();
                let changed = roving.is_some();
                if let Some(roving) = roving {
                    next.roving = roving;
                }
                finish(next, changed, Vec::new())
            }
            TabsEvent::FocusLost => self.navigation(state, RovingEvent::FocusLost),
            TabsEvent::SetPreferred(preferred) => {
                let (roving, commands) =
                    self.roving_event(state, RovingEvent::SetPreferred(preferred));
                let mut next = state.clone();
                let changed = roving.is_some();
                if let Some(roving) = roving {
                    next.roving = roving;
                }
                finish(next, changed, commands)
            }
            TabsEvent::SetSelected(selected) => {
                let mut next = state.clone();
                let mut changed = false;
                match selected {
                    Some(index) => {
                        let update = next.selection.set_selected([index]);
                        changed |= update.changed();
                        // tab stop 跟随选择；焦点不移动，因此不发 Focus 命令。
                        let (roving, _) = self.roving_event(state, RovingEvent::Focus(index));
                        if let Some(roving) = roving {
                            next.roving = roving;
                            changed = true;
                        }
                    }
                    None => {
                        // 父级同步清空是权威值，不是受控交互提案，因此走
                        // `set_selected` 而不是 `Clear` 意图。
                        let update = next.selection.set_selected(std::iter::empty::<usize>());
                        changed |= update.changed();
                    }
                }
                finish(next, changed, Vec::new())
            }
            TabsEvent::Select(index) => {
                if !state.item(index).is_some_and(|tab| !tab.is_disabled()) {
                    return Transition::stay();
                }
                let mut next = state.clone();
                let mut changed = false;
                // 指针激活的 tab 成为活动位置与 tab stop；焦点已由指针
                // 建立，不需要额外的 Focus 命令。
                let (roving, _) = self.roving_event(state, RovingEvent::Focus(index));
                if let Some(roving) = roving {
                    next.roving = roving;
                    changed = true;
                }
                let mut commands = Vec::new();
                changed |=
                    self.select_index(&mut next, index, &mut commands, ChangeReason::ItemPress);
                finish(next, changed, commands)
            }
            TabsEvent::ItemsChanged(items) => {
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
                        .map(|(index, tab)| SelectionItem::with_disabled(index, tab.is_disabled())),
                );
                Transition::to(next)
            }
        }
    }
}
