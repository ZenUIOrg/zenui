//! roving 行为定义：把键、typeahead 与成员变化映射成状态和焦点命令。

use std::time::Duration;

use zenui_runtime::{RovingFocus, Typeahead, TypeaheadItem};
use zenui_view::Key;

use crate::kernel::{Behavior, Command, Transition};

use super::{RovingConfig, RovingEvent, RovingItem, RovingState};

type RovingTransition<T> = Transition<RovingState<T>, Command<T>, RovingEvent<T>>;

/// roving focus 与 typeahead 行为。
///
/// 定义持有配置与初始成员；实例状态由
/// [`BehaviorHost`](crate::kernel::BehaviorHost) 持有。过渡在成员移动时产生
/// [`Command::Focus`](crate::kernel::Command::Focus)，命令目标是新活动成员的
/// [`RovingItem::target`]；其它输入只更新状态。
///
/// 行为不读取时钟：typeahead 的“现在”由适配器从注入时钟读出后放进
/// [`RovingEvent::Text`] 的 `now` 字段。焦点落地、tab stop 属性与渲染仍由组件适配器
/// 完成；模态作用域与背景 inert 由 runtime 的焦点能力执行。
pub struct RovingBehavior<T> {
    config: RovingConfig,
    items: Vec<RovingItem<T>>,
}

impl<T> RovingBehavior<T> {
    /// 用配置与初始成员构造行为。
    ///
    /// 成员顺序就是逻辑顺序；配置中的首选下标越界时按没有首选处理。初始
    /// 成员只在 [`Behavior::initial`] 中复制进状态，之后的成员变化经
    /// [`RovingEvent::ItemsChanged`] 进入。
    pub fn new(config: RovingConfig, items: impl IntoIterator<Item = RovingItem<T>>) -> Self {
        Self {
            config,
            items: items.into_iter().collect(),
        }
    }

    /// 行为配置。
    pub const fn config(&self) -> &RovingConfig {
        &self.config
    }
}

impl<T: Clone + 'static> Behavior for RovingBehavior<T> {
    type State = RovingState<T>;
    type Event = RovingEvent<T>;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        RovingState {
            focus: RovingFocus::new(self.items.len(), self.config.preferred, self.config.memory),
            items: self.items.clone(),
            typeahead: Typeahead::new(self.config.typeahead_timeout),
        }
    }

    fn transition(&self, state: &Self::State, event: Self::Event) -> RovingTransition<T> {
        match event {
            RovingEvent::Key(key) => self.key(state, key),
            RovingEvent::Text { text, now } => self.text(state, text, now),
            RovingEvent::Focus(index) => self.focus(state, index),
            RovingEvent::FocusLost => Self::focus_lost(state),
            RovingEvent::SetPreferred(preferred) => Self::set_preferred(state, preferred),
            RovingEvent::ItemsChanged(items) => Self::items_changed(state, items),
        }
    }
}

impl<T: Clone> RovingBehavior<T> {
    fn key(&self, state: &RovingState<T>, key: Key) -> RovingTransition<T> {
        let Some(motion) = self.config.motion(key) else {
            return Transition::stay();
        };
        let mut next = state.clone();
        let pending_typeahead = !next.typeahead.buffer().is_empty();
        next.typeahead.reset();
        let moved = {
            let RovingState { focus, items, .. } = &mut next;
            focus.step(motion, self.config.wrap, |index| {
                items.get(index).is_none_or(RovingItem::is_disabled)
            })
        };
        match moved {
            Some(index) if Some(index) != state.active() => {
                let target = next.items[index].target().clone();
                Transition::to(next).with_command(Command::Focus(target))
            }
            // 边界不循环时没有移动；清空的累积仍是可观察变化。
            _ if pending_typeahead => Transition::to(next),
            _ => Transition::stay(),
        }
    }

    fn text(&self, state: &RovingState<T>, text: String, now: Duration) -> RovingTransition<T> {
        if text.is_empty() || text.chars().any(char::is_control) {
            return Transition::stay();
        }
        let current = state.active();
        let mut next = state.clone();
        let matched = {
            let candidates: Vec<TypeaheadItem<'_>> = next
                .items
                .iter()
                .map(|item| TypeaheadItem::new(item.label(), !item.is_disabled()))
                .collect();
            next.typeahead.select(&text, now, &candidates, current)
        };
        let Some(index) = matched else {
            return Transition::to(next);
        };
        next.focus.remember(index);
        if Some(index) == current {
            Transition::to(next)
        } else {
            let target = next.items[index].target().clone();
            Transition::to(next).with_command(Command::Focus(target))
        }
    }

    fn focus(&self, state: &RovingState<T>, index: usize) -> RovingTransition<T> {
        if index >= state.items.len() || state.active() == Some(index) {
            return Transition::stay();
        }
        let mut next = state.clone();
        next.focus.remember(index);
        next.typeahead.reset();
        Transition::to(next)
    }

    fn focus_lost(state: &RovingState<T>) -> RovingTransition<T> {
        if state.typeahead.buffer().is_empty() {
            return Transition::stay();
        }
        let mut next = state.clone();
        next.typeahead.reset();
        Transition::to(next)
    }

    fn set_preferred(state: &RovingState<T>, preferred: Option<usize>) -> RovingTransition<T> {
        let preferred = preferred.filter(|index| *index < state.items.len());
        if preferred == state.preferred() {
            return Transition::stay();
        }
        let mut next = state.clone();
        next.focus.set_preferred(preferred);
        Transition::to(next)
    }

    fn items_changed(state: &RovingState<T>, items: Vec<RovingItem<T>>) -> RovingTransition<T> {
        let mut next = state.clone();
        next.items = items;
        next.focus.set_len(next.items.len());
        Transition::to(next)
    }
}
