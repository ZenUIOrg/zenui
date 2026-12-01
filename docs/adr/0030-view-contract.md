---
status: accepted
date: 2026-12-01
---

# `zenui-view` 输入契约

## 背景

`view!` 产生的 `MountPlan`、事件与 handler 类型原本与 runtime 句柄（`Signal`/`Memo`/`Once`/`Field`/`Store`）混在同一模块。`Read<T>` 的变体直接携带这些句柄，因此无法把输入契约下沉到不依赖 runtime 的 crate；宏输出又依赖 facade 的 `zenui::view::*` 路径。

## 决策

- 新增 `zenui-view`，只依赖 `zenui-core`、`zenui-style`、`zenui-presentation`：`MountPlan`/`PlanNode`/attributes、事件与 handler 契约、`For`/`Show`、`Read`/`ReadValue`/`ReadFault`、`MountError`/`MountResult` 归它所有。
- `Read<T>` 不再携带具体句柄：view 定义对象安全的读源契约（`ReadSource<T>` 与 core 身份枚举）；runtime 的 `Signal`/`Memo`/`Field` 实现该契约，`From` 转换在 runtime 侧实现。静态值与一次性快照由 view 自己承载。
- 绑定表、`ReadSlot`、求值/代数/脏检查留在 runtime；view 只描述“读什么”。
- 事件类型 `EventSource`/`EventTarget`/`Modifiers` 与 mount phase 移到 view；runtime 从 view 导入并保持既有路径。
- 宏仍只生成 `::zenui::view::*`、`::zenui::style::*` 与 facade 根类型；宏 crate 不依赖 runtime/view。
- facade 保持 `zenui::view::*` 与根 `MountPlan`/`MountError`/`MountResult` 路径不变；view 内部模块不作为文档入口。

## 后果

- mount 计划可以被不启动 runtime 的工具/测试构造与检查；runtime 成为唯一执行者。
- 任何新增读源都必须实现 view 的读源契约；runtime 侧的绑定求值逻辑集中在一处。
- `Read` 的枚举变体形态变化，但构造入口（`signal(...).into()`、`once(...)`、`field`）与公开路径保持；需要私有过期/代数状态的测试留在 runtime。
- `MountError` 携带的错误数据必须位于 core/view 或可擦除，否则会重新引入 view→runtime 边。

## 备选方案

- **view 依赖 runtime，直接移动 `Read` 原样**：违反依赖方向，headless 计划工具被迫链接 runtime。拒绝。
- **把 view 并入 runtime**：宏与 facade 的输入契约消失，runtime 同时承担“描述”与“执行”，无法独立测试 mount 计划。拒绝。
- **让宏直接生成 runtime 内部类型**：宏契约与内部模块耦合，公共路径无法稳定。拒绝。
