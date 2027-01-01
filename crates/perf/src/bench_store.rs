//! 性能/内存门禁工作负载使用的通用 `RowStore<BenchRow>` 封装。

use std::cell::Cell;
use std::rc::Rc;

use zenui_runtime::model::{
    FieldDef, FieldId, FilterId, FilterSpec, Row, RowId, RowSet, SchemaBuilder, Store as RowStore,
    StoreError, TransactionError,
};
use zenui_runtime::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum BenchFilter {
    All,
    Active,
}

impl BenchFilter {
    const fn filter_id(self) -> FilterId {
        match self {
            Self::All => ALL_FILTER,
            Self::Active => ACTIVE_FILTER,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct BenchRow {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) completed: bool,
}

impl Row for BenchRow {
    type Key = u64;

    fn key(&self) -> u64 {
        self.id
    }
}

const TITLE_FIELD: FieldId = FieldId::new(0);
const COMPLETED_FIELD: FieldId = FieldId::new(1);
const ALL_FILTER: FilterId = FilterId::new(0);
const ACTIVE_FILTER: FilterId = FilterId::new(1);

struct AllRows;
impl FilterSpec<BenchRow> for AllRows {
    fn id(&self) -> FilterId {
        ALL_FILTER
    }
    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }
    fn matches(&self, _row: &BenchRow) -> bool {
        true
    }
}

struct ActiveRows;
impl FilterSpec<BenchRow> for ActiveRows {
    fn id(&self) -> FilterId {
        ACTIVE_FILTER
    }
    fn watched_fields(&self) -> &'static [FieldId] {
        &[COMPLETED_FIELD]
    }
    fn matches(&self, row: &BenchRow) -> bool {
        !row.completed
    }
}

#[derive(Clone)]
pub(crate) struct BenchStore {
    inner: RowStore<BenchRow>,
    next_id: Rc<Cell<u64>>,
}

impl BenchStore {
    pub(crate) fn new() -> Self {
        let schema = SchemaBuilder::new()
            .field(FieldDef::comparing(TITLE_FIELD, |r: &BenchRow| &r.title))
            .field(FieldDef::comparing(COMPLETED_FIELD, |r: &BenchRow| {
                &r.completed
            }))
            .filter(AllRows)
            .filter(ActiveRows)
            .build()
            .expect("bench schema");
        Self {
            inner: RowStore::new(schema),
            next_id: Rc::new(Cell::new(1)),
        }
    }

    pub(crate) fn rows(&self, filter: BenchFilter) -> RowSet {
        self.inner
            .watch_rows(filter.filter_id())
            .expect("bench filter")
    }

    pub(crate) fn completed(&self, row: RowId) -> Field<bool> {
        self.inner.field(row, COMPLETED_FIELD)
    }

    pub(crate) fn insert_batch(&self, titles: impl IntoIterator<Item = String>) {
        let titles: Vec<String> = titles.into_iter().collect();
        let start = self.next_id.get();
        let result = self.inner.transaction(|tx| {
            let mut next = start;
            for title in titles {
                let id = next;
                next += 1;
                tx.insert(BenchRow {
                    id,
                    title,
                    completed: false,
                })?;
            }
            Ok::<_, StoreError>(next)
        });
        if let Ok((next, _)) = result {
            self.next_id.set(next);
        }
    }

    pub(crate) fn noop(&self) {
        let _ = self.inner.transaction(|_| Ok::<_, StoreError>(()));
    }

    pub(crate) fn mutate_first_and_insert(&self, title: &str) {
        let start = self.next_id.get();
        let title = title.to_owned();
        let result = self.inner.transaction(|tx| {
            if let Some(first) = tx.ids().first().copied() {
                tx.remove(first)?;
            }
            tx.insert(BenchRow {
                id: start,
                title,
                completed: false,
            })?;
            Ok::<_, StoreError>(start + 1)
        });
        match result {
            Ok((next, _)) => self.next_id.set(next),
            Err(TransactionError::Aborted(_) | TransactionError::Store(_)) => {}
        }
    }

    pub(crate) fn set_completed(&self, row: RowId, done: bool) {
        let _ = self.inner.update(row, |r| r.completed = done);
    }
}

impl ForStore for BenchStore {
    type Row = BenchRow;

    fn for_source(&self, rows: impl Into<Read<RowSet>>) -> ForSource<BenchRow> {
        ForSource::new(self.inner.clone(), rows)
    }
}
