# 设计索引

本目录保存目标模型、设计提案与历史设计。设计文档描述“打算做成什么样”，不描述当前实现；当前行为以 [ARCHITECTURE.md](../../ARCHITECTURE.md)、[实现架构](../internals/)、[ADR](../adr/README.md) 与测试为准。

| 文档 | 状态 | 日期 | 说明 |
| --- | --- | --- | --- |
| [事件与响应式更新-方案](事件与响应式更新-方案.md) | superseded | 2026-11-26 | 已由 ADR-0035–0040 与[响应式与呈现](../internals/响应式与呈现.md)取代；保留历史目标模型 |
| [目标应用写法](目标应用写法.md) | draft | 2026-12-01 | 目标 SDK 的写法预览，不参与 workspace 构建 |
| [shadcn ui-sdk 对齐](shadcn-ui-sdk-对齐.md) | draft | 2026-12-05 | 无样式原语、部件模型、nova 皮肤与 60 个组件的缺口矩阵 |
| [样式引擎-方案](样式引擎-方案.md) | draft | 2026-12-06 | CSS 级联引擎、Tailwind v4.3.5 前端、原始 CSS 面、帧路径与落地顺序 |

## 规则

- 设计实现后标 `implemented` 并冻结；当前行为写回 `ARCHITECTURE.md`、`internals/` 或 `guide/`。
- 被取代时标 `superseded`；原文保留，不删除历史设计。
- 当前页不得把设计文档的章节号当作行为依据。需要追溯决策时，先写清局部机制，再链接对应的 ADR 或当前规范。
- 新设计使用 front matter：`status`、`date`，可选 `implemented_by`；状态取 `draft`、`proposed`、`accepted`、`implemented`、`superseded`。
