//! 公共 SDK 的 conformance 套件：从外部消费者视角固定 facade 的行为。
//!
//! 本 crate 不实现库逻辑，只承载测试：`tests/public_sdk/main.rs` 是一个领域
//! harness，子模块分别复用公开 facade 的验收场景、固定 headless 场景的字节级
//! 输出、校验公共组件面的 APG pattern，并走 Windows 原生宿主的最小生命周期。
//! 并行 `rustc` 编译失败套件只在 facade crate（`crates/zenui/tests/compile_fail.rs`）
//! 维护一份。所有路径都来自 `zenui` 的公开入口；Windows 原生用例只再加
//! `zenui-windows`，测试宿主上的用例只再加 `zenui-test`。
//!
//! 依赖方向是本 crate 的核心不变量：它不依赖 `zenui-core`、`zenui-runtime`、
//! `zenui-view`、`zenui-render`、`zenui-host` 或其它内部 crate，也不为测试
//! 扩大公共 API。`zenui-test` 是公共测试宿主，只出现在 dev 依赖上。需要私有
//! 访问的测试留在拥有行为的 crate。本 crate 是验证 crate，不属于公共 SDK 的
//! Tier 1–3，也不发布。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
