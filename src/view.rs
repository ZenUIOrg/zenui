use std::any::Any;
use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::Hasher;
use std::rc::Rc;

use zenui_core::PanicInfo;
use zenui_core::model::{
    FieldId, FilterId, FilterSpec, Row, RowId, RowKey, RowSet, Rows, Store as ModelStore,
    StoreError, StoreId,
};

use zenui_style::{Color, Length, Opacity, Property, StyleDeclaration};

use crate::context::Phase;
use crate::node::{BindingRef, BindingTable, BindingValue, ReadSlot};
use crate::presentation::NodeId;
use crate::runtime::{EventSource, EventTarget, Modifiers};
use crate::signal::{Memo, Once, ReactiveValue, Signal, once};
use crate::store::{Field, FieldError, WriteError, WriteOp};

pub type MountResult<T> = Result<T, MountError>;

#[cfg(test)]
thread_local! {
    /// 测试用：本轮动态绑定求值次数；用于证明同一 binding 每轮最多求值一次。
    static BINDING_EVALUATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_binding_evaluations() -> u64 {
    BINDING_EVALUATIONS.with(|count| count.replace(0))
}

/// 挂载、factory 与结构结算的 typed 失败。
///
/// 非穷尽：新增运行时阶段会带来新的失败模式；下游匹配必须保留通配分支。
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MountError {
    MissingProp(&'static str),
    Context {
        operation: &'static str,
        phase: Phase,
    },
    Field(FieldError),
    /// 绑定读取失败；turn 报告里写作 [`TurnError::FieldFault`]，Delivery 批次
    /// 报告里保留同一 typed [`ReadFault`]。
    ///
    /// [`TurnError::FieldFault`]: crate::TurnError::FieldFault
    Read(ReadFault),
    DuplicateKey,
    /// 同一个元素声明了同一种事件处理器；第二个槽永远不会运行。
    DuplicateHandler(&'static str),
    Write(WriteError),
    /// Store 拒绝的读取或投影。
    Store(StoreError),
    /// Signal/Memo 隐式创建被拒绝：无 owner、禁用的阶段或 owner cleanup 中。
    Creation(crate::owner::CreationError),
    /// 行集来自另一个 Store；`ForSource` 的 store 与它不匹配。
    WrongStore {
        expected: StoreId,
        found: StoreId,
    },
    /// 行 factory 返回 `Err`；拟议行已释放，旧行映射保留。
    FactoryFailed(Box<MountError>),
    /// 行 factory panic；拟议行已释放，旧行映射保留。
    FactoryPanicked(PanicInfo),
    /// 结构 staging 的 factory 尝试写入；写入门已拒绝，拟议结构不提交。
    StructureWriteRejected {
        operation: &'static str,
    },
    Delivery(&'static str),
    /// Delivery 批次收尾运行的焦点/blur 处理器返回 `Err`，或批次内排队
    /// Intent 的嵌套 turn 报告 `HandlerFailed`；批次报告保留原始
    /// [`HandlerError`]，与 turn 报告的 `HandlerFailed` 同源。
    HandlerFailed(HandlerError),
    /// Delivery 批次收尾运行的焦点/blur 处理器 panic，或批次内排队 Intent
    /// 的嵌套 turn 报告 `HandlerPanicked`。
    HandlerPanicked(PanicInfo),
    /// Delivery 批次收尾的处理器/请求预算耗尽，或批次内排队 Intent 的
    /// 嵌套 turn 预算超限。
    BudgetExceeded,
    /// Delivery 批次收尾的 cleanup 回调 panic；释放链已经继续，报告保留
    /// panic 消息与位置。turn 报告里写作 `CleanupPanicked`。
    CleanupPanicked(PanicInfo),
    Component(&'static str),
    Setup(&'static str),
    /// 用户闭包 panic 已被 contain；运行时状态已恢复，调用方可继续。
    ///
    /// containment 依赖 `panic = "unwind"` 构建。
    Panic(PanicInfo),
}

impl MountError {
    pub const fn missing_prop(name: &'static str) -> Self {
        Self::MissingProp(name)
    }
}

impl fmt::Display for MountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingProp(name) => write!(f, "missing component prop `{name}`"),
            Self::Context { operation, phase } => {
                write!(f, "{operation} is not allowed during {phase:?}")
            }
            Self::Field(error) => write!(f, "{error}"),
            Self::Read(fault) => write!(f, "{fault}"),
            Self::DuplicateKey => f.write_str("duplicate For key before interface publication"),
            Self::DuplicateHandler(kind) => write!(f, "duplicate `{kind}` handler on one element"),
            Self::Write(error) => write!(f, "{error}"),
            Self::Store(error) => write!(f, "{error}"),
            Self::Creation(error) => write!(f, "reactive creation rejected: {error}"),
            Self::WrongStore { expected, found } => write!(
                f,
                "For rows belong to store {found:?}, expected {expected:?}"
            ),
            Self::FactoryFailed(error) => write!(f, "For row factory failed: {error}"),
            Self::FactoryPanicked(panic) => write!(f, "For row factory panicked: {panic}"),
            Self::StructureWriteRejected { operation } => {
                write!(
                    f,
                    "structure staging rejected {operation} during a structure turn"
                )
            }
            Self::Delivery(message) => f.write_str(message),
            Self::HandlerFailed(error) => write!(f, "handler failed: {error}"),
            Self::HandlerPanicked(panic) => write!(f, "handler panicked: {panic}"),
            Self::BudgetExceeded => f.write_str("turn budget exhausted"),
            Self::CleanupPanicked(panic) => write!(f, "cleanup panicked: {panic}"),
            Self::Component(label) => write!(f, "component {label} rejected its mount"),
            Self::Setup(message) => f.write_str(message),
            Self::Panic(panic) => write!(f, "{panic}"),
        }
    }
}

impl std::error::Error for MountError {}

impl From<FieldError> for MountError {
    fn from(error: FieldError) -> Self {
        Self::Field(error)
    }
}

impl From<ReadFault> for MountError {
    fn from(fault: ReadFault) -> Self {
        Self::Read(fault)
    }
}

impl From<WriteError> for MountError {
    fn from(error: WriteError) -> Self {
        Self::Write(error)
    }
}

impl From<StoreError> for MountError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl From<crate::owner::CreationError> for MountError {
    fn from(error: crate::owner::CreationError) -> Self {
        Self::Creation(error)
    }
}

pub struct MountPlan {
    pub(crate) nodes: Vec<PlanNode>,
}

impl MountPlan {
    pub fn new(nodes: Vec<PlanNode>) -> Self {
        Self { nodes }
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
    pub(crate) tag: &'static str,
    pub(crate) attrs: Vec<Attr>,
    pub(crate) class_styles: &'static [StyleDeclaration],
    pub(crate) inline_styles: Vec<InlineStyle>,
    pub(crate) children: Vec<PlanNode>,
}

/// 数据位置与组件 prop 的统一读源。
///
/// `Static` 只由字面量构造；`Once` 是显式挂载快照；`Signal`/`Memo` 是可观察
/// 句柄；`Field` 的读取可能失败。裸值不会自动变成 `Once`，因此“写了值却永远
/// 不更新”不能靠隐式转换通过编译。
#[derive(Clone, Debug)]
pub enum Read<T> {
    /// 字面量或 `&'static str` 静态值；挂载时写入绑定当前值，没有依赖。
    ///
    /// 条件选择的文本也属于静态值；需要随后更新时写 `once(...)`、signal 或
    /// memo，否则它会永远停留在挂载时的值。
    Static(T),
    /// 显式一次性快照；保留来源诊断，不注册依赖。
    Once(Once<T>),
    Signal(Signal<T>),
    Memo(Memo<T>),
    /// 行字段；读取可能返回 [`ReadFault::FieldMissing`]。
    Field(Field<T>),
}

/// 一次读取的结果；失败与最后已提交值并列，不把失败伪装成默认值。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ReadValue<T> {
    Value(T),
    Fault(ReadFault),
}

/// 数据位置读取失败的 typed 诊断。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ReadFault {
    /// 行已经不存在；绑定保留最后一次成功值。
    FieldMissing(FieldError),
    /// memo 计算 panic 且没有最后已提交值。
    ComputedPanicked,
    /// memo 读取形成环。
    GraphCycle,
    /// 资源随 owner 释放后仍被读取。
    Disposed,
}

impl fmt::Display for ReadFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FieldMissing(error) => write!(f, "field read failed: {error}"),
            Self::ComputedPanicked => f.write_str("memo compute panicked"),
            Self::GraphCycle => f.write_str("memo graph cycle"),
            Self::Disposed => f.write_str("reactive source was disposed"),
        }
    }
}

