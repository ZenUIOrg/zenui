//! 行为内核：显式状态机、类型化命令、注入时钟与 owner 生命周期。
//!
//! 行为是纯过渡：`state + event -> next state + commands + timer commands`。
//! `BehaviorHost` 按实例持有状态、把事件路由给对应行为，并用注入的
//! `Clock` 结算计时器。内核不依赖 renderer、host 或平台类型；行为只经
//! 公共 runtime 契约使用本地 signal 与元素引用。
//!
//! 组合在 host 层完成：一个组件启动多个行为，持有各自类型化的
//! `BehaviorKey`，只经公开状态与命令协作，不读取彼此的内部字段。同一
//! host 的行为共享应用命令类型，通常就是 `Command` 词表。
//!
//! 生命周期随挂载 owner：`BehaviorCx` 提供 owner 作用域的 signal、元素
//! 引用与 cleanup；`BehaviorHost::mount` 在 owner 释放时把 host 置为停止，
//! 之后的派发按 stale 忽略、计时器不再轮询。没有全局单例或进程级注册表。

#[cfg(feature = "kernel-action")]
pub mod action;
#[cfg(feature = "kernel")]
mod behavior;
#[cfg(feature = "kernel-change")]
pub mod change;
#[cfg(feature = "kernel-clock")]
mod clock;
#[cfg(feature = "kernel")]
mod command;
#[cfg(feature = "kernel")]
mod context;
#[cfg(feature = "kernel")]
pub mod controlled;
#[cfg(feature = "kernel-controller")]
pub mod controller;
#[cfg(feature = "kernel")]
mod host;
#[cfg(feature = "kernel")]
pub mod live;

#[cfg(feature = "kernel-action")]
pub use action::{
    ActionConfig, ActionDetails, ActionRunner, ActionTask, ActionTaskError, ActionToken,
    DEFAULT_PENDING_ANNOUNCE_DELAY, DEFAULT_PENDING_ANNOUNCEMENT, SyncActionOutcome,
};
#[cfg(feature = "kernel")]
pub use behavior::{Behavior, TimerCommand, TimerId, Transition};
#[cfg(feature = "kernel-change")]
pub use change::{
    ChangeDetails, ChangeReason, ChangeSource, CommitDetails, is_dismiss_attempt, is_dismissal,
    resolve_source,
};
// 组件适配器从运行时取得只读时钟句柄；行为层只把它适配成 `Clock`。
#[cfg(feature = "kernel-clock")]
pub use clock::{Clock, FakeClock, HostClock};
#[cfg(feature = "kernel")]
pub use command::{Command, CommandError, CommandKind, CommandTarget};
#[cfg(feature = "kernel")]
pub use context::BehaviorCx;
#[cfg(feature = "kernel")]
pub use controlled::{
    ControlledDiagnostic, ControlledDiagnosticKind, ControlledList, ControlledMode,
    ControlledOutcome, ControlledSync, ControlledValue, DEFAULT_WRITEBACK_GRACE,
};
#[cfg(feature = "kernel-controller")]
pub use controller::{
    ChangeOptions, Controller, ControllerDiagnostic, ControllerDiagnosticKind,
    ControllerSubscription, ControllerToken,
};
#[cfg(feature = "kernel")]
pub use host::{
    BehaviorHost, BehaviorKey, DispatchReport, HostError, TimerDispatchReport, TimerReport,
    TimerTicket,
};
#[cfg(feature = "kernel")]
pub use live::{LiveAttrMap, LiveBinding, LiveProp, LiveTarget};
#[cfg(feature = "kernel-clock")]
pub use zenui_runtime::RuntimeClock;
