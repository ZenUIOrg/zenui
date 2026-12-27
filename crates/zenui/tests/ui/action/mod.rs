//! 动作组件（无样式 `Button`、`Toggle`、`ToggleGroup` 与 `Link`）的公共入口测试。
//!
//! 用例只经 `zenui::ui` 挂载组件，用 runtime 的公开输入入口驱动指针、
//! 键盘与 Alt 助记符，并从呈现快照读取语义投影；Windows UIA provider 的
//! 角色/模式映射由既有宿主测试覆盖。

mod button;
mod link;
mod support;
mod toggle;