impl std::error::Error for ReadFault {}

impl From<FieldError> for ReadFault {
    fn from(error: FieldError) -> Self {
        Self::FieldMissing(error)
    }
}

/// 行字段的类型化读取入口；`Field<T>` 目前覆盖文本与布尔字段。
pub(crate) trait FieldSource<T>: Copy {
    /// 在绑定/刷新阶段读取；在 memo 计算中注册字段依赖。
    fn read_field(self) -> Result<T, FieldError>;
    /// 组件 setup 的一次性读取；不注册依赖。
    fn read_field_once(self) -> Result<T, FieldError>;
}

impl<T> FieldSource<T> for Field<T>
where
    T: ReactiveValue,
{
    fn read_field(self) -> Result<T, FieldError> {
        self.read_value(false)
    }

    fn read_field_once(self) -> Result<T, FieldError> {
        self.read_value(true)
    }
}

impl<T> From<Once<T>> for Read<T>
where
    T: ReactiveValue,
{
    fn from(value: Once<T>) -> Self {
        Self::Once(value)
    }
}

impl<T> From<Signal<T>> for Read<T>
where
    T: ReactiveValue,
{
    fn from(value: Signal<T>) -> Self {
        Self::Signal(value)
    }
}

impl<T> From<Memo<T>> for Read<T>
where
    T: ReactiveValue,
{
    fn from(value: Memo<T>) -> Self {
        Self::Memo(value)
    }
}

impl<T: ReactiveValue> From<Field<T>> for Read<T> {
    fn from(value: Field<T>) -> Self {
        Self::Field(value)
    }
}

