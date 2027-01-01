---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0104]
---

# 通用行身份与 `For` 数据入口

## 背景

删除后同业务 key 重建、重排保留编辑状态、窗口化列表只挂载可见行、字段更新不能重挂载，都要求行身份与业务 key 解耦。ADR-0011 只决定窗口化挂载与行窗口，没有记录 `RowId`、`Field` 身份、`RowSet` 顺序与 `ForSource`/`RowView`/`ForDriver` 的契约。

## 决策

- `RowId = { slot, generation }` 是 arena 身份；业务 key 存在行数据中。删除后同 key 重建分配新 `RowId`；旧 `Field` 读 `MissingRow`，旧行元素 Stale，不继承 caret/once/焦点。
- `Field<T>` 的身份是 `StoreId + RowId + FieldId`，以弱引用读取，不延长 Store 存活。
- `RowSet` 是 `Arc<RowSetData>` 的 newtype，元素是 `RowId`；顺序等于 Store 当前用户顺序。相等先 `shares_with`，再比较 store 与顺序；纯 reorder 不被相等抑制。
- `ForSource<R> { Store<R>, Read<RowSet> }` 是 `For` 的唯一数据入口。`Rows` 自带 store；裸 `Read<RowSet>` 必须配 `store`，否则编译错误。
- `RowView` 提供 `id()`、`key()`、`get()` 与 `field::<T>(FieldId)`；`For<R,K>` 的 key selector 接收 `&R`，item factory 接收 `RowView<R>`。
- `ForData` 在边界擦除 `R`/`K`，`ForDriver` 持有类型化映射与 factory；窗口化 `For` 只保存窗口内行，完整顺序由共享 `RowSet` 提供。
- 重复 key 是 typed `DuplicateKey`；多 Store 保留机制，首版只做单活跃 Store 的归属校验。

## 后果

- 行身份、字段身份与业务 key 的职责边界清晰；删除后重建不会继承旧编辑状态。
- 窗口化列表的内存与行窗口成正比；共享 `RowSet` 是 O(总行数) 的单份身份投影。
- 多 Store 的正式支持仍是路线图项；当前机制保留但首版只启用一个活跃 Store。

## 考虑过的选项

- **业务 key 直接作为身份**：重建行会继承旧编辑状态与 caret。拒绝。
- **`RowSet` 使用类型别名**：无法自定义 `shares_with` 与相等语义。拒绝。
- **`For` 只收 `Read<RowSet>`**：key 映射与行数据没有接收者，窗口化行无法按业务 key 重排。拒绝。
