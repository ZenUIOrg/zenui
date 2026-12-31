//! Todo 模型的响应式视图：Store accessor、`Field` 句柄与写事务。
//!
//! Todo 是通用行模型的第一个实例化：行身份是 [`RowId`]，业务键是
//! [`TodoId`]。`Store` 的读取按过滤返回已提交行集并注册依赖；写入先构造
//! 惰性的 [`WriteOp`]，再由 [`Transaction::finish`] 在 `Event`/`Delivery`
//! turn 中一次性提交。相等的值写入不改变模型，但仍记一次写入尝试，文本
//! 编辑器据此判断处理器处理过这次编辑。

use std::fmt;
use std::marker::PhantomData;

use zenui_core::model::{
    ChangeSet, Commit, FieldDef, FieldId, FilterId, FilterSpec, Row as ModelRow, RowId, RowSet,
    SchemaBuilder, Store as ModelStore, TransactionError, Tx as ModelTx,
};
use zenui_core::{Filter, RowKey};

use crate::context::{Phase, filter_slot, with_state, with_state_of};
use crate::node::FieldKey;
use crate::reactive::compact_dep::{CompactDep, CompactFieldKey};
use crate::runtime::ModelFieldRead;

/// Todo 行的业务键。
///
/// 由 [`Store::insert`] 在提交成功后分配，同一行在其存活期间保持不变；
/// 行删除后键不会复用，用同一标题重建会得到新键。`Ord` 按原始 `u64` 排序，
/// 不表示 Store 的行顺序。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TodoId(RowKey);

impl TodoId {
    /// 业务键的原始 `u64`；与 [`FieldError::Missing`] 携带的 `RowKey` 同源。
    pub const fn raw(self) -> u64 {
        self.0.raw()
    }

    /// 用已有 `RowKey` 构造业务键；`from_key(key).raw() == key.raw()`。
    pub const fn from_key(key: RowKey) -> Self {
        Self(key)
    }

    /// 业务键的 `RowKey` 身份；`FieldError::Missing` 与依赖键按它记录。
    pub(crate) const fn key(self) -> RowKey {
        self.0
    }
}

/// Todo 模型的字段标识；`ChangeSet.fields` 与过滤观察都用它。
pub(crate) const TITLE_FIELD: FieldId = FieldId::new(0);
pub(crate) const COMPLETED_FIELD: FieldId = FieldId::new(1);

pub(crate) const ALL_FILTER: FilterId = FilterId::new(0);
pub(crate) const ACTIVE_FILTER: FilterId = FilterId::new(1);
pub(crate) const COMPLETED_ROWS: FilterId = FilterId::new(2);

pub(crate) const fn filter_id(filter: Filter) -> FilterId {
    match filter {
        Filter::All => ALL_FILTER,
        Filter::Active => ACTIVE_FILTER,
        Filter::Completed => COMPLETED_ROWS,
    }
}

pub(crate) const fn filter_kind(filter: FilterId) -> Filter {
    match filter.index() {
        1 => Filter::Active,
        2 => Filter::Completed,
        _ => Filter::All,
    }
}

/// Todo 作为通用行模型的第一个实例化：行身份是 `RowId`，业务键是 `TodoId`。
#[derive(Clone, Debug)]
pub struct TodoRow {
    /// 业务键；行的稳定身份。
    pub id: TodoId,
    /// 标题；参与相等判断，写入相等标题只记一次写入尝试。
    pub title: String,
    /// 完成位；`Active` 与 `Completed` 过滤按它选取行。
    pub completed: bool,
}

impl ModelRow for TodoRow {
    type Key = TodoId;

    fn key(&self) -> TodoId {
        self.id
    }
}

struct AllRows;

impl FilterSpec<TodoRow> for AllRows {
    fn id(&self) -> FilterId {
        ALL_FILTER
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }

    fn matches(&self, _row: &TodoRow) -> bool {
        true
    }
}

struct ActiveRows;

impl FilterSpec<TodoRow> for ActiveRows {
    fn id(&self) -> FilterId {
        ACTIVE_FILTER
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[COMPLETED_FIELD]
    }

    fn matches(&self, row: &TodoRow) -> bool {
        !row.completed
    }
}

struct CompletedRows;

impl FilterSpec<TodoRow> for CompletedRows {
    fn id(&self) -> FilterId {
        COMPLETED_ROWS
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[COMPLETED_FIELD]
    }

    fn matches(&self, row: &TodoRow) -> bool {
        row.completed
    }
}