impl From<&'static str> for Read<String> {
    fn from(value: &'static str) -> Self {
        Self::Static(value.to_owned())
    }
}

impl From<Once<&'static str>> for Read<String> {
    fn from(value: Once<&'static str>) -> Self {
        Self::Once(crate::signal::once(value.into_inner().to_owned()))
    }
}

/// 一个 `RowSet` 是 Store 构造的不可变快照，因此可以显式成为读源；
/// 裸 `RowSet` 仍不会自动出现在 `each` 位置——那需要同时给出 `store`。
impl From<RowSet> for Read<RowSet> {
    fn from(value: RowSet) -> Self {
        Self::Once(once(value))
    }
}

impl<T: ReactiveValue> Read<T> {
    /// 组件 setup 的一次性读取（`Field` 走 `read_once`，不注册依赖）。
    ///
    /// 失败实现 `From<ReadFault> for MountError`，因此组件里可以直接写
    /// `read.read_once()?` 把 typed fault 交给挂载错误通道。
    pub fn read_once(self) -> Result<T, ReadFault> {
        match self {
            Self::Static(value) => Ok(value),
            Self::Once(value) => Ok(value.into_inner()),
            Self::Signal(signal) => signal.try_get_once(),
            Self::Memo(memo) => memo.try_get_once(),
            Self::Field(field) => field.read_field_once().map_err(ReadFault::FieldMissing),
        }
    }

    /// [`Read::read_once`] 的别名，强调读取可能失败。
    pub fn try_get(self) -> Result<T, ReadFault> {
        self.read_once()
    }

    /// 挂载期把公开读源转成绑定槽。
    ///
    /// `Static`/`Once` 的值在这里写入 `BindingSlot.current`，之后不再求值；
    /// 动态源只保存带 generation 的引用。静态值没有依赖，也不注册 `DepKey`。
    pub(crate) fn into_binding(self, table: &mut BindingTable) -> BindingRef
    where
        T: BindingValue,
    {
        match self {
            Self::Static(value) => table.insert::<T>(ReadSlot::Static, Some(value), None),
            Self::Once(value) => {
                let origin = table.once_origin();
                table.insert::<T>(ReadSlot::Once(origin), Some(value.into_inner()), None)
            }
            Self::Signal(signal) => {
                table.insert::<T>(ReadSlot::Signal(signal.source()), None, None)
            }
            Self::Memo(memo) => table.insert::<T>(ReadSlot::Memo(memo.source()), None, None),
            Self::Field(field) => table.insert::<T>(ReadSlot::Field(field.field_key()), None, None),
        }
    }
}

impl ReadSlot {
    /// 求值一个动态绑定源；`Static`/`Once` 的值只在挂载时写入，调用方跳过。
    ///
    /// `Field` 缺失、已释放的源、memo 毒化与 memo 环都返回 typed fault；
    /// 绑定槽保留最后已提交值，刷新边界把 fault 记入 `RefreshReport`。
    pub(crate) fn evaluate<T>(self) -> ReadValue<T>
    where
        T: BindingValue,
    {
        #[cfg(test)]
        BINDING_EVALUATIONS.with(|count| count.set(count.get() + 1));
        match self {
            Self::Static | Self::Once(_) => {
                unreachable!("a static binding slot is written once at mount")
            }
            Self::Signal(source) => match Signal::<T>::from_source(source).try_get_once() {
                Ok(value) => ReadValue::Value(value),
                Err(fault) => ReadValue::Fault(fault),
            },
            Self::Memo(source) => match Memo::<T>::from_source(source).try_read_binding() {
                Ok(value) => ReadValue::Value(value),
                Err(fault) => ReadValue::Fault(fault),
            },
            Self::Field(key) => match Field::<T>::from_key(key).read_field() {
                Ok(value) => ReadValue::Value(value),
                Err(error) => ReadValue::Fault(ReadFault::FieldMissing(error)),
            },
        }
    }

    /// 值绑定的写入尝试代数；静态来源没有写入路径。
    ///
    /// Signal/Field 的相等写入也推进它，文本编辑器据此辨认“处理器处理过
    /// 这次编辑”；普通绑定用 [`ReadSlot::change_epoch`] 跳过相等写入。
    pub(crate) fn epoch(self, state: &crate::runtime::State) -> Option<u64> {
        match self {
            Self::Static | Self::Once(_) => None,
            Self::Signal(source) => Some(state.source_write_epoch(source)),
            Self::Memo(source) => Some(state.source_memo_revision(source)),
            Self::Field(key) => Some(state.field_write_epoch(key)),
        }
    }

    /// 来源 memo 是否仍有未结算的脏状态。
    ///
    /// 值变化代数只在 memo 完成计算后推进；dirty 但尚未结算的 memo 必须
    /// 通过绑定求值触发的读取路径补救，不能按代数相等跳过。
    pub(crate) fn is_dirty(self, state: &crate::runtime::State) -> bool {
        let Self::Memo(source) = self else {
            return false;
        };
        state.memos.get(source.id as usize).is_none_or(|cell| {
            cell.disposed || cell.generation != source.generation || cell.dirty || cell.computing
        }) || state.memo_deps_unsettled(source.id)
    }

