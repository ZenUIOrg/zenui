//! ZenUI 的测试支持：差分 oracle、随机 trace 重放与共享夹具（仅开发使用）。
//!
//! 本 crate 是验证 crate，不属于生产依赖图：生产 crate 只能把它放进
//! `[dev-dependencies]`，`zenui-runtime --edges normal` 不包含它。依赖为
//! `zenui-core`、`zenui-macro`、`zenui-presentation` 与启用 `test-support`
//! feature 的 `zenui-runtime`；它不属于公共 SDK 的 Tier 1–3，也不发布。
//!
//! oracle 绕过生产的 binding、属性与 memo 缓存，每步之后独立重算并以参考
//! 状态机比较已提交的可观察状态；失败信息包含确定性的种子与完整操作序列，
//! 可以原样重放。实现依赖 `zenui-runtime` 的 `test-support` feature 暴露的
//! 只读/篡改钩子，而不是把私有测试移进 runtime 的公开 API。
//!
//! 宏展开使用 `::zenui::` 绝对路径；本别名让夹具在 runtime crate 外部也能
//! 编译，不引入 facade 依赖。

#![forbid(unsafe_code)]

extern crate zenui_runtime as zenui;

/// 公有领域的 Tuffy 字体；render 与 windows 的文本资产测试共用同一份字节。
///
/// 上游声明见 `assets/Tuffy-LICENSE.txt`。
pub const TUFFY: &[u8] = include_bytes!("../assets/Tuffy.ttf");

pub mod fuzz;
pub mod oracle;
