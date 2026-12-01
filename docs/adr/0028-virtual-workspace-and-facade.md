---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0033]
---

# 虚拟 workspace 与 `crates/zenui` facade

> 原型部分由 [ADR-0033](0033-external-renderer-composition.md) 取代；虚拟 workspace 与 facade 的决策仍然有效。

## 背景

根 `Cargo.toml` 曾是 workspace 与 `zenui` facade 包的混合体：实现模块、公共 re-export、测试与 workspace 治理共用一个清单。内部 crate 通过 path 依赖根包会形成 facade 反向依赖；根 `src/` 也无法表达“facade 只 re-export”的边界。目标架构要求 crate 图能直接由 `cargo metadata` 核对，根目录不再承载实现。

## 决策

- 根 `Cargo.toml` 只保留 `[workspace]`、members、`[workspace.package]`、`[workspace.dependencies]`、`[workspace.lints]` 与 profiles；删除根 `[package]`、根 `src/` 与占位 bin。
- facade 移到 `crates/zenui`，包名仍为 `zenui`。它只包含 re-export、prelude 与 canonical path 转发模块；normal dependencies 只有 `zenui-core`、`zenui-style`、`zenui-presentation`、`zenui-view`、`zenui-runtime` 与 `zenui-macro`，不链接 `zenui-render`、`zenui-host` 或 `zenui-windows`。
- 内部 crate 的 path 依赖统一在 `[workspace.dependencies]` 声明；生产 crate 的正常依赖不包含 facade。需要从公共 SDK 视角验证的 `zenui-conformance` 依赖 `zenui`（Windows 原生用例再加 `zenui-windows`）；`zenui-render` 只在 dev-dependencies 中使用 facade 与 demo 做场景测试。
- 模板与原型保持独立 workspace；copy-out 测试把 path 依赖改写到 checkout，验证 facade 作为外部消费者可用。
- 验证 crate 的依赖按实际用途收口：`zenui-app` 只依赖 core；`zenui-perf` 依赖 macro、render、runtime；`zenui-demo` 依赖 macro、runtime；`zenui-test-support` 只在 dev-dependencies 中启用 runtime 的 `test-support` feature。

## 后果

- crate DAG 可以直接从 `cargo metadata` 读取，根目录不再有可被内部 crate 反向依赖的包。自动检查由 `cargo run -p xtask --locked -- check-architecture` 执行，CI 的 `architecture` job 运行同一命令。
- 所有工具（xtask、CI、模板、文档命令）必须从 `crates/zenui` 或 workspace 根解析 manifest；`xtask` 使用 `CARGO_MANIFEST_DIR`，不依赖调用方 cwd。
- 迁移时 trybuild 快照里的 `$WORKSPACE/src/...` 路径随 facade 移动而变化，已按新路径重新生成；当前快照使用 `tests/compile_fail/...` 相对路径。
- 1.0 前所有 crate 保持 `publish = false`；发布策略见 [ADR-0032](0032-public-api-tiers.md)。

## 备选方案

- **保留根包，只移动实现 crate**：根仍是 facade 与 workspace 的混合体，无法用 manifest 表达“facade 无实现”，内部 crate 仍可能反向依赖 facade。拒绝。
- **嵌套 workspace**：模板已经是独立 workspace；再嵌套会让 path 依赖、CI 缓存与 copy-out 更复杂，收益不足。拒绝。
- **单 crate + feature 分层**：无法在编译期强制依赖方向，headless 消费者仍会编译 GPU/Win32 依赖。拒绝。