    /// 来源是否已经释放；释放不推进值变化代数，跳过求值前必须单独检查。
    ///
    /// 槽位复用后旧来源描述与新槽位代际不一致，同样按已释放处理。
    pub(crate) fn is_disposed(self, state: &crate::runtime::State) -> bool {
        match self {
            Self::Static | Self::Once(_) => false,
            Self::Signal(source) => state
                .signals
                .get(source.id as usize)
                .is_none_or(|cell| cell.disposed || cell.generation != source.generation),
            Self::Memo(source) => state
                .memos
                .get(source.id as usize)
                .is_none_or(|cell| cell.disposed || cell.generation != source.generation),
            Self::Field(_) => false,
        }
    }

    /// 值变化代数：只有值真的改变才推进。
    ///
    /// 绑定刷新用它判断能否跳过求值；memo 的相等重算不推进 revision，
    /// 因此下游绑定也不需要重算。
    pub(crate) fn change_epoch(self, state: &crate::runtime::State) -> Option<u64> {
        match self {
            Self::Static | Self::Once(_) => None,
            Self::Signal(source) => Some(
                // 槽位复用后旧来源不再对应任何写入代数；按 0 处理，实际
                // 拦截由 is_disposed 的代际校验完成。
                if state
                    .signals
                    .get(source.id as usize)
                    .is_none_or(|cell| cell.disposed || cell.generation != source.generation)
                {
                    0
                } else {
                    state
                        .write_epochs
                        .get(&crate::context::DepKey::Signal(source.id))
                        .copied()
                        .unwrap_or(0)
                },
            ),
            Self::Memo(source) => Some(state.source_memo_revision(source)),
            Self::Field(key) => Some(
                state
                    .write_epochs
                    .get(&crate::context::DepKey::Field(key))
                    .copied()
                    .unwrap_or(0),
            ),
        }
    }
}

/// 一条 inline `style:` 声明的类型化读源。
pub enum StyleSlot {
    Color(Read<Color>),
    Length(Read<Length>),
    Opacity(Read<Opacity>),
}

/// `ElementPlan` 里的一条 inline 声明。
pub struct InlineStyle {
    pub(crate) property: Property,
    pub(crate) slot: StyleSlot,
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
    pub(crate) label: &'static str,
    pub(crate) mount: Box<dyn FnOnce() -> MountResult<MountPlan>>,
}

pub struct ShowPlan {
    pub(crate) when: Read<bool>,
    pub(crate) then: ChildrenFactory,
    pub(crate) fallback: Option<ChildrenFactory>,
}

/// `For` 的行集来源：显式读源，或跟随 Store 当前投影的 `Rows`。
pub(crate) enum ForRows {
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
/// 快照不随后续 Store 写入变化；`field()` 返回按行身份读取的响应式句柄，
/// 行内字段更新不需要重新挂载。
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

    /// 按已注册 `FieldId` 读取该行的响应式字段。
    ///
    /// 句柄携带 `RowId`：行删除后即使同一业务键重建，旧句柄仍读到
    /// `FieldError::MissingRow`。字段未在 schema 注册时读到 `UnknownField`。
    pub fn field<T: ReactiveValue>(&self, field: FieldId) -> Field<T> {
        crate::store::RowStoreField::field(&self.store, self.id, field)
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
        let attach_store = store.clone();
        // 观察者必须在挂载期安装：`ForSource` 可以在 runtime 外构造，
        // 但只有真正挂载的行才需要进入 `PendingChanges`。
        let attach: Rc<dyn Fn()> =
            Rc::new(move || crate::runtime::observe_store_commits(&attach_store));
        let driver: Rc<dyn ForDriver> = Rc::new(TypedForDriver { store, key, item });
        ForPlan {
            store: store_id,
            rows: source.rows,
            driver,
            row_height,
            attach,
        }
    }
}

impl<R: Row, K: RowKey> IntoNode for For<R, K> {
    fn into_node(self) -> PlanNode {
        PlanNode::For(self.into_plan())
    }
}

/// 擦除后的 `For` 计划；`NodeArena` 只保存它，不接触 `R`/`K`。
pub struct ForPlan {
    pub(crate) store: StoreId,
    pub(crate) rows: ForRows,
    pub(crate) driver: Rc<dyn ForDriver>,
    pub(crate) row_height: Option<Length>,
    /// 挂载期把 Store 提交接入当前 runtime 的 `PendingChanges`。
    pub(crate) attach: Rc<dyn Fn()>,
}

/// 行的 store 归属；行身份本身已在本 runtime 内全局唯一。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ErasedStore {
    pub(crate) store: StoreId,
}

/// 交给驱动的行挂载请求；`row` 是拥有所有权的行快照。
pub(crate) struct ErasedRowView {
    pub(crate) id: RowId,
    pub(crate) store: ErasedStore,
    pub(crate) row: Rc<dyn Any>,
}

/// 唯一持有 `R`/`K` 的边界：键映射、行快照与行 factory 全在 typed driver 内。
pub(crate) trait ForDriver {
    fn row_snapshot(&self, id: RowId) -> Option<Rc<dyn Any>>;

    /// 行是否仍存活；静态快照可能早于删除。
    fn row_live(&self, id: RowId) -> bool;