pub(crate) fn todo_schema() -> zenui_core::model::Schema<TodoRow> {
    SchemaBuilder::new()
        .field(FieldDef::comparing(TITLE_FIELD, |row: &TodoRow| &row.title))
        .field(FieldDef::comparing(COMPLETED_FIELD, |row: &TodoRow| {
            &row.completed
        }))
        .filter(AllRows)
        .filter(ActiveRows)
        .filter(CompletedRows)
        .build()
        .expect("the Todo schema is static and valid")
}

/// 共享的旧 `RowSet` 投影缓存；revision 对未变化时同一 `Arc` 直接复用。
pub(crate) struct CachedRowSet {
    pub(crate) membership: u64,
    pub(crate) order: u64,
    pub(crate) set: RowSet,
}

/// Todo Store 的运行时句柄。
///
/// `Copy`、`!Send`，不拥有行数据；读取经 runtime 的已提交状态并注册依赖，
/// 写入只构造惰性的 [`WriteOp`]。应用通常在 `Runtime::setup` 中创建句柄，
/// 由应用 owner 持有；窗口关闭不释放它。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Store {
    runtime: u32,
    _not_send: PhantomData<*const ()>,
}

impl Store {
    /// 取得当前安装 runtime 的 Todo Store 句柄。
    ///
    /// # Panics
    ///
    /// 当前线程没有安装任何 ZenUI runtime 时 panic；这是调用契约错误，
    /// 应用应在 `Runtime::setup` 中取得句柄并保存。
    pub fn new() -> Self {
        Self {
            runtime: with_state(|state| state.id),
            _not_send: PhantomData,
        }
    }

    /// 当前过滤结果的共享行集投影，按 Store 顺序排列。
    ///
    /// 只反映已提交状态；handler 内刚写入但尚未 `finish` 的行不出现。读取
    /// 注册行集依赖：成员或顺序变化会让读取它的 memo 与绑定失效。同一
    /// `(membership, order)` revision 复用同一份 `RowSet`，克隆只增引用。
    ///
    /// # Panics
    ///
    /// 当前线程未安装该句柄所属的 runtime 时 panic（调用契约错误）。
    pub fn rows(self, filter: Filter) -> RowSet {
        with_state_of(self.runtime, |state| state.store_rows(filter))
    }

    /// 当前过滤结果的业务键，按 Store 顺序。
    pub fn keys(self, filter: Filter) -> Vec<TodoId> {
        with_state_of(self.runtime, |state| state.store_keys(filter))
    }

    /// 行身份对应的业务键；行已删除时返回 `None`。
    pub fn key_of(self, row: RowId) -> Option<TodoId> {
        with_state_of(self.runtime, |state| {
            state.todo_store_ref().and_then(|store| store.key_of(row))
        })
    }

    /// 业务键当前对应的行身份；键不在 Store 中时返回 `None`。
    pub fn row_id(self, id: TodoId) -> Option<RowId> {
        with_state_of(self.runtime, |state| {
            state.todo_store_ref().and_then(|store| store.id_of_key(id))
        })
    }

    /// 运行时持有的模型 Store 句柄；只在 SDK 内部用于 `For` 的行解析。
    pub(crate) fn model_store(self) -> ModelStore<TodoRow> {
        with_state_of(self.runtime, |state| state.ensure_todo_store().clone())
    }

    /// 当前过滤结果是否为空。
    ///
    /// 只统计已提交行，并注册行集依赖。空过滤不扫描行，因此比
    /// [`Store::rows`] 便宜；需要行本身时用 `rows`。
    ///
    /// # Panics
    ///
    /// 当前线程未安装该句柄所属的 runtime 时 panic（调用契约错误）。
    pub fn is_empty(self, filter: Filter) -> bool {
        with_state_of(self.runtime, |state| state.store_is_empty(filter))
    }

    /// 业务键在构造时解析为行身份；删除并以同一标题重建后，旧句柄读到 `Missing`。
    pub fn title(self, id: TodoId) -> Field<String> {
        let (store, row) = with_state_of(self.runtime, |state| {
            let todo = state.ensure_todo_store();
            (todo.id(), todo.id_of_key(id))
        });
        Field::from_key(FieldKey::new(
            self.runtime,
            store,
            row,
            TITLE_FIELD,
            Some(id.0),
        ))
    }

    /// 业务键的完成位字段句柄。
    ///
    /// 句柄在构造时把业务键解析为行身份；行删除后即使同一键语义重建，
    /// 旧句柄仍读到 [`FieldError::Missing`]，不会命中新行。读取注册字段
    /// 依赖，相等写入同样推进写入尝试。
    ///
    /// # Panics
    ///
    /// 当前线程未安装该句柄所属的 runtime 时 panic（调用契约错误）。
    pub fn completed(self, id: TodoId) -> Field<bool> {
        let (store, row) = with_state_of(self.runtime, |state| {
            let todo = state.ensure_todo_store();
            (todo.id(), todo.id_of_key(id))
        });
        Field::from_key(FieldKey::new(
            self.runtime,
            store,
            row,
            COMPLETED_FIELD,
            Some(id.0),
        ))
    }

