use std::any::Any;
use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;
use std::rc::Rc;

use zenui_core::model::{
    CommitObserver, FieldId, FilterId, FilterSpec, Row, RowId, RowKey, RowSet, Rows,
    Store as ModelStore, StoreError, StoreId,
};
use zenui_style::cascade::{ComposeInput, Sheet, SheetRef};
use zenui_style::vocabulary::{AttrKey, DataKey, Intrinsic, Role};
use zenui_style::{Color, Length, Opacity, Property};

use crate::{ClassList, Event, IntoAttr, IntoText, MountResult, Read};

/// `ElementRef` 在视图计划中的来源身份：runtime、槽位与槽位代际。
///
/// 组件 setup 创建的 `ElementRef` 经 [`IntoElementRef`] 归一为本类型；
/// runtime 在挂载时按它校验并绑定元素。字段保持公开只因为宏展开与 runtime
/// 需要构造它；应用不应把本类型当作可比较的节点身份，元素身份只经
/// `ElementRef` 的能力读取。
#[doc(hidden)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ElementRefId {
    /// 所属 runtime 的身份。
    pub runtime: u32,
    /// ref 槽位。
    pub slot: u32,
    /// ref 槽位代际；槽位复用后旧句柄不再命中。
    pub generation: u32,
}

/// 元素引用数据位置接受的值：实现了该 trait 的句柄可以绑定到 `ref`。
///
/// `ElementRef` 在 runtime crate 中实现它；其他类型不能伪造元素引用。
#[diagnostic::on_unimplemented(
    message = "`ref` expects an `ElementRef` created in component setup",
    label = "this value is not an element reference",
    note = "create one with `element_ref()` in component setup and bind it with a `ref` attribute in `view!`"
)]
pub trait IntoElementRef {
    /// 把引用句柄归一为视图计划中的来源身份。
    fn into_element_ref(self) -> ElementRefId;
}

impl IntoElementRef for ElementRefId {
    fn into_element_ref(self) -> ElementRefId {
        self
    }
}

/// 一次挂载的节点列表；runtime 按顺序展开，并把 `Children`/`Factory` 槽
/// 拼接进它们所在的位置。
pub struct MountPlan {
    nodes: Vec<PlanNode>,
}

impl MountPlan {
    /// 由顶层节点构造计划；顺序即挂载顺序，空计划挂载零个节点。
    pub fn new(nodes: Vec<PlanNode>) -> Self {
        Self { nodes }
    }

    /// 计划的顶层节点；runtime 在挂载时展开。
    #[doc(hidden)]
    pub fn into_nodes(self) -> Vec<PlanNode> {
        self.nodes
    }

    /// 给顶层节点加上一张表。
    fn with_sheet(self, sheet: SheetRef, push: fn(&mut ComposeInput, SheetRef)) -> Self {
        Self {
            nodes: self
                .nodes
                .into_iter()
                .map(|node| node.with_sheet(sheet, push))
                .collect(),
        }
    }
}

/// 计划中的单个节点槽。
pub enum PlanNode {
    /// 文本叶子；读源失败时保留最后一次已提交文本并报告 fault。
    Text(Read<String>),
    /// 一次性 children 槽（组件的 `children` prop）；挂载时展开一次。
    Children(Children),
    /// 可重复运行的结构 factory 槽；挂载该计划时展开一次，factory 本身可被
    /// 结构刷新再次调用。
    Factory(ChildrenFactory),
    /// intrinsic 元素。
    Element(ElementPlan),
    /// 组件：运行 setup 并挂载返回的计划。
    Component(ComponentPlan),
    /// 条件分支。
    Show(ShowPlan),
    /// 行列表。
    For(ForPlan),
}

impl PlanNode {
    /// 宏专用：给节点加上 `css!` 作用域表；它落在 components 原点。
    #[doc(hidden)]
    pub fn in_scope(self, scope: &'static Sheet) -> Self {
        self.with_sheet(SheetRef::new(scope), ComposeInput::push_scope)
    }

    /// 宏专用：给节点加上调用方 class 表；它落在 utilities 原点。
    #[doc(hidden)]
    pub fn with_caller_sheet(self, sheet: &'static Sheet) -> Self {
        self.with_sheet(SheetRef::new(sheet), ComposeInput::push_caller)
    }

    /// 元素节点把表追加到自己的 compose 输入。组件、`Show`、`For` 与 factory
    /// 节点把它传给它们产出的顶层节点：子组件的根元素属于父作用域，子组件
    /// 内部的元素不属于。文本与 children 槽的内容由创建它们的 `view!` 负责，
    /// 这里不再追加。
    fn with_sheet(self, sheet: SheetRef, push: fn(&mut ComposeInput, SheetRef)) -> Self {
        match self {
            Self::Element(mut element) => {
                push(&mut element.compose, sheet);
                Self::Element(element)
            }
            Self::Component(plan) => Self::Component(ComponentPlan {
                label: plan.label,
                mount: Box::new(move || (plan.mount)().map(|plan| plan.with_sheet(sheet, push))),
            }),
            Self::Show(plan) => Self::Show(ShowPlan {
                when: plan.when,
                then: plan.then.with_sheet(sheet, push),
                fallback: plan.fallback.map(|factory| factory.with_sheet(sheet, push)),
            }),
            Self::For(plan) => Self::For(ForPlan {
                store: plan.store,
                rows: plan.rows,
                driver: Rc::new(ScopedForDriver {
                    inner: plan.driver,
                    sheet,
                    push,
                }),
                row_height: plan.row_height,
            }),
            Self::Factory(factory) => Self::Factory(factory.with_sheet(sheet, push)),
            other => other,
        }
    }
}

/// 一个 intrinsic 元素的展开结果：标签、属性、class 声明、inline 样式、
/// compose 输入与子节点。
///
/// `intrinsic` 是宏按词汇登记解析出的类型化身份；直接构造时按名称解析，
/// 未登记的名称保留字符串标签但不产生类型化身份。属性同理：`AttrKey`
/// 让运行时不再按名称字符串判断语义键。
pub struct ElementPlan {
    #[doc(hidden)]
    pub tag: &'static str,
    #[doc(hidden)]
    pub intrinsic: Option<Intrinsic>,
    /// 绑定到这个元素的引用来源；空表示元素不暴露引用。
    ///
    /// 一个元素可以绑定多个引用：部件与调用方各自的能力句柄都指向同一个
    /// 元素，卸载时逐个解除。
    #[doc(hidden)]
    pub element_refs: Vec<ElementRefId>,
    #[doc(hidden)]
    pub attrs: Vec<Attr>,
    #[doc(hidden)]
    pub class_styles: ClassList,
    #[doc(hidden)]
    pub inline_styles: Vec<InlineStyle>,
    /// compose 阶段的输入：作用域表与调用方 class 表。
    #[doc(hidden)]
    pub compose: ComposeInput,
    #[doc(hidden)]
    pub children: Vec<PlanNode>,
}

