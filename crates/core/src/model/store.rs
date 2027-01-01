use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use super::change::ChangeSet;
use super::id::{FieldId, FilterId, Generation, RowId, StoreId, next_generation};
use super::row::{FieldDef, FilterDef, FilterSpec, Row, Schema};
use super::rows::{RowSet, RowSetData, Rows};

/// 通用行模型的写事务错误。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StoreError {
    /// 业务键已经有一行存活（或在同一事务中已插入）。
    DuplicateKey,
    /// 行身份不存在、已删除或属于另一个 Store。
    UnknownRow(RowId),
    /// reorder 列表中有重复行身份。
    DuplicateRow(RowId),
    /// reorder 列表没有覆盖全部存活行。
    IncompleteOrder,
    /// filter 未在 schema 注册。
    UnknownFilter(FilterId),
    /// 更新不能改变业务键。
    KeyChanged(RowId),
    /// 同一 Store 已有活动事务。
    Busy,
    /// arena 无法再分配行身份。
    Exhausted,
    /// 当前线程安装了模型写入门，并且当前运行时阶段禁止提交（结构 staging、
    /// 刷新期绑定、`memo` 计算、只读作用域、`on_cleanup` 或无写入权限的空闲阶段）。
    /// 事务在应用任何操作之前被拒绝：Store 保持提交前状态，提交观察者不运行。
    /// 核心模型不认识运行时，门由 [`install_write_gate`] 安装。
    WriteRejected {
        /// 被拒绝的写入入口，例如 `RowStore::insert`。
        operation: &'static str,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateKey => f.write_str("row key is already live"),
            Self::UnknownRow(id) => write!(f, "row {id:?} is not live in this store"),
            Self::DuplicateRow(id) => write!(f, "row {id:?} appears twice in the order"),
            Self::IncompleteOrder => f.write_str("reorder must list every live row"),
            Self::UnknownFilter(filter) => {
                write!(
                    f,
                    "filter {} is not registered by the schema",
                    filter.index()
                )
            }
            Self::KeyChanged(id) => write!(f, "update changed the business key of {id:?}"),
            Self::Busy => f.write_str("the store already has an active transaction"),
            Self::Exhausted => f.write_str("the row arena is exhausted"),
            Self::WriteRejected { operation } => {
                write!(f, "{operation} is not allowed in the current runtime phase")
            }
        }
    }
}

impl std::error::Error for StoreError {}

/// 模型写入门：在事务应用之前询问当前线程是否允许写入。
///
/// 参数是写入入口的名字（`RowStore::insert` 等）；返回 `true` 表示这次写入
/// 必须被拒绝。运行时为结构 staging、刷新期绑定与非写入/只读/cleanup 阶段
/// 安装统一写入门，通用模型本身不认识 UI 阶段；没有安装门时写入总是允许。
pub type WriteGate = Rc<dyn Fn(&'static str) -> bool>;

thread_local! {
    static WRITE_GATE: RefCell<Option<WriteGate>> = const { RefCell::new(None) };
}

/// 安装模型写入门；返回的 guard 在 drop 时恢复之前安装的门。
///
/// 嵌套安装按 LIFO 恢复，与运行时线程上下文的嵌套一致。门只在安装它的
/// 线程上生效。
#[must_use = "the guard restores the previous write gate when dropped"]
pub struct WriteGateGuard {
    previous: Option<WriteGate>,
}

impl Drop for WriteGateGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        WRITE_GATE.with(|cell| {
            cell.replace(previous);
        });
    }
}

/// 为当前线程安装模型写入门；返回的 guard 恢复之前的门。
pub fn install_write_gate(gate: WriteGate) -> WriteGateGuard {
    let previous = WRITE_GATE.with(|cell| cell.replace(Some(gate)));
    WriteGateGuard { previous }
}

/// 当前线程的写门是否拒绝这次写入；记录由门自己完成。
fn write_rejected(operation: &'static str) -> bool {
    WRITE_GATE.with(|cell| cell.borrow().as_ref().is_some_and(|gate| gate(operation)))
}

/// 行字段的类型擦除读取器：`(RowId, FieldId)` → 克隆快照；行或字段不存在返回 `None`。
pub type ErasedFieldRead = Box<dyn Fn(RowId, FieldId) -> Option<Box<dyn std::any::Any>>>;

/// Store 的类型擦除弱存活探测；最后一个句柄释放后返回 `false`。
pub type ErasedStoreLiveness = Box<dyn Fn() -> bool>;

/// 事务闭包错误或 Store 自身拒绝（`Busy`、提交校验）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TransactionError<E> {
    /// 闭包返回的错误；事务已回滚。
    Aborted(E),
    /// Store 拒绝了事务（嵌套事务、提交校验失败）。
    Store(StoreError),
}

