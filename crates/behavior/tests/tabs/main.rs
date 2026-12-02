//! tabs 行为的集成 harness。
//!
//! 用例只经 `zenui_behavior::tabs` 与 `kernel` 的公开 API 驱动状态机；
//! 目标使用可比较的静态标签代替 `ElementRef`，不挂载 runtime、不读取
//! renderer 或宿主类型。

mod activation;
mod controlled;
mod focus;
mod host;
mod keyboard;
mod rtl;
mod support;
