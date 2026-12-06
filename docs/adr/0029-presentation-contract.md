---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0081]
---

# `zenui-presentation` 呈现输出契约

## 背景

runtime 发布的 snapshot/delta/update 类型原本与 runtime 实现、facade re-export 混在根包；`zenui-render` 为了读取 `NodeId`、`PresentationSnapshot` 等类型反向依赖 facade。这破坏了“renderer 只依赖呈现契约”的方向，也让 headless 消费者可能被迫编译更多层。`NodeId` 内部还携带 arena 身份编码，直接暴露会泄漏 runtime 槽位。

## 决策

- 新增 `zenui-presentation`，只依赖 `zenui-style`：`NodeId`、`PresentationKey`、`Appearance`、`NodeStatus`、snapshot 节点/属性/语义、`PresentationDelta`、`PresentationUpdate`、`TextEditState`、`SnapshotRowBand` 全部归它所有。
- 契约是纯数据：不含几何、闭包、句柄、runtime 状态机，也不是第二棵保留树。
- runtime 需要构造这些类型时使用 doc-hidden 构造函数/访问器；字段保持私有，`NodeRef` 作为 doc-hidden 的共享身份编码随契约移动，不复制第二份编码。
- `zenui-render` 的正常依赖为 `zenui-presentation` + `zenui-style`，不再依赖 facade；runtime 也依赖同一份契约。
- facade 只经 `zenui::presentation` 与 `prelude` 暴露这些类型；根路径不再重复转发契约类型。doc-hidden 构造接口不经 facade 重新导出。

## 后果

- snapshot→scene→surface 的单向管线只有一个权威数据结构；renderer 可在不启动 runtime 的情况下测试。
- 公共类型仍由 facade 定义 canonical path（`zenui::presentation`）；`zenui-presentation` 是 Tier 2 契约，演进速度快于 facade。
- 字段私有化把构造集中到少量构造函数；新增快照字段必须同步构造函数与 runtime 收集逻辑。
- 未来若要序列化 snapshot，序列化边界应放在契约 crate，而不是 renderer。

## 备选方案

- **render 继续依赖 facade**：依赖方向倒置，headless/renderer 消费者被迫编译 facade 的全部依赖。拒绝。
- **renderer 定义自己的快照类型并在 runtime 转换**：出现第二份结构和转换成本，违反 ADR-0002 的单一呈现单位。拒绝。
- **把契约并入 `zenui-core`**：core 是 model/reactive 词汇层，呈现契约会反向依赖 style 与文本编辑语义，职责不纯。拒绝。
