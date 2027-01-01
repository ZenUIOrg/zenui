//! ZenUI 宿主机单源 `shadcn` 注册表转换器与 `zenui add` 命令行工具。
//!
//! 本 crate 仅供宿主机工具链（`zenui` CLI 与 `xtask`）调用，绝不进入任何目标应用运行期
//! 依赖图（0 字节进产品二进制）：
//! - [`manifest`]：读取 `registry/registry.json` 并按拓扑序求解非单测 `shadcn_deps` 闭包与最小
//!   `zenui` Cargo `ui-*` 特性集合；
//! - [`style_map`]：解析 `registry/styles/style-*.css`（`.cn-* { @apply ...; }`）与
//!   `registry/styles/zenui-adapt.toml` 确定性桌面适配规则；
//! - [`transform`]：统一驱动两条零漂移通路——`xtask generate-shadcn`/`check-shadcn-sync`
//!   （`crates/shadcn/src/*.rs`）与 `zenui add`（用户拥有源码的 `src/components/ui/*.rs`）；
//! - [`add`]：执行拷贝模式安装、更新 `mod.rs` 并输出最小 `Cargo.toml` 特性提示；
//! - `validate`（`validate-css` feature）：在宿主机经 `zenui-tailwind` + `CapabilityMatrix::CURRENT`
//!   全量校验展开后的 `cn-*` 配方合法性。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod add;
pub mod manifest;
pub mod style_map;
pub mod transform;
#[cfg(feature = "validate-css")]
pub mod validate;

#[cfg(test)]
mod tests;