    fn key_hash(&self, id: RowId) -> Option<u64>;

    fn key_eq(&self, a: RowId, b: RowId) -> bool;

    fn projection_rowset(&self, filter: FilterId) -> Result<RowSet, StoreError>;

    /// 类型擦除读取器；For 挂载时注册到 runtime，供 `Field<T>` 读取。
    fn store_reader(&self) -> crate::runtime::StoreReader;

    fn mount_row(&self, view: ErasedRowView) -> MountResult<MountPlan>;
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

    fn store_reader(&self) -> crate::runtime::StoreReader {
        crate::runtime::StoreReader::of(self.store.clone())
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
    pub(crate) fn mount(self) -> MountResult<MountPlan> {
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
    pub(crate) fn mount(&self) -> MountResult<MountPlan> {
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

/// 用户闭包返回的错误；在 turn 边界进入 [`crate::TurnReport::errors`]。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HandlerError {
    message: String,
}

impl HandlerError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for HandlerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HandlerError {}

impl From<WriteError> for HandlerError {
    fn from(error: WriteError) -> Self {
        Self::new(error.to_string())
    }
}

impl From<crate::runtime::ReactiveError> for HandlerError {
    fn from(error: crate::runtime::ReactiveError) -> Self {
        Self::new(error.to_string())
    }
}

impl From<&str> for HandlerError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

impl From<String> for HandlerError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

/// 事件槽的返回值；`Err` 停止本事件剩余 handler 与默认动作。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum HandlerOutcome {
    Ok,
    Err(HandlerError),
}

impl HandlerOutcome {
    pub const fn is_err(&self) -> bool {
        matches!(self, Self::Err(_))
    }

    pub const fn error(&self) -> Option<&HandlerError> {
        match self {
            Self::Ok => None,
            Self::Err(error) => Some(error),
        }
    }
}

/// 把 `()`、`Result<(), E>` 或 [`HandlerOutcome`] 归一为事件槽结果。
pub trait IntoHandlerOutcome {
    fn into_handler_outcome(self) -> HandlerOutcome;
}

impl IntoHandlerOutcome for HandlerOutcome {
    fn into_handler_outcome(self) -> HandlerOutcome {
        self
    }
}

impl IntoHandlerOutcome for () {
    fn into_handler_outcome(self) -> HandlerOutcome {
        HandlerOutcome::Ok
    }
}

impl<T: 'static> IntoHandlerOutcome for WriteOp<T> {
    fn into_handler_outcome(self) -> HandlerOutcome {
        match crate::store::Transaction::new().write(self).finish() {
            Ok(()) => HandlerOutcome::Ok,
            Err(error) => HandlerOutcome::Err(error.into()),
        }
    }
}

/// 事件处理器尾值的成功载荷：`()` 与 `WriteOp<T>` 在 turn 边界执行一次。
pub trait IntoHandlerPayload {
    fn into_handler_outcome(self) -> HandlerOutcome;
}

impl IntoHandlerPayload for () {
    fn into_handler_outcome(self) -> HandlerOutcome {
        HandlerOutcome::Ok
    }
}

impl IntoHandlerPayload for HandlerOutcome {
    fn into_handler_outcome(self) -> HandlerOutcome {
        self
    }
}

impl<T: 'static> IntoHandlerPayload for WriteOp<T> {
    fn into_handler_outcome(self) -> HandlerOutcome {
        match crate::store::Transaction::new().write(self).finish() {
            Ok(()) => HandlerOutcome::Ok,
            Err(error) => HandlerOutcome::Err(error.into()),
        }
    }
}

impl<T, E> IntoHandlerOutcome for Result<T, E>
where
    T: IntoHandlerPayload,
    E: Into<HandlerError>,
{
    fn into_handler_outcome(self) -> HandlerOutcome {
        match self {
            Ok(value) => value.into_handler_outcome(),
            Err(error) => HandlerOutcome::Err(error.into()),
        }
    }
}