impl<E: fmt::Display> fmt::Display for TransactionError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Aborted(error) => write!(f, "{error}"),
            Self::Store(error) => write!(f, "{error}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for TransactionError<E> {}

/// 提交结果：非泛型变化集 + 受影响行身份的业务键 + 事务开始前已存活、
/// 本次被 `update` 过且没有在同事务内删除的行。
///
/// `key_of` 在提交后仍能解析被删除行的业务键，供上层把字段依赖映射回业务键。
pub struct Commit<R: Row> {
    changes: ChangeSet,
    keys: BTreeMap<RowId, R::Key>,
    updated: Vec<RowId>,
}

impl<R: Row> Commit<R> {
    /// 本次提交的净变化；相等写入不产生字段条目。
    pub const fn changes(&self) -> &ChangeSet {
        &self.changes
    }

    /// 受影响行身份的业务键；提交后仍能解析被删除的行。
    pub fn key_of(&self, id: RowId) -> Option<R::Key> {
        self.keys.get(&id).copied()
    }

    /// 事务开始前已存活、本次被 `update` 过且没有在同事务内删除的行身份，
    /// 按 `RowId` 排序。
    ///
    /// 相等写入不产生 [`ChangeSet`] 变化，但应用确实处理过这些行：文本编辑器
    /// 用它区分“处理器写回了旧值”和“处理器没有处理这次编辑”。同一事务内
    /// 先插入后更新的行不在其中——它们由 [`ChangeSet::inserted`] 表达，且
    /// 事务开始时没有已挂载的消费者需要结算。同一事务内先更新后删除的行也
    /// 不在其中：净变化只报告删除，行身份已经消失，已挂载绑定读到
    /// `FieldMissing`。
    pub fn updated(&self) -> &[RowId] {
        &self.updated
    }

    /// 取出净变化，丢弃键与更新行信息。
    pub fn into_changes(self) -> ChangeSet {
        self.changes
    }
}

impl<R: Row> fmt::Debug for Commit<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Commit")
            .field("changes", &self.changes)
            .field("updated", &self.updated)
            .finish()
    }
}

/// Store 提交观察者：Runtime 在挂载 `For` 时安装，用于累积 `PendingChanges`。
///
/// 观察者在事务应用后同步调用，参数是本次提交的净变化与更新过的行身份。
/// 更新行包含相等写入（它们不产生净变化），但只包含事务开始前已存活、
/// 且没有在同事务内删除的行：同一事务内新插入的行即使随后被更新，也只
/// 出现在净变化的 `inserted` 中；先更新后删除的行只出现在 `removed` 中。
/// 返回 `false` 表示观察者已失效，Store 会把它移除。观察者按调用方
/// 提供的键注册，同一个 Store 可以同时被多个 runtime 观察。普通应用代码
/// 不应依赖这个钩子。
pub type CommitObserver = Rc<dyn Fn(StoreId, &ChangeSet, &[RowId]) -> bool>;

/// 通用行 Store：共享句柄，数据由同一 runtime 的消费者共同持有。
///
/// 句柄是 `Clone` 而不是 `Copy`；这是跨 Store 读取、`ForSource` 共享与
/// 无上下文 `get`/`key_of` 的折中。Store 不是 `Send`，与单线程 UI runtime
/// 一致；FilterSpec/FieldDef 回调必须是纯函数，不能重入同一 Store 的写事务。
pub struct Store<R: Row> {
    inner: Rc<StoreInner<R>>,
}

struct StoreInner<R: Row> {
    data: RefCell<StoreData<R>>,
    active: Cell<bool>,
    commits: RefCell<BTreeMap<u32, CommitObserver>>,
}

struct StoreData<R: Row> {
    id: StoreId,
    rows: RowSlots<R>,
    by_key: BTreeMap<R::Key, RowId>,
    order: Vec<RowId>,
    fields: BTreeMap<FieldId, FieldDef<R>>,
    filters: BTreeMap<FilterId, FilterEntry<R>>,
    /// `FieldId → [FilterId]` 候选反向索引；字段变化只重新求值相关过滤。
    field_filters: BTreeMap<FieldId, Vec<FilterId>>,
    projections: BTreeMap<FilterId, ProjectionCache>,
    order_revision: u64,
    /// 任意插入、删除、重排或字段变化提交后递增，供视图层在 O(1) 内跳过无变更的成员全表扫描。
    data_revision: u64,
}

struct FilterEntry<R: Row> {
    spec: Box<dyn FilterSpec<R>>,
    members: BTreeSet<RowId>,
    membership_revision: u64,
}

struct ProjectionCache {
    membership_revision: u64,
    order_revision: u64,
    data: Arc<RowSetData>,
}

impl<R: Row> Clone for Store<R> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<R: Row> fmt::Debug for Store<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let data = self.inner.data.borrow();
        f.debug_struct("Store")
            .field("id", &data.id)
            .field("rows", &data.order.len())
            .field("order_revision", &data.order_revision)
            .finish()
    }
}

impl<R: Row> Store<R> {
    /// 用一个已校验的 schema 创建空 Store；字段与过滤注册表从此固定。
    pub fn new(schema: Schema<R>) -> Self {
        let (fields, filter_defs) = schema.into_parts();
        let mut filters = BTreeMap::new();
        let mut field_filters: BTreeMap<FieldId, Vec<FilterId>> = BTreeMap::new();
        for (id, FilterDef { spec, watched }) in filter_defs {
            for field in &watched {
                field_filters.entry(*field).or_default().push(id);
            }
            filters.insert(
                id,
                FilterEntry {
                    spec,
                    members: BTreeSet::new(),
                    membership_revision: 0,
                },
            );
        }
        Self {
            inner: Rc::new(StoreInner {
                data: RefCell::new(StoreData {
                    id: StoreId::allocate(),
                    rows: RowSlots::new(),
                    by_key: BTreeMap::new(),
                    order: Vec::new(),
                    fields,
                    filters,
                    field_filters,
                    projections: BTreeMap::new(),
                    order_revision: 0,
                    data_revision: 0,
                }),
                active: Cell::new(false),
                commits: RefCell::new(BTreeMap::new()),
            }),
        }
    }

    /// 本 Store 的 runtime 内身份；行集归属与路由使用它。
    pub fn id(&self) -> StoreId {
        self.inner.data.borrow().id
    }

