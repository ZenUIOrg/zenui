//! Todo 领域模型与基于通用 `RowStore<TodoRow>` 构造的演示 Store。
//!
//! 本模块完全使用 `zenui-runtime` 的公开泛型接口（`RowStore`、`RowStoreField`、
//! `RowStoreQuery`、`ForStore`），不包含任何运行时内置状态或私有钩子。

use std::cell::Cell;
use std::rc::Rc;

use zenui::model::{
    FieldDef, FieldId, FilterId, FilterSpec, Row as ModelRow, RowId, RowSet, Schema, SchemaBuilder,
    Store as RowStore, StoreError, TransactionError,
};
use zenui::prelude::*;

/// Todo 行的业务键。
///
/// 由 [`TodoStore::insert`] 在提交成功后分配，同一行在其存活期间保持不变；
/// 失败或被写入门拒绝的插入不消耗键。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TodoId(u64);

impl TodoId {
    /// 业务键的原始 `u64` 数值。
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// 用原始 `u64` 构造业务键。
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

/// Todo 演示应用的过滤条件。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TodoFilter {
    All,
    Active,
    Completed,
}

impl TodoFilter {
    /// 过滤条件的稳定短名。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Active => "active",
            Self::Completed => "completed",
        }
    }

    /// 映射到 [`todo_schema`] 注册的 [`FilterId`]。
    pub const fn filter_id(self) -> FilterId {
        match self {
            Self::All => ALL_FILTER,
            Self::Active => ACTIVE_FILTER,
            Self::Completed => COMPLETED_FILTER,
        }
    }
}

/// Todo 模型的标题字段标识。
pub const TITLE_FIELD: FieldId = FieldId::new(0);
/// Todo 模型的完成位字段标识。
pub const COMPLETED_FIELD: FieldId = FieldId::new(1);

/// 全部行过滤标识。
pub const ALL_FILTER: FilterId = FilterId::new(0);
/// 未完成行过滤标识。
pub const ACTIVE_FILTER: FilterId = FilterId::new(1);
/// 已完成行过滤标识。
pub const COMPLETED_FILTER: FilterId = FilterId::new(2);

/// Todo 行数据；行身份是 [`RowId`]，业务键是 [`TodoId`]。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodoRow {
    pub id: TodoId,
    pub title: String,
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
        COMPLETED_FILTER
    }
    fn watched_fields(&self) -> &'static [FieldId] {
        &[COMPLETED_FIELD]
    }
    fn matches(&self, row: &TodoRow) -> bool {
        row.completed
    }
}