    /// 构造插入一行的写操作；新行的完成位为 `false`。
    ///
    /// 插入在 [`Transaction::finish`] 中发生；业务键在事务成功提交时分配，
    /// 失败或未提交的插入不占用键。操作的结果类型是新业务键，但
    /// [`Transaction`] 只关心成败并在提交时丢弃结果；需要键时用
    /// [`Store::keys`] 按过滤查询。
    pub fn insert(self, title: impl Into<String>) -> WriteOp<TodoId> {
        let title = title.into();
        WriteOp::new(self.runtime, move |tx, next_key, log| {
            let id = TodoId(RowKey::from_raw(*next_key));
            *next_key += 1;
            tx.insert(TodoRow {
                id,
                title: title.clone(),
                completed: false,
            })
            .map_err(WriteError::Model)?;
            log.wrote();
            log.wrote_field(id, TITLE_FIELD);
            log.wrote_field(id, COMPLETED_FIELD);
            Ok(id)
        })
    }

    /// 延迟设置一行的完成位。
    ///
    /// 行不存在时以 [`WriteError::Missing`] 失败；写入相等值不改变模型，
    /// 但仍记一次字段写入尝试，文本编辑器据此确认处理器处理过这次编辑。
    /// 提交推进 `Active`/`Completed` 过滤的依赖。
    pub fn set_completed(self, id: TodoId, done: bool) -> WriteOp<()> {
        WriteOp::new(self.runtime, move |tx, _next_key, log| {
            let row = tx.id_of_key(id).ok_or(WriteError::Missing(id.0))?;
            log.wrote_field(id, COMPLETED_FIELD);
            let current = tx.get(row).ok_or(WriteError::Missing(id.0))?;
            if current.completed == done {
                return Ok(());
            }
            log.wrote();
            tx.update(row, |row| row.completed = done)
                .map_err(WriteError::Model)
        })
    }

    /// 延迟设置一行的标题。
    ///
    /// 行不存在时以 [`WriteError::Missing`] 失败；相等标题只记一次字段
    /// 写入尝试，不改变模型。
    pub fn set_title(self, id: TodoId, title: impl Into<String>) -> WriteOp<()> {
        let title = title.into();
        WriteOp::new(self.runtime, move |tx, _next_key, log| {
            let row = tx.id_of_key(id).ok_or(WriteError::Missing(id.0))?;
            log.wrote_field(id, TITLE_FIELD);
            let current = tx.get(row).ok_or(WriteError::Missing(id.0))?;
            if current.title == title {
                return Ok(());
            }
            log.wrote();
            tx.update(row, |row| row.title = title.clone())
                .map_err(WriteError::Model)
        })
    }

    /// 延迟删除一行；行不存在时以 [`WriteError::Missing`] 失败。
    ///
    /// 删除让指向该行的字段句柄读到 [`FieldError::Missing`]，并让所有过滤
    /// 的行集失效。
    pub fn remove(self, id: TodoId) -> WriteOp<()> {
        WriteOp::new(self.runtime, move |tx, _next_key, log| {
            let row = tx.id_of_key(id).ok_or(WriteError::Missing(id.0))?;
            log.wrote_field(id, TITLE_FIELD);
            log.wrote_field(id, COMPLETED_FIELD);
            if tx.contains(row) {
                log.wrote();
            }
            tx.remove(row).map_err(WriteError::Model)
        })
    }

    /// 延迟删除所有已完成的行。
    ///
    /// 整批删除在事务日志里只记一次净变化；单个删除失败时其余删除仍尝试，
    /// 事务最终返回第一个模型错误，模型保持提交前状态。
    pub fn clear_completed(self) -> WriteOp<()> {
        WriteOp::new(self.runtime, move |tx, _next_key, log| {
            let mut failure = None;
            let mut removed = 0;
            for row in tx.ids() {
                if !tx.get(row).is_some_and(|row| row.completed) {
                    continue;
                }
                if let Some(key) = tx.key_of(row) {
                    log.wrote_field(key, TITLE_FIELD);
                    log.wrote_field(key, COMPLETED_FIELD);
                }
                match tx.remove(row) {
                    Ok(()) => removed += 1,
                    Err(error) if failure.is_none() => failure = Some(error),
                    Err(_) => {}
                }
            }
            if removed > 0 {
                log.wrote();
            }
            match failure {
                Some(error) => Err(WriteError::Model(error)),
                None => Ok(()),
            }
        })
    }