    /// 以 `key` 注册或移除提交观察者。
    ///
    /// Runtime 用它把自上次 flush 以来的所有提交累积为 `PendingChanges`。
    /// 观察者在事务提交后才运行，不能修改本 Store，也不能读已发布快照；
    /// 返回 `false` 的观察者会在本次提交后被移除。
    pub fn set_commit_observer(&self, key: u32, observer: Option<CommitObserver>) {
        let mut commits = self.inner.commits.borrow_mut();
        match observer {
            Some(observer) => {
                commits.insert(key, observer);
            }
            None => {
                commits.remove(&key);
            }
        }
    }

    /// 一次原子事务：闭包返回 `Ok` 时提交，返回 `Err` 或 panic 时回滚。
    ///
    /// 写入门在当前线程拒绝写入时（结构 staging 或刷新期绑定阶段），事务在
    /// 运行闭包之前返回 [`StoreError::WriteRejected`]；Store 不进入活动事务，
    /// 草稿与 arena 预留都不发生。
    pub fn transaction<T, E>(
        &self,
        f: impl FnOnce(&mut Tx<'_, R>) -> Result<T, E>,
    ) -> Result<(T, Commit<R>), TransactionError<E>> {
        self.transaction_named("RowStore::transaction", f)
    }

    /// 具名事务：入口名字进入 [`StoreError::WriteRejected`]，供诊断区分。
    fn transaction_named<T, E>(
        &self,
        operation: &'static str,
        f: impl FnOnce(&mut Tx<'_, R>) -> Result<T, E>,
    ) -> Result<(T, Commit<R>), TransactionError<E>> {
        if write_rejected(operation) {
            return Err(TransactionError::Store(StoreError::WriteRejected {
                operation,
            }));
        }
        if self.inner.active.replace(true) {
            return Err(TransactionError::Store(StoreError::Busy));
        }
        let mut tx = Tx {
            store: self,
            draft: Draft::default(),
            finished: false,
            plan_changes: ChangeSet::default(),
            plan_keys: BTreeMap::new(),
            plan_order: None,
            plan_order_moved: false,
            plan_membership: BTreeMap::new(),
            plan_updated: Vec::new(),
        };
        match f(&mut tx) {
            Ok(value) => match tx.finish() {
                Ok(commit) => Ok((value, commit)),
                Err(error) => Err(TransactionError::Store(error)),
            },
            Err(error) => Err(TransactionError::Aborted(error)),
        }
    }

    /// 在一次独立事务中插入一行，返回新身份与净变化。
    ///
    /// 业务键已有存活行（或同一提交中已插入）时返回
    /// [`StoreError::DuplicateKey`]；arena 耗尽返回 [`StoreError::Exhausted`]；
    /// 当前线程的写入门拒绝时返回 [`StoreError::WriteRejected`] 且 Store 不变。
    pub fn insert(&self, row: R) -> Result<(RowId, ChangeSet), StoreError> {
        self.transaction_named("RowStore::insert", |tx| tx.insert(row))
            .map(|(id, commit)| (id, commit.into_changes()))
            .map_err(TransactionError::into_store_error)
    }

    /// 以一次事务更新一行。
    ///
    /// 相等写入返回空 [`ChangeSet`]，但提交观察者仍会在 [`Commit::updated`]
    /// 中看到这行：应用确实处理过它。
    pub fn update(&self, id: RowId, change: impl FnOnce(&mut R)) -> Result<ChangeSet, StoreError> {
        self.transaction_named("RowStore::update", |tx| tx.update(id, change))
            .map(|((), commit)| commit.into_changes())
            .map_err(TransactionError::into_store_error)
    }

    /// 在一次独立事务中删除一行，返回净变化。
    ///
    /// 行不存在或属于其他 Store 时返回 [`StoreError::UnknownRow`]。
    pub fn remove(&self, id: RowId) -> Result<ChangeSet, StoreError> {
        self.transaction_named("RowStore::remove", |tx| tx.remove(id))
            .map(|((), commit)| commit.into_changes())
            .map_err(TransactionError::into_store_error)
    }

    /// 在一次独立事务中重排存活行。
    ///
    /// `order` 必须恰好覆盖全部存活行且不重复；否则返回
    /// [`StoreError::DuplicateRow`]、[`StoreError::UnknownRow`] 或
    /// [`StoreError::IncompleteOrder`]，顺序不变。
    pub fn reorder(&self, order: &[RowId]) -> Result<ChangeSet, StoreError> {
        self.transaction_named("RowStore::reorder", |tx| tx.reorder(order))
            .map(|((), commit)| commit.into_changes())
            .map_err(TransactionError::into_store_error)
    }

    /// 按行身份克隆整行；身份不存在或代际过期时返回 `None`。
    pub fn get(&self, id: RowId) -> Option<R> {
        self.inner.data.borrow().rows.get(id).cloned()
    }

    /// 在借用内读取行；行不存在时返回 `None`，闭包不运行。
    pub fn with_row<T>(&self, id: RowId, f: impl FnOnce(&R) -> T) -> Option<T> {
        let data = self.inner.data.borrow();
        data.rows.get(id).map(f)
    }

    /// 按行身份与已注册字段读取类型擦除值；行已删除或字段未注册时返回 `None`。
    ///
    /// 返回的是克隆快照，调用方不持有 Store 内部借用。
    pub fn read_field(&self, id: RowId, field: FieldId) -> Option<Box<dyn std::any::Any>> {
        let data = self.inner.data.borrow();
        let row = data.rows.get(id)?;
        let def = data.fields.get(&field)?;
        Some(def.read(row))
    }

    /// 类型擦除的弱读取器：登记到 runtime 后不延长 Store 的存活。
    ///
    /// 最后一个 Store 句柄释放后，读取按行不存在返回 `None`；schema 的字段
    /// 集合不随行数据释放，调用方仍可用 [`Self::field_ids`] 区分未注册字段。
    pub fn weak_reader(&self) -> ErasedFieldRead {
        let weak = Rc::downgrade(&self.inner);
        Box::new(move |id, field| {
            let inner = weak.upgrade()?;
            let data = inner.data.borrow();
            let row = data.rows.get(id)?;
            let def = data.fields.get(&field)?;
            Some(def.read(row))
        })
    }

    /// 类型擦除的弱存活探测：登记读取器的 runtime 据此回收已释放 Store 的条目。
    pub fn weak_liveness(&self) -> ErasedStoreLiveness {
        let weak = Rc::downgrade(&self.inner);
        Box::new(move || weak.upgrade().is_some())
    }

    /// schema 注册的字段 id；删除行时用来失效该 Store 的全部字段绑定。
    pub fn field_ids(&self) -> Vec<FieldId> {
        self.inner.data.borrow().fields.keys().copied().collect()
    }

    /// 行身份对应的业务键；行不存在时为 `None`。
    pub fn key_of(&self, id: RowId) -> Option<R::Key> {
        self.inner.data.borrow().rows.get(id).map(Row::key)
    }

    /// 业务键当前对应的行身份；键不存在时为 `None`。
    pub fn id_of_key(&self, key: R::Key) -> Option<RowId> {
        self.inner.data.borrow().by_key.get(&key).copied()
    }

    /// 行身份当前是否存活。
    pub fn contains(&self, id: RowId) -> bool {
        self.inner.data.borrow().rows.get(id).is_some()
    }

    /// 存活行数。
    pub fn len(&self) -> usize {
        self.inner.data.borrow().order.len()
    }

    /// 是否没有存活行。
    pub fn is_empty(&self) -> bool {
        self.inner.data.borrow().order.is_empty()
    }

    /// 存活行身份，按 Store 当前用户顺序排列。
    pub fn ids(&self) -> Vec<RowId> {
        self.inner.data.borrow().order.clone()
    }

    /// 按 Store 用户顺序复制全部业务键。
    pub fn keys(&self) -> Vec<R::Key> {
        let data = self.inner.data.borrow();
        data.order
            .iter()
            .filter_map(|id| data.rows.get(*id).map(Row::key))
            .collect()
    }

    /// 为一个已注册过滤创建读投影。
    ///
    /// 过滤未在 schema 注册时返回 [`StoreError::UnknownFilter`]；投影持有
    /// Store 的共享句柄，底层数据释放前一直可读。
    pub fn rows<F: FilterSpec<R>>(&self, filter: F) -> Result<Rows<R, F>, StoreError> {
        let id = filter.id();
        if !self.inner.data.borrow().filters.contains_key(&id) {
            return Err(StoreError::UnknownFilter(id));
        }
        Ok(Rows::new(self.clone(), id))
    }

    /// 从一个行身份集合构造 Store 拥有的快照；输出顺序恒为 Store 当前用户顺序。
    ///
    /// `ids` 是成员集合：输入顺序不生效，重复 id 被去掉；不在本 Store 存活的行
    /// 是调用方错误（`#[track_caller]` panic）。空集合返回空的 Store 快照。
    #[track_caller]
    pub fn rowset(&self, ids: impl IntoIterator<Item = RowId>) -> RowSet {
        let wanted: BTreeSet<RowId> = ids.into_iter().collect();
        let data = self.inner.data.borrow();
        let store = data.id;
        if wanted.is_empty() {
            return RowSet::from_data(Arc::new(RowSetData::new(store, Box::new([]))));
        }
        for id in &wanted {
            assert!(
                data.rows.get(*id).is_some(),
                "row {id:?} is not live in this store"
            );
        }
        let selected: Box<[RowId]> = data
            .order
            .iter()
            .copied()
            .filter(|id| wanted.contains(id))
            .collect();
        debug_assert_eq!(
            selected.len(),
            wanted.len(),
            "every live row appears once in Store order"
        );
        RowSet::from_data(Arc::new(RowSetData::new(store, selected)))
    }

    /// 过滤投影的 [`RowSet`] 包装；同一 `(membership, order)` revision 复用同一 `Arc`。
    pub fn rowset_from_filter(&self, filter: FilterId) -> Result<RowSet, StoreError> {
        self.projection(filter).map(RowSet::from_data)
    }

    /// 过滤投影；同一 `(membership_revision, order_revision)` 复用共享快照。
    ///
    /// 成员为空的 filter 与 order 无关：命中同 membership revision 的缓存即可
    /// 复用，且从不扫描 Store order。
    pub fn projection(&self, filter: FilterId) -> Result<Arc<RowSetData>, StoreError> {
        let mut data = self.inner.data.borrow_mut();
        let entry = data
            .filters
            .get(&filter)
            .ok_or(StoreError::UnknownFilter(filter))?;
        let membership_revision = entry.membership_revision;
        let membership_empty = entry.members.is_empty();
        let order_revision = data.order_revision;
        if let Some(cached) = data.projections.get(&filter)
            && cached.membership_revision == membership_revision
            && (membership_empty || cached.order_revision == order_revision)
        {
            return Ok(Arc::clone(&cached.data));
        }
        let ids: Box<[RowId]> = if membership_empty {
            Box::new([])
        } else {
            data.order
                .iter()
                .copied()
                .filter(|id| data.filters[&filter].members.contains(id))
                .collect()
        };
        let data_arc = Arc::new(RowSetData::new(data.id, ids));
        data.projections.insert(
            filter,
            ProjectionCache {
                membership_revision,
                order_revision,
                data: Arc::clone(&data_arc),
            },
        );
        Ok(data_arc)
    }

    /// 过滤成员的版本号；成员迁移时递增，供绑定判断是否需要重新读取。
    ///
    /// 过滤未注册时返回 [`StoreError::UnknownFilter`]。
    pub fn membership_revision(&self, filter: FilterId) -> Result<u64, StoreError> {
        self.inner
            .data
            .borrow()
            .filters
            .get(&filter)
            .map(|entry| entry.membership_revision)
            .ok_or(StoreError::UnknownFilter(filter))
    }

    /// Store 顺序的版本号；显式重排改变顺序时递增。
    pub fn order_revision(&self) -> u64 {
        self.inner.data.borrow().order_revision
    }

    /// Store 内容的单调版本号；任意非空提交（增删行、重排或字段变更）后递增。
    pub fn data_revision(&self) -> u64 {
        self.inner.data.borrow().data_revision
    }

    /// 过滤当前没有成员；直接从成员集合判断，不构造投影。
    ///
    /// 过滤未注册时返回 [`StoreError::UnknownFilter`]。
    pub fn filter_is_empty(&self, filter: FilterId) -> Result<bool, StoreError> {
        self.inner
            .data
            .borrow()
            .filters
            .get(&filter)
            .map(|entry| entry.members.is_empty())
            .ok_or(StoreError::UnknownFilter(filter))
    }
}

impl<E> TransactionError<E> {
    fn into_store_error(self) -> StoreError
    where
        E: Into<StoreError>,
    {
        match self {
            Self::Aborted(error) => error.into(),
            Self::Store(error) => error,
        }
    }
}

/// 一个按 Store 顺序排列、带代际的行 arena。
struct RowSlots<R> {
    values: Vec<Option<R>>,
    generations: Vec<Generation>,
    free: Vec<u32>,
}

impl<R> RowSlots<R> {
    const fn new() -> Self {
        Self {
            values: Vec::new(),
            generations: Vec::new(),
            free: Vec::new(),
        }
    }

    /// 预留一个未填充的槽位；代际在预留时分配，因此同一行身份永不复用。
    fn reserve(&mut self) -> Option<RowId> {
        let generation = next_generation();
        let slot = match self.free.pop() {
            Some(slot) => {
                self.generations[slot as usize] = generation;
                slot
            }
            None => {
                let slot = u32::try_from(self.values.len()).ok()?;
                self.values.push(None);
                self.generations.push(generation);
                slot
            }
        };
        Some(RowId::new(slot, generation))
    }

    fn fill(&mut self, id: RowId, row: R) -> bool {
        let slot = id.slot() as usize;
        match self.values.get_mut(slot) {
            Some(entry @ None) if self.generations[slot] == id.generation() => {
                *entry = Some(row);
                true
            }
            _ => false,
        }
    }

    /// 归还一个从未填充的预留槽位；已填充的槽位必须经 [`Self::remove`]。
    fn release(&mut self, id: RowId) {
        let slot = id.slot() as usize;
        if self.generations.get(slot) != Some(&id.generation()) {
            return;
        }
        if self.values.get(slot).is_some_and(Option::is_none) {
            self.free.push(id.slot());
        }
    }

    fn remove(&mut self, id: RowId) -> Option<R> {
        let slot = id.slot() as usize;
        if self.generations.get(slot) != Some(&id.generation()) {
            return None;
        }
        let value = self.values.get_mut(slot)?.take()?;
        self.free.push(id.slot());
        Some(value)
    }

    fn get(&self, id: RowId) -> Option<&R> {
        let slot = id.slot() as usize;
        if self.generations.get(slot) != Some(&id.generation()) {
            return None;
        }
        self.values.get(slot)?.as_ref()
    }

    fn get_mut(&mut self, id: RowId) -> Option<&mut R> {
        let slot = id.slot() as usize;
        if self.generations.get(slot) != Some(&id.generation()) {
            return None;
        }
        self.values.get_mut(slot)?.as_mut()
    }
}

struct Draft<R: Row> {
    inserts: BTreeMap<RowId, R>,
    insert_keys: BTreeMap<R::Key, RowId>,
    inserted_order: Vec<RowId>,
    updates: BTreeMap<RowId, R>,
    removed: BTreeSet<RowId>,
    removed_order: Vec<RowId>,
    order: Option<Vec<RowId>>,
    reserved: Vec<RowId>,
}

impl<R: Row> Default for Draft<R> {
    fn default() -> Self {
        Self {
            inserts: BTreeMap::new(),
            insert_keys: BTreeMap::new(),
            inserted_order: Vec::new(),
            updates: BTreeMap::new(),
            removed: BTreeSet::new(),
            removed_order: Vec::new(),
            order: None,
            reserved: Vec::new(),
        }
    }
}

/// 一个 Store 的写事务视图；提交前所有修改都在草稿中。
pub struct Tx<'a, R: Row> {
    store: &'a Store<R>,
    draft: Draft<R>,
    finished: bool,
    plan_changes: ChangeSet,
    plan_keys: BTreeMap<RowId, R::Key>,
    plan_order: Option<Vec<RowId>>,
    plan_order_moved: bool,
    plan_membership: BTreeMap<FilterId, Vec<(RowId, bool)>>,
    /// 事务开始前已存活、被更新且没有在同事务内删除的行身份，按 `RowId`
    /// 排序。先插入后更新的行留在 `draft.inserts` 中，因而不在此列。
    plan_updated: Vec<RowId>,
}

impl<R: Row> Tx<'_, R> {
    /// 在事务草稿中插入一行并返回预分配的行身份。
    ///
    /// 业务键与已提交行或本事务已插入行重复时返回
    /// [`StoreError::DuplicateKey`]；arena 耗尽返回 [`StoreError::Exhausted`]。
    /// 预留的槽位在事务失败时归还，不会留下空洞身份。
    pub fn insert(&mut self, row: R) -> Result<RowId, StoreError> {
        let key = row.key();
        if self.draft.insert_keys.contains_key(&key) {
            return Err(StoreError::DuplicateKey);
        }
        {
            let data = self.store.inner.data.borrow();
            if let Some(existing) = data.by_key.get(&key)
                && !self.draft.removed.contains(existing)
            {
                return Err(StoreError::DuplicateKey);
            }
        }
        let id = self
            .store
            .inner
            .data
            .borrow_mut()
            .rows
            .reserve()
            .ok_or(StoreError::Exhausted)?;
        self.draft.insert_keys.insert(key, id);
        self.draft.inserts.insert(id, row);
        self.draft.inserted_order.push(id);
        self.draft.reserved.push(id);
        Ok(id)
    }

