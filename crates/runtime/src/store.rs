//! 通用行 Store 的响应式视图：[`Field`] 字段句柄、[`RowStoreField`] 与 [`RowStoreQuery`] 扩展入口。
//!
//! 通用行模型（[`zenui_core::model::Store`]，prelude 别名 `RowStore`）定义行身份 [`RowId`]、
//! 字段 [`FieldId`] 与过滤 [`FilterId`]；本模块把它们接入 runtime 的响应式依赖图：
//!
//! - [`RowStoreField::field`] 与 [`RowField::field`] 构造 typed、类型擦除的 [`Field<T>`] 句柄，
//!   在 `memo` 中读取时登记精确 `(StoreId, RowId, FieldId)` 字段依赖；
//! - [`RowStoreQuery::watch_rows`] / [`RowStoreQuery::watch_is_empty`] / [`RowStoreQuery::watch_keys`]
//!   在 `memo` 中登记精确 `(StoreId, FilterId)` 过滤依赖，仅在成员迁移、增删行或重排时失效；
//! - 所有写入通过 [`zenui_core::model::Store`] 自身的事务与模型写入门完成，不内置任何具体领域模型。

use std::fmt;
use std::marker::PhantomData;

use zenui_core::model::{
    FieldId, FilterId, Row as ModelRow, RowId, RowSet, Store as ModelStore, StoreError, StoreId,
};

use crate::context::{Phase, with_state, with_state_of};
use crate::node::FieldKey;
use crate::reactive::compact_dep::{CompactDep, CompactFieldKey};
use crate::runtime::ModelFieldRead;

/// 字段与写入错误的词汇定义位于 `zenui-view`；这里保持 `crate::store::*` 路径。
pub use zenui_view::{FieldError, WriteError};

/// typed、类型擦除的字段句柄：runtime + `FieldKey`。
///
/// `FieldKey` 用 `StoreId + RowId + FieldId` 标识来源；行身份自带代际，因此
/// 删除并以同一业务键重建后，旧句柄继续读到 [`FieldError::MissingRow`]，不会命中新行。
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
    /// 读取字段当前值并注册依赖；行已删除时返回 typed [`FieldError`]。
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

/// 通用行 Store 的响应式字段入口；[`RowField`] 与直接持有 `RowStore` 的代码共用。
pub trait RowStoreField<R: ModelRow> {
    /// 按行身份与已注册字段构造句柄；读取时经 runtime 注册的类型擦除读取器。
    fn field<T: crate::signal::ReactiveValue>(&self, row: RowId, field: FieldId) -> Field<T>;
}

impl<R: ModelRow> RowStoreField<R> for ModelStore<R> {
    fn field<T: crate::signal::ReactiveValue>(&self, row: RowId, field: FieldId) -> Field<T> {
        let store = self.id();
        let (runtime, need_observer) = with_state(|state| {
            let need_register = !state
                .store_readers
                .get(&store)
                .is_some_and(crate::runtime::StoreReader::is_live);
            if need_register {
                state.register_store_reader(store, crate::runtime::StoreReader::of(self.clone()));
            }
            (state.id, need_register)
        });
        if need_observer {
            // 直接持有 Store 的调用方没有 `For` 的 attach 路径；首次建立观测时
            // 订阅提交，写入才能进入 PendingChanges 并推进字段与过滤代数。
            crate::runtime::observe_store_commits(self);
        }
        Field::from_key(FieldKey::new(runtime, store, Some(row), field))
    }
}

/// 在当前 runtime 上确保通用行 Store 已登记弱读取器与提交观察者，并登记精确过滤依赖。
fn watch_store_filter<R: ModelRow>(store: &ModelStore<R>, filter: FilterId) {
    let store_id = store.id();
    let need_observer = with_state(|state| {
        let need_register = !state
            .store_readers
            .get(&store_id)
            .is_some_and(crate::runtime::StoreReader::is_live);
        if need_register {
            state.register_store_reader(store_id, crate::runtime::StoreReader::of(store.clone()));
        }
        state.watch_filter_dep(store_id, filter);
        need_register
    });
    if need_observer {
        crate::runtime::observe_store_commits(store);
    }
}

