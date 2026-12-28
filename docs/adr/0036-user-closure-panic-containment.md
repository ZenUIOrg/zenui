---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0099]
---

# 用户闭包 panic containment 与恢复

## 背景

处理器、memo 计算、绑定求值、`Show`/`For` factory、组件 setup、cleanup、窗口 factory、菜单状态回调与 task continuation 都是用户代码入口。panic 穿过 runtime 会毒化 `RefCell` 借用、事件槽、phase 状态与拟议结构。ADR-0027 只记录 cleanup 的延迟释放与 cleanup panic，没有覆盖其余入口。

## 决策

- 要求 `panic = "unwind"`；`panic = "abort"` 不承诺 containment。
- 所有用户入口用 `catch_panic` 包裹；事件槽按 `take → catch → put` 恢复，phase 由 RAII guard 恢复。
- memo 计算 panic 时保留最后已提交值并报 typed fault；没有最后值时，`get` 按契约 panic，`try_get` 返回 `ComputedPanicked`。
- 结构 factory 的 panic 或 `Err` 只释放本次拟议结构，保持旧结构；挂载失败释放本次 setup 登记的订阅、绑定、任务与子 Owner。
- cleanup panic 收敛为 `CleanupPanicked`，后续 cleanup 继续；cleanup 期间拒绝创建 Signal/Memo 与写入。
- Delivery 批次首个失败停止本批次后续 step，但已提交写入在批次末 flush；错误留在 `DeliveryReport`。
- 所有 scope 用 RAII guard（`PhaseGuard`、`OwnerGuard`、`TurnScopeGuard`、`StructureStagingGuard`）恢复；panic payload 的 `Drop` 也在收敛函数内完成。
- 测试覆盖 handler、memo、factory、cleanup、continuation 与窗口挂载失败路径。

## 后果

- 错误进入 `TurnReport`、`DeliveryReport` 或 `HostDiagnostic`；panic 不会终止宿主消息循环。
- 用户代码不能依赖 panic 后的半提交状态；已提交写入保留，拟议结构不发布。
- 容器中的 panic 恢复成本只在用户边界发生，不在每次 turn 的热路径上。

## 考虑过的选项

- **允许 unwind 穿过 runtime**：事件槽、借用与 phase 会中毒，后续操作不可预测。拒绝。
- **全局 abort**：失去恢复能力，一个用户 bug 杀死整个应用。拒绝。
- **要求用户永不 panic**：不现实，也无法约束第三方组件。拒绝。