    /// 用闭包修改草稿中的行。
    ///
    /// 行不存在或已在本事务删除时返回 [`StoreError::UnknownRow`]；闭包不得
    /// 改变业务键，否则返回 [`StoreError::KeyChanged`]，修改不写回。
    pub fn update(&mut self, id: RowId, change: impl FnOnce(&mut R)) -> Result<(), StoreError> {
        let mut row = self.get(id).ok_or(StoreError::UnknownRow(id))?;
        let key = row.key();
        change(&mut row);
        // 业务键是 `by_key` 与草稿键索引的索引列；在任何分支写回前拒绝改键，
        // 否则同一事务里新建的行会绕过 `plan` 对已提交行的检查。
        if row.key() != key {
            return Err(StoreError::KeyChanged(id));
        }
        if let Some(staged) = self.draft.inserts.get_mut(&id) {
            *staged = row;
        } else {
            self.draft.updates.insert(id, row);
        }
        Ok(())
    }

    /// 在草稿中删除一行；已删除的行再次删除是 no-op。
    ///
    /// 行不存在时返回 [`StoreError::UnknownRow`]。删除本事务插入的行会立即
    /// 归还它的预留槽位。
    pub fn remove(&mut self, id: RowId) -> Result<(), StoreError> {
        if self.draft.removed.contains(&id) {
            return Ok(());
        }
        if let Some(row) = self.draft.inserts.remove(&id) {
            self.draft.insert_keys.remove(&row.key());
            self.draft
                .inserted_order
                .retain(|candidate| *candidate != id);
            if let Some(order) = &mut self.draft.order {
                order.retain(|candidate| *candidate != id);
            }
            self.release_reserved(id);
            return Ok(());
        }
        if self.store.get(id).is_none() {
            return Err(StoreError::UnknownRow(id));
        }
        self.draft.updates.remove(&id);
        self.draft.removed.insert(id);
        self.draft.removed_order.push(id);
        Ok(())
    }

