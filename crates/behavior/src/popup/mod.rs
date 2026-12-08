//! popup 行为：overlay 栈、dismiss 原因、焦点恢复与受控 open。
//!
//! 模型面向 popover、tooltip、select、dialog、menu 与 toast 共享的打开/关闭
//! 语义：每个 overlay 是同一个栈里的一项，打开顺序就是层叠顺序；父项关闭时
//! 先关闭仍在打开的子项。事件经 [`PopupStack::apply`] 进入模型，输出类型化
//! [`Command`](crate::kernel::Command) 与状态变化回调，适配器把命令落到
//! overlay 的 `open`、信号与元素引用上。
//!
//! 边界：
//!
//! - 行为是 headless 的：不读取几何、不查询元素、不派发事件。锚点可见性由
//!   适配器从已提交场景的 `ResolvedPlacement::anchor_visible()` 取得后作为
//!   事件送入。
//! - 模态焦点陷阱与背景 inert 属于 B07 焦点作用域；本模型只用 `modal` 标记
//!   维护 overlay 栈的屏障顺序，从不实现第二套焦点作用域。
//! - 进出场动画由 renderer 拥有；模型用 `Opening`/`Closing` 表示动画窗口，
//!   适配器在场景报告进入/退出完成时送入 `EnterFinished`/`ExitFinished`。
//! - dismiss 原因互斥：一次关闭只记录一个原因；受控模式下多个提案按
//!   关闭原因的优先级收敛为最强的一个。

mod config;
mod event;
mod layer;
mod stack;

pub use config::{
    DismissPolicy, DismissRefusal, FocusRestore, LayerOrder, PopupConfig, PopupId, PopupOwnership,
};
pub use event::{PopupChange, PopupEvent};
pub use layer::{LayerBinding, LayerOptions, PersistentLayerBinding};
pub use stack::{PopupError, PopupPhase, PopupStack, PopupUpdate};
