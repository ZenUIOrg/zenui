---
status: accepted
date: 2026-12-01
---

# 统一 UI 节点 arena 与呈现身份

## 背景

事件路由、焦点结算、脏路径上溯与快照路径复制都需要 O(1) 的父链；内存预算要求节点头固定为 64 B；文本与结构节点需要与元素共用身份，但不暴露元素 `NodeId`。ADR-0004 固定原生输入使用 Node ID，ADR-0029 把 `NodeId`/`PresentationKey` 移入呈现契约，ADR-0027 只覆盖 Signal/Memo 槽位。

## 决策

- 所有挂载节点进入同一个 `NodeArena`：元素、文本、组件、`Show`、`For` 都是带 generation 的槽位，拥有父链与子链。
- `NodeSlot` 为 `repr(C)` 64 B：3×u32 + kind/dirty + 2 B padding + 6×8 B 指针。`NodeKindTag`/`DirtyFlags` 为 `u8`，`TreeKey` 为 `u32`。
- 每种节点有独立 payload arena；`ElementData` 不超过 96 B，只存 tag、owner、flags 与 `AuxArenas` 句柄；attrs、styles、events、edit、binding list 均外置。
- `NodeRef` 是内部 8 B 身份（slot + generation）；`NodeId` 是公开元素身份（16 B）；`PresentationKey` 是所有快照节点（含文本）的 8 B 公开呈现身份，由 `NodeRef` 派生。
- `TreeKey` 单调分配、不复用；槽位 generation 耗尽后退休，不能被后续对象复用。
- 结构节点没有 `NodeId`，在快照中透明，但保留自己的 `NodeRef` 与子树 key。
- 编译期 `size_of` 断言与 arena 测试是本决策的门禁。

## 后果

- 派发、焦点与脏路径上溯为 O(深度)；节点内存固定，缓存局部性可预测。
- 修改节点布局必须同时重做预算、快照身份与内存报告；不能只改结构体。
- 文本与结构节点共享路由/焦点/快照身份，不需要第二套身份类型。

## 考虑过的选项

- **每个节点一个 `Vec` 子列表**：分配次数与缓存局部性不可接受。拒绝。
- **每种节点独立身份类型**：无法共享路由、焦点与快照。拒绝。
- **把 attrs/styles 内联进元素**：节点会膨胀到数百字节，破坏 64 B/96 B 预算。拒绝。