    /// 覆盖草稿中的行顺序；`order` 必须恰好覆盖草稿视角的全部存活行。
    ///
    /// 非法输入返回 [`StoreError::DuplicateRow`]、[`StoreError::UnknownRow`]
    /// 或 [`StoreError::IncompleteOrder`]，草稿顺序不变。
    pub fn reorder(&mut self, order: &[RowId]) -> Result<(), StoreError> {
        let effective = self.effective_order();
        let live: BTreeSet<RowId> = effective.iter().copied().collect();
        let mut seen = BTreeSet::new();
        for id in order {
            if !seen.insert(*id) {
                return Err(StoreError::DuplicateRow(*id));
            }
            if !live.contains(id) {
                return Err(StoreError::UnknownRow(*id));
            }
        }
        if seen != live {
            return Err(StoreError::IncompleteOrder);
        }
        // 请求总是覆盖草稿顺序：与当前草稿视图相等时也不能清空草稿，因为
        // 事务中可能已经有一个更早的重排；清空会让提交退回已提交顺序。
        self.draft.order = Some(order.to_vec());
        Ok(())
    }

    /// 草稿视角的行快照：插入与更新可见，已删除行不可见。
    pub fn get(&self, id: RowId) -> Option<R> {
        if self.draft.removed.contains(&id) {
            return None;
        }
        if let Some(row) = self.draft.inserts.get(&id) {
            return Some(row.clone());
        }
        if let Some(row) = self.draft.updates.get(&id) {
            return Some(row.clone());
        }
        self.store.inner.data.borrow().rows.get(id).cloned()
    }

