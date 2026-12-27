use std::fmt;
use std::rc::Rc;

use zenui_core::RowKey;
use zenui_core::model::{FieldId, RowId, RowSet, StoreId};

use crate::{AttrValue, FieldError};

/// 一次读取的结果；失败与最后已提交值并列，不把失败伪装成默认值。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ReadValue<T> {
    /// 读取成功得到的当前值；绑定刷新时用它推进已提交值与代数。
    Value(T),
    /// 读取失败；绑定保留最后一次已提交值并记录 typed fault，不能把
    /// fault 当作默认值或空值。
    Fault(ReadFault),
}

/// 数据位置读取失败的 typed 诊断。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ReadFault {
    /// 行已经不存在；绑定保留最后一次成功值。
    FieldMissing(FieldError),
    /// memo 计算 panic：常规读取在没有最后已提交值时返回此 fault；
    /// 绑定求值与安全门控等严格读路径在非环路毒化期间即使仍有旧缓存值也返回此 fault（环路毒化返回 `GraphCycle`）。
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

/// 动态读源的来源句柄：runtime 身份、arena 槽位与槽位代际。
///
/// 槽位释放后会被新资源复用，代际让旧绑定读不到新占用者。runtime 据此
/// 还原 `Signal`/`Memo` 句柄并保持既有求值、故障与代数语义。
#[doc(hidden)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct SourceRef {
    pub runtime: u32,
    pub id: u32,
    pub generation: u32,
}

/// 行字段的来源身份。
///
/// 身份是 `StoreId + RowId + FieldId`，RowId 自带代际：删除后以同一业务键
/// 重建行会产生新的 RowId，旧句柄读不到新行。`todo` 由 Todo Store 的行
/// 身份推导，只用于行删除后保留 `FieldError::Missing` 诊断；非 Todo Store
/// 恒为 `None`，同一存活行经 `Store` 或行视图得到的键因此相同。
#[doc(hidden)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct FieldKey {
    pub runtime: u32,
    pub store: StoreId,
    pub row: Option<RowId>,
    pub field: FieldId,
    pub todo: Option<RowKey>,
}

impl FieldKey {
    pub const fn new(
        runtime: u32,
        store: StoreId,
        row: Option<RowId>,
        field: FieldId,
        todo: Option<RowKey>,
    ) -> Self {
        Self {
            runtime,
            store,
            row,
            field,
            todo,
        }
    }
}

/// 动态读源的来源身份；runtime 据此建立 `ReadSlot` 并注册依赖。
#[doc(hidden)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReadIdentity {
    Signal(SourceRef),
    Memo(SourceRef),
    Field(FieldKey),
}

/// 类型擦除的动态读源。
///
/// view 只保存这个接口，不依赖 `Signal`/`Memo`/`Field` 的具体句柄；runtime
/// 为自己的句柄类型实现它，并用 [`ReadSource::identity`] 在挂载时建立绑定
/// 槽。`read_once` 是组件 setup 的一次性读取：不注册依赖，失败返回 typed
/// fault。
#[doc(hidden)]
pub trait ReadSource<T>: fmt::Debug {
    fn read_once(&self) -> Result<T, ReadFault>;
    fn read_tracked(&self) -> Result<T, ReadFault>;
    /// 严格一次性读取：毒化 memo 即使保留最后值也返回 typed `ReadFault`，供安全门控失败关闭使用。
    fn read_once_strict(&self) -> Result<T, ReadFault> {
        self.read_once()
    }
    /// 严格追踪读取：在 `memo` 中注册依赖，毒化 memo 即使保留最后值也返回 typed `ReadFault`。
    fn read_tracked_strict(&self) -> Result<T, ReadFault> {
        self.read_tracked()
    }
    fn identity(&self) -> ReadIdentity;
}

/// 显式一次性快照的读源载荷；保留来源诊断，不携带 runtime 句柄。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct OnceRead<T> {
    value: T,
}

impl<T> OnceRead<T> {
    #[doc(hidden)]
    pub const fn new(value: T) -> Self {
        Self { value }
    }

    /// 取出快照值并消费 `OnceRead`；没有失败路径。
    pub fn into_inner(self) -> T {
        self.value
    }
}

/// 数据位置与组件 prop 的统一读源。
///
/// `Static` 只由字面量构造；`Once` 是显式挂载快照；`Dynamic` 是 `Signal`、
/// `Memo` 与行字段的类型擦除来源。裸值不会自动变成 `Once`，因此“写了值却
/// 永远不更新”不能靠隐式转换通过编译。
#[derive(Clone, Debug)]
pub enum Read<T> {
    /// 字面量或 `&'static str` 静态值；挂载时写入绑定当前值，没有依赖。
    ///
    /// 条件选择的文本也属于静态值；需要随后更新时写 `once(...)`、signal 或
    /// memo，否则它会永远停留在挂载时的值。
    Static(T),
    /// 显式一次性快照；挂载时写入绑定当前值，不注册依赖。
    Once(OnceRead<T>),
    /// 动态读源；挂载时只登记来源身份，刷新期按 runtime 的求值语义读取。
    Dynamic(Rc<dyn ReadSource<T>>),
}

impl<T> Read<T> {
    /// 由类型擦除来源构造动态读源；runtime 的句柄转换经此入口。
    #[doc(hidden)]
    pub fn dynamic(source: Rc<dyn ReadSource<T>>) -> Self {
        Self::Dynamic(source)
    }