/// 一条 inline `style:` 声明的类型化读源。
pub enum StyleSlot {
    /// 颜色读源；`style_background`、`style_color` 与 `style_border_color`
    /// 产出它。
    Color(Read<Color>),
    /// 长度读源；`style_width`、`style_height`、`style_max_width` 与
    /// `style_max_height` 产出它。
    Length(Read<Length>),
    /// 透明度读源；`style_opacity` 产出它。
    Opacity(Read<Opacity>),
}

/// `ElementPlan` 里的一条 inline 声明。
pub struct InlineStyle {
    #[doc(hidden)]
    pub property: Property,
    #[doc(hidden)]
    pub slot: StyleSlot,
}

/// `style:background` 的类型化值。
pub fn style_background(value: impl Into<Read<Color>>) -> InlineStyle {
    InlineStyle {
        property: Property::Background,
        slot: StyleSlot::Color(value.into()),
    }
}

/// `style:color` 的类型化值。
pub fn style_color(value: impl Into<Read<Color>>) -> InlineStyle {
    InlineStyle {
        property: Property::TextColor,
        slot: StyleSlot::Color(value.into()),
    }
}

/// `style:border-color` 的类型化值。
pub fn style_border_color(value: impl Into<Read<Color>>) -> InlineStyle {
    InlineStyle {
        property: Property::BorderColor,
        slot: StyleSlot::Color(value.into()),
    }
}

/// `style:opacity` 的类型化值。
pub fn style_opacity(value: impl Into<Read<Opacity>>) -> InlineStyle {
    InlineStyle {
        property: Property::Opacity,
        slot: StyleSlot::Opacity(value.into()),
    }
}

/// `style:width` 的类型化值。
pub fn style_width(value: impl Into<Read<Length>>) -> InlineStyle {
    InlineStyle {
        property: Property::Width,
        slot: StyleSlot::Length(value.into()),
    }
}

/// `style:height` 的类型化值。
pub fn style_height(value: impl Into<Read<Length>>) -> InlineStyle {
    InlineStyle {
        property: Property::Height,
        slot: StyleSlot::Length(value.into()),
    }
}

/// `style:max-width` 的类型化值。
pub fn style_max_width(value: impl Into<Read<Length>>) -> InlineStyle {
    InlineStyle {
        property: Property::MaxWidth,
        slot: StyleSlot::Length(value.into()),
    }
}

/// `style:max-height` 的类型化值。
pub fn style_max_height(value: impl Into<Read<Length>>) -> InlineStyle {
    InlineStyle {
        property: Property::MaxHeight,
        slot: StyleSlot::Length(value.into()),
    }
}

/// 组件的挂载入口。
///
/// `label` 是组件名，用于 setup 计数与错误报告；`mount` 在组件 owner 下以
/// `Phase::Setup` 运行一次，返回的计划在组件位置展开。
pub struct ComponentPlan {
    #[doc(hidden)]
    pub label: &'static str,
    #[doc(hidden)]
    pub mount: Box<dyn FnOnce() -> MountResult<MountPlan>>,
}

/// `Show` 的展开计划。
///
/// `when` 为真时运行 `then`，为假时运行 `fallback`；没有 `fallback` 时假
/// 分支挂载空内容。读取失败不伪造假分支：保留当前分支、记录 fault，并在
/// 下一次刷新重试。分支切换先完整挂载并预刷新新分支，成功后才释放旧分支。
pub struct ShowPlan {
    #[doc(hidden)]
    pub when: Read<bool>,
    #[doc(hidden)]
    pub then: ChildrenFactory,
    #[doc(hidden)]
    pub fallback: Option<ChildrenFactory>,
}

/// `For` 的行集来源：显式读源，或跟随 Store 当前投影的 `Rows`。
#[doc(hidden)]
pub enum ForRows {
    Read(Read<RowSet>),
    Projection(FilterId),
}

/// `For` 的唯一数据入口：行 Store 与行集来源。
///
/// `ForSource::new` 接受任意 `Read<RowSet>`（Signal/Memo/Once/Static）；
/// [`Rows<R, F>`] 自带 store，经 `From` 转为跟随投影的来源，无需安装 runtime。
pub struct ForSource<R: Row> {
    store: ModelStore<R>,
    rows: ForRows,
}

impl<R: Row> ForSource<R> {
    /// 用行 Store 与行集读源构造来源；`store` 必须与读源产出的 `RowSet`
    /// 同属一个 Store，否则挂载报 [`crate::MountError::WrongStore`]。
    pub fn new(store: ModelStore<R>, rows: impl Into<Read<RowSet>>) -> Self {
        Self {
            store,
            rows: ForRows::Read(rows.into()),
        }
    }
}

impl<R: Row, F: FilterSpec<R>> From<Rows<R, F>> for ForSource<R> {
    fn from(rows: Rows<R, F>) -> Self {
        Self {
            store: rows.store(),
            rows: ForRows::Projection(rows.filter()),
        }
    }
}

/// 一个已解析行的挂载快照：`id()` 是行身份，`key()` 是业务键，`get()` 是行数据。
///
/// 快照不随后续 Store 写入变化；行字段的响应式读取句柄由 runtime 的
/// `RowField` 扩展 trait 提供，行内字段更新不需要重新挂载。
#[derive(Clone)]
pub struct RowView<R: Row> {
    id: RowId,
    store: ModelStore<R>,
    snapshot: R,
}

impl<R: Row> RowView<R> {
    pub(crate) fn new(id: RowId, store: ModelStore<R>, snapshot: R) -> Self {
        Self {
            id,
            store,
            snapshot,
        }
    }

    /// 行身份；删除后以同一业务键重建行会得到新身份。
    pub const fn id(&self) -> RowId {
        self.id
    }

    /// 业务键；由行的 [`Row::key`] 得到，只在所属 Store 内有意义。
    pub fn key(&self) -> R::Key {
        self.snapshot.key()
    }