    /// 草稿视角下行的业务键；行已删除或不存在时为 `None`。
    pub fn key_of(&self, id: RowId) -> Option<R::Key> {
        if self.draft.removed.contains(&id) {
            return None;
        }
        if let Some(row) = self.draft.inserts.get(&id) {
            return Some(row.key());
        }
        if let Some(row) = self.draft.updates.get(&id) {
            return Some(row.key());
        }
        self.store.inner.data.borrow().rows.get(id).map(Row::key)
    }

    /// 草稿视角下业务键对应的行身份；键已删除或不存在时为 `None`。
    pub fn id_of_key(&self, key: R::Key) -> Option<RowId> {
        if let Some(id) = self.draft.insert_keys.get(&key) {
            return Some(*id);
        }
        let data = self.store.inner.data.borrow();
        let id = *data.by_key.get(&key)?;
        if self.draft.removed.contains(&id) {
            None
        } else {
            Some(id)
        }
    }

    /// 行在草稿视角下是否存活。
    pub fn contains(&self, id: RowId) -> bool {
        self.get(id).is_some()
    }

    /// 草稿视角的存活行身份，按当前顺序排列。
    pub fn ids(&self) -> Vec<RowId> {
        self.effective_order()
    }

    /// 草稿视角下的存活行数。
    pub fn len(&self) -> usize {
        self.effective_order().len()
    }

