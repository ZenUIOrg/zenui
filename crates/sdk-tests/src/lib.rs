//! 公共 SDK 与 `zenui-test` 全量组合集成验证 crate（不属于公共 SDK 面）。
//!
//! 承载原位于 `zenui-test/tests/test_host/` 的全量组件/皮肤/示例集成套件，
//! 使 `zenui-test` 自身保持零 GPU、零 `zenui-ui`/`zenui-shadcn`/`zenui-tailwind`、
//! 零 `zenui-demo` 的轻量默认依赖图。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