    /// 延迟把行重排为给出的业务键顺序。
    ///
    /// `ids` 必须恰好是当前全部存活行的一个排列：缺少、重复或未知的键让
    /// 事务失败（[`WriteError::Missing`] 或模型错误），模型保持提交前状态。
    /// 与当前顺序相同时只记一次尝试，不改变模型。
    pub fn reorder(self, ids: &[TodoId]) -> WriteOp<()> {
        let ids = ids.to_vec();
        WriteOp::new(self.runtime, move |tx, _next_key, log| {
            let mut rows = Vec::with_capacity(ids.len());
            for id in &ids {
                rows.push(tx.id_of_key(*id).ok_or(WriteError::Missing(id.0))?);
            }
            let before = tx.ids();
            tx.reorder(&rows).map_err(WriteError::Model)?;
            if before != rows {
                log.wrote();
            }
            Ok(())
        })
    }
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

/// Todo 的 `For` 入口：`each` 读源与应用 Store 组合成 `ForSource<TodoRow>`，
/// 模型 Store 句柄不经公开 API 泄漏。
impl zenui_view::ForStore for Store {
    type Row = TodoRow;

    fn for_source(
        &self,
        rows: impl Into<zenui_view::Read<RowSet>>,
    ) -> zenui_view::ForSource<TodoRow> {
        zenui_view::ForSource::new(self.model_store(), rows)
    }
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("runtime", &self.runtime)
            .finish()
    }
}

/// typed、类型擦除的字段句柄：runtime + `FieldKey`。
///
/// `FieldKey` 用 `StoreId + RowId + FieldId` 标识来源；行身份自带代际，因此
/// 删除并以同一业务键重建后，旧句柄继续读到 `Missing`，不会命中新行。
pub struct Field<T> {
    key: FieldKey,
    _marker: PhantomData<fn() -> T>,
    _not_send: PhantomData<*const ()>,
}

impl<T> Field<T> {
    /// 绑定槽只保存字段键；求值时按键还原同一句柄。
    pub(crate) const fn from_key(key: FieldKey) -> Self {
        Self {
            key,
            _marker: PhantomData,
            _not_send: PhantomData,
        }
    }

    /// 绑定槽的字段键；值类型由持有槽的类型决定。
    pub(crate) const fn field_key(self) -> FieldKey {
        self.key
    }
}

impl<T> Field<T>
where
    T: crate::signal::ReactiveValue,
{
    /// 读取字段当前值并注册依赖；行已删除时返回 typed `FieldError`。
    pub fn get(self) -> Result<T, FieldError> {
        self.read_value(false)
    }

    /// setup 阶段的一次性读取：不注册依赖。
    pub fn read_once(self) -> Result<T, FieldError> {
        self.read_value(true)
    }

    /// 类型擦除读取：字段值的类型由构造字段的 accessor 决定。
    pub(crate) fn read_value(self, once: bool) -> Result<T, FieldError> {
        let value = with_state_of(self.key.runtime, |state| state.read_field(self.key, once))?;
        Ok(*value
            .downcast::<T>()
            .expect("field value type matches its accessor"))
    }
}

impl<T> Copy for Field<T> {}
impl<T> Clone for Field<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> fmt::Debug for Field<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Field").field("key", &self.key).finish()
    }
}

/// 通用行 Store 的响应式字段入口；`RowView::field` 与直接持有 Store 的代码共用。
pub trait RowStoreField<R: ModelRow> {
    /// 按行身份与已注册字段构造句柄；读取时经 runtime 注册的类型擦除读取器。
    fn field<T: crate::signal::ReactiveValue>(&self, row: RowId, field: FieldId) -> Field<T>;
}

impl<R: ModelRow> RowStoreField<R> for ModelStore<R> {
    fn field<T: crate::signal::ReactiveValue>(&self, row: RowId, field: FieldId) -> Field<T> {
        let (runtime, store, todo) = with_state(|state| {
            let store = self.id();
            state.register_store_reader(store, crate::runtime::StoreReader::of(self.clone()));
            // Todo 行经 `RowView::field` 与 `Store::title` 必须得到同一个键，
            // 否则两条 accessor 路径的写入失效互不相通。
            let todo = state
                .todo_store_ref()
                .filter(|todo_store| store == todo_store.id())
                .and_then(|todo_store| todo_store.key_of(row))
                .map(|todo| todo.0);
            (state.id, store, todo)
        });
        // 直接持有 Store 的调用方没有 `For` 的 attach 路径；字段句柄本身
        // 订阅提交，写入才能进入 PendingChanges 并推进字段代数。
        crate::runtime::observe_store_commits(self);
        Field::from_key(FieldKey::new(runtime, store, Some(row), field, todo))
    }
}

