---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0099]
---

# 数据位置、读源与一次性快照

## 背景

“能编译但永远不更新”的裸 `String`、`bool` 或 `.get()` 是界面代码最常见的 silent bug；闭包既可能是数据派生，也可能是 factory。ADR-0030 只决定 `Read<T>` 属于 `zenui-view`、不携带 runtime 句柄，没有记录位置表、`once` 与 typed 常量的编译规则。

## 决策

- 数据位置只接受字面量（`Read::Static`）、`once(...)`（`Read::Once`）或 handle（`Read::Dynamic`，由 Signal/Memo/Field 类型擦除）。
- 只有位置表内的闭包字面量在挂载时降为隐式 memo：文本子节点、intrinsic 的 `value`/`disabled`/`checked`/`aria:*`/`style:*` 与 `Show when`。`on:*`、factory、具名 slot、组件 prop、`For key`、`row-height` 不降。
- 非字面量 `&str`、裸 `String`/`bool`/`.get()`、未包 `once` 的 typed 常量（例如 `em(1.75)`、`Color::Role(...)`）都是编译错误，并给出替代写法。
- 组件 prop 使用 `Read<T>`；需要一次性读取时用 `read_once()?`，需要可失败读取时用 `try_get()`。
- `once(value)` 在每次挂载时读取一次；重排不重复读取，过滤返场不复用旧挂载的值。
- 数据位置的闭包只认字面闭包；带语句或多语句的块保持原表达式，交给类型检查。
- 宏按位置表决定语义，不按表达式形状猜测；`component` 的展开路径与 `view!` 一致。

## 后果

- `crates/zenui/tests/compile_fail/` 固定每类数据位置错误；guide 示例必须写 `once` 或传 handle。
- 用户不能依赖“运行时悄悄冻结值”；一次性语义必须显式。
- `Read::bind()` 尚未实现，组件 prop 的可失败绑定仍是路线图项。

## 考虑过的选项

- **为 `String`/`bool` 实现隐式 `From` 到 `Read`**：会产生永久冻结的值，且没有编译信号。拒绝。
- **按表达式形状猜闭包**：factory 会被误包成 memo，事件闭包会被误判。拒绝。
- **为 `Show` 保留“只收 Memo”的特例**：会 reintroduce 多套读源规则。拒绝。
