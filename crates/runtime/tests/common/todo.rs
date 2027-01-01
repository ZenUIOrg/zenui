//! 集成测试共享的 Todo 夹具：完全构建在 `zenui-runtime` 公开泛型
//! `RowStore<TodoRow>` / `RowStoreQuery` / `RowStoreField` / `ForStore` 之上。

#![allow(dead_code)]

use std::cell::Cell;
use std::rc::Rc;

use zenui_runtime::model::{
    FieldDef, FieldId, FilterId, FilterSpec, Row as ModelRow, RowId, RowSet, Schema, SchemaBuilder,
    Store as RowStore, StoreError, TransactionError,
};
use zenui_runtime::prelude::{Field, ForSource, ForStore, Read, RowStoreField, RowStoreQuery};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TodoId(u64);

impl TodoId {
    pub const fn raw(self) -> u64 {
        self.0
    }

    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TodoFilter {
    All,
    Active,
    Completed,
}

impl TodoFilter {
    pub const fn filter_id(self) -> FilterId {
        match self {
            Self::All => ALL_FILTER,
            Self::Active => ACTIVE_FILTER,
            Self::Completed => COMPLETED_FILTER,
        }
    }
}

pub const TITLE_FIELD: FieldId = FieldId::new(0);
pub const COMPLETED_FIELD: FieldId = FieldId::new(1);

pub const ALL_FILTER: FilterId = FilterId::new(0);
pub const ACTIVE_FILTER: FilterId = FilterId::new(1);
pub const COMPLETED_FILTER: FilterId = FilterId::new(2);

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

#[derive(Clone, Debug)]
pub struct TodoStore {
    inner: RowStore<TodoRow>,
    next_key: Rc<Cell<u64>>,
}

impl TodoStore {
    pub fn new() -> Self {
        Self {
            inner: RowStore::new(todo_schema()),
            next_key: Rc::new(Cell::new(1)),
        }
    }

    pub fn row_store(&self) -> &RowStore<TodoRow> {
        &self.inner
    }

    pub fn rows(&self, filter: TodoFilter) -> RowSet {
        self.inner
            .watch_rows(filter.filter_id())
            .expect("TodoFilter is registered in todo_schema")
    }

    pub fn keys(&self, filter: TodoFilter) -> Vec<TodoId> {
        self.inner
            .watch_keys(filter.filter_id())
            .expect("TodoFilter is registered in todo_schema")
    }

    pub fn is_empty(&self, filter: TodoFilter) -> bool {
        self.inner
            .watch_is_empty(filter.filter_id())
            .expect("TodoFilter is registered in todo_schema")
    }

    pub fn ids(&self) -> Vec<RowId> {
        self.inner.ids()
    }

    pub fn key_of(&self, row: RowId) -> Option<TodoId> {
        self.inner.key_of(row)
    }

    pub fn row_id(&self, id: TodoId) -> Option<RowId> {
        self.inner.id_of_key(id)
    }

    pub fn title(&self, row: RowId) -> Field<String> {
        self.inner.field(row, TITLE_FIELD)
    }

    pub fn completed(&self, row: RowId) -> Field<bool> {
        self.inner.field(row, COMPLETED_FIELD)
    }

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

    pub fn set_title(&self, row: RowId, title: impl Into<String>) -> Result<(), StoreError> {
        let title = title.into();
        self.inner.update(row, |item| item.title = title)?;
        Ok(())
    }

    pub fn set_completed(&self, row: RowId, done: bool) -> Result<(), StoreError> {
        self.inner.update(row, |item| item.completed = done)?;
        Ok(())
    }

    pub fn remove(&self, row: RowId) -> Result<(), StoreError> {
        self.inner.remove(row)?;
        Ok(())
    }

    pub fn remove_all(&self) -> Result<(), StoreError> {
        let result = self.inner.transaction(|tx| {
            for row in tx.ids() {
                tx.remove(row)?;
            }
            Ok::<_, StoreError>(())
        });
        match result {
            Ok(((), _commit)) => Ok(()),
            Err(TransactionError::Aborted(err) | TransactionError::Store(err)) => Err(err),
        }
    }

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
