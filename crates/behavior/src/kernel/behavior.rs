//! 行为定义与转移结果。
//!
//! 行为是纯过渡：给定当前状态与一个事件，返回下一状态、应用命令与计时器
//! 命令。过渡函数拿不到 host，构造上排除重入派发；所有副作用都是可枚举的
//! 值，可以逐项断言。

use std::time::Duration;

/// 显式状态机的定义。
///
/// 定义对象持有配置与可选的本地 signal；状态不放在定义里，而由
/// [`BehaviorHost`](super::BehaviorHost) 按实例持有。`transition` 只读取
/// 定义与当前状态，消费一个事件并返回 [`Transition`]。
///
/// 定义随实例移动并在启动后保持不变：同一行为类型可以启动多个实例，实例
/// 之间不共享状态。行为定义不能访问 host，也不能在过渡里派发事件或读取
/// 计时器结果。过渡同样不应写 signal、调用元素引用或登记资源：这些副作用
/// 属于看到状态与命令的适配器，否则状态变化报告就不再是完整的可观察结果。
pub trait Behavior: 'static {
    /// 实例状态；由 host 持有并只在过渡中替换。
    type State: 'static;
    /// 输入事件；每个行为定义自己的封闭事件集。
    type Event: 'static;
    /// 应用命令；同一 host 内的行为共享同一个命令类型。
    ///
    /// 内核推荐使用 [`Command`](super::Command) 词表；组件组合时把多个行为
    /// 放进一个 host 的前提就是命令类型一致。
    type Command: 'static;

    /// 新实例的初始状态；[`BehaviorHost::start`](super::BehaviorHost::start)
    /// 调用一次。
    fn initial(&self) -> Self::State;

    /// 处理一个事件，返回状态变化、应用命令与计时器命令。
    ///
    /// 事件按值消费；未使状态变化时返回 [`Transition::stay`]，不分配命令与
    /// 计时器容量。过渡中不能调用 host，也不能读取时钟：需要时间的行为在
    /// 事件载荷里携带时间，或通过计时器事件获得。
    fn transition(
        &self,
        state: &Self::State,
        event: Self::Event,
    ) -> Transition<Self::State, Self::Command, Self::Event>;
}

/// 行为内计时器的稳定标识。
///
/// 标识由行为自己选择并在自身作用域内解释；host 以“实例 + 标识”为键，
/// 因此两个行为可以使用相同标识而互不干扰。重复 `Set` 同一标识会替换旧的
/// 截止时间与事件，而不是排队。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TimerId(u32);

impl TimerId {
    /// 用行为内的数值创建标识。
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// 行为内数值。
    pub const fn value(self) -> u32 {
        self.0
    }
}

/// 计时器命令：一次性的 `Set` 或取消。
///
/// `Set` 的 `event` 是到期时要派发给该行为的类型化事件；时间因此只以事件
/// 形式进入过渡，行为不 sleep、不轮询时钟。计时器在 host 轮询到截止时间时
/// 触发一次，然后从表中移除。
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum TimerCommand<E> {
    /// 在 `after` 之后派发 `event`；同一标识的未触发计时器被替换。
    Set {
        /// 行为内标识。
        id: TimerId,
        /// 相对当前注入时钟的延迟；零延迟在下一次轮询触发。
        after: Duration,
        /// 到期时派发的事件。
        event: E,
    },
    /// 取消同一标识的计时器；不存在的标识是静默无操作。
    Cancel {
        /// 行为内标识。
        id: TimerId,
    },
}

/// 一次过渡的完整结果。
///
/// 状态变化是可选的：`None` 表示保持当前状态。应用命令与计时器命令按行为
/// 产生的顺序保存；host 负责应用计时器命令并把应用命令交给适配器。
#[derive(Clone, Debug, PartialEq)]
pub struct Transition<S, C, E> {
    next: Option<S>,
    commands: Vec<C>,
    timers: Vec<TimerCommand<E>>,
}

impl<S, C, E> Transition<S, C, E> {
    /// 保持状态且不产生任何命令；不分配。
    pub fn stay() -> Self {
        Self {
            next: None,
            commands: Vec::new(),
            timers: Vec::new(),
        }
    }

    /// 切换到 `state`，不产生命令。
    pub fn to(state: S) -> Self {
        Self {
            next: Some(state),
            commands: Vec::new(),
            timers: Vec::new(),
        }
    }

    /// 追加一条应用命令。
    #[must_use]
    pub fn with_command(mut self, command: C) -> Self {
        self.commands.push(command);
        self
    }

    /// 按迭代顺序追加多条应用命令。
    #[must_use]
    pub fn with_commands(mut self, commands: impl IntoIterator<Item = C>) -> Self {
        self.commands.extend(commands);
        self
    }

    /// 追加一条计时器命令。
    #[must_use]
    pub fn with_timer(mut self, timer: TimerCommand<E>) -> Self {
        self.timers.push(timer);
        self
    }

    /// 安排一次性计时器，到期派发 `event`。
    #[must_use]
    pub fn set_timer(self, id: TimerId, after: Duration, event: E) -> Self {
        self.with_timer(TimerCommand::Set { id, after, event })
    }

    /// 取消同一标识的计时器。
    #[must_use]
    pub fn cancel_timer(self, id: TimerId) -> Self {
        self.with_timer(TimerCommand::Cancel { id })
    }

    /// 过渡后的状态；`None` 表示保持原状态。
    pub fn next_state(&self) -> Option<&S> {
        self.next.as_ref()
    }

    /// 本次过渡产生的应用命令。
    pub fn commands(&self) -> &[C] {
        &self.commands
    }

    /// 本次过渡产生的计时器命令。
    pub fn timers(&self) -> &[TimerCommand<E>] {
        &self.timers
    }

    /// 拆出状态变化、应用命令与计时器命令。
    pub fn into_parts(self) -> (Option<S>, Vec<C>, Vec<TimerCommand<E>>) {
        (self.next, self.commands, self.timers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stay_does_not_allocate_command_or_timer_capacity() {
        let transition: Transition<u8, u8, u8> = Transition::stay();
        assert!(transition.commands().is_empty());
        assert!(transition.timers().is_empty());
        assert_eq!(transition.commands.capacity(), 0);
        assert_eq!(transition.timers.capacity(), 0);
        assert!(transition.next_state().is_none());
    }

    #[test]
    fn builders_keep_production_order() {
        let transition = Transition::to(String::from("next"))
            .with_command(1_u8)
            .with_commands([2, 3])
            .set_timer(TimerId::new(7), Duration::from_millis(5), "tick")
            .cancel_timer(TimerId::new(8));
        assert_eq!(transition.next_state().map(String::as_str), Some("next"));
        assert_eq!(transition.commands(), &[1, 2, 3]);
        assert_eq!(
            transition.timers(),
            &[
                TimerCommand::Set {
                    id: TimerId::new(7),
                    after: Duration::from_millis(5),
                    event: "tick",
                },
                TimerCommand::Cancel {
                    id: TimerId::new(8),
                },
            ]
        );
        let (next, commands, timers) = transition.into_parts();
        assert_eq!(next.as_deref(), Some("next"));
        assert_eq!(commands, vec![1, 2, 3]);
        assert_eq!(timers.len(), 2);
    }

    #[test]
    fn timer_ids_are_scoped_values() {
        assert_eq!(TimerId::new(3).value(), 3);
        assert!(TimerId::new(3) < TimerId::new(4));
        assert_eq!(TimerId::new(3), TimerId::new(3));
    }
}
