---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0073]
---

# Grid 布局模式与尺寸条件

## 背景

当前布局只有 flexbox 与绝对定位。Table、Calendar、Toolbar 与响应式桌面布局可以用 flex 拼出来，但会迫使组件编写嵌套行/列与手工宽度分配；窗口尺寸变化也没有声明式条件。完整的基础样式层需要 grid 与尺寸条件，但不能引入 CSS 引擎、selector 或运行时样式字符串。

## 决策

- 暴露 Taffy 的 grid 布局：`display: grid`、显式列/行、span、auto-flow、gap 与 min/max 约束；grid 是封闭词汇里的布局模式，不是 CSS。
- 尺寸条件分为两层：viewport 条件（窗口逻辑宽高断点）与 container 条件（声明为 container 的祖先尺寸）。条件在场景构建期解析，不进入业务状态。
- container 条件需要两阶段布局：先按基础样式布局，再解析 container 尺寸条件并对受影响子树重排；实现必须检测并拒绝循环依赖，给出显式错误，不允许静默震荡。
- 增加 aspect-ratio、min/max 与 start/end 对齐作为布局词汇；继续遵守 ADR-0058 的方向语义。
- 条件组合仍按 rank 与源码顺序解析；状态瞬态与尺寸条件分离，避免窗口 resize 把业务状态标脏。
- 不引入 CSS selector、任意字符串、媒体查询解析器或运行时样式解释器。

## 后果

- Table/Calendar/Toolbar 与响应式布局可以使用声明式 grid 与尺寸条件，不需要组件手工计算列宽。
- container 条件引入一次有界重排；缓存身份包含 container 尺寸，damage 与保留布局需要正确处理。
- 尺寸条件只影响样式解析，不改变 Node ID、快照结构或业务 Signal。
- 需要新增布局探针、循环检测测试与 resize 回归；RTL 与 grid 的 start/end 映射同时验证。

## 考虑过的选项

- **继续 flex-only**：组件会重复手写行列与宽度分配，响应式只能靠 Rust 分支。
- **引入完整 CSS 引擎/媒体查询**：违背愿景的封闭词汇与可检查性。
- **只做 viewport 条件、不做 container**：组件级响应式（Toolbar、Card、Table）无法表达。
