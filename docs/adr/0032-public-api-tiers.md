---
status: superseded
date: 2026-12-01
superseded_by: [0055]
---

# 公共 API 分层与发布策略

## 背景

分层 SDK 后，workspace 里有 10 个 SDK crate 与 5 个验证 crate。若所有 crate 都按同等稳定性对外承诺，内部模块移动会变成 semver 破坏；若只发布 facade，定制 renderer/host 又无法依赖契约 crate。1.0 之前还需要明确发布与弃用节奏。

## 决策

- Tier 1（稳定）：`zenui`、`zenui-windows`、`zenui-macro`、`zenui-style`。提供 semver、文档、prelude 与 canonical path。
- Tier 2（进阶契约）：`zenui-render`、`zenui-host`、`zenui-presentation`。供自定义渲染器/宿主使用，semver 但允许更快的演进；公开类型优先 `#[non_exhaustive]`。
- Tier 3（实现细节）：`zenui-core`、`zenui-view`、`zenui-runtime`。用户通过 facade 使用，不承诺直接路径稳定；内部 `pub` 面是给 facade/契约 crate 的实现面。
- 每个公共类型只有一个 canonical path；`zenui::model`、`zenui::style`、`zenui::view`、`zenui::presentation`、`zenui::prelude` 是模块入口；不使用整包 glob re-export 摊平内部模块。
- 1.0 前所有 crate `publish = false`；1.0 时再决定 family 发布（内部 crate 用 0.0.x/精确版本）或收拢为更小的公共面。Cargo private dependencies 仍不稳定，`zenui-windows` 依赖的内部 crate 若发布必须可发布，此选择另立 ADR。
- sealed trait 只用于明确不允许下游实现的内部扩展点；`doc(hidden)` 不作为可见性或 semver 边界；报告/诊断类型用 `#[non_exhaustive]`。
- 验证 crate（`zenui-app`、`zenui-conformance`、`zenui-demo`、`zenui-perf`、`zenui-test-support`）与 `xtask` 不属于 Tier 1–3，也不发布。

## 后果

- 公共稳定性由 facade 与 Tier 2 契约承担；Tier 3 crate 可以随重构移动模块。
- `cargo run -p xtask --locked -- check-architecture` 编译只依赖公共 SDK 的最小 consumer，冻结 canonical path；`cargo doc -p zenui` 与 `zenui-conformance` 继续验证文档入口与公共场景。
- 文档必须标注每个 crate 的 tier；facade 的 prelude 只包含高频稳定类型，不承诺完整导出。
- 1.0 前不引入面向用户的 feature flag；除 `zenui-runtime` 的非默认 `test-support` feature（只由 dev-only 的 `zenui-test-support` 启用）外，内部 crate 保持无 feature。未来若引入，默认 feature 归 facade，内部 crate 默认关闭。

## 备选方案

- **发布所有 crate 并承诺 semver**：内部重构会被 semver 锁死，1.0 前成本过高。拒绝。
- **只发布 facade**：自定义 renderer/host 无法只依赖契约 crate，违背分层目标。拒绝。
- **用 `doc(hidden)` 代替 tier**：隐藏项仍可被依赖，且不构成稳定性承诺，无法替代显式分层。拒绝。
