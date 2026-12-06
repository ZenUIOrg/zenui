//! 行为内核集成测试共用的最小行为。
//!
//! 它们只依赖 `zenui_behavior::kernel` 的公开 API，形状与后续 C02–C10 的真实
//! 行为一致：封闭事件集、显式状态、类型化命令与计时器命令。

use std::time::Duration;

use zenui_behavior::kernel::{Behavior, ChangeReason, Command, TimerId, Transition};

/// 测试共享的命令词表；目标用可比较的静态标签代替 `ElementRef`。
pub type TestCommand = Command<&'static str>;

/// 开关面板：Closed/Open 两态，产生 Open/Close 命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelState {
    Closed,
    Open,
}

/// 开关面板事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelEvent {
    Toggle,
    Open,
    Close,
}

/// 开关面板行为定义。
pub struct Panel {
    /// 命令目标标签；生产行为这里是 `ElementRef`。
    pub target: &'static str,
}

impl Behavior for Panel {
    type State = PanelState;
    type Event = PanelEvent;
    type Command = TestCommand;

    fn initial(&self) -> Self::State {
        PanelState::Closed
    }

    fn transition(
        &self,
        state: &Self::State,
        event: Self::Event,
    ) -> Transition<Self::State, Self::Command, Self::Event> {
        match (state, event) {
            (PanelState::Closed, PanelEvent::Toggle | PanelEvent::Open) => {
                Transition::to(PanelState::Open).with_command(Command::Open {
                    target: self.target,
                    reason: ChangeReason::Press,
                })
            }
            (PanelState::Open, PanelEvent::Toggle | PanelEvent::Close) => {
                Transition::to(PanelState::Closed).with_command(Command::Close {
                    target: self.target,
                    reason: ChangeReason::Press,
                })
            }
            (PanelState::Open, PanelEvent::Open) | (PanelState::Closed, PanelEvent::Close) => {
                Transition::stay()
            }
        }
    }
}

/// 激活按钮：Idle/Activated 两态，激活时产生 Select 命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PulseState {
    Idle,
    Activated,
}

/// 激活按钮事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PulseEvent {
    Press,
    Reset,
}

/// 激活按钮行为定义；命令目标固定为 `pulse`。
#[derive(Default)]
pub struct Pulse;

impl Behavior for Pulse {
    type State = PulseState;
    type Event = PulseEvent;
    type Command = TestCommand;

    fn initial(&self) -> Self::State {
        PulseState::Idle
    }

    fn transition(
        &self,
        state: &Self::State,
        event: Self::Event,
    ) -> Transition<Self::State, Self::Command, Self::Event> {
        match (state, event) {
            (PulseState::Idle, PulseEvent::Press) => Transition::to(PulseState::Activated)
                .with_command(Command::Select {
                    target: "pulse",
                    index: 0,
                    reason: ChangeReason::Press,
                }),
            (_, PulseEvent::Reset) => Transition::to(PulseState::Idle),
            (PulseState::Activated, PulseEvent::Press) => Transition::stay(),
        }
    }
}

/// 计时器行为状态：按到期顺序记录触发标签。
pub type TickState = Vec<&'static str>;

/// 计时器行为事件：安排、取消与到期事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TickEvent {
    /// 在 `after_ms` 后派发 `Fire(label)`。
    Arm {
        id: u32,
        after_ms: u64,
        label: &'static str,
    },
    /// 取消同一标识。
    Cancel { id: u32 },
    /// 计时器到期。
    Fire(&'static str),
}

/// 计时器行为定义；每次触发把标签追加到状态并产生一条 Select 命令。
#[derive(Default)]
pub struct Ticker;

impl Behavior for Ticker {
    type State = TickState;
    type Event = TickEvent;
    type Command = TestCommand;

    fn initial(&self) -> Self::State {
        Vec::new()
    }

    fn transition(
        &self,
        state: &Self::State,
        event: Self::Event,
    ) -> Transition<Self::State, Self::Command, Self::Event> {
        match event {
            TickEvent::Arm {
                id,
                after_ms,
                label,
            } => Transition::stay().set_timer(
                TimerId::new(id),
                Duration::from_millis(after_ms),
                TickEvent::Fire(label),
            ),
            TickEvent::Cancel { id } => Transition::stay().cancel_timer(TimerId::new(id)),
            TickEvent::Fire(label) => {
                let mut next = state.clone();
                next.push(label);
                let index = next.len() - 1;
                Transition::to(next).with_command(Command::Select {
                    target: label,
                    index,
                    reason: ChangeReason::Press,
                })
            }
        }
    }
}