    /// 草稿视角下是否没有存活行。
    pub fn is_empty(&self) -> bool {
        self.effective_order().is_empty()
    }

    fn effective_order(&self) -> Vec<RowId> {
        let base = match &self.draft.order {
            Some(order) => order.clone(),
            None => self.store.inner.data.borrow().order.clone(),
        };
        let mut order: Vec<RowId> = base
            .into_iter()
            .filter(|id| !self.draft.removed.contains(id))
            .collect();
        let mut seen: BTreeSet<RowId> = order.iter().copied().collect();
        for id in &self.draft.inserted_order {
            if seen.insert(*id) {
                order.push(*id);
            }
        }
        order
    }

    fn release_reserved(&mut self, id: RowId) {
        if let Some(index) = self
            .draft
            .reserved
            .iter()
            .position(|candidate| *candidate == id)
        {
            self.draft.reserved.swap_remove(index);
        }
        if let Ok(mut data) = self.store.inner.data.try_borrow_mut() {
            data.rows.release(id);
        }
    }

    fn finish(&mut self) -> Result<Commit<R>, StoreError> {
        {
            let data = self.store.inner.data.borrow();
            self.plan(&data)?;
        }
        // 应用阶段不再运行用户代码，因此不会中途 panic；先标记完成，
        // Drop 不再把已填充的槽位当作预留归还。
        self.finished = true;
        self.draft.reserved.clear();
        self.apply();
        let changes = std::mem::take(&mut self.plan_changes);
        let updated = std::mem::take(&mut self.plan_updated);
        // 观察者只能看到已应用的净变化与更新行，不能借用 Store 的写事务。
        let single_observer = {
            let commits = self.store.inner.commits.borrow();
            if commits.len() == 1 {
                commits
                    .iter()
                    .next()
                    .map(|(key, observer)| (*key, Rc::clone(observer)))
            } else {
                None
            }
        };
        if let Some((key, observer)) = single_observer {
            if !observer(self.store.id(), &changes, &updated) {
                let mut commits = self.store.inner.commits.borrow_mut();
                if commits
                    .get(&key)
                    .is_some_and(|existing| Rc::ptr_eq(existing, &observer))
                {
                    commits.remove(&key);
                }
            }
        } else {
            let observers: Vec<(u32, CommitObserver)> = self
                .store
                .inner
                .commits
                .borrow()
                .iter()
                .map(|(key, observer)| (*key, Rc::clone(observer)))
                .collect();
            if !observers.is_empty() {
                let mut dead: Vec<(u32, CommitObserver)> = Vec::new();
                for (key, observer) in observers {
                    if !observer(self.store.id(), &changes, &updated) {
                        dead.push((key, observer));
                    }
                }
                if !dead.is_empty() {
                    let mut commits = self.store.inner.commits.borrow_mut();
                    for (key, observer) in dead {
                        if commits
                            .get(&key)
                            .is_some_and(|existing| Rc::ptr_eq(existing, &observer))
                        {
                            commits.remove(&key);
                        }
                    }
                }
            }
        }
        Ok(Commit {
            changes,
            keys: std::mem::take(&mut self.plan_keys),
            updated,
        })
    }