    /// 解析时的行快照；不随后续 Store 写入变化，行字段更新不会让它重挂载。
    pub fn get(&self) -> &R {
        &self.snapshot
    }

    /// 行 Store 句柄；runtime 的 `RowField` 扩展 trait 用它构造字段句柄。
    #[doc(hidden)]
    pub fn row_store(&self) -> ModelStore<R> {
        self.store.clone()
    }
}

/// `store` 属性可接受的行 Store：`ModelStore<R>` 自身，或应用对它的封装。
pub trait ForStore {
    /// 该 Store 包装的行类型。
    type Row: Row;

    /// 把行集读源绑定到这个 Store；`store` 属性经此入口构造
    /// [`ForSource`]。
    fn for_source(&self, rows: impl Into<Read<RowSet>>) -> ForSource<Self::Row>;
}

impl<R: Row> ForStore for ModelStore<R> {
    type Row = R;

    fn for_source(&self, rows: impl Into<Read<RowSet>>) -> ForSource<R> {
        ForSource::new(self.clone(), rows)
    }
}

/// `For` 的输入：`ForSource` 本身，或自带 store 的 [`Rows`]。
///
/// 裸 `RowSet`/`Memo<RowSet>` 不会实现本 trait，因此必须配 `store` 属性。
#[diagnostic::on_unimplemented(
    message = "`For` needs a store to resolve row data",
    label = "this row source has no Store handle",
    note = "pass the `store` attribute alongside `each`, or use a `Rows` source that carries its Store"
)]
pub trait IntoForSource {
    /// 行集的行类型。
    type Row: Row;

    /// 消费来源并归一为 [`ForSource`]；`Rows` 自带 Store，裸行集不会实现
    /// 本 trait。
    fn into_for_source(self) -> ForSource<Self::Row>;
}

impl<R: Row> IntoForSource for ForSource<R> {
    type Row = R;

    fn into_for_source(self) -> ForSource<R> {
        self
    }
}

impl<R: Row, F: FilterSpec<R>> IntoForSource for Rows<R, F> {
    type Row = R;

    fn into_for_source(self) -> ForSource<R> {
        self.into()
    }
}

/// 泛型 `For`：行集来源 + 业务键选择 + 行 factory + 可选统一行高。
///
/// 键选择器接收已解析的行快照；投影变化时会重跑，因此必须是纯函数。
/// 挂载时被擦除为 [`ForPlan`]；`R`/`K` 只存在于驱动对象内部。
pub struct For<R: Row, K: RowKey> {
    source: ForSource<R>,
    key: Rc<dyn Fn(&R) -> K>,
    item: Rc<dyn Fn(RowView<R>) -> MountResult<MountPlan>>,
    row_height: Option<Length>,
}

impl<R: Row, K: RowKey> For<R, K> {
    /// 由行集来源、业务键选择器与行 factory 构造列表。
    ///
    /// 键选择器接收已解析的行快照，投影变化时会重跑，因此必须是纯函数且
    /// 键在行集内唯一；重复键在挂载任何行之前以
    /// [`crate::MountError::DuplicateKey`] 拒绝。行 factory 返回的 `Err` 与
    /// panic 分别成为 `FactoryFailed`/`FactoryPanicked`，旧行映射保留。
    pub fn new(
        source: impl IntoForSource<Row = R>,
        key: impl Fn(&R) -> K + 'static,
        item: impl Fn(RowView<R>) -> MountResult<MountPlan> + 'static,
    ) -> Self {
        Self {
            source: source.into_for_source(),
            key: Rc::new(key),
            item: Rc::new(item),
            row_height: None,
        }
    }

    /// 窗口化 For 的统一行高；`None` 保持全量挂载（ADR-0010）。
    pub fn row_height(mut self, height: Length) -> Self {
        self.row_height = Some(height);
        self
    }

    fn into_plan(self) -> ForPlan {
        let Self {
            source,
            key,
            item,
            row_height,
        } = self;
        let store = source.store.clone();
        let store_id = store.id();
        let driver: Rc<dyn ForDriver> = Rc::new(TypedForDriver { store, key, item });
        ForPlan {
            store: store_id,
            rows: source.rows,
            driver,
            row_height,
        }
    }
}

impl<R: Row, K: RowKey> IntoNode for For<R, K> {
    fn into_node(self) -> PlanNode {
        PlanNode::For(self.into_plan())
    }
}

/// 擦除后的 `For` 计划；runtime 只保存它，不接触 `R`/`K`。
pub struct ForPlan {
    #[doc(hidden)]
    pub store: StoreId,
    #[doc(hidden)]
    pub rows: ForRows,
    #[doc(hidden)]
    pub driver: Rc<dyn ForDriver>,
    #[doc(hidden)]
    pub row_height: Option<Length>,
}

/// 行的 store 归属；行身份本身已在同一 runtime 内全局唯一。
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErasedStore {
    pub store: StoreId,
}

/// 交给驱动的行挂载请求；`row` 是拥有所有权的行快照。
#[doc(hidden)]
pub struct ErasedRowView {
    pub id: RowId,
    pub store: ErasedStore,
    pub row: Rc<dyn Any>,
}

/// 唯一持有 `R`/`K` 的边界：键映射、行快照与行 factory 全在 typed driver 内。
#[doc(hidden)]
pub trait ForDriver {
    fn row_snapshot(&self, id: RowId) -> Option<Rc<dyn Any>>;

    /// 行是否仍存活；静态快照可能早于删除。
    fn row_live(&self, id: RowId) -> bool;

    fn key_hash(&self, id: RowId) -> Option<u64>;

    fn key_eq(&self, a: RowId, b: RowId) -> bool;

    fn projection_rowset(&self, filter: FilterId) -> Result<RowSet, StoreError>;

    /// 类型擦除读取器；For 挂载时注册到 runtime，供行字段读取。
    fn store_reader(&self) -> StoreReader;

    /// 提交观察者安装入口；runtime 在挂载时提供记录 `PendingChanges` 的回调。
    fn commit_hook(&self) -> Rc<dyn StoreCommitHook>;

    fn mount_row(&self, view: ErasedRowView) -> MountResult<MountPlan>;
}

/// 给行 factory 产出的顶层节点加上一张表的驱动包装。
struct ScopedForDriver {
    inner: Rc<dyn ForDriver>,
    sheet: SheetRef,
    push: fn(&mut ComposeInput, SheetRef),
}

impl ForDriver for ScopedForDriver {
    fn row_snapshot(&self, id: RowId) -> Option<Rc<dyn Any>> {
        self.inner.row_snapshot(id)
    }

