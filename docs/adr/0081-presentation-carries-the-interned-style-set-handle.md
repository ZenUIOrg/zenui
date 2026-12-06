---
status: accepted
date: 2026-12-07
supersedes: [0029]
---

# 呈现契约携带驻留的 StyleSet 句柄

## 背景

ADR-0029 把 `zenui-presentation` 定义成纯数据契约：不含几何、闭包、句柄、runtime 状态机。ADR-0073 的样式引擎要求快照只带 `StyleSet` 句柄与类型化 inline 值，`StyleSet` 是按原点分层的有序 sheet id 列表加 inline 声明，规范化驻留。样式引擎的步骤 0 落地了 `zenui-style::cascade::StyleSet`（`u32` 句柄，驻留表在 `zenui-style` 里），快照元素用它携带自己的样式；这与 ADR-0029 的「不含句柄」字面冲突。

## 决策

- 部分取代 ADR-0029 的「不含句柄」条款：呈现数据可以携带 `zenui-style::cascade::StyleSet`。
- 这个句柄是驻留 id，不是资源句柄：它不拥有 sheet，也不打开或释放任何东西。驻留注册表属于 `zenui-style`，presentation 不持有注册表，也不缓存第二份。
- presentation 仍然不含几何、闭包、runtime 状态机，不是第二棵保留树，仍然只依赖 `zenui-style`。
- 快照里除这个句柄以外的样式数据仍是 `zenui-style` 的类型化声明，不带 CSS 文本。

## 后果

- renderer 从快照拿到 `StyleSet` 后向 `zenui-style` 取回按原点分层的 sheet，presentation 不复制样式内容。
- presentation 的依赖方向不变：`zenui-style` 仍是它唯一的 workspace 依赖。
- 「presentation 不含句柄」不再成立；依赖这条的检查与文档改看本 ADR。

## 备选方案

- **快照内联完整的样式内容**：每个节点随快照复制规则与声明，快照变大，runtime 与 renderer 各持一份样式数据。拒绝。
- **renderer 自己向 runtime 取样式**：renderer 依赖 runtime，破坏 ADR-0002 的单向管线。拒绝。
