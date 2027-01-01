//! runtime 的领域测试模块树。
//!
//! 所有模块都是 `runtime` 的后代，因此与文件内测试一样可以访问私有状态；
//! 不要在 `tests/` 集成测试 crate 中复制这些用例。测试按领域分目录：
//!
//! - `engine`：state/mount 引擎内部（arena、绑定与刷新、字段尝试、mount 上下文、槽位回收）。
//! - `interaction`：input/focus/text（焦点结算、文本编辑历史与血统）。
//! - `turn`：turn 预算、排队 Intent 的 drain 与 flush 诊断优先级。
//! - `window`：窗口关闭的错误通道与 panic 报告。

mod engine;
mod interaction;
pub(crate) mod todo_fixture;
mod turn;
mod window;