/// 通用行 Store 的响应式过滤查询入口。
///
/// 在 `memo` 中调用会向当前 runtime 注册 `(StoreId, FilterId)` 精确过滤依赖并订阅
/// Store 提交：仅当该过滤的成员集合变化、发生增删行或重排时使上游 `memo` 失效；
/// 修改未触发该过滤成员迁移的字段不引起重算。底层共享 [`RowSet`] 投影直接复用
/// `RowStore` 的 `(membership_revision, order_revision)` 缓存，空过滤零行扫描。
pub trait RowStoreQuery<R: ModelRow> {
    /// 响应式读取已注册过滤的共享 [`RowSet`] 投影，按 Store 当前用户顺序排列。
    fn watch_rows(&self, filter: FilterId) -> Result<RowSet, StoreError>;

    /// 响应式判断已注册过滤是否为空；空过滤不构造投影也不扫描行集。
    fn watch_is_empty(&self, filter: FilterId) -> Result<bool, StoreError>;

    /// 响应式读取已注册过滤的业务键，按 Store 当前用户顺序排列。
    fn watch_keys(&self, filter: FilterId) -> Result<Vec<R::Key>, StoreError>;
}

impl<R: ModelRow> RowStoreQuery<R> for ModelStore<R> {
    fn watch_rows(&self, filter: FilterId) -> Result<RowSet, StoreError> {
        let set = self.rowset_from_filter(filter)?;
        watch_store_filter(self, filter);
        Ok(set)
    }

    fn watch_is_empty(&self, filter: FilterId) -> Result<bool, StoreError> {
        let empty = self.filter_is_empty(filter)?;
        watch_store_filter(self, filter);
        Ok(empty)
    }

    fn watch_keys(&self, filter: FilterId) -> Result<Vec<R::Key>, StoreError> {
        let set = self.watch_rows(filter)?;
        Ok(set
            .ids()
            .iter()
            .filter_map(|row| self.key_of(*row))
            .collect())
    }
}

impl crate::runtime::State {
    /// 在 `Phase::Memo` 求值期间为 `(store, filter)` 登记精确过滤依赖。
    pub(crate) fn watch_filter_dep(&mut self, store: StoreId, filter: FilterId) {
        if self.phase == Phase::Memo && self.reactive.is_eval_tracking() {
            let fid = self.reactive.filters.intern(store, filter);
            self.reactive.note_dep_if_eval(CompactDep::filter(fid));
        }
    }