    fn row_live(&self, id: RowId) -> bool {
        self.inner.row_live(id)
    }

    fn key_hash(&self, id: RowId) -> Option<u64> {
        self.inner.key_hash(id)
    }

    fn key_eq(&self, a: RowId, b: RowId) -> bool {
        self.inner.key_eq(a, b)
    }

    fn projection_rowset(&self, filter: FilterId) -> Result<RowSet, StoreError> {
        self.inner.projection_rowset(filter)
    }

    fn store_reader(&self) -> StoreReader {
        self.inner.store_reader()
    }

    fn commit_hook(&self) -> Rc<dyn StoreCommitHook> {
        self.inner.commit_hook()
    }

    fn mount_row(&self, view: ErasedRowView) -> MountResult<MountPlan> {
        self.inner
            .mount_row(view)
            .map(|plan| plan.with_sheet(self.sheet, self.push))
    }
}

/// 提交观察者的安装 seam：view 拥有 `ModelStore` 句柄，runtime 提供回调。
#[doc(hidden)]
pub trait StoreCommitHook {
    fn set_commit_observer(&self, key: u32, observer: Option<CommitObserver>);
}

struct TypedStoreHook<R: Row> {
    store: ModelStore<R>,
}

impl<R: Row> StoreCommitHook for TypedStoreHook<R> {
    fn set_commit_observer(&self, key: u32, observer: Option<CommitObserver>) {
        self.store.set_commit_observer(key, observer);
    }
}

/// 类型擦除的字段读取器；由 `For` 驱动建立，runtime 登记后按 `StoreId` 读取。
///
/// 读取器只持弱引用：最后一个 Store 句柄释放后，读取按行不存在返回 `None`，
/// runtime 据 `is_live` 回收条目；schema 字段集合不随行数据释放，因此仍可
/// 区分未注册字段。
type ErasedFieldRead = Rc<dyn Fn(RowId, FieldId) -> Option<Box<dyn Any>>>;

#[doc(hidden)]
#[derive(Clone)]
pub struct StoreReader {
    read: ErasedFieldRead,
    alive: Rc<dyn Fn() -> bool>,
    pub field_ids: Rc<[FieldId]>,
}

impl StoreReader {
    pub fn of<R: Row>(store: ModelStore<R>) -> Self {
        Self {
            read: Rc::from(store.weak_reader()),
            alive: Rc::from(store.weak_liveness()),
            field_ids: store.field_ids().into(),
        }
    }

    /// Store 的最后一个句柄是否仍存活；释放后读取器条目可以回收。
    pub fn is_live(&self) -> bool {
        (self.alive)()
    }

    /// 按行身份与字段读取；行或字段不存在时返回 `None`。
    pub fn read(&self, row: RowId, field: FieldId) -> Option<Box<dyn Any>> {
        (self.read)(row, field)
    }

    /// 读取器的诊断字节估算：两个类型擦除闭包 + schema 字段表。
    pub fn memory_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.field_ids.len() * std::mem::size_of::<FieldId>()
            + 4 * std::mem::size_of::<usize>()
    }
}

struct TypedForDriver<R: Row, K: RowKey> {
    store: ModelStore<R>,
    key: Rc<dyn Fn(&R) -> K>,
    item: Rc<dyn Fn(RowView<R>) -> MountResult<MountPlan>>,
}

impl<R: Row, K: RowKey> ForDriver for TypedForDriver<R, K> {
    fn row_snapshot(&self, id: RowId) -> Option<Rc<dyn Any>> {
        self.store.get(id).map(|row| Rc::new(row) as Rc<dyn Any>)
    }

    fn row_live(&self, id: RowId) -> bool {
        self.store.contains(id)
    }

    /// 先克隆行再运行用户选择器，避免在 Store 的 `RefCell` 借用内重入读取。
    fn key_hash(&self, id: RowId) -> Option<u64> {
        let row = self.store.get(id)?;
        let mut hasher = DefaultHasher::new();
        (self.key)(&row).hash(&mut hasher);
        Some(hasher.finish())
    }

    fn key_eq(&self, a: RowId, b: RowId) -> bool {
        let (Some(a), Some(b)) = (self.store.get(a), self.store.get(b)) else {
            return false;
        };
        (self.key)(&a) == (self.key)(&b)
    }

    fn projection_rowset(&self, filter: FilterId) -> Result<RowSet, StoreError> {
        self.store.rowset_from_filter(filter)
    }

    fn store_reader(&self) -> StoreReader {
        StoreReader::of(self.store.clone())
    }

    fn commit_hook(&self) -> Rc<dyn StoreCommitHook> {
        Rc::new(TypedStoreHook {
            store: self.store.clone(),
        })
    }

    fn mount_row(&self, view: ErasedRowView) -> MountResult<MountPlan> {
        debug_assert_eq!(
            view.store.store,
            self.store.id(),
            "a For driver only mounts rows from its own store"
        );
        let row = view
            .row
            .downcast::<R>()
            .expect("a For driver only receives its own row type");
        let snapshot = Rc::try_unwrap(row).unwrap_or_else(|row| (*row).clone());
        (self.item)(RowView::new(view.id, self.store.clone(), snapshot))
    }
}

/// 组件的 children prop：一次性挂载闭包。
///
/// 与 [`ChildrenFactory`] 不同，它只运行一次；需要在结构刷新中重复运行的
/// 槽使用 factory。
pub struct Children {
    mount: Box<dyn FnOnce() -> MountResult<MountPlan>>,
}

impl Children {
    #[doc(hidden)]
    pub fn mount(self) -> MountResult<MountPlan> {
        (self.mount)()
    }
}

impl<F> From<F> for Children
where
    F: FnOnce() -> MountResult<MountPlan> + 'static,
{
    fn from(mount: F) -> Self {
        Self {
            mount: Box::new(mount),
        }
    }
}

/// 可重复运行的结构 factory；`Show` 的分支与 factory 槽用它。
///
/// 分支重新选中或该槽随结构重新挂载时再次调用；返回 `Err` 或 panic 时
/// 拟议内容不提交，已挂载的旧内容保留。
pub struct ChildrenFactory {
    mount: Box<dyn Fn() -> MountResult<MountPlan>>,
}

impl ChildrenFactory {
    #[doc(hidden)]
    pub fn mount(&self) -> MountResult<MountPlan> {
        (self.mount)()
    }