/// 逻辑坐标下的指针位置；UIA 与无坐标的原语为 `None`。
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Point {
    x: f32,
    y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub const fn x(self) -> f32 {
        self.x
    }

    pub const fn y(self) -> f32 {
        self.y
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseButton {
    Primary,
    Secondary,
    Middle,
    Other,
}

/// 一次事件的传播与默认动作决定。
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct EventFlow {
    consumed: bool,
    prevented: bool,
}

impl EventFlow {
    pub const NONE: Self = Self {
        consumed: false,
        prevented: false,
    };

    /// 停止后续捕获/冒泡阶段与全部默认动作。
    pub fn consume(&mut self) {
        self.consumed = true;
    }

    /// 只跳过默认动作，传播继续。
    pub fn prevent_default(&mut self) {
        self.prevented = true;
    }

    pub const fn is_consumed(self) -> bool {
        self.consumed
    }

    pub const fn prevents_default(self) -> bool {
        self.prevented
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct ClickEvent {
    source: EventSource,
    target: NodeId,
    current_target: NodeId,
    position: Option<Point>,
    button: Option<MouseButton>,
    click_count: u8,
    modifiers: Modifiers,
    flow: EventFlow,
}

impl ClickEvent {
    pub(crate) fn new(
        source: EventSource,
        target: NodeId,
        position: Option<Point>,
        button: Option<MouseButton>,
        click_count: u8,
        modifiers: Modifiers,
    ) -> Self {
        Self {
            source,
            target,
            current_target: target,
            position,
            button,
            click_count,
            modifiers,
            flow: EventFlow::NONE,
        }
    }

    pub const fn source(&self) -> EventSource {
        self.source
    }

    pub const fn target(&self) -> NodeId {
        self.target
    }

    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    pub const fn position(&self) -> Option<Point> {
        self.position
    }

    pub const fn button(&self) -> Option<MouseButton> {
        self.button
    }

    pub const fn click_count(&self) -> u8 {
        self.click_count
    }

    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }

    pub(crate) fn set_current_target(&mut self, node: NodeId) {
        self.current_target = node;
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct InputEvent {
    source: EventSource,
    target: NodeId,
    current_target: NodeId,
    value: String,
    flow: EventFlow,
}

impl InputEvent {
    pub(crate) fn new(source: EventSource, target: NodeId, value: String) -> Self {
        Self {
            source,
            target,
            current_target: target,
            value,
            flow: EventFlow::NONE,
        }
    }

    pub const fn source(&self) -> EventSource {
        self.source
    }

    pub const fn target(&self) -> NodeId {
        self.target
    }

    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChangeEvent {
    source: EventSource,
    target: NodeId,
    current_target: NodeId,
    proposed: bool,
    flow: EventFlow,
}

impl ChangeEvent {
    pub(crate) fn new(source: EventSource, target: NodeId, proposed: bool) -> Self {
        Self {
            source,
            target,
            current_target: target,
            proposed,
            flow: EventFlow::NONE,
        }
    }

    pub const fn source(&self) -> EventSource {
        self.source
    }

    pub const fn target(&self) -> NodeId {
        self.target
    }

    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 建议的新状态；不是当前绑定值。
    pub const fn proposed(&self) -> bool {
        self.proposed
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

pub enum Event {
    Click(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    ClickCapture(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    ClickBubble(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    DblClick(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    Input(Box<dyn FnMut(&mut InputEvent) -> HandlerOutcome>),
    Change(Box<dyn FnMut(&mut ChangeEvent) -> HandlerOutcome>),
    Submit(Box<dyn FnMut(&mut SubmitEvent) -> HandlerOutcome>),
    KeyDown(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    KeyDownCapture(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    KeyDownBubble(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    Focus(Box<dyn FnMut(&mut FocusEvent) -> HandlerOutcome>),
    Blur(Box<dyn FnMut(&mut BlurEvent) -> HandlerOutcome>),
    CompositionStart(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
    CompositionUpdate(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
    CompositionEnd(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
    CompositionCancel(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
}

/// 文本数据位置：接受字面量、显式 once 与读句柄；裸 `String` 不再隐式成为 once。
pub trait IntoText {
    fn into_text(self) -> Read<String>;
}

impl IntoText for &'static str {
    fn into_text(self) -> Read<String> {
        Read::Static(self.to_owned())
    }
}

impl IntoText for Once<String> {
    fn into_text(self) -> Read<String> {
        Read::Once(self)
    }
}

impl IntoText for Once<&'static str> {
    fn into_text(self) -> Read<String> {
        Read::from(self)
    }
}

impl IntoText for Signal<String> {
    fn into_text(self) -> Read<String> {
        Read::Signal(self)
    }
}

impl IntoText for Memo<String> {
    fn into_text(self) -> Read<String> {
        Read::Memo(self)
    }
}

impl IntoText for Field<String> {
    fn into_text(self) -> Read<String> {
        Read::Field(self)
    }
}

impl IntoText for Read<String> {
    fn into_text(self) -> Read<String> {
        self
    }
}

/// 属性数据位置：字面量、显式 once 与读句柄；裸 `String`/`bool` 不再隐式成为静态值。
pub trait IntoAttr {
    fn into_attr(self) -> AttrValue;
}

impl IntoAttr for &'static str {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(Read::Static(self.to_owned()))
    }
}

impl IntoAttr for Once<String> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(Read::Once(self))
    }
}

impl IntoAttr for Once<&'static str> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(Read::from(self))
    }
}

impl IntoAttr for Once<bool> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Bool(Read::Once(self))
    }
}

impl IntoAttr for Signal<String> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(Read::Signal(self))
    }
}

impl IntoAttr for Memo<String> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(Read::Memo(self))
    }
}

impl IntoAttr for Signal<bool> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Bool(Read::Signal(self))
    }
}

impl IntoAttr for Memo<bool> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Bool(Read::Memo(self))
    }
}

impl IntoAttr for Field<String> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(Read::Field(self))
    }
}

impl IntoAttr for Field<bool> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Bool(Read::Field(self))
    }
}

impl IntoAttr for Read<String> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(self)
    }
}

impl IntoAttr for Read<bool> {
    fn into_attr(self) -> AttrValue {
        AttrValue::Bool(self)
    }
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

impl IntoNode for Once<String> {
    fn into_node(self) -> PlanNode {
        PlanNode::Text(self.into_text())
    }
}

impl IntoNode for Once<&'static str> {
    fn into_node(self) -> PlanNode {
        PlanNode::Text(self.into_text())
    }
}

