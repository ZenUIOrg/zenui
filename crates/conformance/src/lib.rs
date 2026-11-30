//! 公共 SDK 的 conformance 套件：从外部消费者视角固定 facade 的行为。
//!
//! 本 crate 不实现库逻辑，只承载测试：`tests/acceptance.rs` 复用公开
//! facade 的验收场景，`tests/golden.rs` 固定 headless 场景的字节级输出，
//! `tests/compile_fail.rs` 固定宏诊断，`tests/windows_host.rs` 走 Windows
//! 原生宿主的最小生命周期。所有路径都来自 `zenui` 的公开入口；Windows
//! 原生用例只再加 `zenui-windows`。
//!
//! 依赖方向是本 crate 的核心不变量：它不依赖 `zenui-core`、`zenui-runtime`、
//! `zenui-view`、`zenui-render`、`zenui-host` 或其它内部 crate，也不为测试
//! 扩大公共 API。需要私有访问的测试留在拥有行为的 crate。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