    /// 给 factory 产出的顶层节点加上一张表。
    fn with_sheet(self, sheet: SheetRef, push: fn(&mut ComposeInput, SheetRef)) -> Self {
        let mount = self.mount;
        Self {
            mount: Box::new(move || mount().map(|plan| plan.with_sheet(sheet, push))),
        }
    }
}

impl<F> From<F> for ChildrenFactory
where
    F: Fn() -> MountResult<MountPlan> + 'static,
{
    fn from(mount: F) -> Self {
        Self {
            mount: Box::new(mount),
        }
    }
}

/// 一条数据属性值：文本或布尔，二者共用 [`Read`] 的读取与失败契约。
pub enum AttrValue {
    /// 文本属性值；读取失败时保留最后已提交值。
    Text(Read<String>),
    /// 布尔属性值；对应 `disabled` 与 `checked` 等数据键。
    Bool(Read<bool>),
}

/// 语义属性的类型化值。
///
/// 值形状与语义键一一对应：角色只接受封闭的 [`Role`]，三态状态只接受
/// 布尔值，名称、方向、层级与值范围只接受文本，关系只接受元素引用。
/// 语义值只投影进呈现快照的 `SnapshotSemantics`，不进入属性列表。
pub enum SemanticsValue {
    /// 封闭语义角色。
    Role(Read<Role>),
    /// 文本语义：名称、方向、层级与值范围。
    Text(Read<String>),
    /// 三态布尔状态：`pressed`、`selected`、`expanded` 等。
    Bool(Read<bool>),
    /// 关系语义目标：元素引用身份。
    Relation(ElementRefId),
}

impl SemanticsValue {
    /// 该值形状是否适配语义键。
    ///
    /// 数据键与形状不匹配的语义键都返回 `false`；挂载时据此拒绝错误的
    /// 手工组合，而不是静默丢弃值。
    pub fn matches_key(&self, key: AttrKey) -> bool {
        match self {
            Self::Role(_) => key == AttrKey::Role,
            Self::Text(_) => matches!(
                key,
                AttrKey::Label
                    | AttrKey::Orientation
                    | AttrKey::Level
                    | AttrKey::ValueMin
                    | AttrKey::ValueMax
                    | AttrKey::ValueStep
                    | AttrKey::ColumnIndex
                    | AttrKey::ColumnCount
                    | AttrKey::Sort
            ),
            Self::Bool(_) => matches!(
                key,
                AttrKey::Pressed
                    | AttrKey::Highlighted
                    | AttrKey::Indeterminate
                    | AttrKey::Selected
                    | AttrKey::MultiSelectable
                    | AttrKey::Expanded
                    | AttrKey::ReadOnly
                    | AttrKey::Required
                    | AttrKey::Invalid
                    | AttrKey::Modal
            ),
            Self::Relation(_) => matches!(
                key,
                AttrKey::LabelledBy
                    | AttrKey::DescribedBy
                    | AttrKey::Controls
                    | AttrKey::ActiveDescendant
                    | AttrKey::Anchor
            ),
        }
    }
}

/// 关系数据位置接受的值：元素引用。
///
/// `ElementRef` 在 runtime crate 中实现本 trait；引用在挂载时校验、在快照
/// 构建时解析成同一棵树里的已提交 `NodeId`，不存在按 label、id、兄弟或
/// 位置回退的路径。
#[diagnostic::on_unimplemented(
    message = "relation attributes expect an `ElementRef`",
    label = "this value is not an element reference",
    note = "create one with `element_ref()` in component setup, bind it with a `ref` attribute, and pass the same handle; string ids are not element identity"
)]
pub trait IntoRelationTarget {
    /// 把关系数据位置归一为元素引用身份。
    fn into_relation_target(self) -> ElementRefId;
}

impl IntoRelationTarget for ElementRefId {
    fn into_relation_target(self) -> ElementRefId {
        self
    }
}

/// 一条类型化关系语义；`key` 必须是关系键，否则挂载被拒绝。
///
/// 宏把 `labelled-by`、`described-by`、`controls`、`active-descendant` 与
/// `anchor` 降为本构造器；目标必须是 `ref={handle}` 绑定的 `ElementRef`。
pub fn semantic_relation(key: AttrKey, target: impl IntoRelationTarget) -> Attr {
    Attr::Semantics {
        key,
        value: SemanticsValue::Relation(target.into_relation_target()),
    }
}

/// 元素的一条属性槽：数据属性、类型化语义或事件处理器。
pub enum Attr {
    /// 带名字的数据属性。
    ///
    /// 语义键不能用本变体：挂载会以显式错误拒绝，要求改用
    /// [`semantic_role`]、[`semantic_label`]、[`semantic_state`]、
    /// [`semantic_text`] 或 [`semantic_relation`]。
    Value {
        /// 属性名；宏在展开期校验，直接构造时不校验。
        name: &'static str,
        /// 词汇登记中的属性键；未登记名称不产生类型化身份。
        key: Option<AttrKey>,
        /// 属性值的读源。
        value: AttrValue,
    },
    /// 一条类型化语义属性；`value` 的值形状必须适配 `key`。
    Semantics {
        /// 语义属性键。
        key: AttrKey,
        /// 类型化语义值。
        value: SemanticsValue,
    },
    /// 该事件种类唯一的处理器槽；同一元素重复声明同类事件在挂载时被
    /// 拒绝。
    Event(Event),
}

/// `role` 数据位置接受的值：静态 [`Role`] 或角色读源。
///
/// 字符串不再是角色来源；登记字面量在宏展开期校验，动态值直接以
/// [`Role`] 进入绑定，不经过名称字符串。
#[diagnostic::on_unimplemented(
    message = "`role` expects a typed `Role` value or a read source of `Role`",
    label = "string and other non-`Role` sources are not accepted",
    note = "write a registered role literal such as `role=\"dialog\"`, or pass `Role::Dialog`, `once(Role::Dialog)` or a `Signal<Role>`"
)]
pub trait IntoRoleRead {
    /// 把角色数据位置归一为 [`Read<Role>`]。
    fn into_role_read(self) -> Read<Role>;
}

impl IntoRoleRead for Role {
    fn into_role_read(self) -> Read<Role> {
        Read::Static(self)
    }
}

impl IntoRoleRead for Read<Role> {
    fn into_role_read(self) -> Read<Role> {
        self
    }
}

