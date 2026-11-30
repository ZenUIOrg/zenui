//! app 场景 harness：headless Todo 应用的状态、挂载路径、恢复与 golden trace。
//!
//! 子模块保留原顶层集成目标的用例与断言；golden fixture 随 `golden_trace`
//! 模块移动到 `tests/app/golden/`。

mod bounded_state;
mod golden_trace;
mod mount_path;
mod recovery;
mod remount_once;
