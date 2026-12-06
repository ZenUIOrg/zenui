//! 展开/折叠行为定义。

use crate::kernel::{Behavior, ChangeReason, Command, Transition};

use super::{DisclosureConfig, DisclosureEvent, DisclosureItem, DisclosurePolicy, DisclosureState};

type DisclosureTransition<T> = Transition<DisclosureState<T>, Command<T>, DisclosureEvent<T>>;

/// 展开/折叠行为。
///
/// 定义持有配置与初始成员；实例状态由
/// [`BehaviorHost`](crate::kernel::BehaviorHost) 持有。过渡只产生
/// [`Command::Open`](crate::kernel::Command::Open) 与
/// [`Command::Close`](crate::kernel::Command::Close) 命令；面板可见性、
/// `expanded` 属性与辅助功能投影由适配器完成。
///
/// 受控模式下用户意图只改变待同步标记，不改变 `is_open`；父级调用
/// [`SetExpanded`](DisclosureEvent::SetExpanded) 后行为才提交。请求边沿
/// 已经发过 Open/Close，权威同步不再为同一个目标重复发命令；同步只对
/// 单开策略顺带关闭的其他项发 Close。非受控模式每次状态边沿都发命令。
/// 单开策略的命令顺序是先关闭其他已展开项、再打开目标项。
pub struct DisclosureBehavior<T> {
    config: DisclosureConfig,
    items: Vec<DisclosureItem<T>>,
}

impl<T> DisclosureBehavior<T> {
    /// 用配置与初始成员构造行为；初始时所有项收起。
    ///
    /// 成员顺序就是调用方的逻辑顺序。受控父级可以在启动后立即派发
    /// [`SetExpanded`](DisclosureEvent::SetExpanded) 同步初始展开值。
    pub fn new(
        config: DisclosureConfig,
        items: impl IntoIterator<Item = DisclosureItem<T>>,
    ) -> Self {
        Self {
            config,
            items: items.into_iter().collect(),
        }
    }

    /// 行为配置。
    pub const fn config(&self) -> &DisclosureConfig {
        &self.config
    }
}

impl<T: Clone + 'static> Behavior for DisclosureBehavior<T> {
    type State = DisclosureState<T>;
    type Event = DisclosureEvent<T>;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        let len = self.items.len();
        DisclosureState {
            items: self.items.clone(),
            open: vec![false; len],
            pending: vec![None; len],
        }
    }

    fn transition(&self, state: &Self::State, event: Self::Event) -> DisclosureTransition<T> {
        match event {
            DisclosureEvent::Toggle(index) => {
                if !state.can_toggle(index) {
                    return Transition::stay();
                }
                if state.is_open(index) {
                    self.collapse(state, index)
                } else {
                    self.expand(state, index)
                }
            }
            DisclosureEvent::Expand(index) => {
                if state.can_toggle(index) {
                    self.expand(state, index)
                } else {
                    Transition::stay()
                }
            }
            DisclosureEvent::Collapse(index) => {
                if state.can_toggle(index) {
                    self.collapse(state, index)
                } else {
                    Transition::stay()
                }
            }
            DisclosureEvent::SetExpanded { index, expanded } => {
                self.set_expanded(state, index, expanded)
            }
            DisclosureEvent::ItemsChanged(items) => self.items_changed(state, items),
        }
    }
}

impl<T: Clone> DisclosureBehavior<T> {
    fn controlled(&self) -> bool {
        self.config.ownership.is_controlled()
    }

    fn single(&self) -> bool {
        self.config.policy == DisclosurePolicy::Single
    }

