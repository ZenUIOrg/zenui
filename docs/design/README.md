# 设计索引

本目录保存目标模型、设计提案与历史设计。设计文档描述“打算做成什么样”，不描述当前实现；当前行为以 [ARCHITECTURE.md](../../ARCHITECTURE.md)、[实现架构](../internals/)、[ADR](../adr/README.md) 与测试为准。

| 文档 | 状态 | 日期 | 说明 |
| --- | --- | --- | --- |
| [事件与响应式更新-方案](事件与响应式更新-方案.md) | draft | 2026-11-26 | 目标事件、响应式更新、呈现派生与 DX；Part I/II 合并未执行，§14–§21 不是当前契约 |
| [目标应用写法](目标应用写法.md) | draft | 2026-12-01 | 目标 SDK 的写法预览，不参与 workspace 构建 |

## 规则

- 设计实现后标 `implemented` 并冻结；当前行为写回 `ARCHITECTURE.md`、`internals/` 或 `guide/`。
- 被取代时标 `superseded`；原文保留，不删除历史设计。
- 当前页不得把设计文档的章节号当作行为依据。需要追溯决策时，先写清局部机制，再链接对应的 ADR 或当前规范。
- 新设计使用 front matter：`status`、`date`，可选 `implemented_by`；状态取 `draft`、`proposed`、`accepted`、`implemented`、`superseded`。