impl IntoNode for Signal<String> {
    fn into_node(self) -> PlanNode {
        PlanNode::Text(self.into_text())
    }
}

impl IntoNode for Memo<String> {
    fn into_node(self) -> PlanNode {
        PlanNode::Text(self.into_text())
    }
}

impl IntoNode for Field<String> {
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

pub fn on_click<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Click(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 零参数 click 处理器：不接收 payload，因此不能控制传播或默认动作。
pub fn on_click0<R>(mut handler: impl FnMut() -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Click(Box::new(move |_event| {
        handler().into_handler_outcome()
    })))
}

pub fn on_click_capture<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ClickCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_click_bubble<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ClickBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_dblclick<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::DblClick(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_input<R>(mut handler: impl FnMut(&mut InputEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Input(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 兼容旧式的 `String` input 处理器；新代码应使用 [`InputEvent`]。
pub fn on_input_string<R>(mut handler: impl FnMut(String) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Input(Box::new(move |event| {
        handler(event.value().to_owned()).into_handler_outcome()
    })))
}

/// 兼容旧式的 `bool` change 处理器；新代码应使用 [`ChangeEvent`]。
pub fn on_change_bool<R>(mut handler: impl FnMut(bool) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Change(Box::new(move |event| {
        handler(event.proposed()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 focus 处理器；新代码应使用 `&mut FocusEvent`。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；payload 是按值副本，
/// `consume`/`prevent_default` 的修改无法回到真实事件。焦点结算从不读取
/// flow（`fire_focus` 只看 handler 结果），`&mut FocusEvent` 写法同样不会
/// 让 flow 生效；本适配器保留为兼容拼写并已废弃。
#[deprecated(
    note = "use on_focus with `&mut FocusEvent`; focus settlement reports errors only and never reads flow"
)]
pub fn on_focus_value<R>(mut handler: impl FnMut(FocusEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Focus(Box::new(move |event| {
        handler(*event).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 blur 处理器；新代码应使用 `&mut BlurEvent`。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；payload 是按值副本，
/// `consume`/`prevent_default` 的修改无法回到真实事件。blur 结算从不读取
/// flow（`fire_blur` 只看 handler 结果），`&mut BlurEvent` 写法同样不会
/// 让 flow 生效；本适配器保留为兼容拼写并已废弃。
#[deprecated(
    note = "use on_blur with `&mut BlurEvent`; blur settlement reports errors only and never reads flow"
)]
pub fn on_blur_value<R>(mut handler: impl FnMut(BlurEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Blur(Box::new(move |event| {
        handler(*event).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition start 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_start`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_start with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_start_value<R>(
    mut handler: impl FnMut(CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionStart(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition update 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_update`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_update with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_update_value<R>(
    mut handler: impl FnMut(CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionUpdate(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition end 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_end`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_end with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_end_value<R>(mut handler: impl FnMut(CompositionEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionEnd(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition cancel 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_cancel`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_cancel with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_cancel_value<R>(
    mut handler: impl FnMut(CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionCancel(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

pub fn on_change<R>(mut handler: impl FnMut(&mut ChangeEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Change(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_submit<R>(mut handler: impl FnMut(&mut SubmitEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Submit(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_keydown<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDown(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_keydown_capture<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDownCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_keydown_bubble<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDownBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_focus<R>(mut handler: impl FnMut(&mut FocusEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Focus(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_blur<R>(mut handler: impl FnMut(&mut BlurEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Blur(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_composition_start<R>(
    mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionStart(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_composition_update<R>(
    mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionUpdate(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_composition_end<R>(mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionEnd(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_composition_cancel<R>(
    mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionCancel(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SubmitEvent {
    form: NodeId,
    source: EventSource,
    flow: EventFlow,
}

impl SubmitEvent {
    pub(crate) fn new(form: NodeId, source: EventSource) -> Self {
        Self {
            form,
            source,
            flow: EventFlow::NONE,
        }
    }

    /// 最近的 form 祖先。
    pub const fn form(&self) -> NodeId {
        self.form
    }

    pub const fn source(&self) -> EventSource {
        self.source
    }

    /// 停止后续处理；submit 本身没有后续默认动作，consume 用于统一的 turn flow。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 统一 flow 方法；submit 没有可跳过的后续默认动作。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn is_prevented(&self) -> bool {
        self.flow.prevents_default()
    }
}

/// 焦点移动的来源：显式命令，或旧目标离开可见集合后的自动结算。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FocusCause {
    Command,
    Settlement,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FocusEvent {
    target: NodeId,
    current_target: NodeId,
    cause: FocusCause,
    flow: EventFlow,
}

impl FocusEvent {
    pub(crate) const fn new(target: NodeId, cause: FocusCause) -> Self {
        Self {
            target,
            current_target: target,
            cause,
            flow: EventFlow::NONE,
        }
    }

    pub const fn target(self) -> NodeId {
        self.target
    }

    pub const fn current_target(self) -> NodeId {
        self.current_target
    }

    pub const fn cause(self) -> FocusCause {
        self.cause
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BlurEvent {
    target: NodeId,
    current_target: NodeId,
    cause: FocusCause,
    flow: EventFlow,
}

impl BlurEvent {
    pub(crate) const fn new(target: NodeId, cause: FocusCause) -> Self {
        Self {
            target,
            current_target: target,
            cause,
            flow: EventFlow::NONE,
        }
    }

    pub const fn target(self) -> NodeId {
        self.target
    }

    pub const fn current_target(self) -> NodeId {
        self.current_target
    }

    pub const fn cause(self) -> FocusCause {
        self.cause
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}

/// 一次本地 composition 的阶段；候选确认是 `End`，取消恢复是 `Cancel`。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CompositionPhase {
    Start,
    Update,
    End,
    Cancel,
}

/// 编辑器本地 composition 的 typed 载荷；`text` 在 Start/Update 是 preedit，
/// 在 End 是确认的候选文本，在 Cancel 是被丢弃的 preedit。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CompositionEvent {
    target: NodeId,
    current_target: NodeId,
    phase: CompositionPhase,
    text: String,
    caret: usize,
    selection: Option<(usize, usize)>,
    flow: EventFlow,
}

impl CompositionEvent {
    pub(crate) fn new(
        target: NodeId,
        phase: CompositionPhase,
        text: String,
        caret: usize,
        selection: Option<(usize, usize)>,
    ) -> Self {
        Self {
            target,
            current_target: target,
            phase,
            text,
            caret,
            selection,
            flow: EventFlow::NONE,
        }
    }

    pub const fn target(&self) -> NodeId {
        self.target
    }

    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    pub const fn phase(&self) -> CompositionPhase {
        self.phase
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub const fn caret(&self) -> usize {
        self.caret
    }

    pub const fn selection(&self) -> Option<(usize, usize)> {
        self.selection
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

/// 逻辑键；字符与功能键可被节点处理器直接识别。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Escape,
    Enter,
    Tab,
    Space,
    Backspace,
    Delete,
    Insert,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
    /// 可打印字符（小写字母、数字或符号），由宿主布局解析。
    Character(char),
    /// F1–F24；越界值由宿主折算为 `Other`。
    Function(u8),
    Other,
}

/// 物理键；与逻辑 `Key` 分开，供布局无关的快捷键使用。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Code {
    Escape,
    Enter,
    Tab,
    Space,
    Backspace,
    Delete,
    Insert,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
    /// 字母键，统一小写。
    Key(char),
    /// 主键盘数字键。
    Digit(u8),
    /// F1–F24。
    Function(u8),
    /// 其它物理键以宿主虚拟键表示。
    Other(u32),
}

/// 一次 keydown 的载荷；处理器可消费事件或只跳过默认动作。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyEvent {
    key: Key,
    code: Code,
    modifiers: Modifiers,
    repeat: bool,
    target: EventTarget,
    current_target: EventTarget,
    flow: EventFlow,
}

impl KeyEvent {
    pub const fn new(key: Key) -> Self {
        Self {
            key,
            code: Code::Other(0),
            modifiers: Modifiers::new(false, false, false, false),
            repeat: false,
            target: EventTarget::App,
            current_target: EventTarget::App,
            flow: EventFlow::NONE,
        }
    }

    pub(crate) const fn with_details(
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
        target: EventTarget,
    ) -> Self {
        Self {
            key,
            code,
            modifiers,
            repeat,
            target,
            current_target: target,
            flow: EventFlow::NONE,
        }
    }

    pub const fn key(self) -> Key {
        self.key
    }

    pub const fn code(self) -> Code {
        self.code
    }

    pub const fn modifiers(self) -> Modifiers {
        self.modifiers
    }

    pub const fn repeat(self) -> bool {
        self.repeat
    }

    /// 事件的路由目标。
    ///
    /// 以节点为目标的路由 keydown 与直接 [`crate::Runtime::keydown_node`]
    /// 以被派发的节点为目标，即使此刻另一个节点持有焦点；以窗口为目标派发
    /// 时，有焦点则是焦点节点，[`EventTarget::Window`] 只在没有焦点时作为
    /// 窗口根 fallback 的目标。处理过程中 [`Self::current_target`] 是正在
    /// 运行处理器的节点，`target` 始终是最初的派发目标。
    pub const fn target(self) -> EventTarget {
        self.target
    }

    /// 当前正在运行处理器的路由目标。
    ///
    /// 捕获、目标与冒泡各阶段在调用某个节点的处理器之前把当前目标设为
    /// 该节点；祖先上的捕获/冒泡处理器因此看到自己的节点，而不是最初
    /// 派发的节点。窗口根 fallback 处理器——只有没有焦点走窗口目标、或
    /// 没有节点处理器接手时才运行——以 [`EventTarget::Window`] 为当前
    /// 目标。它随路由阶段变化，而 [`Self::target`] 始终是最初的派发目标。
    pub const fn current_target(self) -> EventTarget {
        self.current_target
    }

    pub(crate) fn set_current_target(&mut self, target: EventTarget) {
        self.current_target = target;
    }

    /// 停止后续捕获/冒泡阶段与全部默认动作。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 只跳过默认动作，传播继续。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}