/// 三态状态数据位置接受的值：布尔读源。
///
/// 裸 `bool` 字面量由宏包成 `once(...)`；手工计划需要显式写 `once(true)`
/// 或传 `Signal<bool>`/`Memo<bool>` 句柄。
#[diagnostic::on_unimplemented(
    message = "semantic state attributes expect a bool value or a read source of `bool`",
    label = "this value is not a bool source",
    note = "write `true`/`false`, `once(true)`, or a `Signal<bool>`/`Memo<bool>` handle"
)]
pub trait IntoStateRead {
    /// 把三态状态数据位置归一为 [`Read<bool>`]。
    fn into_state_read(self) -> Read<bool>;
}

impl IntoStateRead for Read<bool> {
    fn into_state_read(self) -> Read<bool> {
        self
    }
}

/// 一条类型化角色语义。
///
/// 宏把登记过的 `role="..."` 字面量降为本构造器；直接构造计划时同样使用
/// 它，`Role` 之外的来源不能通过类型检查。
pub fn semantic_role(value: impl IntoRoleRead) -> Attr {
    Attr::Semantics {
        key: AttrKey::Role,
        value: SemanticsValue::Role(value.into_role_read()),
    }
}

/// 一条类型化名称语义；`label` 与旧名 `aria:label` 都落到这里。
pub fn semantic_label(value: impl IntoText) -> Attr {
    Attr::Semantics {
        key: AttrKey::Label,
        value: SemanticsValue::Text(value.into_text()),
    }
}

/// 一条类型化三态状态；`key` 必须是状态键，否则挂载被拒绝。
///
/// 宏把 `pressed`、`selected`、`expanded`、`read-only`、`required` 与
/// `invalid`（以及旧名 `aria:pressed`）降为本构造器。
pub fn semantic_state(key: AttrKey, value: impl IntoStateRead) -> Attr {
    Attr::Semantics {
        key,
        value: SemanticsValue::Bool(value.into_state_read()),
    }
}

/// 一条类型化文本语义：名称、方向、层级与值范围；`key` 必须是文本语义键，
/// 否则挂载被拒绝。关系键只接受元素引用，使用 [`semantic_relation`]。
pub fn semantic_text(key: AttrKey, value: impl IntoText) -> Attr {
    Attr::Semantics {
        key,
        value: SemanticsValue::Text(value.into_text()),
    }
}

/// 由 `&'static str` 构造静态文本节点；没有依赖，也不随任何读源更新。
pub fn text_static(value: &'static str) -> PlanNode {
    PlanNode::Text(Read::Static(value.to_owned()))
}

/// 把子节点位置的表达式值归一为 [`PlanNode`]；文本、读源、children 与
/// factory 各有对应实现。
pub fn child(value: impl IntoNode) -> PlanNode {
    value.into_node()
}

/// 子节点位置的归一契约；[`child`] 用它把表达式变成计划节点。
pub trait IntoNode {
    /// 消费该值并生成计划节点。
    fn into_node(self) -> PlanNode;
}

impl IntoNode for &'static str {
    fn into_node(self) -> PlanNode {
        PlanNode::Text(self.into_text())
    }
}

impl IntoNode for Read<String> {
    fn into_node(self) -> PlanNode {
        PlanNode::Text(self.into_text())
    }
}

impl IntoNode for Children {
    fn into_node(self) -> PlanNode {
        PlanNode::Children(self)
    }
}

impl IntoNode for ChildrenFactory {
    fn into_node(self) -> PlanNode {
        PlanNode::Factory(self)
    }
}

/// 构造一条数据属性；`name` 是属性名，`value` 经 [`IntoAttr`] 归一为文本
/// 或布尔读源。登记过的名称同时携带类型化属性键。
///
/// 语义键（`role`、`label`、状态、方向、层级、值范围与关系）不能经本函数
/// 进入计划；挂载会拒绝，要求改用 [`semantic_role`]、[`semantic_label`]、
/// [`semantic_state`]、[`semantic_text`] 或 [`semantic_relation`]。
pub fn attr(name: &'static str, value: impl IntoAttr) -> Attr {
    Attr::Value {
        name,
        key: AttrKey::from_name(name).ok(),
        value: value.into_attr(),
    }
}

/// 构造一条 `data-*` 属性；键来自封闭词表。
///
/// 部件用它发布变体与结构信息（slot、variant、size…），class 的
/// `data-[<键>=<值>]` 条件读取同一份已提交属性。值接受文本或布尔读源。
pub fn data_attr(key: DataKey, value: impl IntoAttr) -> Attr {
    Attr::Value {
        name: key.name(),
        key: None,
        value: value.into_attr(),
    }
}

/// 宏专用：构造一条带词汇登记身份的数据属性；`name` 保留源码拼写，`key`
/// 是宏展开期解析出的类型化属性键。语义键走独立的类型化构造器。
#[doc(hidden)]
pub fn keyed_attr(name: &'static str, key: AttrKey, value: impl IntoAttr) -> Attr {
    Attr::Value {
        name,
        key: Some(key),
        value: value.into_attr(),
    }
}

/// 构造不带 class 声明与 inline 样式的 intrinsic 元素；
/// [`styled_element`] 用于携带类型化样式。
///
/// `tag` 是 intrinsic 标签名；直接构造绕过宏的展开期校验，未登记名称的
/// 类型化身份为 `None`。
pub fn element(tag: &'static str, attrs: Vec<Attr>, children: Vec<PlanNode>) -> PlanNode {
    element_at(
        tag,
        Vec::new(),
        attrs,
        ClassList::empty(),
        Vec::new(),
        children,
    )
}

/// 构造带元素引用的 intrinsic 元素。
///
/// `element_ref` 必须是组件 setup 创建的 [`crate::IntoElementRef`] 句柄；
/// 挂载时绑定到本元素，元素卸载或替换时失效。直接构造计划时使用本入口
/// 绑定引用；`view!` 的 `ref={handle}` 展开为它。
pub fn element_with_ref(
    tag: &'static str,
    element_ref: impl IntoElementRef,
    attrs: Vec<Attr>,
    children: Vec<PlanNode>,
) -> PlanNode {
    element_at(
        tag,
        vec![element_ref.into_element_ref()],
        attrs,
        ClassList::empty(),
        Vec::new(),
        children,
    )
}

/// 带 type-safe 样式的元素；class 声明来自展开期，inline 声明来自 `style:` 属性。
pub fn styled_element(
    tag: &'static str,
    attrs: Vec<Attr>,
    class_styles: impl Into<ClassList>,
    inline_styles: Vec<InlineStyle>,
    children: Vec<PlanNode>,
) -> PlanNode {
    element_at(
        tag,
        Vec::new(),
        attrs,
        class_styles.into(),
        inline_styles,
        children,
    )
}