    fn plan(&mut self, data: &StoreData<R>) -> Result<(), StoreError> {
        let (order_moved, order_changed, plan_order) = if self.draft.order.is_none()
            && self.draft.inserted_order.is_empty()
            && self.draft.removed.is_empty()
        {
            // 纯更新事务不改变存活行集合或相对顺序，跳过 O(N) 拷贝、集合去重与双次扫描。
            (false, false, None)
        } else {
            let mut final_order: Vec<RowId> = Vec::with_capacity(data.order.len());
            let mut seen: BTreeSet<RowId> = BTreeSet::new();
            let base = self.draft.order.as_deref().unwrap_or(&data.order);
            for id in base {
                if self.draft.removed.contains(id) {
                    continue;
                }
                if !seen.insert(*id) {
                    return Err(StoreError::DuplicateRow(*id));
                }
                final_order.push(*id);
            }
            for id in &self.draft.inserted_order {
                if seen.insert(*id) {
                    final_order.push(*id);
                }
            }
            for id in &final_order {
                let live = self.draft.inserts.contains_key(id)
                    || (!self.draft.removed.contains(id) && data.rows.get(*id).is_some());
                if !live {
                    return Err(StoreError::UnknownRow(*id));
                }
            }
            let order_moved = data.order.as_slice() != final_order.as_slice();
            // `order` 只记录存活行相对顺序的变化：插入/删除由身份与成员迁移表达，
            // 虽然两者都会移动序列并推进 `order_revision`。事务内被抵消的重排，
            // 或随后被删除的移动行，都不改变存活行相对顺序。
            let inserted_ids: BTreeSet<RowId> = self.draft.inserted_order.iter().copied().collect();
            let surviving_before = data
                .order
                .iter()
                .copied()
                .filter(|id| !self.draft.removed.contains(id));
            let surviving_after = final_order
                .iter()
                .copied()
                .filter(|id| !inserted_ids.contains(id));
            let order_changed = !surviving_before.eq(surviving_after);
            (
                order_moved,
                order_changed,
                order_moved.then_some(final_order),
            )
        };

        let mut fields = BTreeSet::new();
        for (id, new_row) in &self.draft.updates {
            if self.draft.removed.contains(id) {
                continue;
            }
            let old = data.rows.get(*id).ok_or(StoreError::UnknownRow(*id))?;
            if old.key() != new_row.key() {
                return Err(StoreError::KeyChanged(*id));
            }
            for (field, def) in &data.fields {
                if def.differs(old, new_row) {
                    fields.insert((*id, *field));
                }
            }
        }

        let mut transitions: BTreeMap<FilterId, (Vec<RowId>, Vec<RowId>)> = BTreeMap::new();
        for id in &self.draft.inserted_order {
            let row = &self.draft.inserts[id];
            for (filter_id, entry) in &data.filters {
                if entry.spec.matches(row) {
                    transitions.entry(*filter_id).or_default().0.push(*id);
                }
            }
        }
        for id in &self.draft.removed_order {
            for (filter_id, entry) in &data.filters {
                if entry.members.contains(id) {
                    transitions.entry(*filter_id).or_default().1.push(*id);
                }
            }
        }
        // 字段变化通过反向索引找到候选 filter，并重新求值候选行本身；
        // 当前不在结果内的行因此也能进入 membership 迁移。
        let mut candidates: BTreeSet<(FilterId, RowId)> = BTreeSet::new();
        for (row, field) in &fields {
            if let Some(filters) = data.field_filters.get(field) {
                for filter in filters {
                    candidates.insert((*filter, *row));
                }
            }
        }
        for (filter, row) in candidates {
            let Some(entry) = data.filters.get(&filter) else {
                continue;
            };
            let Some(new_row) = self.draft.updates.get(&row) else {
                continue;
            };
            if self.draft.removed.contains(&row) {
                continue;
            }
            let wanted = entry.spec.matches(new_row);
            if wanted != entry.members.contains(&row) {
                let pair = transitions.entry(filter).or_default();
                if wanted {
                    pair.0.push(row);
                } else {
                    pair.1.push(row);
                }
            }
        }
        let mut membership = Vec::new();
        let mut membership_ops: BTreeMap<FilterId, Vec<(RowId, bool)>> = BTreeMap::new();
        for (filter, (adds, removes)) in transitions {
            if adds.is_empty() && removes.is_empty() {
                continue;
            }
            membership.push(filter);
            let mut ops: Vec<(RowId, bool)> = adds.into_iter().map(|id| (id, true)).collect();
            ops.extend(removes.into_iter().map(|id| (id, false)));
            membership_ops.insert(filter, ops);
        }

        let inserted: Vec<RowId> = self
            .draft
            .inserted_order
            .iter()
            .copied()
            .filter(|id| !self.draft.removed.contains(id))
            .collect();
        let removed = self.draft.removed_order.clone();
        let mut keys = BTreeMap::new();
        for id in &inserted {
            if let Some(row) = self.draft.inserts.get(id) {
                keys.insert(*id, row.key());
            }
        }
        for id in &removed {
            if let Some(row) = data.rows.get(*id) {
                keys.insert(*id, row.key());
            }
        }
        self.plan_changes = ChangeSet {
            inserted,
            removed,
            fields: fields.into_iter().collect(),
            membership,
            order: order_changed,
        };
        self.plan_keys = keys;
        self.plan_order_moved = order_moved;
        self.plan_membership = membership_ops;
        // 更新尝试按行记录：相等写入没有字段差异，但应用确实处理过这行。
        // 只统计事务开始前已存活的行；先用 `Tx::insert` 暂存的行留在
        // `draft.inserts` 中，由 `changes.inserted` 表达其身份。
        self.plan_updated = self
            .draft
            .updates
            .keys()
            .copied()
            .filter(|id| !self.draft.removed.contains(id))
            .collect();
        self.plan_order = plan_order;
        Ok(())
    }

    fn apply(&mut self) {
        let mut data = self.store.inner.data.borrow_mut();
        for id in &self.plan_changes.removed {
            if let Some(row) = data.rows.remove(*id) {
                data.by_key.remove(&row.key());
            }
        }
        for (id, row) in std::mem::take(&mut self.draft.updates) {
            if self.draft.removed.contains(&id) {
                continue;
            }
            if let Some(slot) = data.rows.get_mut(id) {
                *slot = row;
            }
        }
        for id in &self.plan_changes.inserted {
            if let Some(row) = self.draft.inserts.remove(id) {
                data.by_key.insert(row.key(), *id);
                let filled = data.rows.fill(*id, row);
                debug_assert!(filled, "a reserved row slot must be empty");
            }
        }
        if let Some(order) = self.plan_order.take() {
            data.order = order;
        }
        for (filter, ops) in std::mem::take(&mut self.plan_membership) {
            if let Some(entry) = data.filters.get_mut(&filter) {
                for (id, add) in ops {
                    if add {
                        entry.members.insert(id);
                    } else {
                        entry.members.remove(&id);
                    }
                }
                entry.membership_revision = entry.membership_revision.wrapping_add(1);
            }
        }
        if self.plan_order_moved {
            data.order_revision = data.order_revision.wrapping_add(1);
        }
        if !self.plan_changes.is_empty() || self.plan_order_moved {
            data.data_revision = data.data_revision.wrapping_add(1);
        }
    }
}

impl<R: Row> Drop for Tx<'_, R> {
    fn drop(&mut self) {
        self.store.inner.active.set(false);
        if self.finished {
            return;
        }
        let reserved = std::mem::take(&mut self.draft.reserved);
        if let Ok(mut data) = self.store.inner.data.try_borrow_mut() {
            for id in reserved {
                data.rows.release(id);
            }
        }
    }
}
