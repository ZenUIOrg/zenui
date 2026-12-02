//! drag 行为的集成 harness。
//!
//! 用例只经 `zenui_behavior::drag` 与 `kernel` 的公开 API 驱动状态机，不
//! 挂载 runtime、不读取 renderer 或宿主类型；指针位置使用窗口逻辑坐标，
//! 命令目标用 `&'static str` 便于直接断言。

mod auto_scroll;
mod cancel;
mod host;
mod keyboard;
mod session;
mod support;
mod value_mapping;
