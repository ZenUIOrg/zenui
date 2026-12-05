---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0066]
---

# 组件 API 约定

## 背景

此前没有内置组件，组件的 props、受控状态、变体、slot、禁用/只读/加载、错误处理与命名都没有统一约定。组件数量增长后，风格不一致会比单个实现缺陷更难修复。

## 决策

- 受控/非受控一致：值类组件接受受控 `value` 与 `on_change`，或本地状态加默认值；不混用两套语义。
- 变体与尺寸是类型化 props（`variant`、`size`、`tone`），映射到 token 化的静态样式组合；不接受运行时 class 字符串。
- 组合优先：简单组件用 props + children；复合组件用具名 slot 或明确的子组件 API；不引入 VDOM 或隐式重建。
- 状态 props 统一：`disabled`、`read_only`、`loading`、`invalid`、`required` 具有一致语义；禁用与只读都阻止编辑，但焦点/播报/UIA 行为明确区分；`loading` 采用禁用动作与进度/占位的组合，不新增独立的可聚焦 loading 状态。
- 错误与异步：挂载错误走 `MountResult`；动作错误走 handler outcome；长任务有显式取消/代际检查。
- 命名与默认值：组件名、事件名、slot 名与 DOM/ARIA 词汇对齐但不伪装成 DOM；默认外观由主题 token 决定，组件不自带不可覆盖的颜色常量。
- 每个组件附带：键盘矩阵、pointer 行为、UIA 契约、gallery 场景、错误与禁用态示例、文档页。

## 后果

- 组件库的 API 形状可预测；主题与 a11y 测试可以跨组件复用。
- 组件实现必须把交互放进行为层，把视觉放进 token 化样式，把语义放进 typed semantics。
- 新组件评审以本约定为检查表；偏离需要新 ADR。

## 考虑过的选项

- **每个组件自定义 API**：短期灵活，长期不可学习、不可测试。
- **照搬 Web/React 组件 props**：会引入 DOM/VDOM 假设，与 ZenUI 的挂载一次模型冲突。
- **用 CSS 类名作为公开变体**：把视觉实现泄漏成 API。
