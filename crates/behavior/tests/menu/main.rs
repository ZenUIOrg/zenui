//! 菜单行为的集成 harness。
//!
//! 用例只经 `zenui_behavior::menu` 与 `kernel` 的公开 API 驱动状态机；
//! 目标使用可比较的静态标签代替 `ElementRef`，不挂载 runtime、不读取
//! renderer 或宿主类型。每层导航内部组合 roving 模型，时钟经事件载荷注入。

mod checkable;
mod controlled;
mod direction;
mod host;
mod hover;
mod navigation;
mod submenu;
mod support;