/// 字段与写入错误的词汇定义位于 `zenui-view`；这里保持 `crate::store::*` 路径。
pub use zenui_view::{FieldError, WriteError};

/// 写事务里 SDK 层记录的写尝试。
///
/// `writes` 复刻旧 `journal.writes`：实际改变状态的操作各计一次
/// （`clear_completed` 整批一次）。`fields` 记录应用对字段的每次写入尝试，
/// 相等写入也算——文本编辑器据此判断处理器是否处理过这次编辑。
#[derive(Default)]
struct WriteLog {
    writes: u64,
    fields: Vec<(TodoId, FieldId)>,
}

impl WriteLog {
    fn wrote(&mut self) {
        self.writes += 1;
    }

    fn wrote_field(&mut self, id: TodoId, field: FieldId) {
        self.fields.push((id, field));
    }
}

type WriteResult<T> = Result<T, WriteError>;
type WriteAction<T> =
    Box<dyn FnOnce(&mut ModelTx<'_, TodoRow>, &mut u64, &mut WriteLog) -> WriteResult<T>>;
type Op =
    Box<dyn FnOnce(&mut ModelTx<'_, TodoRow>, &mut u64, &mut WriteLog) -> Result<(), WriteError>>;

/// 一个惰性的待提交写操作，携带结果的类型。
///
/// 由 [`Store`] 的写入方法构造，本身不接触模型；在
/// [`Transaction::finish`] 里执行。它可以作为事件处理器的返回值
/// （实现 `IntoHandlerOutcome`），此时自动包成一个单操作事务。`T` 是
/// 操作成功后的结果，例如 [`Store::insert`] 的 `TodoId`；事务只关心成败，
/// 提交时丢弃这个结果值。
pub struct WriteOp<T> {
    runtime: u32,
    action: WriteAction<T>,
}

impl<T> WriteOp<T> {
    fn new(
        runtime: u32,
        action: impl FnOnce(&mut ModelTx<'_, TodoRow>, &mut u64, &mut WriteLog) -> WriteResult<T>
        + 'static,
    ) -> Self {
        Self {
            runtime,
            action: Box::new(action),
        }
    }
}

/// 一组待提交的 Todo 写操作。
///
/// 同一个事务只能包含来自同一个 Runtime 的操作；所有操作在
/// [`Transaction::finish`] 中按加入顺序执行并一次性提交。事务是原子的：
/// 任一操作失败时模型保持提交前状态，已分配的业务键不消耗。
#[derive(Default)]
pub struct Transaction {
    runtime: Option<u32>,
    ops: Vec<Op>,
}

impl Transaction {
    /// 创建一个空事务；空事务的 `finish` 是成功无操作。
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一个写操作并返回事务本身。
    ///
    /// # Panics
    ///
    /// 在同一个事务里混入不同 Runtime 的操作时 panic；这是调用契约错误。
    pub fn write<T: 'static>(mut self, op: WriteOp<T>) -> Self {
        match self.runtime {
            Some(runtime) => assert_eq!(
                runtime, op.runtime,
                "one Transaction cannot mix different Runtimes"
            ),
            None => self.runtime = Some(op.runtime),
        }
        self.ops.push(Box::new(move |tx, next_key, log| {
            (op.action)(tx, next_key, log).map(|_| ())
        }));
        self
    }

    /// 在 `Event`/`Delivery` turn 中执行并提交全部操作。
    ///
    /// 成功时把净变化记入本 turn 的提交日志，由收尾 flush 发布。失败不改变
    /// 模型，并返回第一个错误；错误同时记入 turn 边界，即使调用方忽略返回
    /// 值也会出现在报告里。
    ///
    /// # Errors
    ///
    /// 在只读作用域、cleanup、结构 staging 或其它非 `Event`/`Delivery`
    /// 阶段调用返回 [`WriteError::Context`]；行已不存在返回
    /// [`WriteError::Missing`]；Store 拒绝的操作返回 [`WriteError::Model`]。
    /// 结构 staging 的拒绝改由 turn 报告的 `StructureWriteRejected` 表达。
    pub fn finish(self) -> Result<(), WriteError> {
        match self.runtime {
            Some(runtime) => with_state_of(runtime, |state| state.finish_transaction(self.ops)),
            None => Ok(()),
        }
    }
}

impl crate::runtime::State {
    /// 读取共享的已提交 RowSet；同一 (membership, order) revision 复用同一份投影。
    pub(crate) fn store_rows(&mut self, filter: Filter) -> RowSet {
        let id = filter_id(filter);
        let slot = filter_slot(filter) as usize;
        let (membership, order) = {
            let todo_store = self.ensure_todo_store();
            let membership = todo_store
                .membership_revision(id)
                .expect("the Todo filter is registered");
            let order = todo_store.order_revision();
            (membership, order)
        };
        if let Some(cached) = &self.rowset_cache[slot]
            && cached.membership == membership
            && cached.order == order
        {
            let rows = cached.set.clone();
            if self.phase == Phase::Memo {
                self.reactive
                    .note_dep_if_eval(CompactDep::rows(filter_slot(filter)));
            }
            return rows;
        }
        self.store_counters.query_evals += 1;
        // 旧 QueryCache 对空过滤不扫描，非空过滤扫描全部存活行；
        // `row_visits` 保持“本次重建访问的行数”，而不是结果行数。
        let (empty, set, total_rows) = {
            let todo_store = self.ensure_todo_store();
            let empty = todo_store
                .filter_is_empty(id)
                .expect("the Todo filter is registered");
            let set = todo_store
                .rowset_from_filter(id)
                .expect("the Todo filter is registered");
            (empty, set, todo_store.len() as u64)
        };
        if !empty {
            self.store_counters.cache_builds += 1;
            self.store_counters.id_materializations += 1;
            self.store_counters.row_visits += total_rows;
        }
        self.rowset_cache[slot] = Some(CachedRowSet {
            membership,
            order,
            set: set.clone(),
        });
        if self.phase == Phase::Memo {
            self.reactive
                .note_dep_if_eval(CompactDep::rows(filter_slot(filter)));
        }
        set
    }

    pub(crate) fn store_keys(&mut self, filter: Filter) -> Vec<TodoId> {
        let rows = self.store_rows(filter);
        let Some(todo_store) = self.todo_store_ref() else {
            return Vec::new();
        };
        rows.ids()
            .iter()
            .filter_map(|row| todo_store.key_of(*row))
            .collect()
    }

    pub(crate) fn store_is_empty(&mut self, filter: Filter) -> bool {
        let empty = self
            .ensure_todo_store()
            .filter_is_empty(filter_id(filter))
            .expect("the Todo filter is registered");
        if self.phase == Phase::Memo {
            self.reactive
                .note_dep_if_eval(CompactDep::rows(filter_slot(filter)));
        }
        empty
    }

    /// 一次字段读取的唯一实现；返回类型擦除值，由 `Field<T>` 还原。
    ///
    /// 读取通过 StoreId 对应的已注册读取器完成；Todo accessor 的旧句柄
    /// 仍返回 `FieldError::Missing(RowKey)`（Todo 业务键的 `raw()` 值），
    /// 通用行返回 `MissingRow(RowId)`。
    pub(crate) fn read_field(
        &mut self,
        key: FieldKey,
        once: bool,
    ) -> Result<Box<dyn std::any::Any>, FieldError> {
        if !once && self.phase == Phase::Memo && self.reactive.is_eval_tracking() {
            let fid = self
                .reactive
                .fields
                .intern(CompactFieldKey::from_field_key(key));
            self.reactive.note_dep_if_eval(CompactDep::field(fid));
        }
        if once {
            self.once_reads += 1;
        }
        let Some(row) = key.row else {
            return Err(match key.todo {
                Some(todo) => FieldError::Missing(todo),
                None => FieldError::UnknownField {
                    store: key.store,
                    field: key.field,
                },
            });
        };
        match self.read_model_field(key.store, row, key.field) {
            ModelFieldRead::Value(value) => Ok(value),
            ModelFieldRead::MissingRow => Err(match key.todo {
                Some(todo) => FieldError::Missing(todo),
                None => FieldError::MissingRow(row),
            }),
            ModelFieldRead::UnknownField => Err(FieldError::UnknownField {
                store: key.store,
                field: key.field,
            }),
        }
    }

    /// 事务只在 Event/Delivery turn 中执行；失败不改变模型，但会记录到命令边界，
    /// 即使调用方忽略返回值，dispatch 仍会报告这个错误。
    fn finish_transaction(&mut self, ops: Vec<Op>) -> Result<(), WriteError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery)
            || self.read_only > 0
            || self.disposing > 0
        {
            let error = WriteError::Context {
                operation: "Transaction::finish",
                phase: self.phase,
            };
            // 结构 staging 的拒绝由 StructureWriteRejected 单独报告；否则
            // 即使调用方忽略返回值，turn 边界也要看到这个写入错误。
            if !self.note_rejected_write("Transaction::finish") {
                self.write_error = Some(error);
            }
            return Err(error);
        }

        let store = self.ensure_todo_store().clone();
        let store_id = store.id();
        let mut next_key = self.next_todo_key;
        let mut log = WriteLog::default();
        let outcome = store.transaction(|tx| {
            for op in ops {
                op(tx, &mut next_key, &mut log)?;
            }
            Ok(())
        });
        match outcome {
            Ok(((), commit)) => {
                self.next_todo_key = next_key;
                // 相等写入不脏任何依赖，但仍是应用对字段的处理；
                // 文本编辑器用尝试代数区分“写了旧值”和“没有写”。仅对存在观察者的
                // 字段记录尝试，避免插入大量未挂载行时污染字段历史表。
                for (id, field) in log.fields {
                    if let Some(row) = store.id_of_key(id) {
                        self.note_field_write(store_id, row, field);
                    }
                }
                self.store_counters.commits += 1;
                self.store_counters.io_writes += log.writes;
                self.apply_commit(&commit);
                Ok(())
            }
            Err(TransactionError::Aborted(error)) => {
                self.write_error = Some(error);
                Err(error)
            }
            Err(TransactionError::Store(error)) => {
                let error = WriteError::Model(error);
                self.write_error = Some(error);
                Err(error)
            }
        }
    }

    /// 把通用 ChangeSet 映射为紧凑响应式依赖版本。
    ///
    /// 字段变化仅针对已存在观察者的 `(行, 字段)` 惰性推进，未挂载/未观察行零条目、零分配；
    /// 成员迁移只推进真正变化的 filter，插入/删除按三个 filter 标脏。
    fn apply_commit(&mut self, commit: &Commit<TodoRow>) {
        let changes: &ChangeSet = commit.changes();
        if changes.is_empty() {
            return;
        }
        let runtime = self.id;
        let store = self
            .todo_store_id()
            .expect("apply_commit runs after todo store initialization");
        let mut coarse_rows = false;
        for row in &changes.inserted {
            coarse_rows = true;
            let Some(key) = commit.key_of(*row) else {
                continue;
            };
            self.bump_field_if_observed(FieldKey::new(
                runtime,
                store,
                Some(*row),
                TITLE_FIELD,
                Some(key.0),
            ));
            self.bump_field_if_observed(FieldKey::new(
                runtime,
                store,
                Some(*row),
                COMPLETED_FIELD,
                Some(key.0),
            ));
        }
        let store_idx = store.index();
        let mut purged = Vec::new();
        for row in &changes.removed {
            coarse_rows = true;
            // 仅对所属 Store 且存在存活观察者的已驻留字段推进值版本，仅当挂有编辑器消费者时
            // 推进写尝试代数并标脏编辑器，避免为普通观察者残留写尝试条目。
            let observed: Vec<u32> = self.reactive.fields.observed_ids_for_row(*row).to_vec();
            for fid in observed {
                let Some(has_editor) = self
                    .reactive
                    .fields
                    .get(fid)
                    .filter(|entry| entry.key.store == store_idx)
                    .map(|entry| entry.has_editor_consumer())
                else {
                    continue;
                };
                self.bump_compact(CompactDep::field(fid));
                if has_editor {
                    self.reactive.fields.bump_write_attempt_by_id(fid);
                    self.mark_editor_consumers_dirty_compact(CompactDep::field(fid));
                }
            }
            purged.push(*row);
        }
        self.queue_row_purge(&purged);
        for (row, field) in &changes.fields {
            if let Some(key) = self
                .todo_store_ref()
                .and_then(|todo_store| todo_store.key_of(*row))
            {
                self.bump_field_if_observed(FieldKey::new(
                    runtime,
                    store,
                    Some(*row),
                    *field,
                    Some(key.0),
                ));
            }
        }
        if coarse_rows || changes.order {
            for filter in [Filter::All, Filter::Active, Filter::Completed] {
                self.bump_compact(CompactDep::rows(filter_slot(filter)));
            }
        } else {
            for filter in &changes.membership {
                self.bump_compact(CompactDep::rows(filter_slot(filter_kind(*filter))));
            }
        }
    }
}

