use std::any::Any;
use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;
use std::rc::Rc;

use zenui_core::model::{
    CommitObserver, FieldId, FilterId, FilterSpec, Row, RowId, RowKey, RowSet, Rows,
    Store as ModelStore, StoreError, StoreId,
};
use zenui_style::{Color, Length, Opacity, Property, StyleDeclaration};

use crate::{Event, IntoAttr, IntoText, MountResult, Read};

pub struct MountPlan {
    nodes: Vec<PlanNode>,
}

impl MountPlan {
    pub fn new(nodes: Vec<PlanNode>) -> Self {
        Self { nodes }
    }

    /// 计划的顶层节点；runtime 在挂载时展开。
    #[doc(hidden)]
    pub fn into_nodes(self) -> Vec<PlanNode> {
        self.nodes
    }
}

pub enum PlanNode {
    Text(Read<String>),
    Children(Children),
    Factory(ChildrenFactory),
    Element(ElementPlan),
    Component(ComponentPlan),
    Show(ShowPlan),
    For(ForPlan),
}

pub struct ElementPlan {
    #[doc(hidden)]
    pub tag: &'static str,
    #[doc(hidden)]
    pub attrs: Vec<Attr>,
    #[doc(hidden)]
    pub class_styles: &'static [StyleDeclaration],
    #[doc(hidden)]
    pub inline_styles: Vec<InlineStyle>,
    #[doc(hidden)]
    pub children: Vec<PlanNode>,
}

/// 一条 inline `style:` 声明的类型化读源。
pub enum StyleSlot {
    Color(Read<Color>),
    Length(Read<Length>),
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

pub struct ComponentPlan {
    #[doc(hidden)]
    pub label: &'static str,
    #[doc(hidden)]
    pub mount: Box<dyn FnOnce() -> MountResult<MountPlan>>,
}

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

    pub const fn id(&self) -> RowId {
        self.id
    }

    pub fn key(&self) -> R::Key {
        self.snapshot.key()
    }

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
    type Row: Row;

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
    type Row: Row;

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

pub struct ChildrenFactory {
    mount: Box<dyn Fn() -> MountResult<MountPlan>>,
}

impl ChildrenFactory {
    #[doc(hidden)]
    pub fn mount(&self) -> MountResult<MountPlan> {
        (self.mount)()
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

/// 一条属性值：文本或布尔，二者共用 [`Read`] 的读取与失败契约。
pub enum AttrValue {
    Text(Read<String>),
    Bool(Read<bool>),
}

pub enum Attr {
    Value {
        name: &'static str,
        value: AttrValue,
    },
    Event(Event),
}

pub fn text_static(value: &'static str) -> PlanNode {
    PlanNode::Text(Read::Static(value.to_owned()))
}

pub fn child(value: impl IntoNode) -> PlanNode {
    value.into_node()
}

pub trait IntoNode {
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

pub fn attr(name: &'static str, value: impl IntoAttr) -> Attr {
    Attr::Value {
        name,
        value: value.into_attr(),
    }
}

pub fn element(tag: &'static str, attrs: Vec<Attr>, children: Vec<PlanNode>) -> PlanNode {
    PlanNode::Element(ElementPlan {
        tag,
        attrs,
        class_styles: &[],
        inline_styles: Vec::new(),
        children,
    })
}

/// 带 type-safe 样式的元素；class 声明来自展开期，inline 声明来自 `style:` 属性。
pub fn styled_element(
    tag: &'static str,
    attrs: Vec<Attr>,
    class_styles: &'static [StyleDeclaration],
    inline_styles: Vec<InlineStyle>,
    children: Vec<PlanNode>,
) -> PlanNode {
    PlanNode::Element(ElementPlan {
        tag,
        attrs,
        class_styles,
        inline_styles,
        children,
    })
}

pub fn component(
    label: &'static str,
    mount: impl FnOnce() -> MountResult<MountPlan> + 'static,
) -> PlanNode {
    PlanNode::Component(ComponentPlan {
        label,
        mount: Box::new(mount),
    })
}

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
