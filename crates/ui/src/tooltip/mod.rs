//! tooltip 与 hover card 组件：悬停/焦点延迟、跨间隙宽限与锚定提示面板。
//!
//! `Tooltip` 与 `HoverCard` 是悬停提示行为的组件适配器：控制器拥有
//! 行为实例、runtime 注入时钟与唯一打开投影，组件只渲染触发器、始终挂载
//! 的轻量 `overlay` 根与内容面板。打开延迟、关闭宽限、悬停意图、Escape、
//! 指针离开/焦点离开、锚点与窗口生命周期都由行为与弹层栈决定；放置、翻转、
//! 碰撞与箭头几何由 B03 场景从 `ResolvedPlacement` 派生，组件不读取几何。
//!
//! 已知边界：焦点事件只派发到目标元素本身，内容子树里的焦点移动不作为
//! 单独的保持来源；Escape 只在焦点位于触发器或面板子树内时可达。tooltip
//! 不夺取焦点、没有焦点陷阱，也不声明初始焦点。

mod controller;
mod mount;
mod options;

#[cfg(test)]
mod tests;

pub use controller::TooltipController;
pub use mount::{HoverCard, Tooltip};
pub use options::TooltipOptions;