    /// 一次字段读取的唯一实现；返回类型擦除值，由 `Field<T>` 还原。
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
            return Err(FieldError::UnknownField {
                store: key.store,
                field: key.field,
            });
        };
        match self.read_model_field(key.store, row, key.field) {
            ModelFieldRead::Value(value) => Ok(value),
            ModelFieldRead::MissingRow => Err(FieldError::MissingRow(row)),
            ModelFieldRead::UnknownField => Err(FieldError::UnknownField {
                store: key.store,
                field: key.field,
            }),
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
    /// [`FieldError::MissingRow`]。字段未在 schema 注册时读到 [`FieldError::UnknownField`]。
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

impl zenui_view::IntoAttr for Field<zenui_asset::IconGlyph> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Icon(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Field<zenui_asset::ImageHandle> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Image(zenui_view::Read::from(self))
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

#[cfg(test)]
#[allow(unused_braces)]
mod generic_row_store_tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use zenui_core::model::{FieldDef, FilterSpec, SchemaBuilder};

    use super::*;
    use crate::prelude::*;

    #[derive(Clone, Debug)]
    struct Item {
        id: u64,
        title: String,
        active: bool,
    }

    impl ModelRow for Item {
        type Key = u64;
        fn key(&self) -> u64 {
            self.id
        }
    }

    const TITLE: FieldId = FieldId::new(0);
    const ACTIVE: FieldId = FieldId::new(1);
    const ALL: FilterId = FilterId::new(0);
    const ACTIVE_ONLY: FilterId = FilterId::new(1);

    struct AllItems;
    impl FilterSpec<Item> for AllItems {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [FieldId] {
            &[]
        }
        fn matches(&self, _row: &Item) -> bool {
            true
        }
    }

    struct ActiveItems;
    impl FilterSpec<Item> for ActiveItems {
        fn id(&self) -> FilterId {
            ACTIVE_ONLY
        }
        fn watched_fields(&self) -> &'static [FieldId] {
            &[ACTIVE]
        }
        fn matches(&self, row: &Item) -> bool {
            row.active
        }
    }

    fn item_store() -> ModelStore<Item> {
        let schema = SchemaBuilder::new()
            .field(FieldDef::comparing(TITLE, |row: &Item| &row.title))
            .field(FieldDef::comparing(ACTIVE, |row: &Item| &row.active))
            .filter(AllItems)
            .filter(ActiveItems)
            .build()
            .expect("item schema");
        ModelStore::new(schema)
    }

    #[test]
    fn fresh_runtime_allocates_zero_store_readers() {
        let app = Runtime::new();
        assert_eq!(
            app.storage_report().store_readers,
            0,
            "fresh generic Runtime must register zero store readers"
        );
    }

    #[test]
    fn watch_rows_invalidates_only_affected_filter_and_is_visible_within_same_handler() {
        let store = item_store();
        let (row_id, _) = store
            .insert(Item {
                id: 1,
                title: String::from("a"),
                active: true,
            })
            .expect("seed");

        let active_evals = Rc::new(Cell::new(0u32));
        let in_handler_count = Rc::new(Cell::new(0usize));

        let mut app = Runtime::with_clock(FakeClock::new());
        let s_mount = store.clone();
        let evals_mount = Rc::clone(&active_evals);
        let seen_mount = Rc::clone(&in_handler_count);
        app.mount(move || {
            let s_all = s_mount.clone();
            let s_act = s_mount.clone();
            let s_title = s_mount.clone();
            let s_toggle = s_mount.clone();
            let s_add = s_mount.clone();
            let all_count = memo(move || s_all.watch_rows(ALL).expect("all").len());
            let active_count = memo(move || {
                evals_mount.set(evals_mount.get() + 1);
                s_act.watch_rows(ACTIVE_ONLY).expect("active").len()
            });
            let label = memo(move || format!("all={} act={}", all_count.get(), active_count.get()));
            let seen_click = Rc::clone(&seen_mount);
            view! {
                <view>
                    <text>{label}</text>
                    <button aria:label="rename" on:click={move || -> Result<(), StoreError> {
                        s_title.update(row_id, |r| r.title = String::from("b"))?;
                        Ok(())
                    }}>"Rename"</button>
                    <button aria:label="toggle" on:click={move || -> Result<(), StoreError> {
                        s_toggle.update(row_id, |r| r.active = false)?;
                        Ok(())
                    }}>"Toggle"</button>
                    <button aria:label="add" on:click={move || -> Result<(), StoreError> {
                        s_add.insert(Item { id: 2, title: String::from("c"), active: true })?;
                        seen_click.set(all_count.get());
                        Ok(())
                    }}>"Add"</button>
                </view>
            }
        })
        .expect("mount");

        assert!(app.texts().iter().any(|t| t == "all=1 act=1"));
        let before_rename = active_evals.get();

        // 修改未监视字段 `title` 不得触发 `ACTIVE_ONLY` 过滤重算。
        app.click_label("rename").expect("rename");
        assert_eq!(
            active_evals.get(),
            before_rename,
            "non-watched field update must not invalidate unrelated filter memo"
        );

        // 修改受监视字段 `active` 精准触发 `ACTIVE_ONLY` 重算。
        app.click_label("toggle").expect("toggle");
        assert_eq!(active_evals.get(), before_rename + 1);
        assert!(app.texts().iter().any(|t| t == "all=1 act=0"));

        // 同一事件处理器内插入后立刻读 `all_count.get()` 必须立即可见新计数。
        app.click_label("add").expect("add");
        assert_eq!(in_handler_count.get(), 2);
        assert!(app.texts().iter().any(|t| t == "all=2 act=1"));
    }

    #[test]
    fn write_gate_allows_top_level_setup_and_rejects_read_only_memo_and_cleanup_writes() {
        let store = item_store();

        // 1. 顶层非 staging、非只读 `Runtime::setup` 允许初始数据填充。
        let mut app = Runtime::with_clock(FakeClock::new());
        let s_ok = store.clone();
        app.setup(move || {
            s_ok.insert(Item {
                id: 1,
                title: String::from("seeded"),
                active: true,
            })
            .expect("top-level setup allows initial RowStore seeding");
        })
        .expect("top-level setup seeding succeeds");
        assert_eq!(store.len(), 1);

        // 2. `Runtime::setup` 内只读作用域（`Signal::with`）写入拒绝并报告 `WriteError::Context { phase: Phase::Setup }`。
        let mut app = Runtime::with_clock(FakeClock::new());
        let s_ro = store.clone();
        let err = app
            .setup(move || {
                let sig = signal(0u32);
                sig.with(|_| {
                    let _ = s_ro.insert(Item {
                        id: 2,
                        title: String::from("bad-ro"),
                        active: true,
                    });
                });
            })
            .expect_err("read-only scope inside setup must reject RowStore writes");
        assert_eq!(
            err,
            MountError::Write(WriteError::Context {
                operation: "RowStore::insert",
                phase: Phase::Setup,
            })
        );
        assert_eq!(store.len(), 1);

        // 3. `memo` 内写入拒绝并报告 `WriteError::Context { phase: Phase::Memo }`。
        let mut app = Runtime::with_clock(FakeClock::new());
        let s_memo = store.clone();
        app.mount(move || {
            let s_inner = s_memo.clone();
            let bad = memo(move || {
                let _ = s_inner.insert(Item {
                    id: 3,
                    title: String::from("memo"),
                    active: true,
                });
                0usize
            });
            view! {
                <button aria:label="bad" on:click={move || { let _ = bad.get(); }}>"Bad"</button>
            }
        })
        .expect("mount");
        let report = app.click_label("bad").expect("contained");
        assert_eq!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::Write(
                WriteError::Context {
                    operation: "RowStore::insert",
                    phase: Phase::Memo,
                }
            ))]
        );
        assert_eq!(store.len(), 1);

        // 4. `on_cleanup`（`disposing > 0`）内写入拒绝并报告 `WriteError::Context`。
        let mut app = Runtime::with_clock(FakeClock::new());
        let s_cleanup = store.clone();
        let win = app
            .open_window("cleanup", move |_| {
                let s_inner = s_cleanup.clone();
                on_cleanup(move || {
                    let _ = s_inner.insert(Item {
                        id: 4,
                        title: String::from("cleanup"),
                        active: true,
                    });
                });
                view! { <text>"ok"</text> }
            })
            .expect("open cleanup window");
        let close_err = app
            .close_window(win)
            .expect_err("cleanup must reject RowStore writes");
        assert!(
            matches!(
                close_err,
                WindowError::Mount(MountError::Write(WriteError::Context {
                    operation: "RowStore::insert",
                    ..
                }))
            ),
            "unexpected cleanup error: {close_err:?}"
        );
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn windowless_command_and_task_writes_invalidate_app_level_memos_and_purge_deleted_rows() {
        let mut app = Runtime::with_clock(FakeClock::new());
        let (store, row1, active_count, is_empty, row1_title) = app
            .setup(|| {
                let store = item_store();
                let (row1, _) = store
                    .insert(Item {
                        id: 1,
                        title: String::from("seed"),
                        active: true,
                    })
                    .expect("seed row1");
                let title_field = store.field::<String>(row1, TITLE);
                let s_act = store.clone();
                let active_count = memo(move || s_act.watch_rows(ACTIVE_ONLY).expect("act").len());
                let s_empty = store.clone();
                let is_empty = memo(move || s_empty.watch_is_empty(ALL).expect("all"));
                let row1_title = memo(move || title_field.get());
                (store, row1, active_count, is_empty, row1_title)
            })
            .expect("setup");

        let cmd_store = store.clone();
        app.on_app_command("mutate", move |_| {
            cmd_store
                .update(row1, |r| r.title = String::from("renamed"))
                .expect("rename");
            cmd_store
                .insert(Item {
                    id: 2,
                    title: String::from("second"),
                    active: true,
                })
                .expect("insert second");
        })
        .expect("register mutate");
        let observed_after_cmd = Rc::new(Cell::new((0usize, true)));
        let seen_after_cmd = Rc::clone(&observed_after_cmd);
        app.on_app_command("probe", move |_| {
            seen_after_cmd.set((active_count.get(), is_empty.get()));
        })
        .expect("register probe");

        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let summary = memo(move || {
                    let title = match row1_title.get() {
                        Ok(t) => t,
                        Err(FieldError::MissingRow(_)) => String::from("<missing>"),
                        Err(other) => format!("<err:{other}>"),
                    };
                    format!(
                        "act={} empty={} title={}",
                        active_count.get(),
                        is_empty.get(),
                        title
                    )
                });
                view! { <text>{summary}</text> }
            })
        })
        .expect("declare main");

        // 1. 打开窗口使三个应用级 Memo 完成首次求值并进入 Clean 状态。
        let w1 = app.show("main").expect("open main");
        assert_eq!(app.texts(), ["act=1 empty=false title=seed"]);

        // 2. 关闭最后一扇窗口，进入无窗口状态。
        app.close_window(w1).expect("close last window");

        // 3. 无窗口应用命令同时更新被观察行字段并插入新行。
        app.dispatch_app_command("mutate", CommandSource::Tray, None)
            .expect("windowless mutate");
        app.dispatch_app_command("probe", CommandSource::Tray, None)
            .expect("probe memos");
        assert_eq!(
            observed_after_cmd.get(),
            (2, false),
            "app-level memos must observe windowless app-command mutations"
        );

        let w2 = app.show("main").expect("reopen after command");
        assert_eq!(
            app.texts(),
            ["act=2 empty=false title=renamed"],
            "reopened window must not render stale app-level memos after windowless command"
        );
        app.close_window(w2).expect("close before task delivery");

        // 4. 无窗口任务交付批次删除被观察行与第二行，必须失效全部应用级 Memo 并结算行清理。
        let task = app.spawn_task(app.task_scope(), |_| ()).expect("spawn");
        let task_store = store.clone();
        app.task_done(task, move |()| {
            task_store.remove(row1).expect("remove row1");
            for id in task_store.rowset_from_filter(ALL).expect("all").ids() {
                task_store.remove(*id).expect("remove remaining");
            }
            Ok(())
        })
        .expect("register task_done");
        app.settle_tasks().expect("deliver windowless task batch");

        let report = app.storage_report();
        assert_eq!(report.pending_row_purges, 0);
        assert_eq!(report.field_write_entries, 0);

        let _w3 = app.show("main").expect("reopen after task delivery");
        assert_eq!(
            app.texts(),
            ["act=0 empty=true title=<missing>"],
            "reopened window must reflect windowless task deletions on all app-level memos"
        );
    }

    #[test]
    fn filter_dep_entries_and_store_readers_stay_bounded_across_store_churn() {
        let mut app = Runtime::with_clock(FakeClock::new());
        let open_round = |app: &mut Runtime| {
            let store = item_store();
            let (id, _) = store
                .insert(Item {
                    id: 1,
                    title: String::from("ephemeral"),
                    active: true,
                })
                .expect("seed");
            let s_win = store.clone();
            let win = app
                .open_window("churn", move |_| {
                    let s_rows = s_win.clone();
                    let s_empty = s_win.clone();
                    let summary = memo(move || {
                        format!(
                            "{}:{}",
                            s_rows.watch_rows(ACTIVE_ONLY).expect("act").len(),
                            s_empty.watch_is_empty(ALL).expect("all")
                        )
                    });
                    view! { <text>{summary}</text> }
                })
                .expect("open churn window");
            store
                .update(id, |r| r.active = false)
                .expect("flip membership");
            app.refresh().expect("refresh churn window");
            app.close_window(win).expect("close churn window");
            drop(store);
            // 触发一次无窗口 refresh 驱动 `prune_store_readers` 清理已释放 Store。
            let _ = app.refresh();
        };

        open_round(&mut app);
        let baseline = app.storage_report();
        assert_eq!(baseline.store_readers, 0);
        assert_eq!(baseline.store_reader_entries, 0);
        assert_eq!(baseline.dep_entries, 0);

        for _ in 0..16 {
            open_round(&mut app);
        }
        let after = app.storage_report();
        assert_eq!(after.store_readers, 0);
        assert_eq!(after.store_reader_entries, 0);
        assert_eq!(after.dep_entries, 0);
        assert_eq!(after.write_epoch_entries, baseline.write_epoch_entries);
    }
}