    /// 用户请求展开。
    fn expand(&self, state: &DisclosureState<T>, index: usize) -> DisclosureTransition<T> {
        if state.is_open(index) {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut commands = Vec::new();
        if self.controlled() {
            if state.pending(index) == Some(true) {
                return Transition::stay();
            }
            if self.single() {
                self.request_close_others(&mut next, index, &mut commands);
            }
            next.pending[index] = Some(true);
            commands.push(Command::Open {
                target: next.items[index].target().clone(),
                reason: ChangeReason::TriggerPress,
            });
        } else {
            if self.single() {
                self.close_others(&mut next, index, &mut commands, ChangeReason::TriggerPress);
            }
            next.open[index] = true;
            commands.push(Command::Open {
                target: next.items[index].target().clone(),
                reason: ChangeReason::TriggerPress,
            });
        }
        Transition::to(next).with_commands(commands)
    }

    /// 用户请求收起。
    fn collapse(&self, state: &DisclosureState<T>, index: usize) -> DisclosureTransition<T> {
        if !state.is_open(index) {
            if state.pending(index) == Some(true) {
                // 父级尚未确认的展开请求被用户撤回：清掉请求即可，不产生
                // 关闭命令，因为父级从未收到已提交的展开值。
                let mut next = state.clone();
                next.pending[index] = None;
                return Transition::to(next);
            }
            return Transition::stay();
        }
        if self.controlled() {
            if state.pending(index) == Some(false) {
                return Transition::stay();
            }
            let mut next = state.clone();
            next.pending[index] = Some(false);
            let target = next.items[index].target().clone();
            return Transition::to(next).with_command(Command::Close {
                target,
                reason: ChangeReason::TriggerPress,
            });
        }
        let mut next = state.clone();
        next.open[index] = false;
        next.pending[index] = None;
        let target = next.items[index].target().clone();
        Transition::to(next).with_command(Command::Close {
            target,
            reason: ChangeReason::TriggerPress,
        })
    }

    /// 权威同步一项的展开值。
    fn set_expanded(
        &self,
        state: &DisclosureState<T>,
        index: usize,
        expanded: bool,
    ) -> DisclosureTransition<T> {
        if index >= state.items.len() || index >= state.open.len() {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut commands = Vec::new();
        let was_open = state.is_open(index);
        let had_pending = next.pending[index].take().is_some();
        let mut changed = had_pending;
        if expanded && !was_open {
            if self.single() {
                // 权威同步同样维持单开不变量；被顺带关闭的其他项需要命令
                // 让适配器与父级跟上，目标项本身是这次同步的结果，不再重复
                // 发命令。
                self.close_others(&mut next, index, &mut commands, ChangeReason::Imperative);
            }
            next.open[index] = true;
            if !self.controlled() {
                commands.push(Command::Open {
                    target: next.items[index].target().clone(),
                    reason: ChangeReason::Imperative,
                });
            }
            changed = true;
        } else if !expanded && was_open {
            next.open[index] = false;
            if !self.controlled() {
                commands.push(Command::Close {
                    target: next.items[index].target().clone(),
                    reason: ChangeReason::Imperative,
                });
            }
            changed = true;
        }
        if !changed && commands.is_empty() {
            return Transition::stay();
        }
        Transition::to(next).with_commands(commands)
    }

    /// 关闭除 `keep` 外的已展开项（非受控提交路径）。
    ///
    /// `reason` 是引起这次连带关闭的变化的原因：用户展开另一项时是
    /// `TriggerPress`，父级权威同步时是 `Imperative`。
    fn close_others(
        &self,
        next: &mut DisclosureState<T>,
        keep: usize,
        commands: &mut Vec<Command<T>>,
        reason: ChangeReason,
    ) {
        for other in 0..next.open.len() {
            if other == keep || !next.open[other] {
                next.pending[other] = None;
                continue;
            }
            let pending = next.pending[other];
            next.open[other] = false;
            next.pending[other] = None;
            // 已经请求过收起的项不再重复发命令；行为只对实际状态边沿
            // 产生一条命令。
            if pending != Some(false) {
                commands.push(Command::Close {
                    target: next.items[other].target().clone(),
                    reason,
                });
            }
        }
        for pending in &mut next.pending {
            if pending.is_some() {
                *pending = None;
            }
        }
    }

    /// 受控模式下请求关闭除 `keep` 外的已展开项与待展开项。
    ///
    /// 已提交展开的项记录收起请求并发出 Close；只有待展开请求、尚未提交
    /// 的项静默撤回请求，因为父级从未确认它展开。
    fn request_close_others(
        &self,
        next: &mut DisclosureState<T>,
        keep: usize,
        commands: &mut Vec<Command<T>>,
    ) {
        for other in 0..next.open.len() {
            if other == keep {
                continue;
            }
            if next.open[other] {
                if next.pending[other] != Some(false) {
                    next.pending[other] = Some(false);
                    commands.push(Command::Close {
                        target: next.items[other].target().clone(),
                        reason: ChangeReason::TriggerPress,
                    });
                }
            } else if next.pending[other] == Some(true) {
                next.pending[other] = None;
            }
        }
    }

    /// 替换项列表并收束越界的展开值。
    fn items_changed(
        &self,
        state: &DisclosureState<T>,
        items: Vec<DisclosureItem<T>>,
    ) -> DisclosureTransition<T> {
        let new_len = items.len();
        let mut commands = Vec::new();
        let mut next = state.clone();
        // 被移除的已展开项：适配器需要关闭对应面板。仍处于收起请求中的
        // 项不再重复发命令。
        for index in new_len..state.items.len() {
            let requested_close = state.pending.get(index).copied().flatten() == Some(false);
            let open = state.open.get(index).copied().unwrap_or(false);
            let requested_open = state.pending.get(index).copied().flatten() == Some(true);
            if (open && !requested_close) || requested_open {
                commands.push(Command::Close {
                    target: state.items[index].target().clone(),
                    reason: ChangeReason::Imperative,
                });
            }
        }
        next.open = (0..new_len)
            .map(|index| state.open.get(index).copied().unwrap_or(false))
            .collect();
        next.pending = (0..new_len)
            .map(|index| state.pending.get(index).copied().flatten())
            .collect();
        next.items = items;
        if self.single() {
            // 成员更替不应破坏单开不变量：先保留第一个已提交展开项；没有
            // 已提交项时保留第一个待展开请求。
            let mut keep = None;
            for index in 0..new_len {
                if !next.open[index] {
                    continue;
                }
                if keep.is_none() {
                    keep = Some(index);
                } else {
                    next.open[index] = false;
                    next.pending[index] = None;
                    commands.push(Command::Close {
                        target: next.items[index].target().clone(),
                        reason: ChangeReason::Imperative,
                    });
                }
            }
            if keep.is_none() {
                let mut first_pending = None;
                for index in 0..new_len {
                    if next.pending[index] != Some(true) {
                        continue;
                    }
                    if first_pending.is_none() {
                        first_pending = Some(index);
                    } else {
                        next.pending[index] = None;
                    }
                }
            } else {
                for index in 0..new_len {
                    if next.pending[index] == Some(true) {
                        next.pending[index] = None;
                    }
                }
            }
        }
        Transition::to(next).with_commands(commands)
    }
}