/// 带 type-safe 样式与元素引用的元素。
pub fn styled_element_with_ref(
    tag: &'static str,
    element_ref: impl IntoElementRef,
    attrs: Vec<Attr>,
    class_styles: impl Into<ClassList>,
    inline_styles: Vec<InlineStyle>,
    children: Vec<PlanNode>,
) -> PlanNode {
    element_at(
        tag,
        vec![element_ref.into_element_ref()],
        attrs,
        class_styles.into(),
        inline_styles,
        children,
    )
}

fn element_at(
    tag: &'static str,
    element_refs: Vec<ElementRefId>,
    attrs: Vec<Attr>,
    class_styles: ClassList,
    inline_styles: Vec<InlineStyle>,
    children: Vec<PlanNode>,
) -> PlanNode {
    PlanNode::Element(ElementPlan {
        tag,
        intrinsic: Intrinsic::from_name(tag).ok(),
        element_refs,
        attrs,
        class_styles,
        inline_styles,
        compose: ComposeInput::new(),
        children,
    })
}

/// 宏专用：带词汇登记身份的 intrinsic 元素。
#[doc(hidden)]
pub fn intrinsic_element(
    intrinsic: Intrinsic,
    attrs: Vec<Attr>,
    children: Vec<PlanNode>,
) -> PlanNode {
    intrinsic_element_at(
        intrinsic,
        Vec::new(),
        attrs,
        ClassList::empty(),
        Vec::new(),
        children,
    )
}

/// 宏专用：带词汇登记身份与元素引用的 intrinsic 元素。
#[doc(hidden)]
pub fn intrinsic_element_with_ref(
    intrinsic: Intrinsic,
    element_ref: impl IntoElementRef,
    attrs: Vec<Attr>,
    children: Vec<PlanNode>,
) -> PlanNode {
    intrinsic_element_at(
        intrinsic,
        vec![element_ref.into_element_ref()],
        attrs,
        ClassList::empty(),
        Vec::new(),
        children,
    )
}

/// 宏专用：带词汇登记身份与类型化样式的 intrinsic 元素。
#[doc(hidden)]
pub fn intrinsic_styled_element(
    intrinsic: Intrinsic,
    attrs: Vec<Attr>,
    class_styles: impl Into<ClassList>,
    inline_styles: Vec<InlineStyle>,
    children: Vec<PlanNode>,
) -> PlanNode {
    intrinsic_element_at(
        intrinsic,
        Vec::new(),
        attrs,
        class_styles.into(),
        inline_styles,
        children,
    )
}

/// 宏专用：带词汇登记身份、元素引用与类型化样式的 intrinsic 元素。
#[doc(hidden)]
pub fn intrinsic_styled_element_with_ref(
    intrinsic: Intrinsic,
    element_ref: impl IntoElementRef,
    attrs: Vec<Attr>,
    class_styles: impl Into<ClassList>,
    inline_styles: Vec<InlineStyle>,
    children: Vec<PlanNode>,
) -> PlanNode {
    intrinsic_element_at(
        intrinsic,
        vec![element_ref.into_element_ref()],
        attrs,
        class_styles.into(),
        inline_styles,
        children,
    )
}

fn intrinsic_element_at(
    intrinsic: Intrinsic,
    element_refs: Vec<ElementRefId>,
    attrs: Vec<Attr>,
    class_styles: ClassList,
    inline_styles: Vec<InlineStyle>,
    children: Vec<PlanNode>,
) -> PlanNode {
    PlanNode::Element(ElementPlan {
        tag: intrinsic.name(),
        intrinsic: Some(intrinsic),
        element_refs,
        attrs,
        class_styles,
        inline_styles,
        compose: ComposeInput::new(),
        children,
    })
}

/// 构造组件节点；`label` 用于 setup 计数与错误报告，`mount` 在组件 owner
/// 下以 `Phase::Setup` 运行并返回子计划。
pub fn component(
    label: &'static str,
    mount: impl FnOnce() -> MountResult<MountPlan> + 'static,
) -> PlanNode {
    PlanNode::Component(ComponentPlan {
        label,
        mount: Box::new(mount),
    })
}

/// 构造条件分支；`when` 为真运行 `then`，否则运行 `fallback`（没有时为
/// 空白）。`then`/`fallback` 接受返回 [`MountPlan`] 的 factory，分支切换
/// 会重新运行它。
pub fn show(
    when: impl Into<Read<bool>>,
    then: impl Into<ChildrenFactory>,
    fallback: Option<ChildrenFactory>,
) -> PlanNode {
    PlanNode::Show(ShowPlan {
        when: when.into(),
        then: then.into(),
        fallback,
    })
}

/// 构造非窗口化列表：所有行同时挂载。
///
/// 键必须稳定且唯一，重复键在发布前以
/// [`crate::MountError::DuplicateKey`] 拒绝；大列表应使用
/// [`for_each_windowed`] 限制同时挂载的行数。
pub fn for_each<R: Row, K: RowKey>(
    source: impl IntoForSource<Row = R>,
    key: impl Fn(&R) -> K + 'static,
    item: impl Fn(RowView<R>) -> MountResult<MountPlan> + 'static,
) -> PlanNode {
    For::new(source, key, item).into_node()
}

/// 把 `store` 属性与 `each` 读源组合成唯一的 `For` 数据入口。
///
/// 只借用 Store，因此同一份 Store 句柄仍可在同一声明里的其他节点使用。
pub fn for_source<S: ForStore>(store: &S, rows: impl Into<Read<RowSet>>) -> ForSource<S::Row> {
    store.for_source(rows)
}

/// 窗口化 `For`：只挂载宿主声明的可见行窗口，行槽高由 `row_height` 声明。
///
/// 行高是每行的外层高度，父容器必须是零间距的纵向布局；For 用上下两个
/// spacer 保持 `总行数 × row_height` 的声明范围（ADR-0011）。
pub fn for_each_windowed<R: Row, K: RowKey>(
    source: impl IntoForSource<Row = R>,
    key: impl Fn(&R) -> K + 'static,
    row_height: Length,
    item: impl Fn(RowView<R>) -> MountResult<MountPlan> + 'static,
) -> PlanNode {
    For::new(source, key, item)
        .row_height(row_height)
        .into_node()
}