/// 行视图的响应式字段入口。
///
/// view 的行视图只携带行快照与 Store 句柄；字段句柄需要 runtime 的读取器
/// 登记与写入代数，因此以扩展 trait 提供。`row.field::<T>(id)` 在导入
/// `zenui::prelude` 后保持原拼写；trait 与 `Field<T>` 都留在 runtime，
/// view 不命名它们。
pub trait RowField<R: ModelRow> {
    /// 按已注册 `FieldId` 读取该行的响应式字段。
    ///
    /// 句柄携带 `RowId`：行删除后即使同一业务键重建，旧句柄仍读到
    /// `FieldError::MissingRow`。字段未在 schema 注册时读到 `UnknownField`。
    fn field<T: crate::signal::ReactiveValue>(&self, field: FieldId) -> Field<T>;
}

impl<R: ModelRow> RowField<R> for zenui_view::RowView<R> {
    fn field<T: crate::signal::ReactiveValue>(&self, field: FieldId) -> Field<T> {
        RowStoreField::field(&self.row_store(), self.id(), field)
    }
}

impl<T: crate::signal::ReactiveValue> zenui_view::ReadSource<T> for Field<T> {
    fn read_once(&self) -> Result<T, zenui_view::ReadFault> {
        (*self)
            .read_once()
            .map_err(zenui_view::ReadFault::FieldMissing)
    }

