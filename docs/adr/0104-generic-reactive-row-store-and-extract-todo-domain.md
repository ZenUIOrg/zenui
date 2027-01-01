---
status: accepted
date: 2027-01-01
supersedes: [0038, 0039, 0102]
---

# 通用响应式行 Store、统一写入门与迁出 Todo 领域模型

## 背景

ADR-0038 与 ADR-0039 确立了通用行模型（`zenui_core::model::Store`，prelude 别名 `RowStore`）、`RowId` / `Field<T>` / `RowSet` / `ForSource` 与结构 staging 写入门，但在 `zenui-runtime` 与 `zenui-view` 中仍残留了一套早期 Todo 专用模型路径：

1. **领域泄漏进运行时内核**：`zenui-runtime` 内置 `TodoId`、`TodoRow`、`Store`（Todo 专用句柄）、`Transaction`、`WriteOp`、`CachedRowSet`、`State::todo_store`（ADR-0102 仅将其推迟为惰性装箱）、硬编码 3 槽 `rows_versions: [u64; 3]` 与 `ValueSlot::Filter(Filter)`，并经 `zenui` facade 根导出；
2. **绑定槽布局膨胀**：`zenui-view::FieldKey` 为 Todo 业务键额外保留了 `todo: Option<RowKey>` 字段，迫使每个 `ReadSlot` 与 `BindingSlot<T>` 升级为 8 B 对齐，令全部静态/信号/字段绑定槽无条件多占 16 B（`BindingSlot<()>` 72 B）；
3. **双份写入门分叉**：旧 Todo `Transaction::finish` 同时拦截结构 staging 与非 `Event`/`Delivery` 阶段（`Phase::Setup` / `Phase::Memo` / `Phase::Idle` / `read_only` / `disposing`），而通用 `RowStore` 的 `model_write_gate` 此前仅拦截结构 staging 与 `Phase::Binding`，导致通用 `RowStore` 在 `memo` 或 `setup` 内的非法写入未被统一拒绝。

## 决策

1. **从 `zenui-runtime`、`zenui-view` 与 `zenui` facade 彻底移除 Todo 领域模型**：
   - 删除 `zenui-runtime` 内的 `Store`、`TodoId`、`TodoRow`、`Transaction`、`WriteOp`、`CachedRowSet`、`State::todo_store`、`State::rowset_cache`、`State::store_counters`、`Runtime::counters()`、`StorageReport::cached_row_sets`、`ValueSlot::Filter` 与 3 槽硬编码 `rows_*` 字段，使 `zenui-runtime` 零引用 `zenui_core::Filter`。
   - 删除 `zenui-view` 内的 `FieldKey::todo: Option<RowKey>`、`FieldError::Missing` 与 `WriteError::Missing`，新增 `From<StoreError>` 到 `WriteError` 与 `HandlerError` 的标准转换。`FieldKey` 由 40 B 缩减至 24 B（4 B 对齐），`BindingSlot<()>` 由 72 B 缩减至 **56 B**（−22.2%）。
   - `zenui` facade 不再导出 `Store` / `TodoId` / `TodoRow` / `Transaction` / `WriteOp` / `CachedRowSet` / `Filter`；Todo 示例领域完整迁入 `crates/demo/src/todo_store.rs`（`zenui_demo::{TodoStore, TodoRow, TodoId, TodoFilter}`），100% 构建在公开泛型 `RowStore<R>` / `RowStoreQuery` / `RowStoreField` / `ForStore` API 之上。
2. **新增通用过滤依赖表与 `RowStoreQuery` 扩展 trait**：
   - 在 `zenui-runtime` 的响应式依赖图中以通用 `FilterDepTable`（`CompactDep::filter(u32)`）取代硬编码 3 槽 `rows_*`：每个 `(StoreId, FilterId)` 独立驻留、拥有独立单调版本域（不与全局 `source_version` 混用，槽位回收复用绝不版本碰撞），并在无订阅静默点与死 Store 回收时自动归还空闲槽位。
   - 公开 `RowStoreQuery<R>`（`watch_rows`、`watch_is_empty`、`watch_keys`），在 `memo` 中登记精确 `(StoreId, FilterId)` 过滤依赖并订阅提交，仅在成员迁移、增删行或重排时失效；在 `read_memo_slot` 中通过 `pending_deps_dirty` 快路径按需同步未入图的 Store 提交，确保同事件处理器内写后即读 `memo` 立即可见且与 flush step 0 共享幂等单源路径（失败 flush 在 `flush_prepared_round` 单点重置未排空提交的 `applied_deps` 以供重试）。
3. **单一真值模型写入门（部分修订 ADR-0038）**：
   - `context::model_write_gate()` 成为 `RowStore<R>` 的唯一写入门：在已安装 runtime 上下文时，结构 staging（含 `Show`/`For` factory 及其中嵌套组件 setup）与刷新期 `Phase::Binding` 走 `State::note_rejected_write` 报 `StructureWriteRejected`；只读作用域（`read_only > 0`）、cleanup（`disposing > 0`）与 `Phase::Memo` / `Phase::Idle` 在提交前拒绝写入（返回 `StoreError::WriteRejected { operation }` 并记录首条 `WriteError::Context { operation, phase }`）；`State` 借用重入时闭默认拒绝；未安装 runtime、`Phase::Event` / `Phase::Delivery` 以及顶层非 staging、非只读、非 cleanup 的 `Phase::Setup`（支持挂载初始数据填充与 `DataGrid` 初始排序）允许提交。

## 后果

- **零领域耦合与更小绑定槽**：`zenui-runtime` 与 `zenui` facade 彻底与业务示例解耦，新应用无需为 Todo 领域模型或多余 16 B/槽的 `BindingSlot` 布局付费。
- **破坏性公共 API 变更（pre-1.0）**：直接依赖旧 `zenui::Store` / `Transaction` / `WriteOp` / `TodoId` / `TodoRow` / `Filter` 或在 `Phase::Memo` / `Phase::Idle` / 只读作用域 / `on_cleanup` 内直接写入 `RowStore` 的下游代码须迁移至 `zenui::model::Store`（`RowStore`）+ `RowStoreQuery` / `RowStoreField`。
- **部分修订既有 ADR**：修订 ADR-0038 中列出 `Todo Transaction::finish` 与通用 `RowStore` 双门并存的条款；修订 ADR-0039 中与 Todo accessor 相关的表述（通用 `RowId`/`Field`/`RowSet`/`ForSource` 契约完全保持）；取代 ADR-0102 第 5 条关于惰性装箱 `State::todo_store` 的过渡措施。

## 考虑过的选项

- **保留 `State::todo_store` 惰性装箱但留在 `zenui-runtime`**：虽然消除非 Todo 应用的启动分配，但仍迫使 `FieldKey` / `BindingSlot` 保留 16 B Todo 载荷并在公开 facade 暴露业务专用类型，未能完成运行时领域无关化。拒绝。
- **让 `RowStore` 继续豁免 `Phase::Memo` / `Phase::Idle` / 只读作用域 / `on_cleanup` 检查**：移除 `Transaction::finish` 后会令 `memo`、cleanup 与 `on_menu_state` 中的模型写入失去保护，与 `Signal::set` 契约分裂。拒绝。
