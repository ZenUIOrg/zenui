//! tooltip 与 hover card 行为：悬停/焦点延迟、悬停意图与 dismiss 组合。
//!
//! [`TooltipBehavior`] 面向锚定在 trigger 上的短提示与交互浮层。它把悬停与
//! 焦点生命周期翻译成 [`crate::popup::PopupEvent`]，因此打开/关闭阶段、
//! dismiss 原因、受控提案与命令顺序继续由 popup 栈拥有：
//!
//! - 指针进入锚点或锚点获得焦点后按 `open_delay` 安排打开；离开或失焦在
//!   延迟未到时取消。
//! - 关闭使用 `close_delay` 宽限；交互内容（hover card）上的指针或焦点进入
//!   会取消待关闭。纯 tooltip 关闭延迟默认为零，离开锚点立即关闭。
//! - 指针离开以 [`crate::popup::DismissReason::PointerLeave`] 经
//!   [`PopupEvent::RequestDismiss`](crate::popup::PopupEvent::RequestDismiss)
//!   提交；Escape、焦点离开、锚点隐藏/丢失、trigger 卸载与窗口生命周期沿用
//!   popup 的既有原因与策略。
//! - 行为从不发出 `Focus` 命令，也没有初始焦点；tooltip 不夺取、不困住焦点。
//! - 进入/退出动画由 popup 配置声明，适配器在场景报告完成时送入
//!   `EnterFinished`/`ExitFinished`。
//! - 外点由适配器命中场景后送入 `OutsidePress { hit_inside }`；命中内容时
//!   保持打开，命中页面时按 popup 的外点策略关闭。
//!
//! 放置边、对齐、偏移、碰撞与箭头不属于行为：`overlay` 属性由视图声明，
//! 场景输出 `ResolvedPlacement`，箭头几何由 `Scene::overlay_arrow` 从最终
//! 矩形与锚点派生。行为只消费已提交场景的锚点可见性，不读取几何。
//!
//! 时间只经注入时钟进入行为：指针/焦点事件携带 `now`，延迟以内核一次性
//! 计时器表达。UIA 由适配器投影：内容使用 `role="tooltip"` 并让锚点经
//! `described-by` 指向它；关闭的 overlay 子树不进入辅助功能树。

mod behavior;
mod config;
mod event;

pub use behavior::{TooltipBehavior, TooltipState};
pub use config::TooltipConfig;
pub use event::TooltipEvent;

/// hover card 预设的公开别名；行为与状态和 tooltip 完全相同，只是配置默认
/// 交互内容与跨间隙关闭宽限。
pub type HoverCardBehavior<T> = TooltipBehavior<T>;
