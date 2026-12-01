//! 真实 Windows 宿主的 E2E 验证 crate（不属于公共 SDK）。
//!
//! 逻辑只有 `tests/windows_e2e/` 一个领域 harness：从公共 `zenui` facade 与
//! `zenui-windows` 打开隐藏窗口、驱动消息泵并读取已发布快照。语义测试在
//! `zenui-test`，本 crate 不复制。

#![forbid(unsafe_code)]