#[cfg(test)]
mod scope_tests {
    use super::*;
    use zenui_core::model::SchemaBuilder;

    static OUTER: Sheet = Sheet::scope(&["outer"]);
    static INNER: Sheet = Sheet::scope(&["inner"]);

    fn tokens() -> &'static Sheet {
        Sheet::interned_class_tokens(&["flex"])
    }

    fn element(tag: &'static str) -> PlanNode {
        super::element(tag, Vec::new(), Vec::new())
    }

    fn scopes(node: &PlanNode) -> Vec<&'static [&'static str]> {
        let PlanNode::Element(element) = node else {
            panic!("expected an element");
        };
        element
            .compose
            .scopes()
            .iter()
            .map(|sheet| sheet.sheet().hooks())
            .collect()
    }

    fn callers(node: &PlanNode) -> Vec<&'static [&'static str]> {
        let PlanNode::Element(element) = node else {
            panic!("expected an element");
        };
        element
            .compose
            .callers()
            .iter()
            .filter_map(|sheet| sheet.sheet().tokens())
            .collect()
    }

    fn roots(plan: MountPlan) -> Vec<PlanNode> {
        plan.into_nodes()
    }

    #[test]
    fn an_element_takes_the_scope_and_the_caller_sheet_into_its_compose_input() {
        let node = element("view").in_scope(&OUTER).with_caller_sheet(tokens());
        assert_eq!(scopes(&node), vec![&["outer"][..]]);
        assert_eq!(callers(&node), vec![&["flex"][..]]);
    }

    #[test]
    fn a_component_root_belongs_to_the_parent_scope_and_its_interior_does_not() {
        let child = component("Child", move || {
            Ok(MountPlan::new(vec![
                super::element("view", Vec::new(), vec![element("text")]).in_scope(&INNER),
                component("Grand", move || Ok(MountPlan::new(vec![element("text")]))),
            ]))
        });
        let PlanNode::Component(child) = child.in_scope(&OUTER) else {
            panic!("expected a component");
        };
        let mut nodes = roots((child.mount)().expect("child mounts"));

        // 子组件的根上两张作用域表都在 components 原点：子组件自己的在前，父组件
        // 的在后。级联键的其余部分相同时后写者胜，所以父作用域胜过子组件自己的
        // 作用域——调用方覆盖被调用方的默认值，与 utilities 覆盖 components 同理。
        assert_eq!(scopes(&nodes[0]), vec![&["inner"][..], &["outer"][..]]);
        let PlanNode::Element(root) = &nodes[0] else {
            panic!("expected an element");
        };
        let PlanNode::Element(interior) = &root.children[0] else {
            panic!("expected an element");
        };
        assert!(
            interior.compose.scopes().is_empty(),
            "子组件内部的元素不属于父作用域"
        );

        // 根本身是组件节点时，外层作用域沿根继续传给孙组件的根。
        let PlanNode::Component(grand) = nodes.remove(1) else {
            panic!("expected a component");
        };
        let grand = roots((grand.mount)().expect("grandchild mounts"));
        assert_eq!(scopes(&grand[0]), vec![&["outer"][..]]);
    }

    #[test]
    fn a_structural_root_carries_the_outer_scope_into_its_branch() {
        let branch = || Ok(MountPlan::new(vec![element("view")]));
        let node = show(Read::Static(true), branch, None);
        let PlanNode::Show(plan) = node.in_scope(&OUTER) else {
            panic!("expected a Show");
        };
        let then = roots(plan.then.mount().expect("branch"));
        assert_eq!(scopes(&then[0]), vec![&["outer"][..]]);

        let fallback = ChildrenFactory::from(branch);
        let node = show(
            Read::Static(true),
            || Ok(MountPlan::new(Vec::new())),
            Some(fallback),
        );
        let PlanNode::Show(plan) = node.in_scope(&OUTER) else {
            panic!("expected a Show");
        };
        let fallback = roots(plan.fallback.expect("fallback").mount().expect("fallback"));
        assert_eq!(scopes(&fallback[0]), vec![&["outer"][..]]);

        let factory = PlanNode::Factory(ChildrenFactory::from(branch));
        let PlanNode::Factory(factory) = factory.in_scope(&OUTER) else {
            panic!("expected a factory");
        };
        let produced = roots(factory.mount().expect("factory"));
        assert_eq!(scopes(&produced[0]), vec![&["outer"][..]]);
    }

    #[derive(Clone)]
    struct Item(u32);

    impl Row for Item {
        type Key = u32;

        fn key(&self) -> Self::Key {
            self.0
        }
    }

    #[test]
    fn a_for_row_root_takes_the_outer_scope() {
        let store = ModelStore::new(SchemaBuilder::new().build().expect("empty schema"));
        let (id, _changes) = store.insert(Item(1)).expect("insert");
        let source = ForSource::new(store.clone(), store.rowset([id]));
        let node = for_each(
            source,
            |row: &Item| row.key(),
            |_row| Ok(MountPlan::new(vec![element("view")])),
        );
        let PlanNode::For(plan) = node.in_scope(&OUTER) else {
            panic!("expected a For");
        };
        let row = plan
            .driver
            .mount_row(ErasedRowView {
                id,
                store: ErasedStore { store: store.id() },
                row: Rc::new(Item(1)),
            })
            .expect("row mounts");
        let nodes = roots(row);
        assert_eq!(scopes(&nodes[0]), vec![&["outer"][..]]);
        assert!(plan.driver.row_live(id));
    }

    #[test]
    fn text_and_children_slots_are_left_to_the_view_that_created_them() {
        let text = PlanNode::Text(Read::Static(String::from("text"))).in_scope(&OUTER);
        assert!(matches!(text, PlanNode::Text(_)));

        let children =
            PlanNode::Children(Children::from(|| Ok(MountPlan::new(vec![element("view")]))))
                .in_scope(&OUTER);
        let PlanNode::Children(children) = children else {
            panic!("expected a children slot");
        };
        let nodes = roots(children.mount().expect("children"));
        assert!(scopes(&nodes[0]).is_empty());
    }

    #[test]
    fn a_caller_sheet_on_a_component_reaches_its_root() {
        let child = component("Child", move || Ok(MountPlan::new(vec![element("view")])));
        let PlanNode::Component(child) = child.with_caller_sheet(tokens()) else {
            panic!("expected a component");
        };
        let nodes = roots((child.mount)().expect("child mounts"));
        assert_eq!(callers(&nodes[0]), vec![&["flex"][..]]);
    }
}