/// 构造 Todo 模型的静态 [`Schema`]。
pub fn todo_schema() -> Schema<TodoRow> {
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

/// 基于通用 [`RowStore<TodoRow>`] 的 Todo 应用状态封装。
#[derive(Clone, Debug)]
pub struct TodoStore {
    inner: RowStore<TodoRow>,
    next_key: Rc<Cell<u64>>,
}

impl TodoStore {
    /// 创建一个空的 Todo Store。
    pub fn new() -> Self {
        Self {
            inner: RowStore::new(todo_schema()),
            next_key: Rc::new(Cell::new(1)),
        }
    }

    /// 底层通用 [`RowStore<TodoRow>`] 句柄。
    pub fn row_store(&self) -> &RowStore<TodoRow> {
        &self.inner
    }

    /// 响应式读取当前过滤结果的行集投影，按 Store 顺序排列。
    pub fn rows(&self, filter: TodoFilter) -> RowSet {
        self.inner
            .watch_rows(filter.filter_id())
            .expect("TodoFilter is registered in todo_schema")
    }

    /// 响应式读取当前过滤结果的业务键，按 Store 顺序排列。
    pub fn keys(&self, filter: TodoFilter) -> Vec<TodoId> {
        self.inner
            .watch_keys(filter.filter_id())
            .expect("TodoFilter is registered in todo_schema")
    }

    /// 响应式判断当前过滤结果是否为空。
    pub fn is_empty(&self, filter: TodoFilter) -> bool {
        self.inner
            .watch_is_empty(filter.filter_id())
            .expect("TodoFilter is registered in todo_schema")
    }

    /// 当前全部存活行身份（非响应式一次性快照）。
    pub fn ids(&self) -> Vec<RowId> {
        self.inner.ids()
    }

    /// 行身份对应的业务键；行已删除时返回 `None`。
    pub fn key_of(&self, row: RowId) -> Option<TodoId> {
        self.inner.key_of(row)
    }

    /// 业务键当前对应的行身份；键不存在时返回 `None`。
    pub fn row_id(&self, id: TodoId) -> Option<RowId> {
        self.inner.id_of_key(id)
    }

    /// 标题字段的响应式句柄。
    pub fn title(&self, row: RowId) -> Field<String> {
        self.inner.field(row, TITLE_FIELD)
    }

    /// 完成位字段的响应式句柄。
    pub fn completed(&self, row: RowId) -> Field<bool> {
        self.inner.field(row, COMPLETED_FIELD)
    }

    /// 原子插入单行，提交成功后推进业务键种子并返回 `(TodoId, RowId)`。
    pub fn insert(&self, title: impl Into<String>) -> Result<(TodoId, RowId), StoreError> {
        let title = title.into();
        let next = self.next_key.get();
        let id = TodoId(next);
        let (row, _changes) = self.inner.insert(TodoRow {
            id,
            title,
            completed: false,
        })?;
        self.next_key.set(next + 1);
        Ok((id, row))
    }

    /// 在单次原子事务中批量插入多行；失败时回滚且不消耗业务键。
    pub fn insert_batch(
        &self,
        titles: impl IntoIterator<Item = String>,
    ) -> Result<Vec<(TodoId, RowId)>, StoreError> {
        let titles: Vec<String> = titles.into_iter().collect();
        let start = self.next_key.get();
        let result = self.inner.transaction(|tx| {
            let mut inserted = Vec::with_capacity(titles.len());
            let mut next = start;
            for title in titles {
                let id = TodoId(next);
                next += 1;
                let row = tx.insert(TodoRow {
                    id,
                    title,
                    completed: false,
                })?;
                inserted.push((id, row));
            }
            Ok::<_, StoreError>((inserted, next))
        });
        match result {
            Ok(((inserted, next), _commit)) => {
                self.next_key.set(next);
                Ok(inserted)
            }
            Err(TransactionError::Aborted(err) | TransactionError::Store(err)) => Err(err),
        }
    }

    /// 更新行标题；即使写入相等值也经 `RowStore::update` 记录尝试代数供编辑器结算。
    pub fn set_title(&self, row: RowId, title: impl Into<String>) -> Result<(), StoreError> {
        let title = title.into();
        self.inner.update(row, |item| item.title = title)?;
        Ok(())
    }

    /// 更新行完成位；相等写入同样保留尝试记录。
    pub fn set_completed(&self, row: RowId, done: bool) -> Result<(), StoreError> {
        self.inner.update(row, |item| item.completed = done)?;
        Ok(())
    }

    /// 删除指定行。
    pub fn remove(&self, row: RowId) -> Result<(), StoreError> {
        self.inner.remove(row)?;
        Ok(())
    }

    /// 原子删除所有已完成行。
    pub fn clear_completed(&self) -> Result<(), StoreError> {
        let result = self.inner.transaction(|tx| {
            for row in tx.ids() {
                if tx.get(row).is_some_and(|item| item.completed) {
                    tx.remove(row)?;
                }
            }
            Ok::<_, StoreError>(())
        });
        match result {
            Ok(((), _commit)) => Ok(()),
            Err(TransactionError::Aborted(err) | TransactionError::Store(err)) => Err(err),
        }
    }

    /// 按给出的业务键顺序重排全部存活行。
    pub fn reorder(&self, ids: &[TodoId]) -> Result<(), StoreError> {
        let result = self.inner.transaction(|tx| {
            let mut rows = Vec::with_capacity(ids.len());
            for id in ids {
                let Some(row) = tx.id_of_key(*id) else {
                    return Err(StoreError::IncompleteOrder);
                };
                rows.push(row);
            }
            tx.reorder(&rows)?;
            Ok::<_, StoreError>(())
        });
        match result {
            Ok(((), _commit)) => Ok(()),
            Err(TransactionError::Aborted(err) | TransactionError::Store(err)) => Err(err),
        }
    }
}

impl Default for TodoStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ForStore for TodoStore {
    type Row = TodoRow;

    fn for_source(&self, rows: impl Into<Read<RowSet>>) -> ForSource<TodoRow> {
        ForSource::new(self.inner.clone(), rows)
    }
}