    fn read_tracked(&self) -> Result<T, zenui_view::ReadFault> {
        (*self).get().map_err(zenui_view::ReadFault::FieldMissing)
    }

    fn identity(&self) -> zenui_view::ReadIdentity {
        zenui_view::ReadIdentity::Field(self.field_key())
    }
}

impl<T: crate::signal::ReactiveValue> From<Field<T>> for zenui_view::Read<T> {
    fn from(value: Field<T>) -> Self {
        zenui_view::Read::dynamic(std::rc::Rc::new(value))
    }
}

impl zenui_view::IntoText for Field<String> {
    fn into_text(self) -> zenui_view::Read<String> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoCssValue for Field<String> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Text(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoClass for Field<String> {
    fn into_class(self) -> zenui_view::ClassInput {
        zenui_view::ClassInput::Dynamic(zenui_view::Read::from(self))
    }
}

impl From<Field<String>> for zenui_view::ClassInput {
    fn from(value: Field<String>) -> Self {
        zenui_view::IntoClass::into_class(value)
    }
}

impl zenui_view::IntoClass for Field<zenui_style::cascade::SheetRef> {
    fn into_class(self) -> zenui_view::ClassInput {
        zenui_view::ClassInput::DynamicSheet(zenui_view::Read::from(self))
    }
}

impl From<Field<zenui_style::cascade::SheetRef>> for zenui_view::ClassInput {
    fn from(value: Field<zenui_style::cascade::SheetRef>) -> Self {
        zenui_view::IntoClass::into_class(value)
    }
}

impl zenui_view::IntoAttr for Field<String> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Text(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Field<bool> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Bool(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoStateRead for Field<bool> {
    fn into_state_read(self) -> zenui_view::Read<bool> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoRoleRead for Field<zenui_style::vocabulary::Role> {
    fn into_role_read(self) -> zenui_view::Read<zenui_style::vocabulary::Role> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoNode for Field<String> {
    fn into_node(self) -> zenui_view::PlanNode {
        zenui_view::PlanNode::Text(zenui_view::IntoText::into_text(self))
    }
}

impl<T: 'static> zenui_view::IntoHandlerOutcome for WriteOp<T> {
    fn into_handler_outcome(self) -> zenui_view::HandlerOutcome {
        match Transaction::new().write(self).finish() {
            Ok(()) => zenui_view::HandlerOutcome::Ok,
            Err(error) => zenui_view::HandlerOutcome::Err(error.into()),
        }
    }
}

impl<T: 'static> zenui_view::IntoHandlerPayload for WriteOp<T> {
    fn into_handler_outcome(self) -> zenui_view::HandlerOutcome {
        match Transaction::new().write(self).finish() {
            Ok(()) => zenui_view::HandlerOutcome::Ok,
            Err(error) => zenui_view::HandlerOutcome::Err(error.into()),
        }
    }
}

#[cfg(test)]
mod lazy_todo_store_tests {
    use super::*;
    use crate::Runtime;

    #[test]
    fn runtime_new_leaves_todo_store_unallocated_until_accessed() {
        let app = Runtime::new();
        assert!(
            app.state.borrow().todo_store_ref().is_none(),
            "Runtime::new must not allocate TodoRow store eagerly"
        );
        assert_eq!(
            app.storage_report().store_readers,
            0,
            "fresh non-Todo Runtime must register zero store readers"
        );

        let empty = crate::context::install(&app.state, || {
            let store = Store::new();
            assert_eq!(store.row_id(TodoId::from_key(RowKey::from_raw(1))), None);
            assert!(app.state.borrow().todo_store_ref().is_none());
            store.is_empty(Filter::All)
        });
        assert!(empty);
        assert!(
            app.state.borrow().todo_store_ref().is_some(),
            "first Store query lazily allocates TodoRow store"
        );
        assert_eq!(
            app.storage_report().store_readers,
            1,
            "lazy initialization registers the Todo store reader"
        );
    }
}