    /// 组件 setup 的一次性读取（行字段走不注册依赖的读取）。
    ///
    /// 失败实现 `From<ReadFault> for MountError`，因此组件里可以直接写
    /// `read.read_once()?` 把 typed fault 交给挂载错误通道。
    pub fn read_once(self) -> Result<T, ReadFault> {
        match self {
            Self::Static(value) => Ok(value),
            Self::Once(value) => Ok(value.into_inner()),
            Self::Dynamic(source) => source.read_once(),
        }
    }

    /// 响应式追踪读取：在 `memo` 计算中向 `Signal`/`Memo`/`Field` 注册依赖，
    /// 并在资源释放或行缺失时返回 typed `ReadFault` 而不 panic。
    pub fn read_tracked(self) -> Result<T, ReadFault> {
        match self {
            Self::Static(value) => Ok(value),
            Self::Once(value) => Ok(value.into_inner()),
            Self::Dynamic(source) => source.read_tracked(),
        }
    }

    /// 严格一次性读取：与 [`Read::read_once`] 相同，但上游 `Memo` 处于毒化态时
    /// 不返回旧缓存，而是返回 [`ReadFault::ComputedPanicked`] / [`ReadFault::GraphCycle`]。
    ///
    /// 内部过渡缝隙，仅供 `zenui-ui` 安全门控实现使用；后续统一并入 Outcome-as-a-Value 读 API。
    #[doc(hidden)]
    pub fn read_once_strict(self) -> Result<T, ReadFault> {
        match self {
            Self::Static(value) => Ok(value),
            Self::Once(value) => Ok(value.into_inner()),
            Self::Dynamic(source) => source.read_once_strict(),
        }
    }

    /// 严格响应式追踪读取：在 `memo` 计算中注册依赖，上游 `Memo` 处于毒化态时
    /// 返回 typed fault 而不返回旧缓存（非环路毒化仍保留依赖边以便恢复后自动重算）。
    ///
    /// 内部过渡缝隙，仅供 `zenui-ui` 安全门控实现使用；后续统一并入 Outcome-as-a-Value 读 API。
    #[doc(hidden)]
    pub fn read_tracked_strict(self) -> Result<T, ReadFault> {
        match self {
            Self::Static(value) => Ok(value),
            Self::Once(value) => Ok(value.into_inner()),
            Self::Dynamic(source) => source.read_tracked_strict(),
        }
    }

    /// [`Read::read_once`] 的别名，强调读取可能失败。
    pub fn try_get(self) -> Result<T, ReadFault> {
        self.read_once()
    }
}

impl From<&'static str> for Read<String> {
    fn from(value: &'static str) -> Self {
        Self::Static(value.to_owned())
    }
}

/// 角色字面量是静态读源；动态角色继续用 `Signal<Role>`/`Memo<Role>` 的
/// 读句柄。角色是封闭枚举，静态值因此可以不经字符串中转。
impl From<zenui_style::vocabulary::Role> for Read<zenui_style::vocabulary::Role> {
    fn from(value: zenui_style::vocabulary::Role) -> Self {
        Self::Static(value)
    }
}

/// 一个 `RowSet` 是 Store 构造的不可变快照，因此可以显式成为读源；
/// 裸 `RowSet` 仍不会自动出现在 `each` 位置——那需要同时给出 `store`。
impl From<RowSet> for Read<RowSet> {
    fn from(value: RowSet) -> Self {
        Self::Once(OnceRead::new(value))
    }
}

/// 文本数据位置：接受字面量、显式 once 与读句柄；裸 `String` 不再隐式成为 once。
pub trait IntoText {
    /// 把文本数据位置归一为 [`Read<String>`]；`&'static str` 成为静态值，
    /// 读句柄原样保留。裸 `String` 不实现本 trait。
    fn into_text(self) -> Read<String>;
}

impl IntoText for &'static str {
    fn into_text(self) -> Read<String> {
        Read::Static(self.to_owned())
    }
}

impl IntoText for Read<String> {
    fn into_text(self) -> Read<String> {
        self
    }
}

/// 属性数据位置：字面量、显式 once 与读句柄；裸 `String`/`bool` 不再隐式成为静态值。
pub trait IntoAttr {
    /// 把属性数据位置归一为 [`AttrValue`]；`Read<String>` 成为文本值，
    /// `Read<bool>` 成为布尔值。裸 `String`/`bool` 不实现本 trait。
    fn into_attr(self) -> AttrValue;
}

impl IntoAttr for &'static str {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(Read::Static(self.to_owned()))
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

impl IntoAttr for Read<Option<String>> {
    fn into_attr(self) -> AttrValue {
        AttrValue::OptionalText(self)
    }
}

impl IntoAttr for Option<String> {
    fn into_attr(self) -> AttrValue {
        AttrValue::OptionalText(Read::Once(OnceRead::new(self)))
    }
}

impl IntoAttr for Option<&'static str> {
    fn into_attr(self) -> AttrValue {
        AttrValue::OptionalText(Read::Static(self.map(str::to_owned)))
    }
}

impl From<Option<&'static str>> for Read<Option<String>> {
    fn from(value: Option<&'static str>) -> Self {
        Self::Static(value.map(str::to_owned))
    }
}

/// 整数数据位置按十进制静态文本发布；`rows` 与 `max-length` 等编辑器配置
/// 在挂载时读取一次，不形成响应式绑定。
impl IntoAttr for i32 {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(Read::Static(self.to_string()))
    }
}

impl IntoAttr for u32 {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(Read::Static(self.to_string()))
    }
}

impl IntoAttr for usize {
    fn into_attr(self) -> AttrValue {
        AttrValue::Text(Read::Static(self.to_string()))
    }
}
